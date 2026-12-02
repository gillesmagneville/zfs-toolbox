// SPDX-License-Identifier: GPL-3.0-only
//! Metrics in the Prometheus text format, and the configuration of the
//! exporter that serves them.
//!
//! The metrics are rendered from the same [`Inventory`] as the views, so
//! they say what the interfaces show: pools and their health, devices and
//! their errors, scrubs, datasets and their snapshots, the ARC, and the
//! jobs of the agent. `zfs-toolbox-exporter` serves them over HTTP (or
//! writes them for the textfile collector of node_exporter), and
//! `zfs-toolbox-tui metrics` prints them for any server.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use crate::automation::{job_key, JobKind};
use crate::dataset::{DatasetKind, KeyStatus};
use crate::inventory::{Inventory, Section};
use crate::pool::Health;
use crate::runner::Runner;
use crate::status::{PoolStatus, ScanKind};
use crate::{Error, Result};

/// Configuration of the exporter, written by the helper.
pub const EXPORTER_FILE: &str = "/etc/zfs-toolbox/exporter.toml";
pub const EXPORTER_PATH: &str = "/usr/libexec/zfs-toolbox/zfs-toolbox-exporter";
pub const EXPORTER_SERVICE: &str = "zfs-toolbox-exporter.service";
/// Reachable from this computer only.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:9811";

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidConfig {
        reason: reason.into(),
    }
}

fn default_listen() -> String {
    DEFAULT_LISTEN.to_owned()
}

/// `/etc/zfs-toolbox/exporter.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExporterConfig {
    /// Address and port, e.g. `127.0.0.1:9811` or `[::]:9811`.
    #[serde(default = "default_listen")]
    pub listen: String,
}

impl Default for ExporterConfig {
    fn default() -> Self {
        Self {
            listen: default_listen(),
        }
    }
}

impl ExporterConfig {
    pub fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text).map_err(|e| invalid(e.to_string()))?;
        validate_listen(&config.listen)?;
        Ok(config)
    }

    pub fn to_toml(&self) -> String {
        format!(
            "# ZFS Toolbox metrics exporter, written by zfs-toolbox-helper.\n\
             # Address and port where the Prometheus metrics are served.\n\
             listen = \"{}\"\n",
            self.listen
        )
    }
}

/// An IP address and a port (no host name: the service must not depend on
/// the resolver to start).
pub fn validate_listen(listen: &str) -> Result<()> {
    match listen.parse::<SocketAddr>() {
        Ok(addr) if addr.port() != 0 => Ok(()),
        _ => Err(invalid(format!(
            "`{listen}` is not an address and port such as {DEFAULT_LISTEN}"
        ))),
    }
}

/// Whether the address is only reachable from the server itself.
pub fn is_loopback(listen: &str) -> bool {
    listen
        .parse::<SocketAddr>()
        .is_ok_and(|addr| addr.ip().is_loopback())
}

/// Whether the exporter is installed and running on a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExporterStatus {
    pub installed: bool,
    /// Started at boot.
    pub enabled: bool,
    pub active: bool,
    /// From the configuration file, or the default.
    pub listen: String,
}

/// Reads the state of the exporter, without administrator rights.
pub fn load_status(runner: &dyn Runner) -> Result<ExporterStatus> {
    let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let installed = runner
        .exec(&words(&["test", "-x", EXPORTER_PATH]), None)?
        .success();
    let systemctl = |verb: &str| {
        runner
            .exec(
                &words(&["systemctl", verb, "--quiet", EXPORTER_SERVICE]),
                None,
            )
            .is_ok_and(|o| o.success())
    };
    let config = match runner.exec(&words(&["cat", EXPORTER_FILE]), None)? {
        out if out.success() => ExporterConfig::parse(&out.stdout_text())?,
        _ => ExporterConfig::default(),
    };
    Ok(ExporterStatus {
        installed,
        enabled: systemctl("is-enabled"),
        active: systemctl("is-active"),
        listen: config.listen,
    })
}

/// Offset of the server's local time from UTC, in seconds: `zpool status`
/// prints the end of a scrub in local time.
pub fn utc_offset(runner: &dyn Runner) -> i64 {
    runner
        .exec(&["date".to_owned(), "+%z".to_owned()], None)
        .ok()
        .filter(|o| o.success())
        .and_then(|o| parse_offset(o.stdout_text().trim()))
        .unwrap_or(0)
}

