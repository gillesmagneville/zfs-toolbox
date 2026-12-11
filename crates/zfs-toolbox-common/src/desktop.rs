// SPDX-License-Identifier: GPL-3.0-only
//! Desktop notifications.
//!
//! A desktop notification only makes sense on the computer in front of
//! the user, so this runs there, as the user, never on the servers. The
//! user chooses which servers this desktop follows (the local machine and
//! any server of the list, reached over SSH like the rest of the
//! application). A systemd user timer, `zfs-toolbox-notify.timer`, runs
//! `zfs-toolbox-tui notify` every 5 minutes, even when the application is
//! closed: it reads the state written by the agent of each server (failed
//! jobs and health problems) and shows a notification when a problem
//! appears or goes away.
//!
//! While this desktop follows servers, the GTK application stays in the
//! notification area (StatusNotifierItem) when its window is closed, and
//! starts there at login. Quitting it keeps the notifications; “Quit and
//! stop the desktop notifications” pauses them (the timer stops) until
//! the application is opened again. The agents and metrics exporters on
//! the servers are not affected.
//!
//! Files, in the user's directories:
//! - `~/.config/zfs-toolbox/notify.toml`: `servers = ["local", "nas"]`,
//!   `paused = false`;
//! - `~/.config/autostart/io.github.gillesmagneville.ZfsToolbox.desktop`:
//!   starts the application in the notification area at login;
//! - `~/.local/state/zfs-toolbox/notified.json`: what was already shown.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use gettextrs::gettext;
use serde::{Deserialize, Serialize};
use zfs_core::automation::{AgentState, STATE_FILE};
use zfs_core::server::Server;

use crate::i18n::gettext_f;
use crate::labels;

/// The user timer that runs `zfs-toolbox-tui notify`.
pub const TIMER: &str = "zfs-toolbox-notify.timer";
/// Icon of the notifications (installed with the application).
pub const ICON: &str = "io.github.gillesmagneville.ZfsToolbox";

/// The servers this desktop follows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopConfig {
    pub servers: Vec<String>,
    /// The application was quit with “Quit and stop the desktop
    /// notifications”: the monitoring waits for it to be opened again.
    pub paused: bool,
    /// The user answered “Don't ask again” when closing the window
    /// without following any server.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_tray_offer: bool,
    /// Opening the application starts it in the notification area only,
    /// as at login (when the icon can be shown).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub start_hidden: bool,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn config_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".config")))
        .map(|d| d.join("zfs-toolbox/notify.toml"))
}

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".config")))
}

fn autostart_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join(format!("autostart/{ICON}.desktop")))
}

fn seen_path() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".local/state")))
        .map(|d| d.join("zfs-toolbox/notified.json"))
}

