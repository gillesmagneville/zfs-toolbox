// SPDX-License-Identifier: GPL-3.0-only
//! The window of an installation of Prometheus and Grafana (or of
//! Podman): its steps, marked as they start and end, and the lines of
//! apt-get, dnf, Podman or Docker as they come; at the end, the result.
//!
//! What the installation reports comes from other threads through a
//! channel, read from the window's thread a few times a second.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_core::access::{ActionError, Capabilities};
use zfs_core::helper::{Envelope, Report};
use zfs_core::monitoring::Stage;
use zfs_core::ops::Request;
use zfs_toolbox_common::monitoring::{self, Progress, StageState};
use zfs_toolbox_common::{actions, labels};

use crate::actions::ActionContext;

/// What an installation tells the window, from any thread.
pub enum Event {
    /// The steps, once known.
    Stages(Progress),
    /// A step starts.
    Stage(Stage),
    /// A line of a command.
    Line(String),
}

struct Row {
    row: adw::ActionRow,
    spinner: gtk::Spinner,
    icon: gtk::Image,
}

struct Inner {
    receiver: RefCell<Option<mpsc::Receiver<Event>>>,
    window: adw::Window,
    steps: gtk::ListBox,
    rows: RefCell<Vec<(Stage, Row)>>,
    progress: RefCell<Progress>,
    log: gtk::TextBuffer,
    view: gtk::TextView,
    stack: gtk::Stack,
    result: gtk::Label,
    copy: gtk::Button,
    close: gtk::Button,
}

/// The window of one installation.
#[derive(Clone)]
pub struct InstallWindow(Rc<Inner>);

/// At most this many lines are kept in the output (the download of the
/// images writes many).
const MAX_LINES: i32 = 5000;

