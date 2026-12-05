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

/// The two installations offered on this computer: from the
/// repositories of the system, and in containers (through the helper
/// when Podman is missing, otherwise as the user).
struct Installs {
    context: ActionContext,
    packages: actions::Action,
    containers: actions::Action,
}

fn installs() -> Option<Installs> {
    let context = LOCAL.with(|l| l.borrow().clone())?;
    let list = actions::actions(&Subject::grafana(&context.server), &context.caps);
    let find = |ids: &[ActionId]| list.iter().find(|a| ids.contains(&a.id)).cloned();
    let packages = find(&[ActionId::MonitoringPackages])?;
    let containers = find(&[ActionId::MonitoringContainers, ActionId::MonitoringInstall])?;
    Some(Installs {
        context,
        packages,
        containers,
    })
}

/// Waits until the pages of this computer are loaded (the check at
/// start-up can end first), for at most ten seconds.
async fn local_loaded() {
    for _ in 0..50 {
        if LOCAL.with(|l| l.borrow().is_some()) {
            return;
        }
        glib::timeout_future(std::time::Duration::from_millis(200)).await;
    }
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
        if !found.check.ok() && found.check.install_helps() {
            local_loaded().await;
        }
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

/// A block of commands to copy, with its button.
fn commands_block(title: &str, commands: &str) -> gtk::Box {
    let block = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    let head = gtk::Box::builder().spacing(8).build();
    head.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["heading"])
            .build(),
    );
    let copy = gtk::Button::with_label(&gettext("Copy"));
    {
        let commands = commands.to_owned();
        copy.connect_clicked(move |button| button.clipboard().set_text(&commands));
    }
    head.append(&copy);
    block.append(&head);
    let code = gtk::Label::builder()
        .label(commands)
        .xalign(0.0)
        .selectable(true)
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
    block.append(&gtk::Frame::builder().child(&scrolled).build());
    block
}

/// One way to install them: what it is, and its button (or why it
/// cannot be used here).
fn install_row(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: &str,
    action: Option<&actions::Action>,
) -> Option<gtk::Button> {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(glib::markup_escape_text(subtitle).as_str())
        .build();
    let button = match action {
        Some(action) if action.is_available() => {
            let button = gtk::Button::builder()
                .label(gettext("Install…"))
                .valign(gtk::Align::Center)
                .build();
            row.add_suffix(&button);
            Some(button)
        }
        Some(action) => {
            if let Err(reason) = &action.availability {
                row.set_subtitle(
                    glib::markup_escape_text(&format!("{subtitle}\n{reason}")).as_str(),
                );
            }
            None
        }
        None => None,
    };
    group.add(&row);
    button
}

fn show(window: &gtk::Window, found: Found, purpose: Purpose) {
    let Found { check, tool } = found;
    let (dialog, body) = dialog(window, &gettext("Prometheus and Grafana"));
    body.append(&text(&check.report()));
    let installs = installs();
    let offer = !check.ok() && check.install_helps();
    if !check.ok() {
        body.append(&text(&zfs_toolbox_common::grafana::setup_help()));
    }
    // For those who do without Prometheus and Grafana: no check at
    // start-up any more, so nothing is proposed again (it can be turned
    // back on here or in “Grafana address…”).
    let asked = GrafanaConfig::load().checks_at_start();
    let never = gtk::CheckButton::with_label(&gettext(
        "Don't ask again: use ZFS Toolbox without Prometheus and Grafana",
    ));
    never.set_active(!asked);
    let mut main: Option<gtk::Button> = None;
    if offer {
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Install them on this computer"))
            .description(gettext("ZFS Toolbox does it for you, after a confirmation that lists every change. Changes to the system ask for the administrator password."))
            .build();
        let start = |button: Option<gtk::Button>, action: Option<actions::Action>| {
            let (Some(button), Some(action), Some(installs)) = (button, action, installs.as_ref())
            else {
                return None;
            };
            let dialog = dialog.clone();
            let context = installs.context.clone();
            let window = window.clone();
            let tool = tool.clone();
            button.connect_clicked(move |_| {
                FROM_EXPLANATION.with(|f| f.set(true));
                dialog.close();
                // As the user only, with a Compose tool found here: its
                // own confirmation.
                match (&action.id, &tool) {
                    (ActionId::MonitoringInstall, Some(tool)) => {
                        FROM_EXPLANATION.with(|f| f.set(false));
                        confirm_install(&window, tool.clone());
                    }
                    _ => crate::actions::open(&context, action.clone()),
                }
            });
            // Not while “Don't ask again” is ticked.
            never
                .bind_property("active", &button, "sensitive")
                .invert_boolean()
                .sync_create()
                .build();
            Some(button)
        };
        let packages = installs.as_ref().map(|i| i.packages.clone());
        let containers = installs.as_ref().map(|i| i.containers.clone());
        let repositories = install_row(
            &group,
            &gettext("From the repositories (recommended)"),
            &gettext("The packages prometheus and grafana of the system, kept up to date with it. The repository that provides a missing one is added (Grafana Labs on Debian and Ubuntu, EPEL on RHEL)."),
            packages.as_ref(),
        );
        let in_containers = install_row(
            &group,
            &gettext("In containers"),
            &gettext("Podman is installed if needed, then Prometheus and Grafana run in two containers as your user. Their images (about 500 MB) come from Docker Hub."),
            containers.as_ref(),
        );
        main = start(repositories, packages);
        let other = start(in_containers, containers);
        if main.is_none() {
            main = other;
        }
        if installs.is_none() {
            body.append(&text(&gettext(
                "To install them from here, choose “This computer” in the list of servers first.",
            )));
        }
        body.append(&group);
        // By hand: each way on its own, to copy.
        let by_hand = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(6)
            .build();
        let native = monitoring::native_commands(&zfs_core::monitoring::Facts::gather());
        if !native.is_empty() {
            by_hand.append(&commands_block(&gettext("From the repositories"), &native));
        }
        by_hand.append(&commands_block(
            &gettext("In containers, as your user"),
            &monitoring::install_commands(tool.as_deref()),
        ));
        body.append(
            &gtk::Expander::builder()
                .label(gettext("Install them by hand"))
                .child(&by_hand)
                .build(),
        );
    }
    // Below the scrolled text: the choice and the buttons stay in view.
    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    if !check.ok() {
        footer.append(&never);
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
    footer.append(&row);
    let main = match main {
        Some(button) => {
            button.add_css_class("suggested-action");
            button
        }
        None => {
            close.add_css_class("suggested-action");
            close
        }
    };
    // Long with the commands shown: scrolls rather than leave the
    // screen.
    dialog.set_content(None::<&gtk::Widget>);
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(640)
        .vexpand(true)
        .child(&body)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&scrolled);
    content.append(&footer);
    dialog.set_content(Some(&content));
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