impl DesktopConfig {
    pub fn load() -> Self {
        config_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn save(&self) -> Result<(), String> {
        let path = config_path().ok_or_else(|| gettext("HOME is not set."))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let body = toml::to_string(self).unwrap_or_default();
        let text = format!(
            "# Servers whose problems this desktop shows; see zfs-toolbox-tui notify.\n{body}"
        );
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Remembers “Don't ask again”: closing the window without following
    /// a server no longer offers to stay in the notification area.
    pub fn decline_tray_offer() -> Result<(), String> {
        let mut config = Self::load();
        config.no_tray_offer = true;
        config.save()
    }

    pub fn follows(&self, server: &str) -> bool {
        self.servers.iter().any(|s| s == server)
    }

    /// Whether this desktop watches servers right now.
    pub fn monitoring(&self) -> bool {
        !self.servers.is_empty() && !self.paused
    }
}

/// The autostart entry that opens the application in the notification
/// area at login.
pub fn autostart_entry(exec: &str) -> String {
    let quoted = if exec.contains([' ', '"', '\\', '\'']) {
        format!("\"{}\"", exec.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        exec.to_owned()
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=ZFS Toolbox\n\
         Comment=Shows the problems of the followed ZFS servers\n\
         Icon={ICON}\n\
         Exec={quoted} --background\n\
         Terminal=false\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// The program to start at login: the AppImage when running from one,
/// else this executable.
fn executable() -> String {
    if let Some(image) = std::env::var_os("APPIMAGE") {
        return image.to_string_lossy().into_owned();
    }
    std::env::current_exe()
        .ok()
        .filter(|p| !p.to_string_lossy().contains("zfs-toolbox-tui"))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "zfs-toolbox".to_owned())
}

/// Writes or removes the autostart entry.
fn set_autostart(on: bool) -> Result<(), String> {
    let Some(path) = autostart_path() else {
        return Ok(());
    };
    if !on {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", path.display()))
            }
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, autostart_entry(&executable()))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// “Quit and stop the desktop notifications”: stops the timer and the start at login,
/// until [`resume`]. The followed servers are kept.
pub fn pause() -> Result<(), String> {
    let mut config = DesktopConfig::load();
    if config.servers.is_empty() {
        return Ok(());
    }
    config.paused = true;
    config.save()?;
    let autostart = set_autostart(false);
    systemctl_user(&["disable", "--now", TIMER])?;
    autostart
}

/// Opening the application: the monitoring of the followed servers
/// starts again. Returns whether there is any to watch.
pub fn resume() -> Result<bool, String> {
    let mut config = DesktopConfig::load();
    if config.servers.is_empty() {
        let _ = set_autostart(false);
        return Ok(false);
    }
    if config.paused {
        config.paused = false;
        config.save()?;
    }
    set_autostart(true)?;
    if !timer_active() {
        systemctl_user(&["enable", "--now", TIMER])?;
        let _ = systemctl_user(&["start", "--no-block", "zfs-toolbox-notify.service"]);
    }
    Ok(true)
}

/// Whether the desktop can show an icon in the notification area: a
/// StatusNotifierItem host runs (KDE, Xfce, Cinnamon, MATE, Ubuntu's
/// GNOME; vanilla GNOME needs the AppIndicator extension).
pub fn tray_host_available() -> bool {
    Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest=org.freedesktop.DBus",
            "--object-path=/org/freedesktop/DBus",
            "--method=org.freedesktop.DBus.NameHasOwner",
            "org.kde.StatusNotifierWatcher",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("true"))
        .unwrap_or(false)
}

/// The problems currently shown, by server (what the last pass found).
pub fn current_problems() -> BTreeMap<String, Vec<String>> {
    let seen: Seen = seen_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let config = DesktopConfig::load();
    seen.into_iter()
        .filter(|(name, list)| config.follows(name) && !list.is_empty())
        .map(|(name, list)| (display(&name), list.into_values().collect()))
        .collect()
}

/// Whether a desktop session is reachable from here (not over a plain
/// SSH or console login, where a notification has nowhere to go).
pub fn has_session_bus() -> bool {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
        return true;
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|d| PathBuf::from(d).join("bus").exists())
        .unwrap_or(false)
}

/// Why the notifications cannot be set up here, if they cannot.
pub fn unavailable_reason() -> Option<String> {
    if has_session_bus() {
        None
    } else {
        Some(gettext("No desktop session here: desktop notifications are set up on the computer you sit at (open ZFS Toolbox there, locally)."))
    }
}

fn systemctl_user(args: &[&str]) -> Result<(), String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Whether the user timer runs.
pub fn timer_active() -> bool {
    systemctl_user(&["is-active", "--quiet", TIMER]).is_ok()
}

/// How a server is named in the notifications: its name in the list, or
/// the host name for this computer (`local`).
pub fn display(server: &str) -> String {
    if server == "local" {
        if let Ok(host) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
            if !host.trim().is_empty() {
                return host.trim().to_owned();
            }
        }
    }
    server.to_owned()
}

/// Chooses whether opening the application starts it in the
/// notification area only.
pub fn set_start_hidden(on: bool) -> Result<String, String> {
    let mut config = DesktopConfig::load();
    config.start_hidden = on;
    config.save()?;
    Ok(if !on {
        gettext("ZFS Toolbox will open with its window.")
    } else if config.servers.is_empty() {
        gettext("Saved. ZFS Toolbox will start in the notification area only once this desktop follows a server; until then, it opens with its window.")
    } else {
        gettext("ZFS Toolbox will start in the notification area only: click its icon to open the window.")
    })
}

/// Follows a server on this desktop, or stops following it. The timer is
/// started with the first server and stopped with the last one.
pub fn follow(server: &str, on: bool) -> Result<String, String> {
    let mut config = DesktopConfig::load();
    config.servers.retain(|s| s != server);
    if on {
        config.servers.push(server.to_owned());
        config.paused = false;
    }
    config.save()?;
    if config.servers.is_empty() {
        let _ = set_autostart(false);
        systemctl_user(&["disable", "--now", TIMER])?;
        return Ok(gettext("This desktop no longer shows notifications."));
    }
    if !config.paused {
        // Not fatal: the notifications work without the icon.
        if let Err(e) = set_autostart(true) {
            eprintln!("autostart: {e}");
        }
    }
    systemctl_user(&["enable", "--now", TIMER]).map_err(|e| {
        gettext_f(
            "The list was saved, but the timer could not be started ({}). Is the package installed on this computer?",
            &[&e],
        )
    })?;
    // A first pass at once: present problems are shown now.
    let _ = systemctl_user(&["start", "--no-block", "zfs-toolbox-notify.service"]);
    Ok(if on {
        gettext_f(
            "This desktop now shows the problems of {}.",
            &[&display(server)],
        )
    } else {
        gettext_f(
            "This desktop no longer shows the problems of {}.",
            &[&display(server)],
        )
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    Normal,
    Critical,
}

/// Shows a notification, with `notify-send` (libnotify) or else through
/// D-Bus with `gdbus`.
pub fn show(title: &str, body: &str, urgency: Urgency) -> Result<(), String> {
    let level = match urgency {
        Urgency::Normal => "normal",
        Urgency::Critical => "critical",
    };
    let sent = Command::new("notify-send")
        .args(["--app-name=ZFS Toolbox", &format!("--icon={ICON}")])
        .arg(format!("--urgency={level}"))
        .arg("--")
        .args([title, body])
        .stdin(Stdio::null())
        .output();
    match sent {
        Ok(out) if out.status.success() => return Ok(()),
        Ok(out) => return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
        Err(_) => {}
    }
    // gdbus quotes: a GVariant string literal.
    let quote = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
    let hints = format!(
        "{{'urgency': <byte {}>}}",
        if urgency == Urgency::Critical { 2 } else { 1 }
    );
    let out = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest=org.freedesktop.Notifications",
            "--object-path=/org/freedesktop/Notifications",
            "--method=org.freedesktop.Notifications.Notify",
            "ZFS Toolbox",
            "0",
            ICON,
        ])
        .args([quote(title), quote(body)])
        // "int32": a bare -1 would be read as an option by gdbus.
        .args(["[]", &hints, "int32 -1"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            gettext_f(
                "Neither notify-send nor gdbus could be run: {}",
                &[&e.to_string()],
            )
        })?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// A test notification.
pub fn test() -> Result<String, String> {
    show(
        &gettext("ZFS Toolbox"),
        &gettext("Desktop notifications work."),
        Urgency::Normal,
    )?;
    Ok(gettext("A test notification was shown."))
}

/// Something wrong on a server, as this desktop tracks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// `alert:pool:tank:health`, `job:snapshot:tank/home`, `unreachable`.
    pub key: String,
    pub text: String,
}

/// What is wrong according to the agent's state.
pub fn issues(state: &AgentState) -> Vec<Issue> {
    let mut list: Vec<Issue> = state
        .alerts
        .iter()
        .map(|(key, active)| Issue {
            key: format!("alert:{key}"),
            text: labels::problem(&active.problem),
        })
        .collect();
    for (key, job) in &state.jobs {
        if !job.ok {
            let name = key.split_once(':').map_or(key.as_str(), |(_, n)| n);
            list.push(Issue {
                key: format!("job:{key}"),
                text: gettext_f("job {} failed: {}", &[name, &job.message]),
            });
        }
    }
    list
}

/// What was already notified, by server: key → text.
type Seen = BTreeMap<String, BTreeMap<String, String>>;

/// One notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub urgency: Urgency,
}