impl InstallWindow {
    /// Opens the window; `receiver` is read until every sender is gone.
    pub fn open(context: &ActionContext, title: &str, receiver: mpsc::Receiver<Event>) -> Self {
        // keys: none: a progress window, where Enter must not stop the work.
        let window = adw::Window::builder()
            .modal(true)
            .default_width(760)
            .default_height(800)
            .title(title)
            .deletable(false)
            .build();
        if let Some(parent) = context.ui.window.upgrade() {
            window.set_transient_for(Some(&parent));
        }
        let steps = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let log = gtk::TextBuffer::new(None);
        let view = gtk::TextView::builder()
            .buffer(&log)
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(8)
            .right_margin(8)
            .build();
        let result = gtk::Label::builder()
            .selectable(true)
            .wrap(true)
            .xalign(0.0)
            .yalign(0.0)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(8)
            .margin_end(8)
            .build();
        let stack = gtk::Stack::new();
        stack.add_titled(
            &gtk::ScrolledWindow::builder()
                .child(&view)
                .vexpand(true)
                .build(),
            Some("output"),
            &gettext("Output of the commands"),
        );
        stack.add_titled(
            &gtk::ScrolledWindow::builder()
                .child(&result)
                .vexpand(true)
                .build(),
            Some("result"),
            &gettext("Result"),
        );
        let switcher = gtk::StackSwitcher::builder()
            .stack(&stack)
            .halign(gtk::Align::Center)
            .build();
        let frame = gtk::Frame::builder().child(&stack).vexpand(true).build();
        let copy = gtk::Button::builder()
            .label(gettext("Copy"))
            .sensitive(false)
            .build();
        let close = gtk::Button::builder()
            .label(gettext("Close"))
            .css_classes(["suggested-action"])
            .sensitive(false)
            .build();
        let buttons = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .halign(gtk::Align::End)
            .build();
        buttons.append(&copy);
        buttons.append(&close);
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        body.append(&steps);
        body.append(&switcher);
        body.append(&frame);
        body.append(&buttons);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(
            &adw::HeaderBar::builder()
                .title_widget(&adw::WindowTitle::new(title, ""))
                .show_end_title_buttons(false)
                .build(),
        );
        content.append(&body);
        window.set_content(Some(&content));

        let this = InstallWindow(Rc::new(Inner {
            receiver: RefCell::new(Some(receiver)),
            window,
            steps,
            rows: RefCell::new(Vec::new()),
            progress: RefCell::new(Progress::default()),
            log,
            view,
            stack,
            result,
            copy,
            close,
        }));
        {
            let window = this.0.window.clone();
            this.0.close.connect_clicked(move |_| window.close());
        }
        {
            let this = this.clone();
            this.0.copy.clone().connect_clicked(move |button| {
                let log = &this.0.log;
                let output = log.text(&log.start_iter(), &log.end_iter(), false);
                button
                    .clipboard()
                    .set_text(&format!("{}\n\n{output}", this.0.result.text()));
            });
        }
        {
            let this = this.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                if this.drain() {
                    glib::ControlFlow::Continue
                } else {
                    glib::ControlFlow::Break
                }
            });
        }
        this.0.window.present();
        this
    }

    /// Shows the events waiting in the channel; `false` once it is
    /// closed (or the installation is over).
    fn drain(&self) -> bool {
        loop {
            let next = match self.0.receiver.borrow().as_ref() {
                Some(receiver) => receiver.try_recv(),
                None => return false,
            };
            match next {
                Ok(event) => self.apply(event),
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.0.receiver.replace(None);
                    return false;
                }
            }
        }
    }

    fn apply(&self, event: Event) {
        match event {
            Event::Stages(progress) => {
                *self.0.progress.borrow_mut() = progress;
                self.show_stages();
            }
            Event::Stage(stage) => {
                self.0.progress.borrow_mut().start(stage);
                self.show_stages();
            }
            Event::Line(line) => self.add_line(&line),
        }
    }

    fn add_line(&self, line: &str) {
        let log = &self.0.log;
        let mut end = log.end_iter();
        if log.char_count() > 0 {
            log.insert(&mut end, "\n");
        }
        log.insert(&mut end, line);
        if log.line_count() > MAX_LINES {
            let mut start = log.start_iter();
            let mut cut = log
                .iter_at_line(log.line_count() - MAX_LINES)
                .unwrap_or(start);
            log.delete(&mut start, &mut cut);
        }
        let mark = log.create_mark(None, &log.end_iter(), false);
        self.0.view.scroll_mark_onscreen(&mark);
        log.delete_mark(&mark);
    }

    /// Shows each step with its mark: a spinner while it runs.
    fn show_stages(&self) {
        let progress = self.0.progress.borrow();
        let mut rows = self.0.rows.borrow_mut();
        let same = rows.len() == progress.stages.len()
            && rows
                .iter()
                .zip(&progress.stages)
                .all(|((a, _), (b, _))| a == b);
        if !same {
            for (_, row) in rows.drain(..) {
                self.0.steps.remove(&row.row);
            }
            for (stage, _) in &progress.stages {
                let spinner = gtk::Spinner::builder().width_request(16).build();
                let icon = gtk::Image::builder().pixel_size(16).build();
                let row = adw::ActionRow::builder()
                    .title(crate::widgets::escape(&monitoring::stage_label(*stage)))
                    .build();
                row.add_prefix(&spinner);
                row.add_prefix(&icon);
                self.0.steps.append(&row);
                rows.push((*stage, Row { row, spinner, icon }));
            }
        }
        for ((_, row), (_, state)) in rows.iter().zip(&progress.stages) {
            let running = *state == StageState::Running;
            row.spinner.set_visible(running);
            row.spinner.set_spinning(running);
            row.icon.set_visible(!running);
            for class in ["success", "error", "dim-label"] {
                row.icon.remove_css_class(class);
                row.row.remove_css_class(class);
            }
            let (icon, class, subtitle) = match state {
                StageState::Waiting => ("", "dim-label", String::new()),
                StageState::Running => ("", "", gettext("In progress…")),
                StageState::Done => ("emblem-ok-symbolic", "success", gettext("Done")),
                StageState::Skipped => ("", "dim-label", gettext("Not needed here")),
                StageState::Failed => ("dialog-error-symbolic", "error", gettext("Failed")),
            };
            row.icon.set_icon_name((!icon.is_empty()).then_some(icon));
            if !class.is_empty() {
                row.icon.add_css_class(class);
            }
            if matches!(state, StageState::Waiting | StageState::Skipped) {
                row.row.add_css_class("dim-label");
            }
            row.row.set_subtitle(&crate::widgets::escape(&subtitle));
        }
    }

    /// The end: the steps are marked, the result is shown and the window
    /// can be closed. Events still in the channel are shown first.
    pub fn finish(&self, ok: bool, result: &str) {
        self.drain();
        self.0.receiver.replace(None);
        self.0.progress.borrow_mut().finish(ok);
        self.show_stages();
        self.0.result.set_label(result);
        self.0.stack.set_visible_child_name("result");
        self.0.copy.set_sensitive(true);
        self.0.close.set_sensitive(true);
        self.0.window.set_deletable(true);
        self.0.close.grab_focus();
    }
}

