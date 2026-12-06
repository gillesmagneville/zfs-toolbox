// SPDX-License-Identifier: GPL-3.0-only
//! Installing Prometheus and Grafana from the packages of the system.
//!
//! The helper does it as root ([`crate::ops::Request::MonitoringInstall`]),
//! after the user confirmed what the application showed from the same
//! [`Plan`]:
//!
//! - the packages `prometheus` and `grafana`, with `apt-get` (Debian,
//!   Ubuntu) or `dnf` (RHEL 9 and derivatives);
//! - from the repositories already configured, unless the user confirmed
//!   adding the repository of a package that none provides: Grafana
//!   Labs' on Debian and Ubuntu (its key is checked against
//!   [`GRAFANA_KEY_FINGERPRINT`], the source is written in the deb822
//!   format), EPEL for Prometheus on RHEL. Otherwise that package is left
//!   out, and the application gives the commands to add its repository
//!   by hand;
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

/// A repository added for a missing package, only when the user confirmed
/// it.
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

/// A step of an installation, reported by the helper as it starts it, so
/// that the application can show where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    /// Adding the repositories that the user confirmed.
    Repositories,
    /// Updating the package lists (`apt-get update`).
    Update,
    /// Installing the packages.
    Packages,
    /// Setting up Prometheus.
    Prometheus,
    /// Setting up Grafana.
    Grafana,
    /// Starting the exporter of ZFS Toolbox.
    Exporter,
    /// Enabling and restarting the services.
    Services,
    /// Downloading and starting the containers (done by the application,
    /// as the user).
    Containers,
}

impl Stage {
    /// The word written on the line of the helper.
    pub fn name(self) -> &'static str {
        match self {
            Stage::Repositories => "repositories",
            Stage::Update => "update",
            Stage::Packages => "packages",
            Stage::Prometheus => "prometheus",
            Stage::Grafana => "grafana",
            Stage::Exporter => "exporter",
            Stage::Services => "services",
            Stage::Containers => "containers",
        }
    }

    pub fn from_name(name: &str) -> Option<Stage> {
        [
            Stage::Repositories,
            Stage::Update,
            Stage::Packages,
            Stage::Prometheus,
            Stage::Grafana,
            Stage::Exporter,
            Stage::Services,
            Stage::Containers,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }
}

