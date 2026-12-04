// SPDX-License-Identifier: GPL-3.0-only
//! The link to Grafana, opened from the Health page.
//!
//! Grafana shows the history of the metrics served by
//! `zfs-toolbox-exporter` with the ZFS Toolbox dashboard
//! (`data/grafana/zfs-toolbox-dashboard.json`, uid `zfs-toolbox`). Where
//! Grafana is depends on the site, so its address is a setting of this
//! computer, like the desktop notifications: the browser runs here, even
//! when the server is reached over SSH.
//!
//! Files, read in this order (the user's address wins, instances add up):
//! - `/etc/zfs-toolbox/grafana.toml`, set up by an administrator;
//! - `~/.config/zfs-toolbox/grafana.toml`, written by the application.
//!
//! ```toml
//! url = "http://127.0.0.1:3000"
//! prometheus_url = "http://127.0.0.1:9090"  # checked with Grafana
//! check_at_start = true  # warn at start-up when one is missing
//!
//! # The value of the dashboard's "instance" variable for each server
//! # (the Prometheus target of its exporter); all of them when unset.
//! [instances]
//! nas = "nas.example.org:9811"
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use gettextrs::gettext;
use serde::{Deserialize, Serialize};

use crate::i18n::gettext_f;

/// The uid of the ZFS Toolbox dashboard, kept when it is imported.
pub const DASHBOARD_UID: &str = "zfs-toolbox";
/// Its path in Grafana, under the address of Grafana.
pub const DASHBOARD_PATH: &str = "/d/zfs-toolbox/zfs-toolbox";
/// The address of the example stack (`data/examples/monitoring`).
pub const EXAMPLE_URL: &str = "http://127.0.0.1:3000";
/// The address of Prometheus in the example stack.
pub const EXAMPLE_PROMETHEUS_URL: &str = "http://127.0.0.1:9090";

const SYSTEM_FILE: &str = "/etc/zfs-toolbox/grafana.toml";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GrafanaConfig {
    /// Address of Grafana, or of a dashboard (`…/d/uid/…`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Value of the dashboard's `instance` variable, by server name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub instances: BTreeMap<String, String>,
    /// Address of Prometheus, checked with Grafana.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prometheus_url: Option<String>,
    /// Whether the GTK application checks Prometheus and Grafana at
    /// start-up (default: yes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_at_start: Option<bool>,
}

/// What the user changes in the Grafana settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub url: String,
    pub instance: String,
    pub prometheus_url: String,
    pub check_at_start: bool,
}

fn user_file() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|d| d.join("zfs-toolbox/grafana.toml"))
}

