// SPDX-License-Identifier: GPL-3.0-only
//! The colour of a state: green when it is fine, orange when it is close
//! to a limit or can become a problem, red when the pool, its data or the
//! dataset are in real danger.
//!
//! One set of rules for every interface: the GTK application shows them
//! with the success/warning/error colours of the theme and an icon, the
//! terminal interface with ANSI colours and a symbol, so that the state
//! never depends on the colour alone. The limits are those of the health
//! alerts of the agent ([`Alerts`]), so that what is orange or red here
//! is what the agent reports.
//!
//! Everything here is pure, except [`now`].

use zfs_core::alerts::Alerts;
use zfs_core::dataset::KeyStatus;
use zfs_core::inventory::Inventory;
use zfs_core::metrics::{scan_end, scan_errors};
use zfs_core::pool::{Health, Pool};
use zfs_core::propinfo::Scope;
use zfs_core::space::{self, PoolSpace};
use zfs_core::status::{Device, PoolStatus, Scan, ScanKind};

/// The state of something, from the least to the most serious.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Tone {
    /// Nothing to judge (a size, a name...).
    #[default]
    Neutral,
    /// Correct.
    Good,
    /// Close to a limit, or potentially dangerous.
    Warning,
    /// A real danger for the pool, its data or the dataset.
    Danger,
}

impl Tone {
    /// The more serious of the two.
    pub fn worst(self, other: Tone) -> Tone {
        self.max(other)
    }

    /// Green when `ok`, red otherwise.
    pub fn of(ok: bool) -> Tone {
        if ok {
            Tone::Good
        } else {
            Tone::Danger
        }
    }

    /// Green when `ok`, orange otherwise.
    pub fn good_or_warning(ok: bool) -> Tone {
        if ok {
            Tone::Good
        } else {
            Tone::Warning
        }
    }

    /// The symbol shown next to the value in a terminal (and read by
    /// screen readers), so that the state does not rest on colour alone.
    pub fn symbol(self) -> &'static str {
        match self {
            Tone::Neutral => "",
            Tone::Good => "✔",
            Tone::Warning => "▲",
            Tone::Danger => "✖",
        }
    }

    /// The symbolic icon of the GTK application.
    pub fn icon(self) -> Option<&'static str> {
        match self {
            Tone::Neutral => None,
            Tone::Good => Some("emblem-ok-symbolic"),
            Tone::Warning => Some("dialog-warning-symbolic"),
            Tone::Danger => Some("dialog-error-symbolic"),
        }
    }

    /// The CSS class of the libadwaita colour.
    pub fn css_class(self) -> Option<&'static str> {
        match self {
            Tone::Neutral => None,
            Tone::Good => Some("success"),
            Tone::Warning => Some("warning"),
            Tone::Danger => Some("error"),
        }
    }
}

/// The current time, in seconds since the epoch.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The alert limits configured on the server, or the defaults when its
/// automation could not be read.
pub fn limits(inventory: &Inventory) -> Alerts {
    inventory
        .automation
        .as_ref()
        .map(|o| o.config.alerts)
        .unwrap_or_default()
}

/// A pool or a device by its state. DEGRADED still serves every block but
/// one more failure can lose data: orange. A pool that is not serving its
/// data (FAULTED, UNAVAIL, SUSPENDED...) is red.
pub fn health(health: &Health) -> Tone {
    match health {
        Health::Online => Tone::Good,
        Health::Degraded => Tone::Warning,
        Health::Faulted | Health::Unavail | Health::Removed | Health::Suspended => Tone::Danger,
        // A device taken offline on purpose, or a spare.
        Health::Offline => Tone::Warning,
        Health::Other(raw) => match raw.as_str() {
            "AVAIL" | "INUSE" => Tone::Good,
            "" => Tone::Neutral,
            _ => Tone::Warning,
        },
    }
}

/// A pool by its state alone, as `zpool list` gives it. An OFFLINE pool
/// (exported...) is not a device taken offline: its data is unreachable.
pub fn pool_health(state: &Health) -> Tone {
    match state {
        Health::Offline => Tone::Danger,
        other => health(other),
    }
}