impl Plan {
    /// The steps that the helper may go through, in their order (a step
    /// that turns out not to be needed is skipped).
    pub fn stages(&self, setup: bool) -> Vec<Stage> {
        let mut stages = Vec::new();
        if !self.repositories.is_empty() {
            stages.push(Stage::Repositories);
        }
        if !self.packages.is_empty() {
            if self.family == Family::Debian {
                stages.push(Stage::Update);
            }
            stages.push(Stage::Packages);
        }
        if setup {
            stages.extend([Stage::Prometheus, Stage::Grafana]);
            if self.start_exporter {
                stages.push(Stage::Exporter);
            }
            stages.push(Stage::Services);
        }
        stages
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
/// Fingerprint of the key that signs apt.grafana.com since August 2023,
/// as published on https://apt.grafana.com and in Grafana Labs' notice
/// of its rotation. A downloaded key with another fingerprint is refused.
pub const GRAFANA_KEY_FINGERPRINT: &str = "B53AE77BADB630A683046005963FA27710458545";
pub const GRAFANA_KEY_FILE: &str = "/etc/apt/keyrings/grafana.asc";
/// In the deb822 format (`.sources`), the current one of APT, not the
/// one-line `.list` format.
pub const GRAFANA_SOURCE_FILE: &str = "/etc/apt/sources.list.d/grafana.sources";
pub const GRAFANA_SOURCE: &str = "\
Types: deb
URIs: https://apt.grafana.com
Suites: stable
Components: main
Signed-By: /etc/apt/keyrings/grafana.asc
";
pub const PROMETHEUS_SERVICE: &str = "prometheus.service";
pub const GRAFANA_SERVICE: &str = "grafana-server.service";
/// Name of the scrape job added to Prometheus.
pub const SCRAPE_JOB: &str = "zfs-toolbox";
/// Link written by `systemctl enable` for the exporter.
pub const EXPORTER_WANTS: &str =
    "/etc/systemd/system/multi-user.target.wants/zfs-toolbox-exporter.service";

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
    /// The exporter has a configuration (it was started once, and may
    /// have been stopped since).
    pub exporter_configured: bool,
    /// The exporter is started at boot (`systemctl enable`).
    #[serde(default)]
    pub exporter_enabled: bool,
    /// The address of the exporter in its configuration; empty for the
    /// default one, 127.0.0.1:9811.
    #[serde(default)]
    pub exporter_listen: String,
    /// Podman is installed.
    #[serde(default)]
    pub podman_installed: bool,
    /// Podman Compose (`podman-compose`) is installed.
    #[serde(default)]
    pub podman_compose_installed: bool,
    /// A tool that runs a Compose file is installed: Podman Compose,
    /// Docker Compose (plug-in or program).
    #[serde(default)]
    pub compose_installed: bool,
}

impl Facts {
    /// The address the exporter serves on: from its configuration, or the
    /// default one.
    pub fn exporter_address(&self) -> &str {
        if self.exporter_listen.is_empty() {
            crate::metrics::DEFAULT_LISTEN
        } else {
            &self.exporter_listen
        }
    }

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
        let podman_installed = any(&["/usr/bin/podman", "/usr/local/bin/podman"]);
        let podman_compose_installed =
            any(&["/usr/bin/podman-compose", "/usr/local/bin/podman-compose"]);
        let compose_installed = podman_compose_installed
            || any(&[
                "/usr/bin/docker-compose",
                "/usr/local/bin/docker-compose",
                "/usr/libexec/docker/cli-plugins/docker-compose",
                "/usr/lib/docker/cli-plugins/docker-compose",
                "/usr/local/lib/docker/cli-plugins/docker-compose",
            ]);
        Facts {
            family,
            system,
            prometheus_installed,
            grafana_installed,
            grafana_repository,
            epel,
            exporter_configured: exists(crate::metrics::EXPORTER_FILE),
            exporter_enabled: exists(EXPORTER_WANTS),
            exporter_listen: std::fs::read_to_string(file(crate::metrics::EXPORTER_FILE))
                .ok()
                .and_then(|text| crate::metrics::ExporterConfig::parse(&text).ok())
                .map(|config| config.listen)
                .unwrap_or_default(),
            podman_installed,
            podman_compose_installed,
            compose_installed,
        }
    }
}

/// Whether an APT source file uses Grafana Labs' repository, in the
/// deb822 format (`.sources`) or the one-line format (`.list`). A deb822
/// stanza with `Enabled: no` does not count.
fn mentions_grafana_repository(text: &str) -> bool {
    let grafana = |l: &str| l.contains("apt.grafana.com") || l.contains("packages.grafana.com");
    let mut lines = text.lines().map(str::trim).filter(|l| !l.starts_with('#'));
    let mut stanza_grafana = false;
    let mut stanza_disabled = false;
    loop {
        let line = lines.next();
        match line {
            None | Some("") => {
                if stanza_grafana && !stanza_disabled {
                    return true;
                }
                if line.is_none() {
                    return false;
                }
                stanza_grafana = false;
                stanza_disabled = false;
            }
            Some(l) => {
                stanza_grafana |= grafana(l);
                if let Some(value) = l
                    .split_once(':')
                    .filter(|(key, _)| key.trim().eq_ignore_ascii_case("enabled"))
                    .map(|(_, value)| value.trim())
                {
                    stanza_disabled = value.eq_ignore_ascii_case("no");
                }
            }
        }
    }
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
/// user confirmed adding a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub family: Family,
    /// Repositories added first (only when the user confirmed it).
    pub repositories: Vec<Repository>,
    /// Packages to install (those already installed are kept as they
    /// are), when a configured repository provides them.
    pub packages: Vec<&'static str>,
    /// Among them, those that the configured repositories most likely do
    /// not provide: Grafana on Debian and Ubuntu without Grafana Labs'
    /// repository, Prometheus on RHEL without EPEL. The helper checks
    /// with the package manager.
    pub likely_missing: Vec<&'static str>,
    /// Grafana is installed now: it is set to listen on 127.0.0.1.
    pub grafana_local_only: bool,
    /// The exporter is started (now and at boot) on
    /// [`Plan::exporter_listen`]: it is not enabled yet. A configuration
    /// left from an exporter stopped since does not count, or Prometheus
    /// would have nothing to read.
    pub start_exporter: bool,
    /// Where the exporter serves: its configured address, kept, or
    /// 127.0.0.1:9811.
    pub exporter_listen: String,
}

