// SPDX-License-Identifier: GPL-3.0-only
//! Installing Prometheus and Grafana from the packages of the system.
//!
//! The helper does it as root ([`crate::ops::Request::MonitoringInstall`]),
//! after the user confirmed what the application showed from the same
//! [`Plan`]:
//!
//! - the packages `prometheus` and `grafana`, with `apt-get` (Debian,
//!   Ubuntu) or `dnf` (RHEL 9 and derivatives);
//! - when one of them is not in the configured repositories, and only
//!   when the user allowed it, the repository that provides it: Grafana
//!   Labs' (apt.grafana.com) on Debian and Ubuntu, EPEL for Prometheus on
//!   RHEL;
//! - a scrape job for the exporter (127.0.0.1:9811) and its alerting rules
//!   in the configuration of Prometheus (saved first, checked with
//!   `promtool`, restored when the check fails);
//! - a data source and the ZFS Toolbox dashboard, provisioned in Grafana;
//! - when Grafana was not installed yet, Grafana listening on 127.0.0.1
//!   only (its first login is admin/admin);
//! - the exporter on 127.0.0.1:9811 when it is not set up;
//! - the services enabled at boot and restarted.
//!
//! Files that already exist are kept, except the dashboard (ZFS Toolbox's
//! own) and the configuration of Prometheus (where a job is added).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Package managers handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Family {
    /// Debian, Ubuntu and derivatives: `apt-get`.
    Debian,
    /// RHEL, Rocky, Alma, CentOS Stream, Fedora: `dnf`.
    RedHat,
}

/// A repository added for a missing package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Repository {
    /// apt.grafana.com, signed by Grafana Labs' key.
    GrafanaLabs,
    /// Extra Packages for Enterprise Linux (package `epel-release`).
    Epel,
}

impl Repository {
    /// The package it provides here.
    pub fn provides(self) -> &'static str {
        match self {
            Repository::GrafanaLabs => "grafana",
            Repository::Epel => "prometheus",
        }
    }
}

pub const PROMETHEUS_CONFIG: &str = "/etc/prometheus/prometheus.yml";
pub const PROMETHEUS_RULES: &str = "/etc/prometheus/zfs-toolbox-alerts.yml";
pub const GRAFANA_DATASOURCE: &str = "/etc/grafana/provisioning/datasources/zfs-toolbox.yml";
pub const GRAFANA_PROVIDER: &str = "/etc/grafana/provisioning/dashboards/zfs-toolbox.yml";
pub const GRAFANA_DASHBOARD_DIR: &str = "/var/lib/grafana/dashboards/zfs-toolbox";
pub const GRAFANA_DASHBOARD_FILE: &str =
    "/var/lib/grafana/dashboards/zfs-toolbox/zfs-toolbox-dashboard.json";
/// Makes Grafana listen on 127.0.0.1 only (`GF_SERVER_HTTP_ADDR`).
pub const GRAFANA_DROP_IN: &str = "/etc/systemd/system/grafana-server.service.d/zfs-toolbox.conf";
pub const GRAFANA_KEY_URL: &str = "https://apt.grafana.com/gpg.key";
pub const GRAFANA_KEY_FILE: &str = "/etc/apt/keyrings/grafana.asc";
pub const GRAFANA_SOURCE_FILE: &str = "/etc/apt/sources.list.d/grafana.list";
pub const GRAFANA_SOURCE: &str =
    "deb [signed-by=/etc/apt/keyrings/grafana.asc] https://apt.grafana.com stable main\n";
pub const PROMETHEUS_SERVICE: &str = "prometheus.service";
pub const GRAFANA_SERVICE: &str = "grafana-server.service";
/// Name of the scrape job added to Prometheus.
pub const SCRAPE_JOB: &str = "zfs-toolbox";

pub const DATASOURCE_YAML: &str = "\
# Written by ZFS Toolbox: the Prometheus of this computer.
apiVersion: 1
datasources:
  - name: Prometheus (ZFS Toolbox)
    uid: zfs-toolbox-prometheus
    type: prometheus
    access: proxy
    url: http://127.0.0.1:9090