/// A device: its state, then its error counters (orange: ZFS repaired
/// them from the redundancy, but the disk may be failing).
pub fn device(device: &Device) -> Tone {
    let state = device.health().map_or(Tone::Neutral, |h| health(&h));
    let errors = if device.error_count() > 0 {
        Tone::Warning
    } else if device.read_errors.is_some() {
        Tone::Good
    } else {
        Tone::Neutral
    };
    state.worst(errors)
}

/// The sum of the error counters of the disks of a pool.
pub fn device_errors(count: u64) -> Tone {
    Tone::good_or_warning(count == 0)
}

/// The `errors:` line of `zpool status`: files are damaged.
pub fn data_errors(status: &PoolStatus) -> Tone {
    match status.errors {
        None => Tone::Neutral,
        Some(_) => Tone::of(!status.has_data_errors()),
    }
}

/// Everything `zpool status` says about a pool: state, disk errors and
/// data errors.
pub fn pool_status(status: &PoolStatus) -> Tone {
    pool_health(&status.state)
        .worst(device_errors(status.device_errors()))
        .worst(data_errors(status))
}

/// A share of the space usable by the datasets, against the limits of
/// the alerts (80 % and 90 % by default). A limit set to 0 is off.
pub fn space_percent(percent: u8, limits: &Alerts) -> Tone {
    if limits.space_critical > 0 && percent >= limits.space_critical {
        Tone::Danger
    } else if limits.space_warning > 0 && percent >= limits.space_warning {
        Tone::Warning
    } else {
        Tone::Good
    }
}

pub fn pool_space(space: &PoolSpace, limits: &Alerts) -> Tone {
    space_percent(space.percent(), limits)
}

/// The raw fill of a pool (`zpool list` CAP): orange from the capacity
/// alert (80 % by default: ZFS slows down), red from 90 % or the
/// critical space limit when higher (writes may soon fail).
pub fn capacity(percent: u8, limits: &Alerts) -> Tone {
    let critical = limits.space_critical.max(90).max(limits.capacity);
    if percent >= critical {
        Tone::Danger
    } else if limits.capacity > 0 && percent >= limits.capacity {
        Tone::Warning
    } else {
        Tone::Good
    }
}

/// Free-space fragmentation: slower writes, never a danger for the data.
pub fn fragmentation(percent: Option<u8>) -> Tone {
    match percent {
        None => Tone::Neutral,
        Some(p) => Tone::good_or_warning(p < 50),
    }
}

/// The last scrub or resilver. Red when it found errors it could not
/// repair... or any error; orange when never run, canceled, older than
/// the scrub limit, or while a resilver rebuilds a disk. `now` is in
/// seconds since the epoch; the date of the scan is read as UTC (a few
/// hours do not matter against a limit in days).
pub fn scan(scan: Option<&Scan>, limits: &Alerts, now: i64) -> Tone {
    let Some(scan) = scan else {
        return Tone::Neutral;
    };
    if scan_errors(&scan.text).is_some_and(|n| n > 0) {
        return Tone::Danger;
    }
    match scan.kind {
        ScanKind::Never | ScanKind::ScrubCanceled => Tone::Warning,
        ScanKind::ResilverRunning => Tone::Warning,
        ScanKind::ScrubRunning | ScanKind::ScrubPaused | ScanKind::Other => Tone::Neutral,
        ScanKind::ScrubFinished | ScanKind::ResilverFinished => {
            let limit = i64::from(limits.scrub_days) * 86_400;
            match scan_end(&scan.text) {
                Some(end) if limits.scrub_days > 0 && now - end > limit => Tone::Warning,
                _ => Tone::Good,
            }
        }
    }
}

/// The state of a pool with what `zpool status` adds (disk and data
/// errors): the colour of its state badge.
pub fn pool_state(pool: &Pool, inventory: &Inventory) -> Tone {
    let tone = pool_health(&pool.health);
    match inventory.status_of(&pool.name) {
        Some(status) => tone.worst(pool_status(status)),
        None => tone,
    }
}