impl Plan {
    /// `None` when the system is not handled.
    pub fn new(facts: &Facts, add_repository: bool) -> Option<Self> {
        let family = facts.family?;
        let (needs, has_repository) = needed_repository(family, facts);
        let outside = needs.provides();
        let mut plan = Plan {
            family,
            repositories: Vec::new(),
            packages: Vec::new(),
            likely_missing: Vec::new(),
            grafana_local_only: false,
            start_exporter: !facts.exporter_enabled,
            exporter_listen: facts.exporter_address().to_owned(),
        };
        for (package, installed) in [
            ("prometheus", facts.prometheus_installed),
            ("grafana", facts.grafana_installed),
        ] {
            if installed {
                continue;
            }
            plan.packages.push(package);
            if package == outside && !has_repository {
                if add_repository {
                    plan.repositories.push(needs);
                } else {
                    plan.likely_missing.push(package);
                }
            }
        }
        plan.grafana_local_only = plan.packages.contains(&"grafana");
        Some(plan)
    }

    /// The repository that adding would bring, when a package to install
    /// is most likely in no configured repository.
    pub fn repository_needed(facts: &Facts) -> Option<Repository> {
        Plan::new(facts, true)?.repositories.first().copied()
    }

    /// Installing Podman and Podman Compose, for Prometheus and Grafana in
    /// containers: `podman` and `podman-compose` (with `uidmap` on Debian
    /// and Ubuntu, which Podman needs to run as a user). On RHEL,
    /// podman-compose is in EPEL. `None` when the system is not handled.
    pub fn containers(facts: &Facts, add_repository: bool) -> Option<Self> {
        let family = facts.family?;
        let mut plan = Plan {
            family,
            repositories: Vec::new(),
            packages: Vec::new(),
            likely_missing: Vec::new(),
            grafana_local_only: false,
            start_exporter: false,
            exporter_listen: facts.exporter_address().to_owned(),
        };
        if !facts.podman_installed {
            plan.packages.push("podman");
            if family == Family::Debian {
                plan.packages.push("uidmap");
            }
        }
        if !facts.podman_compose_installed {
            plan.packages.push("podman-compose");
            if family == Family::RedHat && !facts.epel {
                if add_repository {
                    plan.repositories.push(Repository::Epel);
                } else {
                    plan.likely_missing.push("podman-compose");
                }
            }
        }
        Some(plan)
    }

    /// The repository that installing Podman Compose needs, if any.
    pub fn container_repository_needed(facts: &Facts) -> Option<Repository> {
        Plan::containers(facts, true)?.repositories.first().copied()
    }
}

/// The repository outside the distribution, and whether it is set up.
/// Debian 12 and Ubuntu (universe) have prometheus; Grafana is only in
/// Grafana Labs' repository. RHEL 9 has grafana in AppStream; Prometheus
/// is in EPEL.
fn needed_repository(family: Family, facts: &Facts) -> (Repository, bool) {
    match family {
        Family::Debian => (Repository::GrafanaLabs, facts.grafana_repository),
        Family::RedHat => (Repository::Epel, facts.epel),
    }
}