/// Compares what is wrong now on a server with what was notified, and
/// returns the notifications (new problems, then resolved ones).
pub fn diff(server: &str, now: &[Issue], before: &BTreeMap<String, String>) -> Vec<Notice> {
    let current: BTreeSet<&str> = now.iter().map(|i| i.key.as_str()).collect();
    let mut notices = Vec::new();
    let new: Vec<&Issue> = now
        .iter()
        .filter(|i| !before.contains_key(&i.key))
        .collect();
    if !new.is_empty() {
        notices.push(Notice {
            title: gettext_f(
                "ZFS Toolbox · {}: {} problem(s)",
                &[server, &new.len().to_string()],
            ),
            body: new
                .iter()
                .map(|i| i.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            urgency: Urgency::Critical,
        });
    }
    let gone: Vec<&String> = before
        .iter()
        .filter(|(k, _)| !current.contains(k.as_str()))
        .map(|(_, text)| text)
        .collect();
    if !gone.is_empty() {
        notices.push(Notice {
            title: gettext_f("ZFS Toolbox · {}: resolved", &[server]),
            body: gone
                .iter()
                .map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            urgency: Urgency::Normal,
        });
    }
    notices
}

fn read_state(server: &Server) -> Result<AgentState, String> {
    if server.is_local() {
        return match std::fs::read_to_string(STATE_FILE) {
            Ok(text) => AgentState::parse(&text).map_err(|e| e.to_string()),
            // The agent has not run yet.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AgentState::default()),
            Err(e) => Err(e.to_string()),
        };
    }
    let out = server
        .runner()
        .exec(&["cat".to_owned(), STATE_FILE.to_owned()], None)
        .map_err(|e| crate::labels::core_error(&e))?;
    if out.success() {
        AgentState::parse(&out.stdout_text()).map_err(|e| e.to_string())
    } else if out.stderr.contains("No such file") {
        Ok(AgentState::default())
    } else {
        Err(out.stderr.trim().to_owned())
    }
}

/// One pass over the followed servers: what `zfs-toolbox-notify.service`
/// runs. Returns the number of notifications shown.
pub fn run_once(servers: &[Server]) -> Result<usize, String> {
    let config = DesktopConfig::load();
    let path = seen_path().ok_or_else(|| gettext("HOME is not set."))?;
    let mut seen: Seen = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut shown = 0;
    let mut errors = Vec::new();
    for name in &config.servers {
        let Some(server) = servers.iter().find(|s| &s.name == name) else {
            errors.push(gettext_f("Unknown server: {}", &[name]));
            continue;
        };
        let before = seen.get(name).cloned().unwrap_or_default();
        let now = match read_state(server) {
            Ok(state) => issues(&state),
            Err(e) => {
                // Unreachable: what was known stays, plus this.
                eprintln!("{name}: {e}");
                let mut list: Vec<Issue> = before
                    .iter()
                    .filter(|(k, _)| k.as_str() != "unreachable")
                    .map(|(k, t)| Issue {
                        key: k.clone(),
                        text: t.clone(),
                    })
                    .collect();
                list.push(Issue {
                    key: "unreachable".into(),
                    text: gettext("the server cannot be reached"),
                });
                list
            }
        };
        for notice in diff(&display(name), &now, &before) {
            match show(&notice.title, &notice.body, notice.urgency) {
                Ok(()) => shown += 1,
                Err(e) => errors.push(e),
            }
        }
        seen.insert(
            name.clone(),
            now.into_iter().map(|i| (i.key, i.text)).collect(),
        );
    }
    seen.retain(|name, _| config.follows(name));
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&seen).unwrap_or_default(),
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    if errors.is_empty() {
        Ok(shown)
    } else {
        Err(errors.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zfs_core::alerts::{Active, Problem};
    use zfs_core::automation::JobState;

    #[test]
    fn writes_the_autostart_entry() {
        let entry = autostart_entry("/usr/bin/zfs-toolbox");
        assert!(entry.contains("\nExec=/usr/bin/zfs-toolbox --background\n"));
        assert!(entry.contains("\nIcon=io.github.gillesmagneville.ZfsToolbox\n"));
        assert!(entry.starts_with("[Desktop Entry]\nType=Application\n"));
        let entry = autostart_entry("/home/g/Mes apps/ZFS.AppImage");
        assert!(entry.contains("Exec=\"/home/g/Mes apps/ZFS.AppImage\" --background"));
        let config: DesktopConfig = toml::from_str("servers = [\"local\"]").unwrap();
        assert!(config.monitoring());
        let paused = DesktopConfig {
            paused: true,
            ..config
        };
        assert!(!paused.monitoring());
        assert!(!DesktopConfig::default().monitoring());
        // The answer to the offer is written only when given.
        assert!(!toml::to_string(&DesktopConfig::default())
            .unwrap()
            .contains("no_tray_offer"));
        let declined: DesktopConfig = toml::from_str("servers = []\nno_tray_offer = true").unwrap();
        assert!(declined.no_tray_offer && !declined.monitoring());
    }

    #[test]
    fn notifies_new_and_resolved_problems() {
        let mut state = AgentState::default();
        let full = Problem::Capacity {
            pool: "tank".into(),
            percent: 91,
            limit: 80,
        };
        state.alerts.insert(
            full.key(),
            Active {
                since: 0,
                problem: full,
            },
        );
        state.jobs.insert(
            "replication:home".into(),
            JobState {
                last_run: 0,
                ok: false,
                message: "ssh: timeout".into(),
                last_success: None,
            },
        );
        let now = issues(&state);
        assert_eq!(now.len(), 2);
        assert_eq!(now[0].key, "alert:pool:tank:capacity");
        assert_eq!(now[1].text, "job home failed: ssh: timeout");

        // First pass: both are new.
        let notices = diff("nas", &now, &BTreeMap::new());
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].title, "ZFS Toolbox · nas: 2 problem(s)");
        assert_eq!(notices[0].urgency, Urgency::Critical);

        // Nothing changed: nothing shown.
        let before: BTreeMap<String, String> = now
            .iter()
            .map(|i| (i.key.clone(), i.text.clone()))
            .collect();
        assert!(diff("nas", &now, &before).is_empty());

        // The job works again.
        let notices = diff("nas", &now[..1], &before);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].title, "ZFS Toolbox · nas: resolved");
        assert_eq!(notices[0].body, "job home failed: ssh: timeout");
    }
}