/// The lines of the result of the helper, as the other actions show them.
fn result_text(request: &Request, result: &Result<String, ActionError>) -> String {
    match result {
        Ok(output) => actions::output_lines(request, output).join("\n"),
        Err(error) => labels::action_error(error),
    }
}

/// Installs from the repositories, or Podman then the containers: the
/// helper of this computer does the first part and reports its steps and
/// the lines of apt-get or dnf; the containers follow as the user.
pub fn run(context: &ActionContext, label: &str, envelope: Envelope) {
    let (sender, receiver) = mpsc::channel();
    let window = InstallWindow::open(context, label, receiver);
    let context = context.clone();
    glib::spawn_future_local(async move {
        let server = context.server.clone();
        let caps = Capabilities::clone(&context.caps);
        let request = envelope.request.clone();
        let helper_sender = sender.clone();
        let result = gio::spawn_blocking(move || {
            if let Some(progress) = Progress::for_request(&envelope.request) {
                let _ = helper_sender.send(Event::Stages(progress));
            }
            let sender = std::sync::Mutex::new(helper_sender);
            let progress = |report: Report| {
                let event = match report {
                    Report::Stage(stage) => Event::Stage(stage),
                    Report::Log(line) => Event::Line(line),
                    _ => return,
                };
                let _ = sender.lock().expect("sender").send(event);
            };
            zfs_core::access::execute_with_progress(&server, &caps, &envelope, Some(&progress))
        })
        .await
        .unwrap_or_else(|_| {
            Err(ActionError::Failed(gettext(
                "The administration helper crashed.",
            )))
        });
        if let Ok(output) = &result {
            actions::after_success(&request, output);
        }
        let mut text = result_text(&request, &result);
        let mut ok = result.is_ok();
        // Podman is installed: the containers follow, as the user.
        if ok && matches!(request, Request::ContainerToolInstall { .. }) {
            let _ = sender.send(Event::Stage(Stage::Containers));
            let done = containers(sender).await;
            ok = done.is_ok();
            text.push('\n');
            text.push_str(match &done {
                Ok(done) | Err(done) => done,
            });
        } else {
            drop(sender);
        }
        window.finish(ok, &text);
        (context.ui.reload)();
    });
}

/// Downloads and starts the containers, as the user, with each line of
/// Podman or Docker sent to the window.
async fn containers(sender: mpsc::Sender<Event>) -> Result<String, String> {
    gio::spawn_blocking(move || {
        let sender = std::sync::Mutex::new(sender);
        let line = |line: String| {
            let _ = sender.lock().expect("sender").send(Event::Line(line));
        };
        match monitoring::compose_tool() {
            Some(tool) => monitoring::install(&tool, monitoring::Shown::Lines(&line)),
            None => Err(gettext("Podman Compose was not found after its installation: run the commands of the installation in containers by hand.")),
        }
    })
    .await
    .unwrap_or_else(|_| Err(gettext("The action crashed.")))
}

/// Installs in containers when Podman or Docker is there already.
pub fn run_containers(context: &ActionContext, label: &str) {
    let (sender, receiver) = mpsc::channel();
    let window = InstallWindow::open(context, label, receiver);
    let _ = sender.send(Event::Stages(Progress::new(vec![Stage::Containers])));
    let _ = sender.send(Event::Stage(Stage::Containers));
    let context = context.clone();
    glib::spawn_future_local(async move {
        let done = if monitoring::compose_tool().is_some() {
            containers(sender).await
        } else {
            Err(format!(
                "{}\n\n{}",
                gettext("No container tool (Podman or Docker with Compose) was found. Install one, then try again, or run these commands:"),
                monitoring::container_commands()
            ))
        };
        window.finish(
            done.is_ok(),
            match &done {
                Ok(text) | Err(text) => text,
            },
        );
        (context.ui.reload)();
    });
}