/// The fingerprint (version 4, upper-case hexadecimal) of the primary key
/// of an ASCII-armored OpenPGP public key, `None` when the text is not
/// one. Only the first primary key counts: a file with several is
/// refused.
pub fn armored_key_fingerprint(text: &str) -> Option<String> {
    use base64::Engine as _;
    use sha1::Digest as _;
    let text = text.trim();
    if text.len() > 64 * 1024 {
        return None;
    }
    let body = text
        .strip_prefix("-----BEGIN PGP PUBLIC KEY BLOCK-----")?
        .strip_suffix("-----END PGP PUBLIC KEY BLOCK-----")?;
    // Headers end at the first empty line; the checksum line starts
    // with '='.
    let mut lines = body.lines().map(str::trim);
    let mut data = String::new();
    let mut in_headers = true;
    for line in lines.by_ref() {
        if in_headers {
            if line.is_empty() {
                in_headers = false;
            } else if !line.contains(':') {
                in_headers = false;
                data.push_str(line);
            }
            continue;
        }
        if line.starts_with('=') {
            break;
        }
        data.push_str(line);
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let mut primary: Vec<&[u8]> = Vec::new();
    let mut rest = bytes.as_slice();
    while let Some((&tag, after)) = rest.split_first() {
        if tag & 0x80 == 0 {
            return None;
        }
        let (kind, length, after) = if tag & 0x40 != 0 {
            // New format.
            let kind = tag & 0x3f;
            let (&first, after) = after.split_first()?;
            match first {
                0..=191 => (kind, first as usize, after),
                192..=223 => {
                    let (&second, after) = after.split_first()?;
                    (
                        kind,
                        ((first as usize - 192) << 8) + second as usize + 192,
                        after,
                    )
                }
                255 => {
                    let four = after.get(..4)?;
                    let length = u32::from_be_bytes(four.try_into().ok()?) as usize;
                    (kind, length, &after[4..])
                }
                // Partial lengths are not used by keys.
                _ => return None,
            }
        } else {
            // Old format.
            let kind = (tag >> 2) & 0x0f;
            let (length, after) = match tag & 0x03 {
                0 => (*after.first()? as usize, after.get(1..)?),
                1 => (
                    u16::from_be_bytes(after.get(..2)?.try_into().ok()?) as usize,
                    after.get(2..)?,
                ),
                2 => (
                    u32::from_be_bytes(after.get(..4)?.try_into().ok()?) as usize,
                    after.get(4..)?,
                ),
                _ => return None,
            };
            (kind, length, after)
        };
        let packet = after.get(..length)?;
        if kind == 6 {
            primary.push(packet);
        }
        rest = &after[length..];
    }
    let [packet] = primary.as_slice() else {
        return None;
    };
    // Version 4 only: 0x99, two-byte length, then the packet.
    if packet.first() != Some(&4) || packet.len() > u16::MAX as usize {
        return None;
    }
    let mut hasher = sha1::Sha1::new();
    hasher.update([0x99]);
    hasher.update((packet.len() as u16).to_be_bytes());
    hasher.update(packet);
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect(),
    )
}

/// What the helper did, sent back as JSON so that the application can
/// say it in the user's language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// Repositories added (the user confirmed it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<Repository>,
    pub packages: Vec<String>,
    /// Not installed: no configured repository provides them.
    pub left_out: Vec<String>,
    /// Files written or changed.
    pub files: Vec<String>,
    /// Copy of the configuration of Prometheus before it was changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
    pub exporter_started: bool,
    /// Where the exporter serves (and Prometheus reads it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exporter_listen: Option<String>,
    pub grafana_local_only: bool,
    /// Services enabled and restarted.
    pub services: Vec<String>,
    /// Repositories that `apt-get update` could not read: the installation
    /// went on with the others, and these were left as they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreachable: Vec<Unreachable>,
}

// ----- Repositories that APT could not read ---------------------------------

/// A repository that `apt-get update` could not read (a third-party PPA
/// that does not exist for this release, a server that is down…).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreachable {
    /// Its address, as APT gives it.
    pub uri: String,
    /// Its suite (distribution).
    pub suite: String,
    /// Why, as APT gives it (“404 Not Found”).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The APT source file that declares it, when it was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

impl Unreachable {
    /// Whether it is Grafana Labs' repository.
    pub fn is_grafana_labs(&self) -> bool {
        self.uri.contains("apt.grafana.com") || self.uri.contains("packages.grafana.com")
    }

    /// The command that disables it without deleting anything, when it is
    /// declared in a file of its own (APT ignores files with another
    /// extension than `.list` or `.sources`).
    pub fn disable_command(&self) -> Option<String> {
        let file = self.file.as_deref()?;
        if !file.starts_with("/etc/apt/sources.list.d/") || file.contains(char::is_whitespace) {
            return None;
        }
        Some(format!("sudo mv {file} {file}.disabled"))
    }
}

/// The repositories that `apt-get update` (run with `LC_ALL=C`) reports
/// it could not read: its `Err:` lines, each followed by the reason.
pub fn apt_update_failures(output: &str) -> Vec<Unreachable> {
    let mut found: Vec<Unreachable> = Vec::new();
    let mut lines = output.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(rest) = line.strip_prefix("Err:") else {
            continue;
        };
        let mut words = rest.split_whitespace().skip(1);
        let (Some(uri), Some(suite)) = (words.next(), words.next()) else {
            continue;
        };
        let reason = match lines.peek() {
            Some(next) if next.starts_with(char::is_whitespace) => {
                let next = next.split(" [IP:").next().unwrap_or(next);
                next.split_whitespace().collect::<Vec<_>>().join(" ")
            }
            _ => String::new(),
        };
        let uri = uri.trim_end_matches('/').to_owned();
        if found.iter().any(|u| u.uri == uri && u.suite == suite) {
            continue;
        }
        found.push(Unreachable {
            uri,
            suite: suite.to_owned(),
            reason,
            file: None,
        });
    }
    found
}