/// `+0100` → 3600.
fn parse_offset(text: &str) -> Option<i64> {
    let (sign, digits) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: i64 = digits[..2].parse().ok()?;
    let minutes: i64 = digits[2..].parse().ok()?;
    Some(sign * (hours * 3600 + minutes * 60))
}

// ----- Reading the scan line ---------------------------------------------

/// Days since 1970-01-01 of a date of the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// When a finished scan ended, from `… on Sun Nov  9 00:25:24 2026`, as
/// seconds since the epoch of that local time read as UTC.
pub fn scan_end(text: &str) -> Option<i64> {
    let (_, date) = text.rsplit_once(" on ")?;
    let words: Vec<&str> = date.split_whitespace().collect();
    let [_, month, day, time, year] = words.as_slice() else {
        return None;
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS.iter().position(|m| m == month)? as u32 + 1;
    let day: u32 = day.parse().ok()?;
    let year: i64 = year.parse().ok()?;
    let mut parts = time.split(':').map(|p| p.parse::<i64>());
    let (h, m, s) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    if !(1..=31).contains(&day) || h > 23 || m > 59 || s > 60 {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + h * 3600 + m * 60 + s)
}

/// Errors found by a finished scan: `… with 3 errors on …`.
pub fn scan_errors(text: &str) -> Option<u64> {
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .windows(3)
        .find(|w| w[0] == "with" && w[2].starts_with("error"))
        .and_then(|w| w[1].parse().ok())
}

// ----- Rendering ------------------------------------------------------------

struct Family {
    help: &'static str,
    kind: &'static str,
    samples: Vec<String>,
}

/// Metrics grouped by family, in the order they were first given.
#[derive(Default)]
pub struct Registry {
    order: Vec<&'static str>,
    families: BTreeMap<&'static str, Family>,
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

impl Registry {
    fn add(
        &mut self,
        name: &'static str,
        kind: &'static str,
        help: &'static str,
        labels: &[(&str, &str)],
        value: f64,
    ) {
        let family = self.families.entry(name).or_insert_with(|| Family {
            help,
            kind,
            samples: Vec::new(),
        });
        if family.samples.is_empty() && !self.order.contains(&name) {
            self.order.push(name);
        }
        let mut line = name.to_owned();
        if !labels.is_empty() {
            let pairs: Vec<String> = labels
                .iter()
                .map(|(k, v)| format!("{k}=\"{}\"", escape(v)))
                .collect();
            let _ = write!(line, "{{{}}}", pairs.join(","));
        }
        let _ = write!(line, " {}", number(value));
        family.samples.push(line);
    }

    pub fn gauge(
        &mut self,
        name: &'static str,
        help: &'static str,
        labels: &[(&str, &str)],
        value: f64,
    ) {
        self.add(name, "gauge", help, labels, value);
    }

    pub fn counter(
        &mut self,
        name: &'static str,
        help: &'static str,
        labels: &[(&str, &str)],
        value: f64,
    ) {
        self.add(name, "counter", help, labels, value);
    }

    /// The text format, version 0.0.4.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for name in &self.order {
            let family = &self.families[name];
            let _ = writeln!(out, "# HELP {name} {}", family.help);
            let _ = writeln!(out, "# TYPE {name} {}", family.kind);
            for line in &family.samples {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }
}

fn flag(value: bool) -> f64 {
    if value {
        1.0
    } else {
        0.0
    }
}

const HEALTH_STATES: [&str; 7] = [
    "ONLINE",
    "DEGRADED",
    "FAULTED",
    "OFFLINE",
    "UNAVAIL",
    "REMOVED",
    "SUSPENDED",
];

fn health_name(health: &Health) -> &str {
    match health {
        Health::Online => "ONLINE",
        Health::Degraded => "DEGRADED",
        Health::Faulted => "FAULTED",
        Health::Offline => "OFFLINE",
        Health::Unavail => "UNAVAIL",
        Health::Removed => "REMOVED",
        Health::Suspended => "SUSPENDED",
        Health::Other(other) => other,
    }
}

fn scan_name(kind: ScanKind) -> &'static str {
    match kind {
        ScanKind::Never => "none",
        ScanKind::ScrubRunning => "scrub_running",
        ScanKind::ScrubPaused => "scrub_paused",
        ScanKind::ScrubFinished => "scrub_finished",
        ScanKind::ScrubCanceled => "scrub_canceled",
        ScanKind::ResilverRunning => "resilver_running",
        ScanKind::ResilverFinished => "resilver_finished",
        ScanKind::Other => "other",
    }
}

fn section_ok<T>(registry: &mut Registry, name: &str, section: &Section<T>) {
    registry.gauge(
        "zfs_toolbox_section_ok",
        "Whether this part of the state could be read (1) or not (0).",
        &[("section", name)],
        flag(section.is_ok()),
    );
}

fn pool_status(registry: &mut Registry, status: &PoolStatus, utc_offset: i64) {
    let pool = status.name.as_str();
    registry.gauge(
        "zfs_pool_data_errors",
        "Whether zpool status reports data errors (1) or not (0).",
        &[("pool", pool)],
        flag(status.has_data_errors()),
    );
    registry.gauge(
        "zfs_pool_device_errors",
        "Read, write and checksum errors of the devices of the pool, since they were last cleared.",
        &[("pool", pool)],
        status.device_errors() as f64,
    );
    for (index, device) in status.devices.iter().enumerate() {
        if !device.is_leaf(status.devices.get(index + 1)) {
            continue;
        }
        let name = device.name.as_str();
        let state = device.state.as_deref().unwrap_or("");
        registry.gauge(
            "zfs_device_online",
            "Whether the device works (ONLINE, or an available or used spare) (1) or not (0).",
            &[("pool", pool), ("device", name), ("state", state)],
            flag(matches!(state, "ONLINE" | "AVAIL" | "INUSE")),
        );
        for (kind, count) in [
            ("read", device.read_errors),
            ("write", device.write_errors),
            ("checksum", device.checksum_errors),
        ] {
            if let Some(count) = count {
                registry.gauge(
                    "zfs_device_errors",
                    "Errors of the device since they were last cleared.",
                    &[("pool", pool), ("device", name), ("type", kind)],
                    count as f64,
                );
            }
        }
    }
    let Some(scan) = &status.scan else {
        return;
    };
    registry.gauge(
        "zfs_pool_scan_running",
        "Whether a scrub or resilver is running (1) or not (0).",
        &[("pool", pool)],
        flag(scan.is_running()),
    );
    registry.gauge(
        "zfs_pool_scan_state",
        "State of the last or current scrub or resilver (1 for the current state).",
        &[("pool", pool), ("state", scan_name(scan.kind))],
        1.0,
    );
    if let Some(progress) = scan.progress {
        registry.gauge(
            "zfs_pool_scan_progress_ratio",
            "Completion of the running scrub or resilver, from 0 to 1.",
            &[("pool", pool)],
            f64::from(progress) / 100.0,
        );
    }
    if !scan.is_running() {
        if let Some(end) = scan_end(&scan.text) {
            registry.gauge(
                "zfs_pool_scan_end_timestamp_seconds",
                "When the last scrub or resilver ended, in seconds since the epoch.",
                &[("pool", pool), ("state", scan_name(scan.kind))],
                (end - utc_offset) as f64,
            );
        }
        if let Some(errors) = scan_errors(&scan.text) {
            registry.gauge(
                "zfs_pool_scan_errors",
                "Errors found by the last scrub or resilver.",
                &[("pool", pool)],
                errors as f64,
            );
        }
    }
}

/// Renders the metrics of a server. `utc_offset` is the offset of its
/// local time (see [`utc_offset`]).
pub fn render(inventory: &Inventory, utc_offset: i64) -> String {
    let mut registry = Registry::default();
    collect(&mut registry, inventory, utc_offset);
    registry.render()
}

/// Adds the metrics of a server to `registry`.
pub fn collect(registry: &mut Registry, inventory: &Inventory, utc_offset: i64) {
    if let Some(version) = &inventory.version {
        registry.gauge(
            "zfs_toolbox_zfs_info",
            "Versions of the OpenZFS tools and kernel module.",
            &[
                ("userland", &version.userland),
                ("kernel", version.kernel.as_deref().unwrap_or("")),
            ],
            1.0,
        );
    }
    section_ok(registry, "pools", &inventory.pools);
    section_ok(registry, "status", &inventory.statuses);
    section_ok(registry, "datasets", &inventory.datasets);
    section_ok(registry, "snapshots", &inventory.snapshots);
    section_ok(registry, "arc", &inventory.arc);
    section_ok(registry, "automation", &inventory.automation);

    for pool in inventory.pools.iter().flatten() {
        let labels = [("pool", pool.name.as_str())];
        registry.gauge(
            "zfs_pool_size_bytes",
            "Size of the pool.",
            &labels,
            pool.size as f64,
        );
        registry.gauge(
            "zfs_pool_allocated_bytes",
            "Space allocated in the pool.",
            &labels,
            pool.allocated as f64,
        );
        registry.gauge(
            "zfs_pool_free_bytes",
            "Free space in the pool.",
            &labels,
            pool.free as f64,
        );
        registry.gauge(
            "zfs_pool_capacity_ratio",
            "Share of the pool in use, from 0 to 1.",
            &labels,
            f64::from(pool.capacity) / 100.0,
        );
        if let Some(fragmentation) = pool.fragmentation {
            registry.gauge(
                "zfs_pool_fragmentation_ratio",
                "Fragmentation of the free space, from 0 to 1.",
                &labels,
                f64::from(fragmentation) / 100.0,
            );
        }
        let current = health_name(&pool.health);
        for state in HEALTH_STATES {
            registry.gauge(
                "zfs_pool_health",
                "Health of the pool (1 for the current state).",
                &[("pool", &pool.name), ("state", state)],
                flag(state == current),
            );
        }
        if !HEALTH_STATES.contains(&current) {
            registry.gauge(
                "zfs_pool_health",
                "Health of the pool (1 for the current state).",
                &[("pool", &pool.name), ("state", current)],
                1.0,
            );
        }
    }
    for status in inventory.statuses.iter().flatten() {
        pool_status(registry, status, utc_offset);
    }

    if let Ok(datasets) = &inventory.datasets {
        for usage in crate::space::usages(datasets) {
            if usage.is_pool() {
                registry.gauge(
                    "zfs_pool_available_bytes",
                    "Space the datasets of the pool can still write (AVAIL of its root dataset): unlike zfs_pool_free_bytes, reservations and the space ZFS keeps back are excluded.",
                    &[("pool", usage.pool.as_str())],
                    usage.available as f64,
                );
            }
            registry.gauge(
                "zfs_space_used_ratio",
                "Share of the usable space in use, from 0 to 1: of each pool as its datasets see it (reservations counted as used), and of each dataset limited by its own quota or refquota.",
                &[
                    ("dataset", usage.dataset.as_str()),
                    ("pool", usage.pool.as_str()),
                    ("limit", usage.limit.name()),
                ],
                usage.ratio(),
            );
        }
    }

    for dataset in inventory.datasets.iter().flatten() {
        let kind = match dataset.kind {
            DatasetKind::Filesystem => "filesystem",
            DatasetKind::Volume => "volume",
        };
        let labels = [
            ("dataset", dataset.name.as_str()),
            ("pool", dataset.pool()),
            ("type", kind),
        ];
        registry.gauge(
            "zfs_dataset_used_bytes",
            "Space used by the dataset and everything below it.",
            &labels,
            dataset.used as f64,
        );
        registry.gauge(
            "zfs_dataset_available_bytes",
            "Space available to the dataset.",
            &labels,
            dataset.available as f64,
        );
        registry.gauge(
            "zfs_dataset_referenced_bytes",
            "Data referenced by the dataset.",
            &labels,
            dataset.referenced as f64,
        );
        if dataset.kind == DatasetKind::Filesystem {
            registry.gauge(
                "zfs_dataset_mounted",
                "Whether the file system is mounted (1) or not (0).",
                &[("dataset", &dataset.name)],
                flag(dataset.mounted),
            );
        }
        if dataset.key_status != KeyStatus::None {
            registry.gauge(
                "zfs_dataset_key_available",
                "Whether the encryption key of the dataset is loaded (1) or not (0).",
                &[("dataset", &dataset.name)],
                flag(dataset.key_status == KeyStatus::Available),
            );
        }
    }

    if let Ok(snapshots) = &inventory.snapshots {
        // Count and newest snapshot of every dataset, including those
        // without any.
        let mut per_dataset: BTreeMap<&str, (u64, Option<i64>)> = inventory
            .datasets
            .iter()
            .flatten()
            .map(|d| (d.name.as_str(), (0, None)))
            .collect();
        for snapshot in snapshots {
            let entry = per_dataset.entry(snapshot.dataset()).or_insert((0, None));
            entry.0 += 1;
            entry.1 = entry.1.max(Some(snapshot.creation));
        }
        for (dataset, (count, newest)) in &per_dataset {
            registry.gauge(
                "zfs_dataset_snapshots",
                "Number of snapshots of the dataset.",
                &[("dataset", dataset)],
                *count as f64,
            );
            if let Some(newest) = newest {
                registry.gauge(
                    "zfs_dataset_newest_snapshot_timestamp_seconds",
                    "When the newest snapshot of the dataset was taken, in seconds since the epoch.",
                    &[("dataset", dataset)],
                    *newest as f64,
                );
            }
        }
    }

    if let Ok(arc) = &inventory.arc {
        let gauges = [
            ("zfs_arc_size_bytes", "Current size of the ARC.", arc.size),
            (
                "zfs_arc_target_bytes",
                "Size the ARC is aiming for.",
                arc.target,
            ),
            ("zfs_arc_min_bytes", "Minimum size of the ARC.", arc.min),
            ("zfs_arc_max_bytes", "Maximum size of the ARC.", arc.max),
            (
                "zfs_l2arc_size_bytes",
                "Size of the data in the L2ARC (cache devices).",
                arc.l2_size,
            ),
        ];
        for (name, help, value) in gauges {
            registry.gauge(name, help, &[], value as f64);
        }
        let counters = [
            ("zfs_arc_hits_total", "Reads served by the ARC.", arc.hits),
            (
                "zfs_arc_misses_total",
                "Reads the ARC could not serve.",
                arc.misses,
            ),
            (
                "zfs_l2arc_hits_total",
                "Reads served by the L2ARC.",
                arc.l2_hits,
            ),
            (
                "zfs_l2arc_misses_total",
                "Reads the L2ARC could not serve.",
                arc.l2_misses,
            ),
        ];
        for (name, help, value) in counters {
            registry.counter(name, help, &[], value as f64);
        }
    }

    if let Ok(overview) = &inventory.automation {
        registry.gauge(
            "zfs_toolbox_agent_installed",
            "Whether the ZFS Toolbox agent is installed (1) or not (0).",
            &[],
            flag(overview.installed),
        );
        registry.gauge(
            "zfs_toolbox_agent_timer_active",
            "Whether the timer of the agent is active (1) or not (0).",
            &[],
            flag(overview.timer_active),
        );
        if let Some(last) = overview.state.last_run {
            registry.gauge(
                "zfs_toolbox_agent_last_run_timestamp_seconds",
                "When the agent last ran, in seconds since the epoch.",
                &[],
                last as f64,
            );
        }
        let config = &overview.config;
        let jobs = config
            .snapshots
            .iter()
            .map(|p| (JobKind::Snapshot, p.dataset.as_str(), p.enabled, p.interval))
            .chain(
                config
                    .replications
                    .iter()
                    .map(|r| (JobKind::Replication, r.name.as_str(), r.enabled, r.interval)),
            );
        for (kind, id, enabled, interval) in jobs {
            let kind_name = match kind {
                JobKind::Snapshot => "snapshot",
                JobKind::Replication => "replication",
            };
            let labels = [("kind", kind_name), ("name", id)];
            registry.gauge(
                "zfs_toolbox_job_enabled",
                "Whether the job is enabled (1) or paused (0).",
                &labels,
                flag(enabled),
            );
            registry.gauge(
                "zfs_toolbox_job_interval_seconds",
                "How often the job runs.",
                &labels,
                f64::from(interval) * 60.0,
            );
            let Some(state) = overview.state.jobs.get(&job_key(kind, id)) else {
                continue;
            };
            registry.gauge(
                "zfs_toolbox_job_ok",
                "Whether the last run of the job worked (1) or failed (0).",
                &labels,
                flag(state.ok),
            );
            registry.gauge(
                "zfs_toolbox_job_last_run_timestamp_seconds",
                "When the job last ran, in seconds since the epoch.",
                &labels,
                state.last_run as f64,
            );
            if let Some(success) = state.last_success.or(state.ok.then_some(state.last_run)) {
                registry.gauge(
                    "zfs_toolbox_job_last_success_timestamp_seconds",
                    "When the job last worked, in seconds since the epoch.",
                    &labels,
                    success as f64,
                );
            }
        }
        registry.gauge(
            "zfs_toolbox_alerts_active",
            "Problems found by the agent's health checks, still present.",
            &[],
            overview.state.alerts.len() as f64,
        );
        for active in overview.state.alerts.values() {
            let problem = &active.problem;
            registry.gauge(
                "zfs_toolbox_alert_since_timestamp_seconds",
                "Since when a problem found by the agent is present, by pool (or dataset) and check.",
                &[
                    ("pool", problem.pool()),
                    ("dataset", problem.subject()),
                    ("check", problem.check()),
                ],
                active.since as f64,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{AgentState, Automation, JobState, Keep, Overview, SnapshotPolicy};
    use crate::dataset::Dataset;
    use crate::pool::Pool;
    use crate::snapshot::Snapshot;
    use crate::status::{Device, DeviceClass, Scan};
    use crate::tunables::ArcSummary;

    fn device(name: &str, depth: usize, state: &str, errors: u64) -> Device {
        Device {
            name: name.into(),
            depth,
            class: DeviceClass::Data,
            is_heading: false,
            state: Some(state.into()),
            read_errors: Some(0),
            write_errors: Some(0),
            checksum_errors: Some(errors),
            note: None,
        }
    }

    fn inventory() -> Inventory {
        let dataset = |name: &str, kind, key_status| Dataset {
            name: name.into(),
            kind,
            used: 1024,
            available: 2048,
            referenced: 512,
            mountpoint: None,
            mounted: true,
            encryption: None,
            key_status,
            encryption_root: None,
            key_format: None,
            key_location: None,
            origin: None,
            quota: None,
            refquota: None,
            resume_token: None,
        };
        let mut jobs = BTreeMap::new();
        jobs.insert(
            "snapshot:tank/home".to_owned(),
            JobState {
                last_run: 1_000,
                ok: false,
                message: "failed".into(),
                last_success: Some(400),
            },
        );
        Inventory {
            location: "local".into(),
            version: None,
            pools: Ok(vec![Pool {
                name: "tank".into(),
                size: 1000,
                allocated: 250,
                free: 750,
                fragmentation: Some(12),
                capacity: 25,
                health: Health::Degraded,
            }]),
            statuses: Ok(vec![PoolStatus {
                name: "tank".into(),
                state: Health::Degraded,
                status: None,
                action: None,
                see: None,
                scan: Some(Scan::parse(
                    "scrub repaired 0B in 00:01:23 with 2 errors on Sun Nov  9 00:25:24 2026",
                )),
                devices: vec![
                    Device {
                        is_heading: false,
                        ..device("tank", 0, "DEGRADED", 0)
                    },
                    device("mirror-0", 1, "DEGRADED", 0),
                    device("sda", 2, "ONLINE", 3),
                    device("sdb", 2, "FAULTED", 0),
                ],
                errors: Some("No known data errors".into()),
            }]),
            datasets: Ok(vec![
                dataset("tank", DatasetKind::Filesystem, KeyStatus::None),
                dataset("tank/home", DatasetKind::Filesystem, KeyStatus::Unavailable),
                dataset("tank/vm", DatasetKind::Volume, KeyStatus::None),
            ]),
            snapshots: Ok(vec![
                Snapshot {
                    name: "tank/home@a".into(),
                    used: 0,
                    referenced: 0,
                    creation: 100,
                    holds: 0,
                },
                Snapshot {
                    name: "tank/home@b".into(),
                    used: 0,
                    referenced: 0,
                    creation: 200,
                    holds: 0,
                },
            ]),
            holds: Ok(Vec::new()),
            tunables: Ok(Vec::new()),
            arc: Err("not loaded".into()),
            automation: Ok(Overview {
                config: Automation {
                    snapshots: vec![SnapshotPolicy {
                        dataset: "tank/home".into(),
                        recursive: false,
                        interval: 60,
                        keep: Keep::default(),
                        enabled: true,
                    }],
                    ..Automation::default()
                },
                state: AgentState {
                    last_run: Some(1_000),
                    jobs,
                    ..AgentState::default()
                },
                installed: true,
                timer_active: true,
                webhook: false,
            }),
            exporter: Err(String::new()),
        }
    }

    #[test]
    fn renders_the_text_format() {
        let text = render(&inventory(), 3600);
        let has = |line: &str| text.lines().any(|l| l == line);
        assert!(has("# TYPE zfs_pool_size_bytes gauge"));
        assert!(has("zfs_pool_size_bytes{pool=\"tank\"} 1000"));
        assert!(has("zfs_pool_capacity_ratio{pool=\"tank\"} 0.25"));
        assert!(has("zfs_pool_available_bytes{pool=\"tank\"} 2048"));
        assert!(text
            .contains("zfs_space_used_ratio{dataset=\"tank\",pool=\"tank\",limit=\"pool\"} 0.333"));
        assert!(has("zfs_pool_fragmentation_ratio{pool=\"tank\"} 0.12"));
        assert!(has("zfs_pool_health{pool=\"tank\",state=\"DEGRADED\"} 1"));
        assert!(has("zfs_pool_health{pool=\"tank\",state=\"ONLINE\"} 0"));
        // Only the disks count, not the mirror or the pool line.
        assert!(has("zfs_pool_device_errors{pool=\"tank\"} 3"));
        assert!(has(
            "zfs_device_errors{pool=\"tank\",device=\"sda\",type=\"checksum\"} 3"
        ));
        assert!(has(
            "zfs_device_online{pool=\"tank\",device=\"sdb\",state=\"FAULTED\"} 0"
        ));
        assert!(!text.contains("device=\"mirror-0\""));
        assert!(has("zfs_pool_scan_errors{pool=\"tank\"} 2"));
        // 2026-11-09 00:25:24 at UTC+1.
        assert!(has(
            "zfs_pool_scan_end_timestamp_seconds{pool=\"tank\",state=\"scrub_finished\"} 1794180324"
        ));
        assert!(has("zfs_dataset_snapshots{dataset=\"tank/home\"} 2"));
        assert!(has("zfs_dataset_snapshots{dataset=\"tank\"} 0"));
        assert!(has(
            "zfs_dataset_newest_snapshot_timestamp_seconds{dataset=\"tank/home\"} 200"
        ));
        assert!(has("zfs_dataset_key_available{dataset=\"tank/home\"} 0"));
        assert!(!text.contains("zfs_dataset_mounted{dataset=\"tank/vm\"}"));
        assert!(has("zfs_toolbox_section_ok{section=\"arc\"} 0"));
        assert!(!text.contains("zfs_arc_size_bytes"));
        assert!(has(
            "zfs_toolbox_job_ok{kind=\"snapshot\",name=\"tank/home\"} 0"
        ));
        assert!(has(
            "zfs_toolbox_job_last_success_timestamp_seconds{kind=\"snapshot\",name=\"tank/home\"} 400"
        ));
        assert!(has(
            "zfs_toolbox_job_interval_seconds{kind=\"snapshot\",name=\"tank/home\"} 3600"
        ));
    }

    #[test]
    fn groups_each_family_once() {
        let text = render(&inventory(), 0);
        let types: Vec<&str> = text.lines().filter(|l| l.starts_with("# TYPE")).collect();
        let mut unique = types.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(types.len(), unique.len());
        // Every sample follows the header of its family.
        let mut current = "";
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("# TYPE ") {
                current = rest.split(' ').next().unwrap();
            } else if !line.starts_with('#') {
                let name = line.split(['{', ' ']).next().unwrap();
                assert_eq!(name, current, "{line}");
            }
        }
    }

    #[test]
    fn renders_arc_counters() {
        let mut inventory = inventory();
        inventory.arc = Ok(ArcSummary {
            size: 10,
            target: 20,
            min: 1,
            max: 30,
            hits: 99,
            misses: 1,
            l2_size: 0,
            l2_hits: 0,
            l2_misses: 0,
        });
        let text = render(&inventory, 0);
        assert!(text.contains("# TYPE zfs_arc_hits_total counter\nzfs_arc_hits_total 99\n"));
        assert!(text.contains("zfs_arc_size_bytes 10\n"));
    }

    #[test]
    fn example_alerts_use_existing_metrics() {
        let text = include_str!("../../../data/examples/prometheus-alerts.yml");
        let rules: serde_norway::Value = serde_norway::from_str(text).unwrap();
        let mut inventory = inventory();
        inventory.arc = Ok(ArcSummary::default());
        let rendered = render(&inventory, 0);
        let groups = rules["groups"].as_sequence().unwrap();
        let mut checked = 0;
        for rule in groups[0]["rules"].as_sequence().unwrap() {
            let expr = rule["expr"].as_str().unwrap();
            for word in expr.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                // `zfs_toolbox_up` is added by the exporter itself.
                if word.starts_with("zfs_") && word != "zfs_toolbox_up" {
                    assert!(
                        rendered.contains(&format!("# TYPE {word} ")),
                        "{word} is not a metric"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 8);
    }

    #[test]
    fn grafana_dashboard_uses_existing_metrics() {
        fn exprs(value: &serde_json::Value, out: &mut Vec<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, v) in map {
                        match (key.as_str(), v) {
                            ("expr", serde_json::Value::String(e)) => out.push(e.clone()),
                            _ => exprs(v, out),
                        }
                    }
                }
                serde_json::Value::Array(list) => list.iter().for_each(|v| exprs(v, out)),
                _ => {}
            }
        }
        let text = include_str!("../../../data/grafana/zfs-toolbox-dashboard.json");
        let dashboard: serde_json::Value = serde_json::from_str(text).unwrap();
        let mut list = Vec::new();
        exprs(&dashboard, &mut list);
        let mut inventory = inventory();
        inventory.arc = Ok(ArcSummary::default());
        let rendered = render(&inventory, 0);
        let mut checked = 0;
        for expr in &list {
            for word in expr.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                // Some families only appear with a running scrub or an
                // active alert: those are looked up in this file.
                let source = include_str!("metrics.rs");
                if word.starts_with("zfs_") && word != "zfs_toolbox_up" {
                    assert!(
                        rendered.contains(&format!("# TYPE {word} "))
                            || source.contains(&format!("\"{word}\",")),
                        "{word} is not a metric"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 25, "{checked}");
    }

    #[test]
    fn escapes_labels() {
        assert_eq!(escape("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(3.0), "3");
    }

    #[test]
    fn reads_scan_lines() {
        assert_eq!(
            scan_end("scrub canceled on Mon Nov 24 10:00:00 2026"),
            Some(1_795_514_400)
        );
        assert_eq!(scan_end("scrub in progress since Mon Nov 24 2026"), None);
        assert_eq!(
            scan_errors("resilvered 1.2G in 00:10:00 with 0 errors on Thu Nov 27 21:12:11 2026"),
            Some(0)
        );
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 11, 30), 1_795_996_800 / 86_400);
        assert_eq!(parse_offset("+0130"), Some(5400));
        assert_eq!(parse_offset("-0500"), Some(-18000));
        assert_eq!(parse_offset("UTC"), None);
    }

    #[test]
    fn validates_the_exporter_configuration() {
        assert!(validate_listen("127.0.0.1:9811").is_ok());
        assert!(validate_listen("[::]:9811").is_ok());
        assert!(validate_listen("0.0.0.0:0").is_err());
        assert!(validate_listen("localhost:9811").is_err());
        assert!(validate_listen("9811").is_err());
        assert!(is_loopback("127.0.0.1:9811"));
        assert!(is_loopback("[::1]:9811"));
        assert!(!is_loopback("0.0.0.0:9811"));
        let config = ExporterConfig {
            listen: "[::]:9100".into(),
        };
        assert_eq!(ExporterConfig::parse(&config.to_toml()).unwrap(), config);
        assert_eq!(
            ExporterConfig::parse("").unwrap(),
            ExporterConfig::default()
        );
        assert!(ExporterConfig::parse("listen = \"x\"").is_err());
        assert!(ExporterConfig::parse("port = 1").is_err());
    }
}
