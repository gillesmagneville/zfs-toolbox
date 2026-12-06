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

fn show_about(app: &adw::Application) {
    let mut about = gtk::AboutDialog::builder()
        .program_name("ZFS Toolbox")
        .logo_icon_name(config::APP_ID)
        .version(config::VERSION)
        .comments(gettext(
            "Manage OpenZFS pools, datasets, snapshots and replication",
        ))
        .website(config::REPOSITORY)
        .license_type(gtk::License::Gpl30Only)
        .authors(["Gilles Magneville"])
        .modal(true);
    if let Some(window) = app.active_window() {
        about = about.transient_for(&window);
    }
    about.build().present();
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
            .activate(|app: &adw::Application, _, _| tray::quit(app))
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
