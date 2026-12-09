// SPDX-License-Identifier: GPL-3.0-only
//! The window of a running transfer (`zfs send`, `zfs receive`): its
//! progress, speed and time left, a button to stop it, and its result.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_core::access::{ActionError, Capabilities};
use zfs_core::transfer::{self, Cancel, Job, Progress};
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::{labels, sendrecv};

use crate::actions::ActionContext;

/// Where the data goes, in a few words.
fn route(job: &Job, server: &str) -> String {
    use transfer::{Destination, Origin};
    match job {
        Job::Send { send, to, .. } => {
            let what = if send.snapshot.is_empty() {
                gettext("interrupted transfer")
            } else {
                send.snapshot.clone()
            };
            let to = match to {
                Destination::SameServer(receive) => receive.target.clone(),
                Destination::OtherServer { server, receive } => {
                    format!("{}:{}", server.name, receive.target)
                }
                Destination::Ssh { target, receive } => {
                    format!("{}:{}", target.destination(), receive.target)
                }
                Destination::ServerFile(path) => format!("{server}:{path}"),
                Destination::LocalFile(path) => path.display().to_string(),
            };
            format!("{server}:{what} → {to}")
        }
        Job::Receive { receive, from } => {
            let from = match from {
                Origin::ServerFile(path) => format!("{server}:{path}"),
                Origin::LocalFile(path) => path.display().to_string(),
            };
            format!("{from} → {server}:{}", receive.target)
        }
    }
}

/// Starts a transfer in the background and shows its progress.
pub fn run(context: &ActionContext, label: &str, job: Job, ticket: Option<String>) {
    let title = label.trim_end_matches('…').to_owned();
    // keys: none: a progress window, where Enter must not stop the work.
    let window = adw::Window::builder()
        .modal(true)
        .default_width(560)
        .title(&title)
        .build();
    if let Some(parent) = context.ui.window.upgrade() {
        window.set_transient_for(Some(&parent));
    }
    let heading = gtk::Label::builder()
        .label(route(&job, &context.server.name))
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .css_classes(["heading"])
        .build();
    let status = gtk::Label::builder()
        .label(gettext(
            "Starting… (an administrator password may be asked)",
        ))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let bar = gtk::ProgressBar::builder().show_text(true).build();
    let detail = gtk::Label::builder()
        .label(" ")
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .build();
    let stop = gtk::Button::builder()
        .label(gettext("Stop"))
        .css_classes(["destructive-action"])
        .halign(gtk::Align::End)
        .build();
    let close = gtk::Button::builder()
        .label(gettext("Close"))
        .css_classes(["suggested-action"])
        .halign(gtk::Align::End)
        .visible(false)
        .build();
    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk::Align::End)
        .build();
    buttons.append(&stop);
    buttons.append(&close);
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    body.append(&heading);
    body.append(&bar);
    body.append(&status);
    body.append(&detail);
    body.append(&buttons);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&adw::HeaderBar::new());
    content.append(&body);
    window.set_content(Some(&content));

    let cancel = Cancel::new();
    let progress: Arc<Mutex<Option<Progress>>> = Arc::default();
    let running = std::rc::Rc::new(std::cell::Cell::new(true));
    {
        let cancel = cancel.clone();
        let status = status.clone();
        stop.connect_clicked(move |button| {
            cancel.cancel();
            button.set_sensitive(false);
            status.set_label(&gettext("Stopping…"));
        });
    }
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    // Closing the window while the transfer runs stops it.
    {
        let running = running.clone();
        let stop = stop.clone();
        window.connect_close_request(move |_| {
            if running.get() {
                stop.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    // The progress, read a few times a second.
    {
        let progress = Arc::clone(&progress);
        let running = running.clone();
        let bar = bar.clone();
        let status = status.clone();
        let cancel = cancel.clone();
        glib::timeout_add_local(Duration::from_millis(250), move || {
            if !running.get() {
                return glib::ControlFlow::Break;
            }
            let Some(now) = *progress.lock().expect("progress") else {
                return glib::ControlFlow::Continue;
            };
            match now.fraction() {
                Some(fraction) => {
                    bar.set_fraction(fraction);
                    bar.set_text(Some(&format!("{:.0} %", fraction * 100.0)));
                }
                None => {
                    bar.pulse();
                    bar.set_text(Some(&labels::size(now.bytes)));
                }
            }
            if !cancel.is_cancelled() {
                status.set_label(&sendrecv::progress_line(&now));
            }
            glib::ControlFlow::Continue
        });
    }

    let stop_focus = stop.clone();
    let context = context.clone();
    let server = context.server.clone();
    let caps = Capabilities::clone(&context.caps);
    let shared = Arc::clone(&progress);
    let worker_cancel = cancel.clone();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            transfer::run(&job, &server, &caps, ticket, &worker_cancel, &mut |p| {
                *shared.lock().expect("progress") = Some(*p);
            })
        })
        .await
        .unwrap_or_else(|_| Err(ActionError::Failed(gettext("The transfer crashed."))));
        running.set(false);
        stop.set_visible(false);
        close.set_visible(true);
        close.grab_focus();
        for class in ["dim-label", "success", "warning", "error"] {
            status.remove_css_class(class);
        }
        match result {
            Ok(done) => {
                bar.set_fraction(1.0);
                bar.set_text(Some("100 %"));
                status.set_label(&sendrecv::done_message(&done));
                status.add_css_class("success");
                detail.set_label("");
                context
                    .ui
                    .toasts
                    .add_toast(crate::widgets::toast(&gettext_f("{}: done.", &[&title])));
            }
            Err(ActionError::Interrupted) => {
                status.set_label(&gettext("Stopped."));
                status.add_css_class("warning");
                detail.set_label(&labels::action_error(&ActionError::Interrupted));
            }
            Err(error) => {
                status.set_label(&gettext("The transfer failed."));
                status.add_css_class("error");
                detail.set_label(&labels::action_error(&error));
            }
        }
        (context.ui.reload)();
    });
    window.present();
    // Otherwise the selectable heading takes the focus and shows selected.
    stop_focus.grab_focus();
}