/// Whether an APT source file declares this repository (address and
/// suite), enabled, in the deb822 format (`.sources`) or the one-line
/// format (`.list`).
pub fn source_declares(text: &str, uri: &str, suite: &str) -> bool {
    let uri = uri.trim_end_matches('/');
    let same_uri = |u: &str| u.trim_end_matches('/') == uri;
    // One-line format: deb [options] uri suite components
    for line in text.lines().map(str::trim) {
        let Some(rest) = line
            .strip_prefix("deb ")
            .or_else(|| line.strip_prefix("deb-src "))
        else {
            continue;
        };
        let rest = rest.trim_start();
        let rest = match rest.strip_prefix('[') {
            Some(options) => options.split_once(']').map_or("", |(_, r)| r),
            None => rest,
        };
        let mut words = rest.split_whitespace();
        if words.next().is_some_and(same_uri) && words.next() == Some(suite) {
            return true;
        }
    }
    // deb822 format: stanzas separated by empty lines.
    for stanza in text.split("\n\n") {
        let mut uris = false;
        let mut suites = false;
        let mut enabled = true;
        for line in stanza
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with('#'))
        {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            match key.trim().to_ascii_lowercase().as_str() {
                "uris" => uris = value.split_whitespace().any(same_uri),
                "suites" => suites = value.split_whitespace().any(|s| s == suite),
                "enabled" => enabled = !value.trim().eq_ignore_ascii_case("no"),
                _ => {}
            }
        }
        if uris && suites && enabled {
            return true;
        }
    }
    false
}

/// The APT source file that declares this repository, among
/// `/etc/apt/sources.list` and `/etc/apt/sources.list.d/*.{list,sources}`.
pub fn find_source_file(uri: &str, suite: &str) -> Option<String> {
    let mut files = vec!["/etc/apt/sources.list".to_owned()];
    if let Ok(entries) = std::fs::read_dir("/etc/apt/sources.list.d") {
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path().to_string_lossy().into_owned())
            .filter(|p| p.ends_with(".list") || p.ends_with(".sources"))
            .collect();
        names.sort();
        files.extend(names);
    }
    files.into_iter().find(|file| {
        std::fs::read_to_string(file).is_ok_and(|text| source_declares(&text, uri, suite))
    })
}

// ----- The configuration of Prometheus --------------------------------------

/// Where Prometheus, on the same computer, reads an exporter that serves
/// on `listen`: a wildcard address (`0.0.0.0`, `[::]`) is read on the
/// loopback, another address as it is.
pub fn scrape_target(listen: &str) -> String {
    match listen.parse::<std::net::SocketAddr>() {
        Ok(addr) if addr.ip().is_unspecified() => match addr {
            std::net::SocketAddr::V4(_) => format!("127.0.0.1:{}", addr.port()),
            std::net::SocketAddr::V6(_) => format!("[::1]:{}", addr.port()),
        },
        Ok(addr) => addr.to_string(),
        Err(_) => crate::metrics::DEFAULT_LISTEN.to_owned(),
    }
}

