// SPDX-License-Identifier: GPL-3.0-only
//! Prometheus and Grafana, seen from the window: the check made at
//! start-up and before opening Grafana, and their installation: from the
//! packages of the system, through the helper of this computer (the same
//! action as in the menu of the Grafana row), or in containers (see
//! `zfs_toolbox_common::monitoring`).
//!
//! Every check runs away from the window's thread: it connects to two
//! addresses, which can take a few seconds.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_toolbox_common::actions::{self, ActionId, Subject};
use zfs_toolbox_common::grafana::GrafanaConfig;
use zfs_toolbox_common::monitoring::{self, Check, State};

use crate::actions::ActionContext;

thread_local! {
    /// This computer, as last loaded in the window: the installation from
    /// the packages goes through its helper.
    static LOCAL: RefCell<Option<ActionContext>> = const { RefCell::new(None) };
    /// An installation was chosen from the explanation: refusing its
    /// confirmation shows the explanation again.
    static FROM_EXPLANATION: Cell<bool> = const { Cell::new(false) };
}

/// The confirmation of an installation was closed, confirmed or not.
pub fn confirmation_closed(window: &gtk::Window, confirmed: bool) {
    if FROM_EXPLANATION.with(|f| f.replace(false)) && !confirmed {
        report(window);
    }
}

/// Remembers this computer, each time its pages are loaded.
pub fn set_local(context: &ActionContext) {
    LOCAL.with(|l| *l.borrow_mut() = Some(context.clone()));
}

/// The installations from the packages, for this computer: from the
/// configured repositories, and after adding the missing one when one
/// is missing.
fn native_actions() -> Option<(ActionContext, actions::Action, Option<actions::Action>)> {
    let context = LOCAL.with(|l| l.borrow().clone())?;
    let list = actions::actions(&Subject::grafana(&context.server), &context.caps);
    let find = |id| list.iter().find(|a| a.id == id).cloned();
    let packages = find(ActionId::MonitoringPackages)?;
    let repository = find(ActionId::MonitoringRepository).filter(|a| a.is_available());
    Some((context, packages, repository))
}

/// Why the check is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    /// When the window opens: only shown when something is missing.
    Startup,
    /// Before opening this address.
    Open(String),
    /// Asked from the menu: always shown.
    Report,
}

/// What the background check found.
struct Found {
    check: Check,
    /// `docker compose`, `podman compose`…, when one exists.
    tool: Option<Vec<String>>,
}

fn look() -> Found {
    let check = monitoring::check(&GrafanaConfig::load());
    let tool = if check.ok() {
        None
    } else {
        monitoring::compose_tool()
    };
    Found { check, tool }
}

fn run(window: &gtk::Window, purpose: Purpose) {
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let Ok(found) = gio::spawn_blocking(look).await else {
            return;
        };
        let Some(window) = window.upgrade() else {
            return;
        };
        match &purpose {
            Purpose::Open(link) if found.check.ok() => launch(&window, link),
            Purpose::Startup if found.check.ok() => {}
            _ => show(&window, found, purpose),
        }
    });
}

/// When the window opens, unless turned off: says if Prometheus or
/// Grafana does not answer.
pub fn check_at_startup(window: &gtk::Window) {
    if GrafanaConfig::load().checks_at_start() {
        run(window, Purpose::Startup);
    }
}

/// Opens Grafana once both answer; otherwise says what is missing first.
pub fn open_grafana(window: &gtk::Window, link: &str) {
    run(window, Purpose::Open(link.to_owned()));
}

/// Shows what was found, whatever it is.
pub fn report(window: &gtk::Window) {
    run(window, Purpose::Report);
}

/// Opens a web address in the default browser of this desktop.
fn launch(window: &gtk::Window, uri: &str) {
    if let Err(error) = gio::AppInfo::launch_default_for_uri(uri, None::<&gio::AppLaunchContext>) {
        message(
            window,
            "Grafana",
            &zfs_toolbox_common::i18n::gettext_f(
                "Could not open the browser ({}). Open this address in a browser:\n{}",
                &[&error.to_string(), uri],
            ),
        );
    }
}

fn dialog(window: &gtk::Window, title: &str) -> (adw::Window, gtk::Box) {
    let dialog = adw::Window::builder()
        .modal(true)
        .transient_for(window)
        .default_width(720)
        .title(title)
        .build();
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    body.append(
        &gtk::Label::builder()
            .label(title)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["title-3"])
            .build(),
    );
    dialog.set_content(Some(&body));
    (dialog, body)
}

fn text(label: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(label)
        .wrap(true)
        .xalign(0.0)
        .build()
}

/// A row of buttons, at the right.
fn buttons() -> gtk::Box {
    gtk::Box::builder()
        .spacing(8)
        .halign(gtk::Align::End)
        .margin_top(6)
        .build()
}

fn message(window: &gtk::Window, title: &str, body_text: &str) {
    let (dialog, body) = dialog(window, title);
    body.append(&text(body_text));
    let row = buttons();
    let close = gtk::Button::with_label(&gettext("Close"));
    {
        let dialog = dialog.clone();
        close.connect_clicked(move |_| dialog.close());
    }
    row.append(&close);
    body.append(&row);
    dialog.present();
}