fn read(path: &std::path::Path) -> GrafanaConfig {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

impl GrafanaConfig {
    /// The settings of the administrator, then the user's.
    pub fn load() -> Self {
        let mut config = read(std::path::Path::new(SYSTEM_FILE));
        if let Some(path) = user_file() {
            config.merge(read(&path));
        }
        config
    }

    fn merge(&mut self, other: GrafanaConfig) {
        if other.url.is_some() {
            self.url = other.url;
        }
        self.instances.extend(other.instances);
        if other.prometheus_url.is_some() {
            self.prometheus_url = other.prometheus_url;
        }
        if other.check_at_start.is_some() {
            self.check_at_start = other.check_at_start;
        }
    }

    /// Where Grafana is looked for: the address set, else the example
    /// stack's.
    pub fn grafana_address(&self) -> String {
        match self.url.as_deref().map(str::trim) {
            Some(url) if !url.is_empty() => url.to_owned(),
            _ => EXAMPLE_URL.to_owned(),
        }
    }

    /// Where Prometheus is looked for.
    pub fn prometheus_address(&self) -> String {
        match self.prometheus_url.as_deref().map(str::trim) {
            Some(url) if !url.is_empty() => url.to_owned(),
            _ => EXAMPLE_PROMETHEUS_URL.to_owned(),
        }
    }

    pub fn checks_at_start(&self) -> bool {
        self.check_at_start.unwrap_or(true)
    }

    /// The dashboard for every server (the notification area).
    pub fn general_link(&self) -> String {
        dashboard_link(&self.grafana_address(), None)
    }

    /// The `instance` chosen for a server, if any.
    pub fn instance(&self, server: &str) -> Option<&str> {
        self.instances
            .get(server)
            .map(String::as_str)
            .filter(|i| !i.is_empty())
    }

    /// The address that opens the dashboard on this server, when the
    /// address of Grafana is known.
    pub fn link(&self, server: &str) -> Option<String> {
        let url = self.url.as_deref()?.trim();
        if url.is_empty() {
            return None;
        }
        Some(dashboard_link(url, self.instance(server)))
    }
}

/// The dashboard's address: under Grafana's address, unless that is a
/// dashboard already, filtered on one instance if given.
pub fn dashboard_link(url: &str, instance: Option<&str>) -> String {
    let url = url.trim();
    let mut link = if url.contains("/d/") {
        url.to_owned()
    } else {
        format!("{}{DASHBOARD_PATH}", url.trim_end_matches('/'))
    };
    if let Some(instance) = instance {
        let separator = if link.contains('?') { '&' } else { '?' };
        link.push(separator);
        link.push_str("var-instance=");
        link.push_str(&encode(instance));
    }
    link
}

/// Percent-encodes a query value.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Checks an address typed by the user; returns it trimmed.
pub fn validate_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    match rest {
        Some(host)
            if !host.is_empty()
                && !host.starts_with('/')
                && !url.chars().any(|c| c.is_whitespace() || c.is_control()) =>
        {
            Ok(url.to_owned())
        }
        _ => Err(gettext_f(
            "“{}” is not a web address: it must start with http:// or https://, for example {}.",
            &[url, EXAMPLE_URL],
        )),
    }
}

/// Saves the address of Grafana and the instance of a server in the
/// user's file. An empty address removes the user's own, an empty
/// instance shows every instance.
pub fn set(server: &str, edit: &Edit) -> Result<String, String> {
    let path = user_file().ok_or_else(|| gettext("HOME is not set."))?;
    save_to(&path, server, edit)?;
    Ok(match GrafanaConfig::load().link(server) {
        Some(link) => gettext_f("Grafana link saved: {}", &[&link]),
        None => gettext("Grafana link removed."),
    })
}

fn save_to(path: &std::path::Path, server: &str, edit: &Edit) -> Result<(), String> {
    let mut config = read(path);
    let url = edit.url.trim();
    config.url = if url.is_empty() {
        None
    } else {
        Some(validate_url(url)?)
    };
    let prometheus = edit.prometheus_url.trim();
    config.prometheus_url = if prometheus.is_empty() || prometheus == EXAMPLE_PROMETHEUS_URL {
        None
    } else {
        Some(validate_url(prometheus)?)
    };
    config.check_at_start = (!edit.check_at_start).then_some(false);
    let instance = edit.instance.trim();
    if instance.chars().any(char::is_control) {
        return Err(gettext("The instance cannot hold control characters."));
    }
    if instance.is_empty() {
        config.instances.remove(server);
    } else {
        config
            .instances
            .insert(server.to_owned(), instance.to_owned());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let body = toml::to_string(&config).unwrap_or_default();
    let text = format!("# Grafana and Prometheus for the Health page of ZFS Toolbox.\n{body}");
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether a graphical session can show a browser.
pub fn has_display() -> bool {
    ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|d| !d.is_empty()))
}

/// Opens the address in the default browser with `xdg-open` (the
/// terminal interface; the GTK application asks GIO). Without a graphical
/// session (a bastion), the message gives the address to copy.
pub fn open(link: &str) -> Result<String, String> {
    if !has_display() {
        return Ok(gettext_f(
            "No graphical session here: open this address in a browser:\n{}",
            &[link],
        ));
    }
    Command::new("xdg-open")
        .arg(link)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            gettext_f(
                "Could not open the browser ({}). Open this address in a browser:\n{}",
                &[&e.to_string(), link],
            )
        })?;
    Ok(gettext_f("Grafana opened in the browser: {}", &[link]))
}

