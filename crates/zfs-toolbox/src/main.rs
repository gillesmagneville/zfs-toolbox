// SPDX-License-Identifier: GPL-3.0-only
//! ZFS Toolbox: a GTK4 desktop application to manage OpenZFS on Linux.

mod actions;
mod config;
mod declarative;
mod install;
mod monitoring;
mod overview;
mod pages;
mod timing;
mod transfer;
mod tray;
mod widgets;
mod window;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_toolbox_common::i18n::{fill, gettext_f};

fn show_about(app: &adw::Application) {
    // No authors: they would add a "Credits" tab. The credits are lines
    // of the single "About" page instead (see `about_credits`).
    let mut about = gtk::AboutDialog::builder()
        .program_name("ZFS Toolbox")
        .logo_icon_name(config::APP_ID)
        .version(config::VERSION)
        .comments(gettext(
            "Manage OpenZFS pools, datasets, snapshots and replication",
        ))
        .website(config::REPOSITORY)
        .license_type(gtk::License::Gpl30Only)
        .modal(true);
    if let Some(window) = app.active_window() {
        about = about.transient_for(&window);
    }
    let about = about.build();
    // The "About" page is the child named "main" of the dialog's stack,
    // and ends with the license text ("This program comes with absolutely
    // no warranty…"): the credits go below it.
    if let Some(page) = find_stack(about.upcast_ref())
        .and_then(|stack| stack.child_by_name("main"))
        .and_then(|page| page.downcast::<gtk::Box>().ok())
    {
        page.append(&about_credits());
    }
    about.present();
}

/// The first stack inside `widget`.
fn find_stack(widget: &gtk::Widget) -> Option<gtk::Stack> {
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Ok(stack) = current.clone().downcast::<gtk::Stack>() {
            return Some(stack);
        }
        if let Some(stack) = find_stack(&current) {
            return Some(stack);
        }
        child = current.next_sibling();
    }
    None
}

/// The credits of the "About" page: author, help and license, centred.
fn about_credits() -> gtk::Box {
    let credits = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .halign(gtk::Align::Center)
        .build();
    let claude = r#"<a href="https://claude.ai">Claude.ai</a>"#;
    let lines = [
        widgets::escape(&gettext_f("Developed by {}", &["Gilles MAGNEVILLE"])),
        fill(
            widgets::escape(&gettext("Designed with the help of {} (Anthropic)")),
            &[claude],
        ),
        widgets::escape(&gettext("Distributed under the GNU GPL v3 license")),
    ];
    for line in lines {
        let label = gtk::Label::builder()
            .label(line)
            .use_markup(true)
            .justify(gtk::Justification::Center)
            .wrap(true)
            .build();
        label.add_css_class("about-credits");
        credits.append(&label);
    }
    credits
}

fn main() -> glib::ExitCode {
    zfs_toolbox_common::i18n::init();
    glib::set_application_name("ZFS Toolbox");
    // One password per window (see zfs_core::session).
    zfs_core::session::enable();

    let app = adw::Application::builder()
        .application_id(config::APP_ID)
        .build();

    app.add_action_entries([
        gio::ActionEntry::builder("about")
            .activate(|app: &adw::Application, _, _| show_about(app))
            .build(),
        gio::ActionEntry::builder("quit")
            .activate(|app: &adw::Application, _, _| tray::quit(app, false))
            .build(),
        gio::ActionEntry::builder("quit-stop-notifications")
            .activate(|app: &adw::Application, _, _| tray::quit(app, true))
            .build(),
    ]);
    app.set_accels_for_action("app.quit", &["<Control>q"]);

    // `--background`: started at login, only in the notification area.
    let args: Vec<String> = std::env::args().collect();
    let at_login = args.iter().any(|a| a == "--background");
    let args: Vec<String> = args.into_iter().filter(|a| a != "--background").collect();
    // The user may want every start that way: “Start-up…” in the
    // desktop notifications. The icon needs a followed server.
    let desktop = zfs_toolbox_common::desktop::DesktopConfig::load();
    let start_hidden = !at_login && desktop.start_hidden && !desktop.servers.is_empty();
    let background = at_login || start_hidden;

    app.connect_startup(move |app| {
        timing::start_watchdog();
        tray::start(app, background);
        if start_hidden {
            // No notification area after all: open the window rather
            // than run unseen.
            let app = app.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_secs(8), move || {
                if let Some(app) = app.upgrade() {
                    if !tray::is_shown() && app.windows().is_empty() {
                        app.activate();
                    }
                }
            });
        }
    });
    let checked = std::cell::Cell::new(false);
    let first = std::cell::Cell::new(background);
    app.connect_activate(move |app| {
        if first.replace(false) {
            return;
        }
        if let Some(window) = app
            .active_window()
            .or_else(|| app.windows().into_iter().next())
        {
            window.present();
        } else {
            let window = window::build(app);
            window.connect_map(|window| timing::log_setup(window.upcast_ref()));
            window.present();
            // Once per run: can the metrics be viewed in Grafana?
            if !checked.replace(true) {
                monitoring::check_at_startup(window.upcast_ref());
            }
        }
    });

    app.run_with_args(&args)
}
