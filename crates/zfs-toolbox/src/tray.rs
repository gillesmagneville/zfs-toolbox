// SPDX-License-Identifier: GPL-3.0-only
//! The icon in the notification area (StatusNotifierItem).
//!
//! While this desktop follows servers, the application keeps running
//! when its window is closed, with an icon in the notification area:
//! a click opens the window, the right-click menu opens it or quits for
//! good. Quitting keeps the desktop notifications (user timer); “Quit
//! and stop the desktop notifications” pauses them ([`desktop::pause`])
//! until the application is opened again. The agents and metrics
//! exporters of the servers are system services and keep running.
//!
//! The icon needs a StatusNotifierItem host: KDE, Xfce, Cinnamon, MATE,
//! Ubuntu's GNOME, or GNOME with the AppIndicator extension. Without one,
//! closing the window quits the application as before; the notifications
//! keep coming from the user timer.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use ksni::blocking::TrayMethods;
use zfs_toolbox_common::desktop::{self, DesktopConfig};
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;

use crate::config::APP_ID;

/// What the menu asks the application to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Open,
    Grafana,
    Quit,
    QuitAndStop,
}

struct Icon {
    sender: async_channel::Sender<Command>,
    /// Problems shown on this desktop, by server.
    problems: BTreeMap<String, Vec<String>>,
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        "zfs-toolbox".into()
    }

    fn title(&self) -> String {
        "ZFS Toolbox".into()
    }

    fn icon_name(&self) -> String {
        APP_ID.into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::SystemServices
    }

    fn status(&self) -> ksni::Status {
        if self.problems.is_empty() {
            ksni::Status::Active
        } else {
            ksni::Status::NeedsAttention
        }
    }

    fn attention_icon_name(&self) -> String {
        "dialog-warning".into()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let description = if self.problems.is_empty() {
            gettext("Monitoring: no problem.")
        } else {
            self.problems
                .iter()
                .flat_map(|(server, list)| list.iter().map(move |p| format!("{server}: {p}")))
                .collect::<Vec<_>>()
                .join("\n")
        };
        ksni::ToolTip {
            icon_name: APP_ID.into(),
            title: "ZFS Toolbox".into(),
            description,
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.sender.try_send(Command::Open);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        let count: usize = self.problems.values().map(Vec::len).sum();
        let state = if count == 0 {
            gettext("Monitoring: no problem.")
        } else {
            gettext_f("Monitoring: {} problem(s).", &[&count.to_string()])
        };
        vec![
            StandardItem {
                label: state,
                enabled: false,
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
            StandardItem {
                label: gettext("Open ZFS Toolbox"),
                icon_name: "window-new".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.sender.try_send(Command::Open);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: gettext("Open Grafana"),
                icon_name: "web-browser".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.sender.try_send(Command::Grafana);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: gettext("Quit"),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.sender.try_send(Command::Quit);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: gettext("Quit and stop the desktop notifications"),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.sender.try_send(Command::QuitAndStop);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        // The panel went away (session restarting, extension turned off):
        // keep the service so that the icon comes back with it.
        true
    }
}

/// The running icon, and the hold that keeps the application alive
/// without a window.
struct Running {
    handle: ksni::blocking::Handle<Icon>,
    _hold: gio::ApplicationHoldGuard,
}

thread_local! {
    static RUNNING: RefCell<Option<Running>> = const { RefCell::new(None) };
}

/// Whether the icon is shown.
pub fn is_shown() -> bool {
    RUNNING.with(|r| r.borrow().is_some())
}

/// Quits for good. The desktop notifications go on (user timer) and
/// ZFS Toolbox comes back in the notification area at login, unless
/// `stop_notifications`: then they are paused until the application is
/// opened again ([`desktop::pause`]).
pub fn quit(app: &adw::Application, stop_notifications: bool) {
    if stop_notifications && DesktopConfig::load().monitoring() {
        if let Err(e) = desktop::pause() {
            eprintln!("pause: {e}");
        }
    }
    hide();
    app.quit();
}

/// Takes the icon away. The tray service is stopped in another thread:
/// waiting for it here froze the window when the panel was slow.
fn hide() {
    if let Some(running) = RUNNING.with(|r| r.borrow_mut().take()) {
        let Running { handle, _hold } = running;
        stop_in_background(handle);
    }
}

fn stop_in_background(handle: ksni::blocking::Handle<Icon>) {
    std::thread::spawn(move || {
        let _span = crate::timing::span("tray: stop the icon (background)");
        handle.shutdown().wait();
    });
}

/// Starts the tray service, in a background thread: it registers with
/// the panel over D-Bus and waits for the answer.
fn spawn_icon() -> Sync {
    let (sender, receiver) = async_channel::unbounded();
    let icon = Icon {
        sender,
        problems: desktop::current_problems(),
    };
    match icon.spawn() {
        Ok(handle) => Sync::Shown(handle, receiver),
        Err(e) => {
            eprintln!("notification area: {e}");
            Sync::Nothing
        }
    }
}

/// Keeps a started icon, on the window's thread.
fn show(
    app: &adw::Application,
    handle: ksni::blocking::Handle<Icon>,
    receiver: async_channel::Receiver<Command>,
) {
    if is_shown() {
        stop_in_background(handle);
        return;
    }
    let weak = app.downgrade();
    glib::spawn_future_local(async move {
        while let Ok(command) = receiver.recv().await {
            let Some(app) = weak.upgrade() else { break };
            match command {
                Command::Open => app.activate(),
                Command::Grafana => open_grafana(&app),
                Command::Quit => quit(&app, false),
                Command::QuitAndStop => quit(&app, true),
            }
        }
    });
    RUNNING.with(|r| {
        *r.borrow_mut() = Some(Running {
            handle,
            _hold: app.hold(),
        })
    });
}

/// Opens the dashboard of every server; when Prometheus or Grafana does
/// not answer, the window opens to say so.
fn open_grafana(app: &adw::Application) {
    let link = zfs_toolbox_common::grafana::GrafanaConfig::load().general_link();
    let app = app.downgrade();
    glib::spawn_future_local(async move {
        let Ok(check) = gio::spawn_blocking(|| {
            zfs_toolbox_common::monitoring::check(
                &zfs_toolbox_common::grafana::GrafanaConfig::load(),
            )
        })
        .await
        else {
            return;
        };
        let Some(app) = app.upgrade() else { return };
        if check.ok() {
            if let Err(e) =
                gio::AppInfo::launch_default_for_uri(&link, None::<&gio::AppLaunchContext>)
            {
                eprintln!("{link}: {e}");
            } else {
                return;
            }
        }
        app.activate();
        if let Some(window) = app
            .active_window()
            .or_else(|| app.windows().into_iter().next())
        {
            crate::monitoring::open_grafana(&window, &link);
        }
    });
}

/// What [`sync`] found, away from the window.
enum Sync {
    Hide,
    /// The icon was started.
    Shown(
        ksni::blocking::Handle<Icon>,
        async_channel::Receiver<Command>,
    ),
    Nothing,
}

thread_local! {
    /// Closing the window may offer to follow the server and stay in the
    /// notification area: no server is followed, the offer was not
    /// declined, and a notification area exists (as last checked by
    /// [`sync`], away from the window).
    static OFFER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    /// A [`sync`] is running; `true` inside when another one was asked
    /// for meanwhile.
    static SYNCING: RefCell<Option<bool>> = const { RefCell::new(None) };
}

/// Shows or hides the icon to match the monitoring of this desktop, and
/// refreshes the problems it lists.
///
/// Everything that can wait runs in the background: updating the icon
/// waits for the tray service, which waits for the panel over D-Bus,
/// looking for a panel starts `gdbus`, and starting or stopping the
/// service talks to the panel too. Done in the window's thread, a slow
/// panel froze the window (menus did not open) for as long as it took.
pub fn sync(app: &adw::Application) {
    let busy = SYNCING.with(|s| {
        let mut s = s.borrow_mut();
        match s.as_mut() {
            Some(again) => {
                *again = true;
                true
            }
            None => {
                *s = Some(false);
                false
            }
        }
    });
    if busy {
        return;
    }
    let handle = RUNNING.with(|r| r.borrow().as_ref().map(|r| r.handle.clone()));
    let app = app.downgrade();
    glib::spawn_future_local(async move {
        let (found, host) = gio::spawn_blocking(move || {
            let _span = crate::timing::span("tray: sync (background)");
            let config = DesktopConfig::load();
            if !config.monitoring() {
                // Whether closing the window may offer to stay in the
                // notification area.
                let host = config.servers.is_empty()
                    && !config.no_tray_offer
                    && desktop::has_session_bus()
                    && desktop::tray_host_available();
                return (Sync::Hide, Some(host));
            }
            match handle {
                Some(handle) => {
                    let problems = desktop::current_problems();
                    handle.update(|icon: &mut Icon| icon.problems = problems);
                    (Sync::Nothing, None)
                }
                None if desktop::tray_host_available() => (spawn_icon(), Some(true)),
                None => (Sync::Nothing, Some(false)),
            }
        })
        .await
        .unwrap_or((Sync::Nothing, None));
        if let Some(host) = host {
            OFFER.with(|o| o.set(host));
        }
        let again = SYNCING.with(|s| s.borrow_mut().take()).unwrap_or(false);
        let Some(app) = app.upgrade() else {
            if let Sync::Shown(handle, _) = found {
                stop_in_background(handle);
            }
            return;
        };
        match found {
            Sync::Hide => hide(),
            Sync::Shown(handle, receiver) => show(&app, handle, receiver),
            Sync::Nothing => {}
        }
        if again {
            sync(&app);
        }
    });
}

/// At start-up: resumes the monitoring paused by a previous quit, shows
/// the icon, and keeps it in step (every 30 seconds, and after each
/// change made on this desktop). In `background`
/// mode (start at login), the panel may not be ready yet: a few tries
/// are made before giving up.
pub fn start(app: &adw::Application, background: bool) {
    match desktop::resume() {
        Ok(true) => {}
        Ok(false) => {
            // No icon to show, but closing the window may offer one.
            sync(app);
            return watch(app);
        }
        Err(e) => eprintln!("resume: {e}"),
    }
    sync(app);
    if background && !is_shown() {
        // Keep the application alive while waiting for the panel.
        let hold = RefCell::new(Some(app.hold()));
        let mut tries = 0;
        let app = app.downgrade();
        glib::timeout_add_local(Duration::from_secs(5), move || {
            tries += 1;
            if let Some(app) = app.upgrade() {
                sync(&app);
                if is_shown() || tries >= 12 {
                    hold.borrow_mut().take();
                    return glib::ControlFlow::Break;
                }
            }
            glib::ControlFlow::Continue
        });
    }
    watch(app);
}

fn watch(app: &adw::Application) {
    let app = app.downgrade();
    glib::timeout_add_local(Duration::from_secs(30), move || match app.upgrade() {
        Some(app) => {
            sync(&app);
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
}

/// Asked when the main window is closed. Without any followed server
/// the icon does not exist and closing quits: where a notification area
/// exists, offers to follow `server` so that ZFS Toolbox stays there.
/// Returns `true` when the offer is shown (the window then stays open
/// until it is answered).
pub fn offer_on_close(window: &adw::ApplicationWindow, server: &str) -> bool {
    if is_shown() || !OFFER.with(|o| o.replace(false)) {
        return false;
    }
    let Some(app) = window.application().and_downcast::<adw::Application>() else {
        return false;
    };
    let dialog = adw::Window::builder()
        .modal(true)
        .transient_for(window)
        .default_width(480)
        .title(gettext("Stay in the notification area?"))
        .build();
    let heading = gtk::Label::builder()
        .label(gettext("Stay in the notification area?"))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["title-3"])
        .build();
    let text = gtk::Label::builder()
        .label(labels::tray_offer(&desktop::display(server)))
        .wrap(true)
        .xalign(0.0)
        .build();
    let keep = gtk::Button::builder()
        .label(gettext("Follow and stay there"))
        .css_classes(["suggested-action"])
        .build();
    let quit = gtk::Button::with_label(&gettext("Quit"));
    let never = gtk::Button::with_label(&gettext("Don't ask again"));
    let buttons = gtk::Box::builder()
        .spacing(12)
        .halign(gtk::Align::End)
        .build();
    buttons.append(&never);
    buttons.append(&quit);
    buttons.append(&keep);
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    body.append(&heading);
    body.append(&text);
    body.append(&buttons);
    dialog.set_content(Some(&body));
    crate::widgets::dialog_keys(&dialog, &keep, &[]);

    // The offer is shown once per window: closing the dialog itself
    // leaves the window open, closing the window again quits.
    {
        let dialog = dialog.clone();
        let window = window.clone();
        quit.connect_clicked(move |_| {
            dialog.close();
            window.close();
        });
    }
    {
        let dialog = dialog.clone();
        let window = window.clone();
        never.connect_clicked(move |_| {
            if let Err(e) = DesktopConfig::decline_tray_offer() {
                eprintln!("notify.toml: {e}");
            }
            dialog.close();
            window.close();
        });
    }
    {
        let dialog = dialog.clone();
        let window = window.clone();
        let server = server.to_owned();
        keep.connect_clicked(move |_| {
            dialog.close();
            // Stay alive while the icon starts: its own hold takes over
            // once it is shown.
            let hold = app.hold();
            let server = server.clone();
            let window = window.clone();
            let app = app.clone();
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || desktop::follow(&server, true))
                    .await
                    .unwrap_or_else(|_| Err(gettext("The action crashed.")));
                sync(&app);
                match result {
                    Ok(_) => window.close(),
                    // Keep the window: the problem is shown there.
                    Err(e) => error(&window, &e),
                }
                glib::timeout_add_local_once(Duration::from_secs(15), move || drop(hold));
            });
        });
    }
    dialog.present();
    true
}

fn error(window: &adw::ApplicationWindow, message: &str) {
    let dialog = adw::Window::builder()
        .modal(true)
        .transient_for(window)
        .default_width(480)
        .title(gettext("Stay in the notification area?"))
        .build();
    let text = gtk::Label::builder()
        .label(message)
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .build();
    let close = gtk::Button::builder()
        .label(gettext("Close"))
        .halign(gtk::Align::End)
        .build();
    {
        let dialog = dialog.clone();
        close.connect_clicked(move |_| dialog.close());
    }
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    body.append(&text);
    body.append(&close);
    dialog.set_content(Some(&body));
    crate::widgets::dialog_keys(&dialog, &close, &[]);
    dialog.present();
}
