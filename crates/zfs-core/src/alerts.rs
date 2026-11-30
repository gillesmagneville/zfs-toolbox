// SPDX-License-Identifier: GPL-3.0-only
//! Health alerts: the checks the agent runs on every pool at each pass.
//!
//! A pool that is not ONLINE, a disk with errors, a pool fuller than the
//! limit, datasets short of space and a scrub older than the limit are
//! *problems*. The agent keeps
//! the active ones in its state file, with the time they appeared, and
//! notifies when one appears or goes away (by e-mail, webhook, and on the
//! desktops that follow the server).
//!
//! Everything here is pure: the agent reads `zpool` and does the I/O.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::dataset::Dataset;
use crate::pool::Pool;
use crate::space::{self, Limit};
use crate::status::{PoolStatus, ScanKind};
use crate::{Error, Result};

const DAY: i64 = 86_400;
/// Longest scrub interval that can be asked for (ten years).
pub const MAX_SCRUB_DAYS: u32 = 3650;

/// Which checks run, and their limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Alerts {
    /// A pool that is not ONLINE.
    pub pool_health: bool,
    /// Read, write or checksum errors on a disk, or data errors.
    pub device_errors: bool,
    /// Raw fill of the pool (`zpool list` CAP), in percent, from which a
    /// pool is reported (0: never).
    pub capacity: u8,
    /// Share of the space usable by the datasets (reservations counted
    /// as used) from which a pool, or a dataset limited by its quota, is
    /// reported as a warning (0: never).
    pub space_warning: u8,
    /// Same, reported as critical (0: never).
    pub space_critical: u8,
    /// Days after which a pool not scrubbed is reported (0: never).
    pub scrub_days: u32,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            pool_health: true,
            device_errors: true,
            capacity: 80,
            space_warning: 80,
            space_critical: 90,
            scrub_days: 35,
        }
    }
}

impl Alerts {
    pub fn validate(&self) -> Result<()> {
        if self.capacity > 100 || self.space_warning > 100 || self.space_critical > 100 {
            return Err(Error::InvalidConfig {
                reason: "the space limits are percentages (0 to 100)".into(),
            });
        }
        if self.space_warning > 0
            && self.space_critical > 0
            && self.space_warning >= self.space_critical
        {
            return Err(Error::InvalidConfig {
                reason: "the space warning must be below the critical limit".into(),
            });
        }
        if self.scrub_days > MAX_SCRUB_DAYS {
            return Err(Error::InvalidConfig {
                reason: format!("the scrub limit is at most {MAX_SCRUB_DAYS} days"),
            });
        }
        Ok(())
    }

    /// Whether a check is turned off: hiding problems is sensitive.
    pub fn disables_any(&self) -> bool {
        !self.pool_health
            || !self.device_errors
            || self.capacity == 0
            || self.space_warning == 0
            || self.space_critical == 0
            || self.scrub_days == 0
    }
}

/// One problem found on a pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Problem {
    /// The pool is not ONLINE.
    PoolHealth { pool: String, state: String },
    /// Errors on the disks (sum of their counters), or data errors.
    DeviceErrors {
        pool: String,
        errors: u64,
        data_errors: bool,
    },
    /// The pool is fuller than the limit.
    Capacity {
        pool: String,
        percent: u8,
        limit: u8,
    },
    /// Little space left for the datasets of a pool (`dataset` is then
    /// the pool's name), or for a dataset limited by its own quota.
    Space {
        pool: String,
        dataset: String,
        /// `pool`, `quota` or `refquota`.
        limited_by: String,
        percent: u8,
        available: u64,
        limit: u8,
        critical: bool,
    },
    /// The last scrub is older than the limit; `days` is `None` when the
    /// pool was never scrubbed.
    Scrub {
        pool: String,
        days: Option<u32>,
        limit: u32,
    },
}