/// Everything known about a pool: its state, its disks, its data, its
/// space and its last scrub. This is the colour of the pool in lists.
pub fn pool(pool: &Pool, inventory: &Inventory, now: i64) -> Tone {
    let limits = limits(inventory);
    let mut tone = pool_health(&pool.health).worst(capacity(pool.capacity, &limits));
    if let Some(status) = inventory.status_of(&pool.name) {
        tone = tone
            .worst(pool_status(status))
            .worst(scan(status.scan.as_ref(), &limits, now));
    }
    if let Some(space) = inventory
        .datasets
        .as_ref()
        .ok()
        .and_then(|d| space::pool_space(pool, d))
    {
        tone = tone.worst(pool_space(&space, &limits));
    }
    tone
}

/// The space of a dataset limited by its own quota (orange or red), or
/// neutral when the pool is what limits it (shown on the pool).
pub fn dataset_space(dataset: &str, inventory: &Inventory) -> Tone {
    let Ok(datasets) = &inventory.datasets else {
        return Tone::Neutral;
    };
    let limits = limits(inventory);
    space::usages(datasets)
        .into_iter()
        .find(|u| u.dataset == dataset && !u.is_pool())
        .map_or(Tone::Neutral, |u| space_percent(u.percent(), &limits))
}

/// An encrypted dataset whose key is not loaded: its data is unreachable
/// until it is.
pub fn key_status(status: KeyStatus) -> Tone {
    match status {
        KeyStatus::None => Tone::Neutral,
        KeyStatus::Available => Tone::Good,
        KeyStatus::Unavailable => Tone::Warning,
    }
}

/// The worst state of all the pools of a server.
pub fn server(inventory: &Inventory, now: i64) -> Tone {
    match &inventory.pools {
        Err(_) => Tone::Danger,
        Ok(pools) => pools
            .iter()
            .map(|p| pool(p, inventory, now))
            .fold(Tone::Neutral, Tone::worst),
    }
}