/// The scrape job of the exporter, as list items indented by `indent`.
fn scrape_job(indent: &str, target: &str) -> String {
    format!(
        "{indent}# Added by ZFS Toolbox: its exporter on this computer.\n\
         {indent}- job_name: {SCRAPE_JOB}\n\
         {indent}  static_configs:\n\
         {indent}    - targets: [\"{target}\"]\n"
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

/// Adds the scrape job of the exporter (read at `target`, see
/// [`scrape_target`]) and its rules to the configuration of Prometheus.
/// `None` when both are there already.
pub fn configure_prometheus(text: &str, target: &str) -> Result<Option<String>, String> {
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
        text = insert_items(&text, "scrape_configs", |indent| scrape_job(indent, target))?;
    }
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPDATE: &str = "\
Hit:13 https://repo.protonvpn.com/debian stable InRelease
Hit:15 https://ppa.launchpadcontent.net/mozillateam/ppa/ubuntu resolute InRelease
Err:16 https://ppa.launchpadcontent.net/dhor/myway/ubuntu resolute Release
  404  Not Found [IP: 185.125.189.187 443]
Hit:17 http://archive.ubuntu.com/ubuntu resolute-backports InRelease
Err:18 https://apt.grafana.com stable InRelease
  Could not resolve 'apt.grafana.com'
Reading package lists...
E: The repository 'https://ppa.launchpadcontent.net/dhor/myway/ubuntu resolute Release' does not have a Release file.
";

    #[test]
    fn finds_the_repositories_apt_could_not_read() {
        let failures = apt_update_failures(UPDATE);
        assert_eq!(failures.len(), 2);
        assert_eq!(
            failures[0].uri,
            "https://ppa.launchpadcontent.net/dhor/myway/ubuntu"
        );
        assert_eq!(failures[0].suite, "resolute");
        assert_eq!(failures[0].reason, "404 Not Found");
        assert!(!failures[0].is_grafana_labs());
        assert!(failures[1].is_grafana_labs());
        assert_eq!(failures[1].reason, "Could not resolve 'apt.grafana.com'");
        assert!(apt_update_failures("Hit:1 http://x stable InRelease\n").is_empty());
    }

    #[test]
    fn finds_the_source_of_a_repository() {
        let uri = "https://ppa.launchpadcontent.net/dhor/myway/ubuntu";
        let deb822 = "Types: deb\nURIs: https://ppa.launchpadcontent.net/dhor/myway/ubuntu/\nSuites: resolute\nComponents: main\n";
        assert!(source_declares(deb822, uri, "resolute"));
        assert!(!source_declares(deb822, uri, "noble"));
        assert!(!source_declares(
            &format!("{deb822}Enabled: no\n"),
            uri,
            "resolute"
        ));
        let list = "# deb http://old stable main\ndeb [signed-by=/etc/apt/keyrings/x.gpg arch=amd64] https://ppa.launchpadcontent.net/dhor/myway/ubuntu resolute main\n";
        assert!(source_declares(list, uri, "resolute"));
        assert!(!source_declares(
            "# deb https://ppa.launchpadcontent.net/dhor/myway/ubuntu resolute main\n",
            uri,
            "resolute"
        ));
        assert!(source_declares(
            GRAFANA_SOURCE,
            "https://apt.grafana.com",
            "stable"
        ));
    }

    #[test]
    fn disables_a_repository_by_renaming_its_file() {
        let mut failure = apt_update_failures(UPDATE).remove(0);
        assert_eq!(failure.disable_command(), None);
        failure.file = Some("/etc/apt/sources.list.d/dhor-ubuntu-myway-resolute.sources".into());
        assert_eq!(
            failure.disable_command().as_deref(),
            Some("sudo mv /etc/apt/sources.list.d/dhor-ubuntu-myway-resolute.sources /etc/apt/sources.list.d/dhor-ubuntu-myway-resolute.sources.disabled")
        );
        failure.file = Some("/etc/apt/sources.list".into());
        assert_eq!(failure.disable_command(), None);
    }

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
        let plan = Plan::new(&facts(Family::Debian), false).unwrap();
        assert_eq!(plan.packages, vec!["prometheus", "grafana"]);
        assert_eq!(plan.likely_missing, vec!["grafana"]);
        assert!(plan.grafana_local_only && plan.start_exporter);
        // Grafana Labs' repository added by the administrator.
        let f = Facts {
            grafana_repository: true,
            exporter_configured: true,
            exporter_enabled: true,
            ..facts(Family::Debian)
        };
        let plan = Plan::new(&f, false).unwrap();
        assert!(plan.likely_missing.is_empty() && !plan.start_exporter);
        assert_eq!(plan.exporter_listen, "127.0.0.1:9811");
    }

    #[test]
    fn starts_an_exporter_that_was_stopped() {
        // Set up once, then stopped: the configuration is still there,
        // and its address is kept.
        let f = Facts {
            exporter_configured: true,
            exporter_listen: "0.0.0.0:9900".into(),
            ..facts(Family::Debian)
        };
        let plan = Plan::new(&f, false).unwrap();
        assert!(plan.start_exporter);
        assert_eq!(plan.exporter_listen, "0.0.0.0:9900");
    }

    #[test]
    fn reads_the_exporter_where_it_serves() {
        assert_eq!(scrape_target("127.0.0.1:9811"), "127.0.0.1:9811");
        assert_eq!(scrape_target("0.0.0.0:9900"), "127.0.0.1:9900");
        assert_eq!(scrape_target("[::]:9811"), "[::1]:9811");
        assert_eq!(scrape_target("192.168.1.5:9811"), "192.168.1.5:9811");
        assert_eq!(scrape_target("[::1]:9811"), "[::1]:9811");
        assert_eq!(scrape_target("nonsense"), "127.0.0.1:9811");
        let out = configure_prometheus(DEBIAN_DEFAULT, "192.168.1.5:9811")
            .unwrap()
            .unwrap();
        assert!(out.contains("- targets: [\"192.168.1.5:9811\"]"));
    }

    #[test]
    fn adds_a_repository_only_when_confirmed() {
        let f = facts(Family::Debian);
        assert_eq!(Plan::repository_needed(&f), Some(Repository::GrafanaLabs));
        let plan = Plan::new(&f, true).unwrap();
        assert_eq!(plan.repositories, vec![Repository::GrafanaLabs]);
        assert_eq!(plan.packages, vec!["prometheus", "grafana"]);
        assert!(plan.likely_missing.is_empty());
        let plan = Plan::new(&f, false).unwrap();
        assert!(plan.repositories.is_empty());
        let f = facts(Family::RedHat);
        assert_eq!(Plan::repository_needed(&f), Some(Repository::Epel));
        let with_epel = Facts { epel: true, ..f };
        assert_eq!(Plan::repository_needed(&with_epel), None);
        assert!(Plan::new(&with_epel, true).unwrap().repositories.is_empty());
        let installed = Facts {
            grafana_installed: true,
            ..facts(Family::Debian)
        };
        assert_eq!(Plan::repository_needed(&installed), None);
    }

    #[test]
    fn plans_the_container_tool() {
        let plan = Plan::containers(&facts(Family::Debian), false).unwrap();
        assert_eq!(plan.packages, vec!["podman", "uidmap", "podman-compose"]);
        assert!(plan.repositories.is_empty() && plan.likely_missing.is_empty());
        assert!(!plan.start_exporter && !plan.grafana_local_only);
        let red_hat = facts(Family::RedHat);
        assert_eq!(
            Plan::containers(&red_hat, false).unwrap().likely_missing,
            vec!["podman-compose"]
        );
        assert_eq!(
            Plan::container_repository_needed(&red_hat),
            Some(Repository::Epel)
        );
        let ready = Facts {
            podman_installed: true,
            podman_compose_installed: true,
            ..facts(Family::RedHat)
        };
        assert!(Plan::containers(&ready, true).unwrap().packages.is_empty());
        assert_eq!(Plan::container_repository_needed(&ready), None);
        use crate::ops::{OperationClass, Request};
        let request: Request = serde_json::from_str(r#"{"op":"container-tool-install"}"#).unwrap();
        assert_eq!(
            request,
            Request::ContainerToolInstall {
                add_repository: false
            }
        );
        assert_eq!(request.class(), OperationClass::Standard);
        assert_eq!(
            Request::ContainerToolInstall {
                add_repository: true
            }
            .class(),
            OperationClass::Sensitive
        );
    }

    #[test]
    fn adding_a_repository_is_sensitive_and_compatible() {
        use crate::ops::{OperationClass, Request};
        let plain: Request = serde_json::from_str(r#"{"op":"monitoring-install"}"#).unwrap();
        assert_eq!(
            plain,
            Request::MonitoringInstall {
                add_repository: false
            }
        );
        assert_eq!(
            serde_json::to_string(&plain).unwrap(),
            r#"{"op":"monitoring-install"}"#
        );
        assert_eq!(plain.class(), OperationClass::Standard);
        let with = Request::MonitoringInstall {
            add_repository: true,
        };
        assert_eq!(
            serde_json::to_string(&with).unwrap(),
            r#"{"op":"monitoring-install","add_repository":true}"#
        );
        assert_eq!(with.class(), OperationClass::Sensitive);
    }

    #[test]
    fn fingerprints_keys() {
        // A test key made with gpg, and its fingerprint as gpg shows it.
        let key = include_str!("../tests/data/test-key.asc");
        let fingerprint = include_str!("../tests/data/test-key.fpr").trim();
        assert_eq!(armored_key_fingerprint(key).as_deref(), Some(fingerprint));
        assert_eq!(armored_key_fingerprint("<html>"), None);
        assert_eq!(
            armored_key_fingerprint(
                "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nabc\n-----END PGP PUBLIC KEY BLOCK-----\n"
            ),
            None
        );
        // Two primary keys in one file: refused.
        let two = include_str!("../tests/data/two-keys.asc");
        assert_eq!(armored_key_fingerprint(two), None);
    }

    #[test]
    fn plans_red_hat() {
        let plan = Plan::new(&facts(Family::RedHat), false).unwrap();
        assert_eq!(plan.likely_missing, vec!["prometheus"]);
        let installed = Facts {
            prometheus_installed: true,
            grafana_installed: true,
            ..facts(Family::RedHat)
        };
        let plan = Plan::new(&installed, false).unwrap();
        assert!(plan.packages.is_empty() && !plan.grafana_local_only);
        assert!(Plan::new(&Facts::default(), true).is_none());
    }

    #[test]
    fn adds_the_job_to_the_debian_configuration() {
        let text = configure_prometheus(DEBIAN_DEFAULT, "127.0.0.1:9811")
            .unwrap()
            .unwrap();
        assert!(text.contains(
            "rule_files:\n  - /etc/prometheus/zfs-toolbox-alerts.yml\n  # - \"first.rules\""
        ));
        assert!(text.contains(
            "scrape_configs:\n  # Added by ZFS Toolbox: its exporter on this computer.\n  - job_name: zfs-toolbox\n    static_configs:\n      - targets: [\"127.0.0.1:9811\"]\n  # The job name"
        ));
        // Once is enough.
        assert_eq!(configure_prometheus(&text, "127.0.0.1:9811").unwrap(), None);
    }

    #[test]
    fn follows_the_indentation_and_adds_missing_keys() {
        let text = "global:\n    scrape_interval: 30s\nscrape_configs:\n- job_name: x\n  static_configs:\n  - targets: ['a:1']\n";
        let out = configure_prometheus(text, "127.0.0.1:9811")
            .unwrap()
            .unwrap();
        assert!(out.contains("scrape_configs:\n# Added by ZFS Toolbox: its exporter on this computer.\n- job_name: zfs-toolbox\n  static_configs:\n    - targets: [\"127.0.0.1:9811\"]\n- job_name: x"));
        assert!(
            out.ends_with("\nrule_files:\n  - /etc/prometheus/zfs-toolbox-alerts.yml\n")
                || out.contains("\nrule_files:\n  - /etc/prometheus/zfs-toolbox-alerts.yml\n")
        );
        let out = configure_prometheus("global:\n  scrape_interval: 15s", "127.0.0.1:9811")
            .unwrap()
            .unwrap();
        assert!(out.contains("\nscrape_configs:\n  # Added by ZFS Toolbox"));
        assert!(configure_prometheus("scrape_configs: []\n", "127.0.0.1:9811").is_err());
    }

    #[test]
    fn finds_the_grafana_repository() {
        assert!(mentions_grafana_repository(GRAFANA_SOURCE));
        assert!(mentions_grafana_repository(
            "deb [signed-by=/etc/apt/keyrings/grafana.asc] https://apt.grafana.com stable main\n"
        ));
        assert!(!mentions_grafana_repository(
            "# deb https://apt.grafana.com stable main\n"
        ));
        assert!(!mentions_grafana_repository(&format!(
            "{GRAFANA_SOURCE}Enabled: no\n"
        )));
        assert!(mentions_grafana_repository(&format!(
            "Types: deb\nURIs: http://deb.debian.org/debian\nEnabled: no\n\n{GRAFANA_SOURCE}"
        )));
        assert!(!mentions_grafana_repository(
            "Types: deb\nURIs: http://archive.ubuntu.com/ubuntu\nSuites: noble\n"
        ));
        let root = std::env::temp_dir().join(format!("zt-facts-{}", std::process::id()));
        std::fs::create_dir_all(root.join("etc/apt/sources.list.d")).unwrap();
        std::fs::write(
            root.join("etc/os-release"),
            "PRETTY_NAME=\"Ubuntu 24.04\"\nID=ubuntu\nID_LIKE=debian\n",
        )
        .unwrap();
        std::fs::write(
            root.join("etc/apt/sources.list.d/grafana.sources"),
            GRAFANA_SOURCE,
        )
        .unwrap();
        let facts = Facts::gather_in(&root);
        assert_eq!(facts.family, Some(Family::Debian));
        assert_eq!(facts.system, "Ubuntu 24.04");
        assert!(facts.grafana_repository && !facts.grafana_installed);
        let _ = std::fs::remove_dir_all(&root);
    }
}