";

pub const PROVIDER_YAML: &str = "\
# Written by ZFS Toolbox: loads its dashboard into the folder ZFS.
apiVersion: 1
providers:
  - name: zfs-toolbox
    folder: ZFS
    type: file
    options:
      path: /var/lib/grafana/dashboards/zfs-toolbox
";

pub const GRAFANA_DROP_IN_TEXT: &str = "\
# Written by ZFS Toolbox when it installed Grafana: listen on this
# computer only (the first login is admin/admin). Remove this file, then
# run systemctl daemon-reload and restart grafana-server, to open Grafana
# to the network.
[Service]
Environment=GF_SERVER_HTTP_ADDR=127.0.0.1
";

/// What is found on this computer, without running anything: read from
/// files, so that it can be shown in a menu at once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    pub family: Option<Family>,
    /// `PRETTY_NAME` of `/etc/os-release`.
    pub system: String,
    pub prometheus_installed: bool,
    pub grafana_installed: bool,
    /// A repository that provides Grafana is configured (Debian family).
    pub grafana_repository: bool,
    /// EPEL is configured (Red Hat family).
    pub epel: bool,
    /// The exporter has a configuration (it was started once).
    pub exporter_configured: bool,
}

impl Facts {
    /// Reads the facts of this computer.
    pub fn gather() -> Self {
        Self::gather_in(Path::new("/"))
    }

    /// Same, under another root (tests).
    pub fn gather_in(root: &Path) -> Self {
        let file = |p: &str| root.join(p.trim_start_matches('/'));
        let exists = |p: &str| file(p).exists();
        let os_release = std::fs::read_to_string(file("/etc/os-release"))
            .or_else(|_| std::fs::read_to_string(file("/usr/lib/os-release")))
            .unwrap_or_default();
        let family = family(&os_release);
        let system = os_value(&os_release, "PRETTY_NAME").unwrap_or_default();
        let any = |paths: &[&str]| paths.iter().any(|p| exists(p));
        let prometheus_installed = any(&[
            "/usr/bin/prometheus",
            "/usr/sbin/prometheus",
            "/usr/local/bin/prometheus",
        ]);
        let grafana_installed = any(&[
            "/usr/sbin/grafana-server",
            "/usr/sbin/grafana",
            "/usr/share/grafana/bin/grafana",
            "/usr/share/grafana/bin/grafana-server",
        ]);
        let grafana_repository = family == Some(Family::Debian) && {
            let mut texts =
                vec![std::fs::read_to_string(file("/etc/apt/sources.list")).unwrap_or_default()];
            if let Ok(dir) = std::fs::read_dir(file("/etc/apt/sources.list.d")) {
                for entry in dir.flatten() {
                    texts.push(std::fs::read_to_string(entry.path()).unwrap_or_default());
                }
            }
            texts.iter().any(|t| mentions_grafana_repository(t))
        };
        let epel = family == Some(Family::RedHat)
            && any(&["/etc/yum.repos.d/epel.repo", "/etc/yum.repos.d/epel9.repo"]);
        Facts {
            family,
            system,
            prometheus_installed,
            grafana_installed,
            grafana_repository,
            epel,
            exporter_configured: exists(crate::metrics::EXPORTER_FILE),
        }
    }
}

/// Whether an APT source list uses Grafana Labs' repository.
fn mentions_grafana_repository(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .any(|l| l.contains("apt.grafana.com") || l.contains("packages.grafana.com"))
}

/// A value of `/etc/os-release`, without its quotes.
fn os_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.strip_prefix(key)?.strip_prefix('=')?;
        Some(value.trim().trim_matches(['"', '\'']).to_owned())
    })
}

/// The package family of a system, from `/etc/os-release`.
pub fn family(os_release: &str) -> Option<Family> {
    let mut words: Vec<String> = Vec::new();
    for key in ["ID", "ID_LIKE"] {
        if let Some(value) = os_value(os_release, key) {
            words.extend(value.split_whitespace().map(str::to_lowercase));
        }
    }
    if words.iter().any(|w| w == "debian" || w == "ubuntu") {
        Some(Family::Debian)
    } else if words.iter().any(|w| {
        matches!(
            w.as_str(),
            "rhel" | "fedora" | "centos" | "rocky" | "almalinux"
        )
    }) {
        Some(Family::RedHat)
    } else {
        None
    }
}