/// The current value of a property, when it is risky in itself: what
/// stays true as long as the value is set (not what changing it does,
/// which [`zfs_core::propinfo::risks`] tells). `value` is the exact
/// value (`get -p`).
pub fn property(scope: Scope, name: &str, value: &str, limits: &Alerts) -> Tone {
    let lower = value.to_ascii_lowercase();
    let off = matches!(lower.as_str(), "off" | "none" | "disabled" | "-" | "");
    match (scope, name) {
        (Scope::Pool, "health") => pool_health(&Health::parse(value)),
        (Scope::Pool, "capacity") => value
            .trim_end_matches('%')
            .parse()
            .map_or(Tone::Neutral, |p| capacity(p, limits)),
        (Scope::Pool, "fragmentation") => fragmentation(value.trim_end_matches('%').parse().ok()),
        // The system stops on a pool failure.
        (Scope::Pool, "failmode") if lower == "panic" => Tone::Warning,
        (Scope::Pool, "readonly") if lower == "on" => Tone::Warning,
        // The last seconds of writes are lost in a crash.
        (Scope::Dataset, "sync") if lower == "disabled" => Tone::Danger,
        // Corruption is no longer detected.
        (Scope::Dataset, "checksum") if off || lower == "noparity" => Tone::Danger,
        (Scope::Dataset, "redundant_metadata") => match lower.as_str() {
            "none" => Tone::Danger,
            "some" => Tone::Warning,
            _ => Tone::Neutral,
        },
        // Much more memory, slower writes.
        (Scope::Dataset, "dedup") if !off => Tone::Warning,
        (Scope::Dataset, "readonly") if lower == "on" => Tone::Warning,
        (Scope::Dataset, "keystatus") if lower == "unavailable" => Tone::Warning,
        (Scope::Dataset, "primarycache") if off => Tone::Warning,
        // Shared on the network.
        (Scope::Dataset, "sharenfs" | "sharesmb") if !off => Tone::Warning,
        _ => Tone::Neutral,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_of(text: &str) -> Scan {
        Scan::parse(text)
    }

    #[test]
    fn worst_wins() {
        assert_eq!(Tone::Good.worst(Tone::Warning), Tone::Warning);
        assert_eq!(Tone::Danger.worst(Tone::Good), Tone::Danger);
        assert_eq!(Tone::Neutral.worst(Tone::Good), Tone::Good);
    }

    #[test]
    fn health_colours() {
        assert_eq!(pool_health(&Health::Online), Tone::Good);
        assert_eq!(pool_health(&Health::Degraded), Tone::Warning);
        assert_eq!(pool_health(&Health::Faulted), Tone::Danger);
        assert_eq!(pool_health(&Health::Suspended), Tone::Danger);
        assert_eq!(pool_health(&Health::Offline), Tone::Danger);
        assert_eq!(health(&Health::Offline), Tone::Warning);
        assert_eq!(health(&Health::parse("AVAIL")), Tone::Good);
    }

    #[test]
    fn space_follows_the_alert_limits() {
        let limits = Alerts::default();
        assert_eq!(space_percent(79, &limits), Tone::Good);
        assert_eq!(space_percent(80, &limits), Tone::Warning);
        assert_eq!(space_percent(90, &limits), Tone::Danger);
        let off = Alerts {
            space_warning: 0,
            space_critical: 0,
            ..limits
        };
        assert_eq!(space_percent(99, &off), Tone::Good);
        assert_eq!(capacity(50, &limits), Tone::Good);
        assert_eq!(capacity(85, &limits), Tone::Warning);
        assert_eq!(capacity(95, &limits), Tone::Danger);
        assert_eq!(fragmentation(Some(60)), Tone::Warning);
        assert_eq!(fragmentation(None), Tone::Neutral);
    }

    #[test]
    fn scrub_colours() {
        let limits = Alerts::default();
        let now = scan_end("x on Mon Dec  1 00:00:00 2026").unwrap();
        let recent =
            scan_of("scrub repaired 0B in 00:01:23 with 0 errors on Sun Nov 30 00:25:24 2026");
        assert_eq!(scan(Some(&recent), &limits, now), Tone::Good);
        let old =
            scan_of("scrub repaired 0B in 00:01:23 with 0 errors on Sun Sep  7 00:25:24 2026");
        assert_eq!(scan(Some(&old), &limits, now), Tone::Warning);
        let errors =
            scan_of("scrub repaired 0B in 00:01:23 with 2 errors on Sun Nov 30 00:25:24 2026");
        assert_eq!(scan(Some(&errors), &limits, now), Tone::Danger);
        assert_eq!(
            scan(Some(&scan_of("none requested")), &limits, now),
            Tone::Warning
        );
        assert_eq!(scan(None, &limits, now), Tone::Neutral);
    }

    #[test]
    fn risky_property_values() {
        let limits = Alerts::default();
        let ds = |name, value| property(Scope::Dataset, name, value, &limits);
        assert_eq!(ds("sync", "disabled"), Tone::Danger);
        assert_eq!(ds("sync", "standard"), Tone::Neutral);
        assert_eq!(ds("checksum", "off"), Tone::Danger);
        assert_eq!(ds("checksum", "on"), Tone::Neutral);
        assert_eq!(ds("dedup", "on"), Tone::Warning);
        assert_eq!(ds("dedup", "off"), Tone::Neutral);
        assert_eq!(ds("sharenfs", "off"), Tone::Neutral);
        assert_eq!(ds("keystatus", "unavailable"), Tone::Warning);
        let pool = |name, value| property(Scope::Pool, name, value, &limits);
        assert_eq!(pool("health", "DEGRADED"), Tone::Warning);
        assert_eq!(pool("capacity", "93"), Tone::Danger);
        assert_eq!(pool("failmode", "wait"), Tone::Neutral);
    }
}