impl Problem {
    pub fn pool(&self) -> &str {
        match self {
            Problem::PoolHealth { pool, .. }
            | Problem::DeviceErrors { pool, .. }
            | Problem::Capacity { pool, .. }
            | Problem::Space { pool, .. }
            | Problem::Scrub { pool, .. } => pool,
        }
    }

    /// What the problem is about: the pool, or a dataset with a quota.
    pub fn subject(&self) -> &str {
        match self {
            Problem::Space { dataset, .. } => dataset,
            _ => self.pool(),
        }
    }

    /// Identifies the check: `pool:tank:health`, `dataset:tank/home:space`.
    pub fn key(&self) -> String {
        match self {
            Problem::Space { dataset, pool, .. } if dataset != pool => {
                dataset_key(dataset, self.check())
            }
            _ => check_key(self.pool(), self.check()),
        }
    }

    pub fn check(&self) -> &'static str {
        match self {
            Problem::PoolHealth { .. } => "health",
            Problem::DeviceErrors { .. } => "devices",
            Problem::Capacity { .. } => "capacity",
            Problem::Space {
                critical: false, ..
            } => "space",
            Problem::Space { critical: true, .. } => "space-critical",
            Problem::Scrub { .. } => "scrub",
        }
    }
}

pub fn check_key(pool: &str, check: &str) -> String {
    format!("pool:{pool}:{check}")
}

fn dataset_key(dataset: &str, check: &str) -> String {
    format!("dataset:{dataset}:{check}")
}

/// A problem still present, and since when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Active {
    pub since: i64,
    pub problem: Problem,
}

/// The result of one pass of the checks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Evaluation {
    /// Keys of every check that ran (with or without a problem).
    pub checked: BTreeSet<String>,
    pub problems: Vec<Problem>,
}

/// Runs the checks.
///
/// `datasets` is `None` when they could not be listed: the space checks
/// do not run. `first_seen` gives, for each pool, when the agent first saw it: a pool
/// never scrubbed is reported only once it has existed longer than the
/// limit. `utc_offset` is the server's offset from UTC (`zpool status`
/// prints local times).
pub fn evaluate(
    alerts: &Alerts,
    pools: &[Pool],
    statuses: &[PoolStatus],
    datasets: Option<&[Dataset]>,
    now: i64,
    utc_offset: i64,
    first_seen: &BTreeMap<String, i64>,
) -> Evaluation {
    let mut eval = Evaluation::default();
    for pool in pools {
        let status = statuses.iter().find(|s| s.name == pool.name);
        let name = pool.name.clone();
        if alerts.pool_health {
            eval.checked.insert(check_key(&name, "health"));
            if pool.health.is_problem() {
                let state = status
                    .map(|s| health_name(&s.state))
                    .unwrap_or_else(|| health_name(&pool.health));
                eval.problems.push(Problem::PoolHealth {
                    pool: name.clone(),
                    state,
                });
            }
        }
        if alerts.device_errors {
            if let Some(status) = status {
                eval.checked.insert(check_key(&name, "devices"));
                let errors = status.device_errors();
                let data_errors = status.has_data_errors();
                if errors > 0 || data_errors {
                    eval.problems.push(Problem::DeviceErrors {
                        pool: name.clone(),
                        errors,
                        data_errors,
                    });
                }
            }
        }
        if alerts.capacity > 0 {
            eval.checked.insert(check_key(&name, "capacity"));
            if pool.capacity >= alerts.capacity {
                eval.problems.push(Problem::Capacity {
                    pool: name.clone(),
                    percent: pool.capacity,
                    limit: alerts.capacity,
                });
            }
        }
        if alerts.scrub_days > 0 {
            let Some(scan) = status.and_then(|s| s.scan.as_ref()) else {
                continue;
            };
            eval.checked.insert(check_key(&name, "scrub"));
            let limit = i64::from(alerts.scrub_days) * DAY;
            let finished = matches!(
                scan.kind,
                ScanKind::ScrubFinished | ScanKind::ResilverFinished
            );
            let end = if finished {
                crate::metrics::scan_end(&scan.text).map(|t| t - utc_offset)
            } else {
                None
            };
            let problem = match (scan.kind, end) {
                (ScanKind::ScrubRunning | ScanKind::ScrubPaused | ScanKind::ResilverRunning, _) => {
                    None
                }
                (_, Some(end)) if now - end > limit => Some(Some(((now - end) / DAY) as u32)),
                (_, Some(_)) => None,
                // Never scrubbed (or canceled): count from when the pool
                // was first seen.
                (_, None) => first_seen
                    .get(&name)
                    .filter(|&&seen| now - seen > limit)
                    .map(|_| None),
            };
            if let Some(days) = problem {
                eval.problems.push(Problem::Scrub {
                    pool: name.clone(),
                    days,
                    limit: alerts.scrub_days,
                });
            }
        }
    }
    if let Some(datasets) = datasets {
        space_checks(alerts, datasets, &mut eval);
    }
    eval
}

