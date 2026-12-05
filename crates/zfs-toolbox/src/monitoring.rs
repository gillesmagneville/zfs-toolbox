// SPDX-License-Identifier: GPL-3.0-only
//! Prometheus and Grafana, seen from the window: the check made at
//! start-up and before opening Grafana, and their installation, offered
//! two ways, each after a warning and a confirmation that say what
//! changes (see `zfs_toolbox_common::monitoring`):
//! - from the repositories: the packages of the system, by the helper of
//!   this computer (the administrator password is asked);
//! - in containers: Podman first when no Compose tool is installed (by
//!   the helper too), then the example stack as the user.
//!
//! Each also gives its own commands, to copy.
//!
//! Every check runs away from the window's thread: it connects to two
//! addresses, which can take a few seconds.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_core::access::Capabilities;
use zfs_core::server::Server;
use zfs_toolbox_common::actions::{self, ActionId, Subject};
use zfs_toolbox_common::grafana::GrafanaConfig;
use zfs_toolbox_common::monitoring::{self, Check, State};

use crate::actions::{ActionContext, Ui};

/// The window, and the servers of its list.
type WindowAndServers = (Rc<Ui>, Rc<Vec<Server>>);

thread_local! {
    /// This computer, as last loaded in the window: the installations go
    /// through its helper.
    static LOCAL: RefCell<Option<ActionContext>> = const { RefCell::new(None) };
    /// The window and its list of servers, known before any page is
    /// loaded: at start-up, the check is usually done first.
    static WINDOW: RefCell<Option<WindowAndServers>> = const { RefCell::new(None) };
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

/// Remembers the window, once it is built.
pub fn set_ui(ui: &Rc<Ui>, servers: &[Server]) {
    WINDOW.with(|w| *w.borrow_mut() = Some((Rc::clone(ui), Rc::new(servers.to_vec()))));
}

/// This computer as listed (or the default local server).
fn local_server(servers: &[Server]) -> Server {
    servers
        .iter()
        .find(|s| s.is_local())
        .cloned()
        .unwrap_or_else(Server::local)
}

/// This computer, to install through its helper: as loaded in the
/// window, or else with the capabilities read with the check.
fn local_context(probed: Option<Capabilities>) -> Option<ActionContext> {
    if let Some(context) = LOCAL.with(|l| l.borrow().clone()) {
        return Some(context);
    }
    let caps = probed?;
    let (ui, servers) = WINDOW.with(|w| w.borrow().clone())?;
    Some(ActionContext {
        server: local_server(&servers),
        caps: Rc::new(caps),
        servers,
        ui,
    })
}

/// The two installations offered on this computer: from the
/// repositories, and in containers.
fn install_actions(context: &ActionContext) -> (actions::Action, actions::Action) {
    let list = actions::actions(&Subject::grafana(&context.server), &context.caps);
    let find = |wanted: &[ActionId]| {
        list.iter()
            .find(|a| wanted.contains(&a.id))
            .cloned()
            .expect("the Grafana row offers both installations")
    };
    (
        find(&[ActionId::MonitoringPackages]),
        find(&[ActionId::ContainerTool, ActionId::MonitoringInstall]),
    )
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
    /// The capabilities of this computer, read when something is
    /// missing and its pages are not loaded yet.
    caps: Option<Capabilities>,
}

fn look(servers: Option<Rc<Vec<Server>>>) -> impl FnOnce() -> Found + Send + 'static {
    // `Rc` stays on the window's thread: only the server goes.
    let server = servers.map(|s| local_server(&s));
    move || {
        let check = monitoring::check(&GrafanaConfig::load());
        let caps = match server {
            Some(server) if !check.ok() => {
                let runner = server.runner();
                Some(Capabilities::probe(&server, runner.as_ref(), &[]))
            }
            _ => None,
        };
        Found { check, caps }
    }
}

