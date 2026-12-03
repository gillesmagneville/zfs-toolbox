// SPDX-License-Identifier: GPL-3.0-only
//! The icon in the notification area (StatusNotifierItem).
//!
//! While this desktop follows servers, the application keeps running
//! when its window is closed, with an icon in the notification area:
//! a click opens the window, the right-click menu opens it or quits for
//! good. Quitting pauses the monitoring of this desktop
//! ([`desktop::pause`]); opening the application again resumes it.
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

use crate::config::APP_ID;

/// What the menu asks the application to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Open,
    Quit,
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
                label: gettext("Quit and stop the monitoring"),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.sender.try_send(Command::Quit);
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

/// Quits for good: pauses the monitoring of this desktop, then the
/// application.
pub fn quit(app: &adw::Application) {
    if DesktopConfig::load().monitoring() {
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
                Command::Quit => quit(&app),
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
        let found = gio::spawn_blocking(move || {
            let _span = crate::timing::span("tray: sync (background)");
            if !DesktopConfig::load().monitoring() {
                return Sync::Hide;
            }
            match handle {
                Some(handle) => {
                    let problems = desktop::current_problems();
                    handle.update(|icon: &mut Icon| icon.problems = problems);
                    Sync::Nothing
                }
                None if desktop::tray_host_available() => spawn_icon(),
                None => Sync::Nothing,
            }
        })
        .await
        .unwrap_or(Sync::Nothing);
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
        Ok(false) => return watch(app),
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