/// What the installation does, decided from the [`Facts`] and whether the
/// user allows adding a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub family: Family,
    /// Repositories added first.
    pub repositories: Vec<Repository>,
    /// Packages installed (those already installed are kept as they are).
    pub packages: Vec<&'static str>,
    /// Packages left out: no repository provides them and adding one was
    /// not allowed.
    pub left_out: Vec<&'static str>,
    /// Grafana is installed now: it is set to listen on 127.0.0.1.
    pub grafana_local_only: bool,
    /// The exporter is started on 127.0.0.1:9811.
    pub start_exporter: bool,
}

impl Plan {
    /// `None` when the system is not handled.
    pub fn new(facts: &Facts, add_repository: bool) -> Option<Self> {
        let family = facts.family?;
        let mut plan = Plan {
            family,
            repositories: Vec::new(),
            packages: Vec::new(),
            left_out: Vec::new(),
            grafana_local_only: false,
            start_exporter: !facts.exporter_configured,
        };
        // Debian 12 and Ubuntu (universe) have prometheus; Grafana is only
        // in Grafana Labs' repository. RHEL 9 has grafana in AppStream;
        // Prometheus is in EPEL.
        let (needs, has_repository) = match family {
            Family::Debian => (Repository::GrafanaLabs, facts.grafana_repository),
            Family::RedHat => (Repository::Epel, facts.epel),
        };
        for (package, installed) in [
            ("prometheus", facts.prometheus_installed),
            ("grafana", facts.grafana_installed),
        ] {
            if installed {
                continue;
            }
            if package == needs.provides() && !has_repository {
                if add_repository {
                    plan.repositories.push(needs);
                } else {
                    plan.left_out.push(package);
                    continue;
                }
            }
            plan.packages.push(package);
        }
        plan.grafana_local_only = plan.packages.contains(&"grafana");
        Some(plan)
    }

    /// Whether a repository would be added if allowed.
    pub fn repository_needed(facts: &Facts) -> Option<Repository> {
        let plan = Plan::new(facts, true)?;
        plan.repositories.first().copied()
    }

    /// Whether Prometheus and Grafana will both be there afterwards.
    pub fn complete(&self) -> bool {
        self.left_out.is_empty()
    }
}

/// What the helper did, sent back as JSON so that the application can
/// say it in the user's language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub repositories: Vec<Repository>,
    pub packages: Vec<String>,
    pub left_out: Vec<String>,
    /// Files written or changed.
    pub files: Vec<String>,
    /// Copy of the configuration of Prometheus before it was changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
    pub exporter_started: bool,
    pub grafana_local_only: bool,
    /// Services enabled and restarted.
    pub services: Vec<String>,
}

// ----- The configuration of Prometheus --------------------------------------

/// The scrape job of the exporter, as list items indented by `indent`.
fn scrape_job(indent: &str) -> String {
    format!(
        "{indent}# Added by ZFS Toolbox: its exporter on this computer.\n\
         {indent}- job_name: {SCRAPE_JOB}\n\
         {indent}  static_configs:\n\
         {indent}    - targets: [\"127.0.0.1:9811\"]\n"
    )
}

/// Where a top-level key is, and what follows it on its line.
fn top_level_key<'a>(lines: &[&'a str], key: &str) -> Option<(usize, &'a str)> {
    lines.iter().enumerate().find_map(|(i, line)| {
        let rest = line.strip_prefix(key)?.strip_prefix(':')?;
        Some((i, rest.split('#').next().unwrap_or("").trim()))
    })
}

/// The indentation of the items of the block list after line `key`, or
/// two spaces when the list is empty.
fn item_indent(lines: &[&str], key: usize) -> String {
    for line in &lines[key + 1..] {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("- ") || trimmed == "-" {
            return line[..line.len() - trimmed.len()].to_owned();
        }
        break;
    }
    "  ".to_owned()
}