fn run(window: &gtk::Window, purpose: Purpose) {
    let window = window.downgrade();
    let servers = LOCAL
        .with(|l| l.borrow().is_none())
        .then(|| WINDOW.with(|w| w.borrow().as_ref().map(|(_, s)| Rc::clone(s))))
        .flatten();
    let task = look(servers);
    glib::spawn_future_local(async move {
        let Ok(found) = gio::spawn_blocking(task).await else {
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

/// One way to install: what it is, its commands to copy, and the button
/// that opens its warning and confirmation (or why it is not possible).
fn way(
    title: &str,
    action: &actions::Action,
    context: &ActionContext,
    dialog: &adw::Window,
    never: &gtk::CheckButton,
    suggested: bool,
) -> gtk::Widget {
    let group = adw::PreferencesGroup::builder()
        .title(title)
        .description(action.warning().unwrap_or_default())
        .build();
    let row = buttons();
    if let Some(commands) = action.commands() {
        row.append(&crate::actions::copy_button(&commands));
    }
    let install = gtk::Button::with_label(&gettext("Install…"));
    if suggested {
        install.add_css_class("suggested-action");
    }
    match &action.availability {
        Ok(()) => {
            // Not while “Don't ask again” is ticked.
            never
                .bind_property("active", &install, "sensitive")
                .invert_boolean()
                .sync_create()
                .build();
        }
        Err(reason) => {
            install.set_sensitive(false);
            install.set_tooltip_text(Some(reason));
            group.set_description(Some(&format!(
                "{}\n{}",
                action.warning().unwrap_or_default(),
                reason
            )));
        }
    }
    {
        let dialog = dialog.clone();
        let context = context.clone();
        let action = action.clone();
        install.connect_clicked(move |_| {
            FROM_EXPLANATION.with(|f| f.set(true));
            dialog.close();
            crate::actions::open(&context, action.clone());
        });
    }
    row.append(&install);
    group.add(&row);
    group.upcast()
}

fn show(window: &gtk::Window, found: Found, purpose: Purpose) {
    let Found { check, caps } = found;
    let (dialog, body) = dialog(window, &gettext("Prometheus and Grafana"));
    body.append(&text(&check.report()));
    // For those who do without Prometheus and Grafana: no check at
    // start-up any more, so nothing is proposed again (it can be turned
    // back on here or in “Grafana address…”).
    let asked = GrafanaConfig::load().checks_at_start();
    let never = gtk::CheckButton::with_label(&gettext(
        "Don't ask again: use ZFS Toolbox without Prometheus and Grafana",
    ));
    never.set_active(!asked);
    let mut first_install: Option<gtk::Widget> = None;
    if !check.ok() {
        body.append(&text(&zfs_toolbox_common::grafana::setup_help()));
        if check.install_helps() {
            match local_context(caps) {
                Some(context) => {
                    body.append(&text(&gettext("ZFS Toolbox can install them on this computer, in one of two ways. Each first says what it changes and asks for your confirmation.")));
                    let (packages, containers) = install_actions(&context);
                    let native = way(
                        &monitoring::repositories_title(),
                        &packages,
                        &context,
                        &dialog,
                        &never,
                        true,
                    );
                    body.append(&native);
                    body.append(&way(
                        &monitoring::containers_title(),
                        &containers,
                        &context,
                        &dialog,
                        &never,
                        false,
                    ));
                    first_install = packages.is_available().then_some(native);
                }
                // No window to install from (should not happen): the
                // commands, each way apart.
                None => {
                    for (title, commands) in [
                        (
                            monitoring::repositories_title(),
                            monitoring::repository_commands(),
                        ),
                        (
                            monitoring::containers_title(),
                            monitoring::container_commands(),
                        ),
                    ] {
                        if commands.is_empty() {
                            continue;
                        }
                        let group = adw::PreferencesGroup::builder().title(title).build();
                        let row = buttons();
                        row.append(&crate::actions::copy_button(&commands));
                        group.add(&row);
                        body.append(&group);
                    }
                }
            }
        }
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
    let close = gtk::Button::with_label(&gettext("Close"));
    {
        let dialog = dialog.clone();
        close.connect_clicked(move |_| dialog.close());
    }
    row.append(&close);
    let mut main = close.clone();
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
        main = open;
    }
    if first_install.is_none() {
        main.add_css_class("suggested-action");
    }
    body.append(&row);
    dialog.set_default_widget(Some(&main));
    dialog.present();
    main.grab_focus();
}

/// Podman was installed by the helper: the containers follow, as the
/// user, then everything that was done is said.
pub fn after_container_tool(context: &ActionContext, output: &str) {
    let mut lines = monitoring::container_tool_report_lines(output);
    let context = context.clone();
    let label = gettext("Install in containers…")
        .trim_end_matches('…')
        .to_owned();
    let progress = adw::Toast::builder()
        .title(gettext(
            "Downloading and starting the containers… This can take a few minutes.",
        ))
        .timeout(0)
        .build();
    context.ui.toasts.add_toast(progress.clone());
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(|| match monitoring::compose_tool() {
            Some(tool) => monitoring::install(&tool, false),
            None => Err(gettext("Podman Compose was not found after its installation: run the commands of the installation in containers by hand.")),
        })
        .await
        .unwrap_or_else(|_| Err(gettext("The action crashed.")));
        progress.dismiss();
        match result {
            Ok(done) | Err(done) => lines.push(done),
        }
        crate::actions::show_message(&context, &label, &lines.join("\n"));
        (context.ui.reload)();
    });
}