/// The link as shown on the Health page.
pub fn status(link: Option<&str>) -> String {
    link.map_or_else(|| gettext("No address set yet."), str::to_owned)
}

/// What to do so that the dashboard has something to show.
pub fn setup_help() -> String {
    gettext("Grafana shows the history of this server's metrics. Start the exporter (Automation page, Metrics group), have Prometheus collect it, then import the ZFS Toolbox dashboard in Grafana (Save the Grafana dashboard…, or the example stack in /usr/share/doc/zfs-toolbox/examples/monitoring).")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_dashboard_link() {
        assert_eq!(
            dashboard_link("http://127.0.0.1:3000/", None),
            "http://127.0.0.1:3000/d/zfs-toolbox/zfs-toolbox"
        );
        assert_eq!(
            dashboard_link("https://g.example.org/grafana", Some("nas:9811")),
            "https://g.example.org/grafana/d/zfs-toolbox/zfs-toolbox?var-instance=nas%3A9811"
        );
        // A dashboard's own address is kept.
        assert_eq!(
            dashboard_link("https://g.example.org/d/abc/zfs?orgId=1", Some("a b")),
            "https://g.example.org/d/abc/zfs?orgId=1&var-instance=a%20b"
        );
    }

    #[test]
    fn checks_the_address() {
        assert_eq!(
            validate_url(" http://127.0.0.1:3000 ").unwrap(),
            "http://127.0.0.1:3000"
        );
        assert!(validate_url("https://grafana.example.org/x").is_ok());
        for bad in [
            "",
            "grafana:3000",
            "file:///etc/passwd",
            "http://",
            "http:///x",
            "http://a b",
            "javascript:alert(1)",
        ] {
            assert!(validate_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn user_settings_win_and_instances_add_up() {
        let mut config: GrafanaConfig =
            toml::from_str("url = \"http://site:3000\"\n[instances]\nnas = \"nas:9811\"\n")
                .unwrap();
        config.merge(
            toml::from_str("url = \"http://mine:3000\"\n[instances]\nbackup = \"b:9811\"\n")
                .unwrap(),
        );
        assert_eq!(
            config.link("nas").unwrap(),
            "http://mine:3000/d/zfs-toolbox/zfs-toolbox?var-instance=nas%3A9811"
        );
        assert_eq!(
            config.link("local").unwrap(),
            "http://mine:3000/d/zfs-toolbox/zfs-toolbox"
        );
        assert_eq!(GrafanaConfig::default().link("nas"), None);
    }

    #[test]
    fn saves_the_user_settings() {
        let dir = std::env::temp_dir().join(format!("zt-grafana-{}", std::process::id()));
        let path = dir.join("zfs-toolbox/grafana.toml");
        let edit = |url: &str, instance: &str| Edit {
            url: url.into(),
            instance: instance.into(),
            prometheus_url: EXAMPLE_PROMETHEUS_URL.into(),
            check_at_start: true,
        };
        assert!(save_to(&path, "nas", &edit("ftp://x", "")).is_err());
        save_to(&path, "nas", &edit("http://127.0.0.1:3000", "nas:9811")).unwrap();
        save_to(&path, "backup", &edit("http://127.0.0.1:3000", "b:9811")).unwrap();
        let saved = read(&path);
        assert_eq!(saved.url.as_deref(), Some("http://127.0.0.1:3000"));
        assert_eq!(saved.instance("nas"), Some("nas:9811"));
        assert_eq!(saved.instance("backup"), Some("b:9811"));
        // The defaults are not written.
        assert_eq!(
            (saved.prometheus_url.as_deref(), saved.check_at_start),
            (None, None)
        );
        save_to(
            &path,
            "nas",
            &Edit {
                prometheus_url: "http://prom:9090".into(),
                check_at_start: false,
                ..edit("", "")
            },
        )
        .unwrap();
        let saved = read(&path);
        assert_eq!((saved.url.as_deref(), saved.instance("nas")), (None, None));
        assert_eq!(saved.prometheus_address(), "http://prom:9090");
        assert!(!saved.checks_at_start());
        assert_eq!(saved.grafana_address(), EXAMPLE_URL);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