/// Inserts `items` (already indented) as the first items of the block list
/// of a top-level key, or appends the key with them at the end.
fn insert_items(text: &str, key: &str, items: impl Fn(&str) -> String) -> Result<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    match top_level_key(&lines, key) {
        Some((i, rest)) => {
            if !rest.is_empty() {
                return Err(format!(
                    "{key} is not a block list in the configuration of Prometheus"
                ));
            }
            let indent = item_indent(&lines, i);
            for line in &lines[..=i] {
                out.push_str(line);
                out.push('\n');
            }
            out.push_str(&items(&indent));
            for line in &lines[i + 1..] {
                out.push_str(line);
                out.push('\n');
            }
        }
        None => {
            out.push_str(text);
            if !text.is_empty() && !text.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&format!("\n{key}:\n"));
            out.push_str(&items("  "));
        }
    }
    Ok(out)
}

/// Adds the scrape job of the exporter and its rules to the configuration
/// of Prometheus. `None` when both are there already.
pub fn configure_prometheus(text: &str) -> Result<Option<String>, String> {
    let has_job = text.lines().any(|l| {
        let l = l.trim().trim_start_matches("- ").trim();
        l.strip_prefix("job_name:")
            .is_some_and(|v| v.trim().trim_matches(['"', '\'']) == SCRAPE_JOB)
    });
    let has_rules = text.contains(PROMETHEUS_RULES);
    if has_job && has_rules {
        return Ok(None);
    }
    let mut text = text.to_owned();
    if !has_rules {
        text = insert_items(&text, "rule_files", |indent| {
            format!("{indent}- {PROMETHEUS_RULES}\n")
        })?;
    }
    if !has_job {
        text = insert_items(&text, "scrape_configs", scrape_job)?;
    }
    Ok(Some(text))
}