/// One warning or critical problem per pool, and per dataset limited by
/// its own quota. When critical, the warning is dropped without a
/// "resolved" notification: only the worse one stays.
fn space_checks(alerts: &Alerts, datasets: &[Dataset], eval: &mut Evaluation) {
    if alerts.space_warning == 0 && alerts.space_critical == 0 {
        return;
    }
    for usage in space::usages(datasets) {
        let key = |check: &str| match usage.limit {
            Limit::Pool => check_key(&usage.pool, check),
            _ => dataset_key(&usage.dataset, check),
        };
        let percent = usage.percent();
        let critical = alerts.space_critical > 0 && percent >= alerts.space_critical;
        if alerts.space_critical > 0 {
            eval.checked.insert(key("space-critical"));
        }
        if alerts.space_warning > 0 && !critical {
            eval.checked.insert(key("space"));
        }
        let limit = if critical {
            alerts.space_critical
        } else if alerts.space_warning > 0 && percent >= alerts.space_warning {
            alerts.space_warning
        } else {
            continue;
        };
        eval.problems.push(Problem::Space {
            pool: usage.pool.clone(),
            dataset: usage.dataset.clone(),
            limited_by: usage.limit.name().into(),
            percent,
            available: usage.available,
            limit,
            critical,
        });
    }
}

fn health_name(health: &crate::pool::Health) -> String {
    use crate::pool::Health::*;
    match health {
        Online => "ONLINE".into(),
        Degraded => "DEGRADED".into(),
        Faulted => "FAULTED".into(),
        Offline => "OFFLINE".into(),
        Unavail => "UNAVAIL".into(),
        Removed => "REMOVED".into(),
        Suspended => "SUSPENDED".into(),
        Other(s) => s.clone(),
    }
}

/// What changed since the previous pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    Raised(Problem),
    Cleared(Problem),
}