fn show(window: &gtk::Window, found: Found, purpose: Purpose) {
    let Found { check, tool } = found;
    let (dialog, body) = dialog(window, &gettext("Prometheus and Grafana"));
    body.append(&text(&check.report()));
    let commands = monitoring::manual_commands();
    let native = native_actions().filter(|(_, a, _)| a.is_available());
    if !check.ok() {
        body.append(&text(&zfs_toolbox_common::grafana::setup_help()));
        if check.install_helps() {
            if let Some((_, _, repository)) = &native {
                body.append(&text(&gettext("“Install…” installs them from the packages of this system, as administrator, from the repositories already configured, after a confirmation that lists every package and file.")));
                if let Some(repository) = repository {
                    body.append(&text(&zfs_toolbox_common::i18n::gettext_f("“{}” first adds the repository that provides the missing package, after a confirmation that says what is trusted (address, key) and which files are written. Refusing comes back here.", &[repository.label.trim_end_matches('…')])));
                }
            }
            body.append(&text(&gettext("To install them by hand:")));
            let code = gtk::Label::builder()
                .label(&commands)
                .xalign(0.0)
                .css_classes(["monospace"])
                .margin_top(8)
                .margin_bottom(8)
                .margin_start(8)
                .margin_end(8)
                .build();
            let scrolled = gtk::ScrolledWindow::builder()
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .child(&code)
                .build();
            body.append(&gtk::Frame::builder().child(&scrolled).build());
        }
    }
    // For those who do without Prometheus and Grafana: no check at
    // start-up any more, so nothing is proposed again (it can be turned
    // back on here or in “Grafana address…”).
    let asked = GrafanaConfig::load().checks_at_start();
    let never = gtk::CheckButton::with_label(&gettext(
        "Don't ask again: use ZFS Toolbox without Prometheus and Grafana",
    ));
    never.set_active(!asked);
    if !check.ok() {
        body.append(&never);
    }
    {
        let never = never.clone();
        dialog.connect_close_request(move |_| {
            if never.is_active() == asked {
                if let Err(e) = monitoring::set_check_at_start(!never.is_active()) {
                    eprintln!("grafana.toml: {e}");
                }
            }
            glib::Propagation::Proceed
        });
    }
    let row = buttons();
    if !check.ok() && check.install_helps() {
        let copy = gtk::Button::with_label(&gettext("Copy the commands"));
        let commands = commands.clone();
        copy.connect_clicked(move |button| button.clipboard().set_text(&commands));
        row.append(&copy);
    }
    let close = gtk::Button::with_label(&gettext("Close"));
    {
        let dialog = dialog.clone();
        close.connect_clicked(move |_| dialog.close());
    }
    row.append(&close);
    if let (Purpose::Open(link), State::Answers) = (&purpose, check.grafana.state) {
        let open = gtk::Button::with_label(&gettext("Open Grafana anyway"));
        let dialog = dialog.clone();
        let link = link.clone();
        let window = window.clone();
        open.connect_clicked(move |_| {
            dialog.close();
            launch(&window, &link);
        });
        row.append(&open);
    }
    if let Some(tool) = tool.filter(|_| check.install_helps()) {
        let containers = gtk::Button::with_label(&gettext("In containers…"));
        never
            .bind_property("active", &containers, "sensitive")
            .invert_boolean()
            .sync_create()
            .build();
        let dialog = dialog.clone();
        let window = window.clone();
        containers.connect_clicked(move |_| {
            dialog.close();
            confirm_install(&window, tool.clone());
        });
        row.append(&containers);
    }
    let main = match native.filter(|_| check.install_helps()) {
        Some((context, action, repository)) => {
            let install_button = |label: &str, action: actions::Action| {
                let button = gtk::Button::with_label(label);
                let dialog = dialog.clone();
                let context = context.clone();
                button.connect_clicked(move |_| {
                    FROM_EXPLANATION.with(|f| f.set(true));
                    dialog.close();
                    crate::actions::open(&context, action.clone());
                });
                // Not while “Don't ask again” is ticked.
                never
                    .bind_property("active", &button, "sensitive")
                    .invert_boolean()
                    .sync_create()
                    .build();
                row.append(&button);
                button
            };
            let install = install_button(&gettext("Install…"), action);
            match repository {
                Some(repository) => {
                    let label = repository.label.clone();
                    let with_repository = install_button(&label, repository);
                    with_repository.add_css_class("suggested-action");
                    with_repository
                }
                None => {
                    install.add_css_class("suggested-action");
                    install
                }
            }
        }
        None => {
            close.add_css_class("suggested-action");
            close
        }
    };
    body.append(&row);
    dialog.set_default_widget(Some(&main));
    dialog.present();
    main.grab_focus();
}

/// Asks before installing: what is downloaded, where, and how it runs.
fn confirm_install(window: &gtk::Window, tool: Vec<String>) {
    let (dialog, body) = dialog(window, &gettext("Install Prometheus and Grafana?"));
    body.append(&text(&monitoring::install_description(&tool)));
    let row = buttons();
    let cancel = gtk::Button::with_label(&gettext("Cancel"));
    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| dialog.close());
    }
    let install = gtk::Button::builder()
        .label(gettext("Install"))
        .css_classes(["suggested-action"])
        .build();
    row.append(&cancel);
    row.append(&install);
    body.append(&row);
    {
        let dialog = dialog.clone();
        let body = body.clone();
        let row = row.clone();
        let window = window.clone();
        install.connect_clicked(move |_| {
            body.remove(&row);
            let spinner = gtk::Spinner::builder().spinning(true).build();
            let progress = gtk::Box::builder().spacing(12).build();
            progress.append(&spinner);
            progress.append(&text(&gettext(
                "Downloading and starting the containers… This can take a few minutes.",
            )));
            body.append(&progress);
            dialog.set_deletable(false);
            let tool = tool.clone();
            let dialog = dialog.clone();
            let window = window.clone();
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || monitoring::install(&tool, false))
                    .await
                    .unwrap_or_else(|_| Err(gettext("The action crashed.")));
                dialog.close();
                match result {
                    Ok(done) => message(&window, &gettext("Prometheus and Grafana"), &done),
                    Err(e) => message(&window, &gettext("Prometheus and Grafana"), &e),
                }
            });
        });
    }
    dialog.present();
}