/// Whether a downloaded key looks like an armored OpenPGP public key.
pub fn is_armored_key(text: &str) -> bool {
    let text = text.trim();
    text.len() < 64 * 1024
        && text.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----")
        && text.ends_with("-----END PGP PUBLIC KEY BLOCK-----")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEBIAN_DEFAULT: &str = "\
# Sample config for Prometheus.

global:
  scrape_interval:     15s
  evaluation_interval: 15s

# Load rules once and periodically evaluate them.
rule_files:
  # - \"first.rules\"

scrape_configs:
  # The job name is added as a label.
  - job_name: 'prometheus'
    static_configs:
      - targets: ['localhost:9090']

  - job_name: node
    static_configs:
      - targets: ['localhost:9100']
";

    #[test]
    fn detects_the_family() {
        assert_eq!(family("ID=ubuntu\nID_LIKE=debian\n"), Some(Family::Debian));
        assert_eq!(family("ID=debian\n"), Some(Family::Debian));
        assert_eq!(
            family("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            Some(Family::Debian)
        );
        assert_eq!(
            family("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"),
            Some(Family::RedHat)
        );
        assert_eq!(family("ID=rhel\n"), Some(Family::RedHat));
        assert_eq!(family("ID=arch\n"), None);
    }

    fn facts(family: Family) -> Facts {
        Facts {
            family: Some(family),
            ..Facts::default()
        }
    }

    #[test]
    fn plans_debian() {
        let f = facts(Family::Debian);
        let plan = Plan::new(&f, true).unwrap();
        assert_eq!(plan.repositories, vec![Repository::GrafanaLabs]);
        assert_eq!(plan.packages, vec!["prometheus", "grafana"]);
        assert!(plan.grafana_local_only && plan.start_exporter && plan.complete());
        let plan = Plan::new(&f, false).unwrap();
        assert!(plan.repositories.is_empty());
        assert_eq!(plan.packages, vec!["prometheus"]);
        assert_eq!(plan.left_out, vec!["grafana"]);
        assert!(!plan.grafana_local_only);
        // Already there: nothing to add.
        let f = Facts {
            grafana_repository: true,
            exporter_configured: true,
            ..facts(Family::Debian)
        };
        let plan = Plan::new(&f, false).unwrap();
        assert!(plan.repositories.is_empty() && plan.complete() && !plan.start_exporter);
        assert_eq!(Plan::repository_needed(&f), None);
    }

    #[test]
    fn plans_red_hat() {
        let f = facts(Family::RedHat);
        assert_eq!(Plan::repository_needed(&f), Some(Repository::Epel));
        let plan = Plan::new(&f, false).unwrap();
        assert_eq!(plan.packages, vec!["grafana"]);
        assert_eq!(plan.left_out, vec!["prometheus"]);
        let installed = Facts {
            prometheus_installed: true,
            grafana_installed: true,
            ..facts(Family::RedHat)
        };
        let plan = Plan::new(&installed, false).unwrap();
        assert!(plan.packages.is_empty() && plan.complete() && !plan.grafana_local_only);
        assert!(Plan::new(&Facts::default(), true).is_none());
    }

    #[test]
    fn adds_the_job_to_the_debian_configuration() {
        let text = configure_prometheus(DEBIAN_DEFAULT).unwrap().unwrap();
        assert!(text.contains(
            "rule_files:\n  - /etc/prometheus/zfs-toolbox-alerts.yml\n  # - \"first.rules\""
        ));
        assert!(text.contains(
            "scrape_configs:\n  # Added by ZFS Toolbox: its exporter on this computer.\n  - job_name: zfs-toolbox\n    static_configs:\n      - targets: [\"127.0.0.1:9811\"]\n  # The job name"
        ));
        // Once is enough.
        assert_eq!(configure_prometheus(&text).unwrap(), None);
    }

    #[test]
    fn follows_the_indentation_and_adds_missing_keys() {
        let text = "global:\n    scrape_interval: 30s\nscrape_configs:\n- job_name: x\n  static_configs:\n  - targets: ['a:1']\n";
        let out = configure_prometheus(text).unwrap().unwrap();
        assert!(out.contains("scrape_configs:\n# Added by ZFS Toolbox: its exporter on this computer.\n- job_name: zfs-toolbox\n  static_configs:\n    - targets: [\"127.0.0.1:9811\"]\n- job_name: x"));
        assert!(
            out.ends_with("\nrule_files:\n  - /etc/prometheus/zfs-toolbox-alerts.yml\n")
                || out.contains("\nrule_files:\n  - /etc/prometheus/zfs-toolbox-alerts.yml\n")
        );
        let out = configure_prometheus("global:\n  scrape_interval: 15s")
            .unwrap()
            .unwrap();
        assert!(out.contains("\nscrape_configs:\n  # Added by ZFS Toolbox"));
        assert!(configure_prometheus("scrape_configs: []\n").is_err());
    }

    #[test]
    fn finds_the_grafana_repository() {
        assert!(mentions_grafana_repository(GRAFANA_SOURCE));
        assert!(!mentions_grafana_repository(
            "# deb https://apt.grafana.com stable main\n"
        ));
        let root = std::env::temp_dir().join(format!("zt-facts-{}", std::process::id()));
        std::fs::create_dir_all(root.join("etc/apt/sources.list.d")).unwrap();
        std::fs::write(
            root.join("etc/os-release"),
            "PRETTY_NAME=\"Ubuntu 24.04\"\nID=ubuntu\nID_LIKE=debian\n",
        )
        .unwrap();
        std::fs::write(
            root.join("etc/apt/sources.list.d/grafana.list"),
            GRAFANA_SOURCE,
        )
        .unwrap();
        let facts = Facts::gather_in(&root);
        assert_eq!(facts.family, Some(Family::Debian));
        assert_eq!(facts.system, "Ubuntu 24.04");
        assert!(facts.grafana_repository && !facts.grafana_installed);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn checks_keys() {
        assert!(is_armored_key(
            "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nabc\n-----END PGP PUBLIC KEY BLOCK-----\n"
        ));
        assert!(!is_armored_key("<html>"));
    }
}