/// The new list of active problems, and what changed. A problem whose
/// check did not run this time (turned off, pool gone) is dropped
/// without a "cleared" notification.
pub fn update(
    previous: &BTreeMap<String, Active>,
    eval: &Evaluation,
    now: i64,
) -> (BTreeMap<String, Active>, Vec<Transition>) {
    let mut active = BTreeMap::new();
    let mut changes = Vec::new();
    for problem in &eval.problems {
        let key = problem.key();
        let since = match previous.get(&key) {
            Some(before) => before.since,
            None => {
                changes.push(Transition::Raised(problem.clone()));
                now
            }
        };
        active.insert(
            key,
            Active {
                since,
                problem: problem.clone(),
            },
        );
    }
    for (key, before) in previous {
        if eval.checked.contains(key) && !active.contains_key(key) {
            changes.push(Transition::Cleared(before.problem.clone()));
        }
    }
    (active, changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::Health;
    use crate::status::parse_status;

    const NOW: i64 = 1_795_996_800; // 2026-11-30 00:00 UTC

    fn pool(name: &str, capacity: u8, health: Health) -> Pool {
        Pool {
            name: name.into(),
            size: 100,
            allocated: u64::from(capacity),
            free: 100 - u64::from(capacity),
            fragmentation: None,
            capacity,
            health,
        }
    }

    const DEGRADED: &str = "  pool: tank
 state: DEGRADED
  scan: scrub repaired 0B in 00:10:00 with 0 errors on Sun Sep 27 00:25:24 2026
config:

\tNAME        STATE     READ WRITE CKSUM
\ttank        DEGRADED     0     0     0
\t  mirror-0  DEGRADED     0     0     0
\t    sda     ONLINE       0     0     3
\t    sdb     FAULTED      0     0     0

errors: No known data errors

  pool: data
 state: ONLINE
  scan: none requested
config:

\tNAME        STATE     READ WRITE CKSUM
\tdata        ONLINE       0     0     0
\t  sdc       ONLINE       0     0     0

errors: No known data errors
";

    #[test]
    fn finds_the_problems() {
        let pools = [
            pool("tank", 85, Health::Degraded),
            pool("data", 10, Health::Online),
        ];
        let statuses = parse_status(DEGRADED);
        let mut seen = BTreeMap::new();
        seen.insert("data".to_owned(), NOW - 10 * DAY);
        let eval = evaluate(
            &Alerts::default(),
            &pools,
            &statuses,
            None,
            NOW,
            3600,
            &seen,
        );
        assert_eq!(
            eval.problems,
            vec![
                Problem::PoolHealth {
                    pool: "tank".into(),
                    state: "DEGRADED".into()
                },
                Problem::DeviceErrors {
                    pool: "tank".into(),
                    errors: 3,
                    data_errors: false
                },
                Problem::Capacity {
                    pool: "tank".into(),
                    percent: 85,
                    limit: 80
                },
                Problem::Scrub {
                    pool: "tank".into(),
                    days: Some(64),
                    limit: 35
                },
            ]
        );
        assert_eq!(eval.checked.len(), 8);

        // "data" was never scrubbed, but is new: only reported later.
        seen.insert("data".to_owned(), NOW - 40 * DAY);
        let eval = evaluate(
            &Alerts::default(),
            &pools,
            &statuses,
            None,
            NOW,
            3600,
            &seen,
        );
        assert!(eval.problems.contains(&Problem::Scrub {
            pool: "data".into(),
            days: None,
            limit: 35
        }));

        // Everything off: nothing checked.
        let off = Alerts {
            pool_health: false,
            device_errors: false,
            capacity: 0,
            space_warning: 0,
            space_critical: 0,
            scrub_days: 0,
        };
        assert!(off.disables_any());
        assert!(!Alerts::default().disables_any());
        let datasets = space_sample(70, 95);
        let eval = evaluate(&off, &pools, &statuses, Some(&datasets), NOW, 0, &seen);
        assert!(eval.checked.is_empty() && eval.problems.is_empty());
    }

    #[test]
    fn reports_transitions() {
        let full = Problem::Capacity {
            pool: "tank".into(),
            percent: 90,
            limit: 80,
        };
        let eval = Evaluation {
            checked: [full.key()].into(),
            problems: vec![full.clone()],
        };
        let (active, changes) = update(&BTreeMap::new(), &eval, NOW);
        assert_eq!(changes, vec![Transition::Raised(full.clone())]);
        assert_eq!(active[&full.key()].since, NOW);

        // Still there: no change, same start.
        let (again, changes) = update(&active, &eval, NOW + 900);
        assert!(changes.is_empty());
        assert_eq!(again[&full.key()].since, NOW);

        // Gone.
        let fixed = Evaluation {
            checked: [full.key()].into(),
            problems: Vec::new(),
        };
        let (after, changes) = update(&again, &fixed, NOW + 1800);
        assert!(after.is_empty());
        assert_eq!(changes, vec![Transition::Cleared(full.clone())]);

        // Check turned off: dropped silently.
        let (after, changes) = update(&again, &Evaluation::default(), NOW + 1800);
        assert!(after.is_empty() && changes.is_empty());
    }

    #[test]
    fn validates_the_limits() {
        assert!(Alerts::default().validate().is_ok());
        let bad = Alerts {
            capacity: 101,
            ..Alerts::default()
        };
        assert!(bad.validate().is_err());
        let bad = Alerts {
            scrub_days: 5000,
            ..Alerts::default()
        };
        assert!(bad.validate().is_err());
        let bad = Alerts {
            space_warning: 90,
            space_critical: 90,
            ..Alerts::default()
        };
        assert!(bad.validate().is_err());
        let only_critical = Alerts {
            space_warning: 0,
            ..Alerts::default()
        };
        assert!(only_critical.validate().is_ok());
        assert!(only_critical.disables_any());
        // A configuration written before the space checks gets them.
        let parsed: Alerts = toml::from_str("capacity = 90").unwrap();
        assert_eq!(parsed.capacity, 90);
        assert_eq!((parsed.space_warning, parsed.space_critical), (80, 90));
        assert!(parsed.pool_health);
    }

    /// A pool whose datasets use `pool`% of their space, and a dataset
    /// with a quota using `home`% of it.
    fn space_sample(pool: u64, home: u64) -> Vec<Dataset> {
        let line = |name: &str, used: u64, avail: u64, quota: u64| {
            format!("{name}\tfilesystem\t{used}\t{avail}\t{used}\t-\tyes\toff\t-\t-\tnone\tnone\t-\t{quota}\t0\n")
        };
        let text = line("tank", pool, 100 - pool, 0) + &line("tank/home", home, 100 - home, 100);
        crate::dataset::parse_dataset_list(&text).unwrap()
    }

    #[test]
    fn checks_the_space_of_the_datasets() {
        let alerts = Alerts::default();
        let run = |datasets: &[Dataset]| {
            evaluate(&alerts, &[], &[], Some(datasets), NOW, 0, &BTreeMap::new())
        };

        let eval = run(&space_sample(70, 50));
        assert!(eval.problems.is_empty());
        assert_eq!(eval.checked.len(), 4);

        let eval = run(&space_sample(85, 95));
        assert_eq!(
            eval.problems,
            vec![
                Problem::Space {
                    pool: "tank".into(),
                    dataset: "tank".into(),
                    limited_by: "pool".into(),
                    percent: 85,
                    available: 15,
                    limit: 80,
                    critical: false,
                },
                Problem::Space {
                    pool: "tank".into(),
                    dataset: "tank/home".into(),
                    limited_by: "quota".into(),
                    percent: 95,
                    available: 5,
                    limit: 90,
                    critical: true,
                },
            ]
        );
        assert_eq!(eval.problems[0].key(), "pool:tank:space");
        assert_eq!(eval.problems[1].key(), "dataset:tank/home:space-critical");
        assert_eq!(eval.problems[1].subject(), "tank/home");
        // Critical: the warning of tank/home is not checked, so it goes
        // away without a "resolved" notification.
        assert!(!eval.checked.contains("dataset:tank/home:space"));

        // From warning to critical: one new problem, nothing resolved.
        let (active, _) = update(&BTreeMap::new(), &run(&space_sample(85, 50)), NOW);
        let (active, changes) = update(&active, &run(&space_sample(92, 50)), NOW + 900);
        assert_eq!(changes.len(), 1);
        assert!(matches!(
            &changes[0],
            Transition::Raised(Problem::Space { critical: true, .. })
        ));
        assert_eq!(active.len(), 1);

        // Back to normal: the critical one is resolved.
        let (active, changes) = update(&active, &run(&space_sample(60, 50)), NOW + 1800);
        assert!(active.is_empty());
        assert!(matches!(
            &changes[0],
            Transition::Cleared(Problem::Space { critical: true, .. })
        ));
    }
}
