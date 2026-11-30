// SPDX-License-Identifier: GPL-3.0-only
//! Automation: scheduled snapshots with retention, replication and
//! notifications.
//!
//! The configuration lives on each server in [`AUTOMATION_FILE`]. It is
//! read by `zfs-toolbox-agent`, started every few minutes by a systemd
//! timer, and changed only through the helper (one [`Edit`] per request).
//! The agent writes what happened in [`STATE_FILE`], which the interfaces
//! read without administrator rights.
//!
//! Everything here is pure: the agent and the helper do the I/O.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::alerts::{Active, Alerts};
use crate::{names, Error, Result};

/// The automation configuration (owned by root, mode 0644).
pub const AUTOMATION_FILE: &str = "/etc/zfs-toolbox/automation.toml";
/// The webhook URL, kept apart because it often carries a token (mode 0600).
pub const WEBHOOK_FILE: &str = "/etc/zfs-toolbox/webhook";
/// What the agent did last (mode 0644).
pub const STATE_FILE: &str = "/var/lib/zfs-toolbox/agent-state.json";
/// The agent itself.
pub const AGENT_PATH: &str = "/usr/libexec/zfs-toolbox/zfs-toolbox-agent";
/// The systemd units that run the agent.
pub const AGENT_SERVICE: &str = "zfs-toolbox-agent.service";
pub const AGENT_TIMER: &str = "zfs-toolbox-agent.timer";

/// Every snapshot made by the agent starts with this, followed by the
/// UTC time: `ztb-2026-11-30_0715`. Other snapshots are never touched.
pub const SNAPSHOT_PREFIX: &str = "ztb-";
/// Prefix of the holds that protect the base of a replication.
pub const HOLD_PREFIX: &str = "ztb-repl-";

/// How often the timer starts the agent, in minutes; the smallest
/// interval that can be asked for.
pub const TIMER_MINUTES: u32 = 15;
const MAX_INTERVAL: u32 = 60 * 24 * 31;
const MAX_KEEP: u32 = 10_000;

// ----- Configuration -----------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Automation {
    #[serde(rename = "snapshot", skip_serializing_if = "Vec::is_empty")]
    pub snapshots: Vec<SnapshotPolicy>,
    #[serde(rename = "replication", skip_serializing_if = "Vec::is_empty")]
    pub replications: Vec<Replication>,
    pub notify: Notify,
    /// Health checks of the pools, notified like the jobs.
    pub alerts: Alerts,
}

/// Scheduled snapshots of one dataset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotPolicy {
    pub dataset: String,
    /// Also snapshot every descendant, atomically (`zfs snapshot -r`).
    #[serde(default)]
    pub recursive: bool,
    /// Minutes between two snapshots.
    #[serde(default = "default_interval")]
    pub interval: u32,
    #[serde(default)]
    pub keep: Keep,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// How many snapshots to keep, from the most recent: the last `frequent`
/// ones, then the newest of each of the last `hourly` hours, `daily`
/// days, and so on. A snapshot kept by any rule stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keep {
    // A rule left out of a written `keep` keeps nothing; a missing `keep`
    // gives the defaults below.
    #[serde(default)]
    pub frequent: u32,
    #[serde(default)]
    pub hourly: u32,
    #[serde(default)]
    pub daily: u32,
    #[serde(default)]
    pub weekly: u32,
    #[serde(default)]
    pub monthly: u32,
    #[serde(default)]
    pub yearly: u32,
}

impl Default for Keep {
    fn default() -> Self {
        Self {
            frequent: 4,
            hourly: 24,
            daily: 31,
            weekly: 8,
            monthly: 12,
            yearly: 0,
        }
    }
}

/// Sends a dataset to another one, on this server or over SSH.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replication {
    /// Unique name of the job (letters, digits, `-`, `_`, `.`).
    pub name: String,
    pub source: String,
    /// The receiving dataset; created by the first transfer.
    pub target: String,
    /// The receiving server; none means this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Private key used by the agent (root) to reach `host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// Also send every descendant (`zfs send -R`).
    #[serde(default)]
    pub recursive: bool,
    /// Send encrypted datasets as they are (`zfs send -w`): the receiving
    /// side never sees the key.
    #[serde(default = "yes")]
    pub raw: bool,
    #[serde(default = "default_interval")]
    pub interval: u32,
    /// Retention of the agent's snapshots on the receiving side.
    #[serde(default)]
    pub keep: Keep,
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl Replication {
    /// Where the data goes, for display: `backup/home` or
    /// `admin@nas:backup/home`.
    pub fn destination(&self) -> String {
        match &self.host {
            None => self.target.clone(),
            Some(host) => match &self.user {
                Some(user) => format!("{user}@{host}:{}", self.target),
                None => format!("{host}:{}", self.target),
            },
        }
    }

    /// The tag of the hold that protects the base snapshot on the source.
    pub fn hold_tag(&self) -> String {
        format!("{HOLD_PREFIX}{}", self.name)
    }

    pub fn ssh_target(&self) -> Option<crate::server::SshTarget> {
        self.host.as_ref().map(|host| crate::server::SshTarget {
            host: host.clone(),
            user: self.user.clone(),
            port: self.port,
            jump: None,
            identity: self.identity.as_ref().map(std::path::PathBuf::from),
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotifyOn {
    Never,
    /// When a job fails, and when it works again.
    #[default]
    Changes,
    /// After every run that did something.
    Always,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Notify {
    pub on: NotifyOn,
    /// Sent with the local `sendmail`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

fn default_interval() -> u32 {
    60
}

fn yes() -> bool {
    true
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidConfig {
        reason: reason.into(),
    }
}

impl Automation {
    pub fn parse(text: &str) -> Result<Self> {
        let automation: Self = toml::from_str(text).map_err(|e| invalid(e.to_string()))?;
        automation.validate()?;
        Ok(automation)
    }

    pub fn to_toml(&self) -> String {
        let body = toml::to_string_pretty(self).unwrap_or_default();
        format!(
            "# ZFS Toolbox automation, written by zfs-toolbox-helper.\n\
             # Change it from the application; see zfs-toolbox-agent(8).\n\n{body}"
        )
    }

    pub fn validate(&self) -> Result<()> {
        let mut seen = BTreeSet::new();
        for policy in &self.snapshots {
            policy.validate()?;
            if !seen.insert(&policy.dataset) {
                return Err(invalid(format!(
                    "two snapshot schedules for `{}`",
                    policy.dataset
                )));
            }
        }
        let mut seen = BTreeSet::new();
        for job in &self.replications {
            job.validate()?;
            if !seen.insert(&job.name) {
                return Err(invalid(format!("two replications named `{}`", job.name)));
            }
            // A snapshot taken on the receiving side would make the next
            // incremental transfer fail.
            if job.host.is_none() {
                let inside =
                    |d: &str| d == job.target || d.starts_with(&format!("{}/", job.target));
                if let Some(policy) = self.snapshots.iter().find(|p| inside(&p.dataset)) {
                    return Err(invalid(format!(
                        "`{}` receives the replication `{}`: it cannot have its own snapshot schedule",
                        policy.dataset, job.name
                    )));
                }
            }
        }
        self.notify.validate()?;
        self.alerts.validate()
    }

    pub fn policy(&self, dataset: &str) -> Option<&SnapshotPolicy> {
        self.snapshots.iter().find(|p| p.dataset == dataset)
    }

    pub fn replication(&self, name: &str) -> Option<&Replication> {
        self.replications.iter().find(|r| r.name == name)
    }

    /// Applies one change, then checks the result.
    pub fn apply(&mut self, edit: &Edit) -> Result<()> {
        match edit {
            Edit::SetSnapshot(policy) => {
                match self
                    .snapshots
                    .iter_mut()
                    .find(|p| p.dataset == policy.dataset)
                {
                    Some(existing) => *existing = policy.clone(),
                    None => self.snapshots.push(policy.clone()),
                }
            }
            Edit::RemoveSnapshot(dataset) => {
                let before = self.snapshots.len();
                self.snapshots.retain(|p| &p.dataset != dataset);
                if self.snapshots.len() == before {
                    return Err(invalid(format!("no snapshot schedule for `{dataset}`")));
                }
            }
            Edit::SetReplication(job) => {
                match self.replications.iter_mut().find(|r| r.name == job.name) {
                    Some(existing) => *existing = job.clone(),
                    None => self.replications.push(job.clone()),
                }
            }
            Edit::RemoveReplication(name) => {
                let before = self.replications.len();
                self.replications.retain(|r| &r.name != name);
                if self.replications.len() == before {
                    return Err(invalid(format!("no replication named `{name}`")));
                }
            }
            Edit::SetNotify(notify) => self.notify = notify.clone(),
            Edit::SetAlerts(alerts) => self.alerts = *alerts,
        }
        self.validate()
    }
}

fn validate_interval(interval: u32) -> Result<()> {
    if !(TIMER_MINUTES..=MAX_INTERVAL).contains(&interval) {
        return Err(invalid(format!(
            "the interval must be between {TIMER_MINUTES} and {MAX_INTERVAL} minutes"
        )));
    }
    Ok(())
}

impl Keep {
    pub fn validate(&self) -> Result<()> {
        let all = [
            self.frequent,
            self.hourly,
            self.daily,
            self.weekly,
            self.monthly,
            self.yearly,
        ];
        if all.iter().any(|&n| n > MAX_KEEP) {
            return Err(invalid(format!("at most {MAX_KEEP} snapshots per rule")));
        }
        if all.iter().all(|&n| n == 0) {
            return Err(invalid("the retention keeps nothing"));
        }
        Ok(())
    }
}

impl SnapshotPolicy {
    pub fn validate(&self) -> Result<()> {
        names::validate_dataset_name(&self.dataset)?;
        validate_interval(self.interval)?;
        self.keep.validate()
    }
}

/// Job names end up in hold tags and in the state file.
pub fn validate_job_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidName {
            name: name.to_owned(),
            reason: "use letters, digits, `-`, `_` and `.` (64 at most)",
        })
    }
}

impl Replication {
    pub fn validate(&self) -> Result<()> {
        validate_job_name(&self.name)?;
        names::validate_dataset_name(&self.source)?;
        names::validate_dataset_name(&self.target)?;
        validate_interval(self.interval)?;
        self.keep.validate()?;
        if self.host.is_none() {
            if self.user.is_some() || self.port.is_some() || self.identity.is_some() {
                return Err(invalid("user, port and key only apply to a remote server"));
            }
            let inside = |a: &str, b: &str| a == b || a.starts_with(&format!("{b}/"));
            if inside(&self.target, &self.source) || inside(&self.source, &self.target) {
                return Err(invalid(
                    "the source and the target cannot contain each other",
                ));
            }
        }
        if let Some(target) = self.ssh_target() {
            target.validate()?;
        }
        if let Some(identity) = &self.identity {
            if !identity.starts_with('/') || identity.contains("..") {
                return Err(invalid("the SSH key must be an absolute path"));
            }
        }
        Ok(())
    }
}

impl Notify {
    pub fn validate(&self) -> Result<()> {
        if let Some(email) = &self.email {
            validate_email(email)?;
        }
        Ok(())
    }
}

/// A plain address: it is given to `sendmail` in a header, so no spaces,
/// line breaks, commas or angle brackets.
pub fn validate_email(email: &str) -> Result<()> {
    let ok = email.len() <= 254
        && !email.starts_with('-')
        && email.split_once('@').is_some_and(|(user, domain)| {
            !user.is_empty() && domain.contains('.') && !domain.starts_with('.')
        })
        && email
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(invalid(format!("`{email}` is not an e-mail address")))
    }
}

/// An `https://` (or `http://`) URL without spaces or quotes.
pub fn validate_webhook(url: &str) -> Result<()> {
    let ok = (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 2048
        && url
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '\'' | '`'));
    if ok {
        Ok(())
    } else {
        Err(invalid(
            "the webhook must be an http(s) URL without spaces or quotes",
        ))
    }
}

/// One change to the configuration, sent to the helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Edit {
    SetSnapshot(SnapshotPolicy),
    RemoveSnapshot(String),
    SetReplication(Replication),
    RemoveReplication(String),
    SetNotify(Notify),
    SetAlerts(Alerts),
}

impl Edit {
    pub fn validate(&self) -> Result<()> {
        match self {
            Edit::SetSnapshot(p) => p.validate(),
            Edit::RemoveSnapshot(d) => names::validate_dataset_name(d),
            Edit::SetReplication(r) => r.validate(),
            Edit::RemoveReplication(n) => validate_job_name(n),
            Edit::SetNotify(n) => n.validate(),
            Edit::SetAlerts(a) => a.validate(),
        }
    }
}

// ----- Time --------------------------------------------------------------

/// Civil date (year, month, day) of a day number since 1970-01-01
/// (Howard Hinnant's algorithm).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// Name of a snapshot taken at `seconds` (UTC): `ztb-2026-11-30_0715`.
pub fn snapshot_name(seconds: i64) -> String {
    let (y, m, d) = civil(seconds.div_euclid(86_400));
    let secs = seconds.rem_euclid(86_400);
    format!(
        "{SNAPSHOT_PREFIX}{y:04}-{m:02}-{d:02}_{:02}{:02}",
        secs / 3600,
        secs % 3600 / 60
    )
}

/// Whether a snapshot (short name) was made by the agent.
pub fn is_ours(short_name: &str) -> bool {
    short_name
        .strip_prefix(SNAPSHOT_PREFIX)
        .is_some_and(|rest| {
            rest.len() == 15
                && rest.chars().enumerate().all(|(i, c)| match i {
                    4 | 7 => c == '-',
                    10 => c == '_',
                    _ => c.is_ascii_digit(),
                })
        })
}

/// Whether a new snapshot is due. A few minutes of slack let a timer that
/// fires slightly early still take the snapshot.
pub fn is_due(newest: Option<i64>, interval_minutes: u32, now: i64) -> bool {
    let slack = 120;
    newest.is_none_or(|t| now - t + slack >= i64::from(interval_minutes) * 60)
}

// ----- Retention ---------------------------------------------------------

/// A snapshot as retention sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Short name (after `@`).
    pub name: String,
    pub creation: i64,
    pub holds: u32,
}

/// The period a creation time falls in (an hour, a day...).
type Bucket = fn(i64) -> i64;

/// Which of the agent's snapshots retention destroys, oldest first.
///
/// Only the agent's own snapshots are considered; the newest one and
/// held ones are always kept.
pub fn to_destroy(snapshots: &[Candidate], keep: &Keep) -> Vec<String> {
    let mut ours: Vec<&Candidate> = snapshots.iter().filter(|s| is_ours(&s.name)).collect();
    // Newest first; the name breaks ties between equal creation times.
    ours.sort_by(|a, b| (b.creation, &b.name).cmp(&(a.creation, &a.name)));
    let mut kept: BTreeSet<&str> = BTreeSet::new();
    if let Some(newest) = ours.first() {
        kept.insert(&newest.name);
    }
    for s in ours.iter().take(keep.frequent as usize) {
        kept.insert(&s.name);
    }
    let buckets: [(u32, Bucket); 5] = [
        (keep.hourly, |t| t.div_euclid(3600)),
        (keep.daily, |t| t.div_euclid(86_400)),
        // Weeks start on Monday; 1970-01-01 was a Thursday.
        (keep.weekly, |t| (t.div_euclid(86_400) + 3).div_euclid(7)),
        (keep.monthly, |t| {
            let (y, m, _) = civil(t.div_euclid(86_400));
            y * 12 + i64::from(m)
        }),
        (keep.yearly, |t| civil(t.div_euclid(86_400)).0),
    ];
    for (count, bucket) in buckets {
        let mut seen = BTreeSet::new();
        for s in &ours {
            if seen.len() >= count as usize {
                break;
            }
            if seen.insert(bucket(s.creation)) {
                kept.insert(&s.name);
            }
        }
    }
    let mut destroy: Vec<&Candidate> = ours
        .into_iter()
        .filter(|s| s.holds == 0 && !kept.contains(s.name.as_str()))
        .collect();
    destroy.reverse();
    destroy.into_iter().map(|s| s.name.clone()).collect()
}

// ----- Replication -------------------------------------------------------

/// A snapshot as replication sees it: its identity is the GUID, which a
/// transfer keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    pub name: String,
    pub guid: u64,
    pub creation: i64,
}

/// What a replication run sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transfer {
    /// The target is up to date.
    Nothing,
    /// The target does not exist yet: a full stream of `snapshot`.
    Full { snapshot: String },
    /// Every snapshot after `from`, up to `to`.
    Incremental { from: String, to: String },
    /// The source and the target share no snapshot: the target was not
    /// filled by this job, or lost its base. Nothing is sent.
    NoCommonBase,
}

/// Chooses the transfer. `target` is `None` when the target dataset does
/// not exist.
pub fn plan_transfer(source: &[Point], target: Option<&[Point]>) -> Transfer {
    let newest = source.iter().max_by_key(|p| (p.creation, p.name.clone()));
    let Some(newest) = newest else {
        return Transfer::Nothing;
    };
    let Some(target) = target else {
        return Transfer::Full {
            snapshot: newest.name.clone(),
        };
    };
    let guids: BTreeSet<u64> = target.iter().map(|p| p.guid).collect();
    let base = source
        .iter()
        .filter(|p| guids.contains(&p.guid))
        .max_by_key(|p| (p.creation, p.name.clone()));
    match base {
        None => Transfer::NoCommonBase,
        Some(base) if base.guid == newest.guid => Transfer::Nothing,
        Some(base) => Transfer::Incremental {
            from: base.name.clone(),
            to: newest.name.clone(),
        },
    }
}

/// `zfs list -H -p -t snapshot -o name,guid,creation,userrefs -d 1 <dataset>`
pub fn parse_points(output: &str) -> Result<Vec<(Point, u32)>> {
    let mut points = Vec::new();
    for (index, line) in output.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let bad = |reason: &str| Error::Parse {
            program: "zfs",
            line: index + 1,
            reason: reason.to_owned(),
        };
        if fields.len() != 4 {
            return Err(bad("expected 4 columns"));
        }
        let name = fields[0]
            .split_once('@')
            .map(|(_, s)| s.to_owned())
            .ok_or_else(|| bad("not a snapshot"))?;
        let number = |s: &str| s.parse::<i64>().map_err(|_| bad("not a number"));
        points.push((
            Point {
                name,
                guid: fields[1].parse().map_err(|_| bad("not a GUID"))?,
                creation: number(fields[2])?,
            },
            u32::try_from(number(fields[3])?).unwrap_or(0),
        ));
    }
    Ok(points)
}

// ----- State -------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobKind {
    Snapshot,
    Replication,
}

/// What happened the last time a job ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobState {
    /// Seconds since the Unix epoch.
    pub last_run: i64,
    pub ok: bool,
    /// One line: what was done, or why it failed.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_success: Option<i64>,
}

/// The agent's state file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentState {
    pub last_run: Option<i64>,
    /// Keys: `snapshot:<dataset>` and `replication:<name>`.
    pub jobs: BTreeMap<String, JobState>,
    /// Problems found by the health checks, by key (`pool:tank:health`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub alerts: BTreeMap<String, Active>,
    /// When the agent first saw each pool.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub pools_seen: BTreeMap<String, i64>,
}

pub fn job_key(kind: JobKind, id: &str) -> String {
    match kind {
        JobKind::Snapshot => format!("snapshot:{id}"),
        JobKind::Replication => format!("replication:{id}"),
    }
}

impl AgentState {
    pub fn parse(text: &str) -> Result<Self> {
        serde_json::from_str(text).map_err(|e| invalid(e.to_string()))
    }

    pub fn job(&self, kind: JobKind, id: &str) -> Option<&JobState> {
        self.jobs.get(&job_key(kind, id))
    }
}

/// What the interfaces show about automation on a server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overview {
    pub config: Automation,
    pub state: AgentState,
    /// Whether the agent is installed on the server.
    pub installed: bool,
    /// Whether its timer is active.
    pub timer_active: bool,
    pub webhook: bool,
}

/// Reads the automation of a server, without administrator rights.
pub fn load(runner: &dyn crate::runner::Runner) -> Result<Overview> {
    let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let config = match runner.exec(&words(&["cat", AUTOMATION_FILE]), None)? {
        out if out.success() => Automation::parse(&out.stdout_text())?,
        out if out.stderr.contains("No such file") => Automation::default(),
        out => return Err(invalid(format!("{AUTOMATION_FILE}: {}", out.stderr.trim()))),
    };
    let state = match runner.exec(&words(&["cat", STATE_FILE]), None)? {
        out if out.success() => AgentState::parse(&out.stdout_text()).unwrap_or_default(),
        _ => AgentState::default(),
    };
    let installed = runner
        .exec(&words(&["test", "-x", AGENT_PATH]), None)?
        .success();
    let timer_active = runner
        .exec(
            &words(&["systemctl", "is-active", "--quiet", AGENT_TIMER]),
            None,
        )
        .is_ok_and(|o| o.success());
    let webhook = runner
        .exec(&words(&["test", "-e", WEBHOOK_FILE]), None)?
        .success();
    Ok(Overview {
        config,
        state,
        installed,
        timer_active,
        webhook,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;
    // 2026-11-30 00:00 UTC, a Monday.
    const MONDAY: i64 = 1_795_996_800;

    #[test]
    fn names_snapshots_in_utc() {
        assert_eq!(
            snapshot_name(MONDAY + 7 * 3600 + 15 * 60),
            "ztb-2026-11-30_0715"
        );
        assert_eq!(snapshot_name(0), "ztb-1970-01-01_0000");
        assert!(is_ours("ztb-2026-11-30_0715"));
        assert!(!is_ours("ztb-2026-11-30_07155"));
        assert!(!is_ours("manual"));
        assert!(!is_ours("autosnap_2026-11-30_07:15:00_hourly"));
    }

    #[test]
    fn checks_monday() {
        let (y, m, d) = civil(MONDAY / DAY);
        assert_eq!((y, m, d), (2026, 11, 30));
        assert_eq!((MONDAY / DAY + 3).rem_euclid(7), 0);
    }

    #[test]
    fn is_due_after_the_interval() {
        assert!(is_due(None, 60, MONDAY));
        assert!(!is_due(Some(MONDAY), 60, MONDAY + 30 * 60));
        // A timer firing a minute early still counts.
        assert!(is_due(Some(MONDAY), 60, MONDAY + 59 * 60));
    }

    fn hourly_series(hours: i64) -> Vec<Candidate> {
        (0..hours)
            .map(|h| {
                let t = MONDAY - h * 3600;
                Candidate {
                    name: snapshot_name(t),
                    creation: t,
                    holds: 0,
                }
            })
            .collect()
    }

    #[test]
    fn retention_keeps_one_per_bucket() {
        // 10 days of hourly snapshots, keep 4 frequent, 24 hourly, 7 daily.
        let snaps = hourly_series(240);
        let keep = Keep {
            frequent: 4,
            hourly: 24,
            daily: 7,
            weekly: 0,
            monthly: 0,
            yearly: 0,
        };
        let destroy = to_destroy(&snaps, &keep);
        let kept: Vec<&Candidate> = snaps
            .iter()
            .filter(|s| !destroy.contains(&s.name))
            .collect();
        // 24 hourly (the 4 frequent are among them, and they cover the
        // newest two days) + the newest of each of the 5 days before.
        assert_eq!(kept.len(), 24 + 5);
        // Oldest first.
        assert!(destroy.first().unwrap() < destroy.last().unwrap());
        // Never the newest.
        assert!(!destroy.contains(&snaps[0].name));
    }

    #[test]
    fn retention_spares_held_and_foreign_snapshots() {
        let mut snaps = hourly_series(10);
        snaps[9].holds = 1;
        snaps.push(Candidate {
            name: "before-upgrade".into(),
            creation: MONDAY - 100 * DAY,
            holds: 0,
        });
        let keep = Keep {
            frequent: 2,
            hourly: 0,
            daily: 0,
            weekly: 0,
            monthly: 0,
            yearly: 0,
        };
        let destroy = to_destroy(&snaps, &keep);
        assert_eq!(destroy.len(), 7);
        assert!(!destroy.contains(&snaps[9].name));
        assert!(!destroy.contains(&"before-upgrade".to_owned()));
    }

    #[test]
    fn retention_by_week_month_and_year() {
        // One snapshot a day for two years.
        let snaps: Vec<Candidate> = (0..730)
            .map(|d| Candidate {
                name: snapshot_name(MONDAY - d * DAY),
                creation: MONDAY - d * DAY,
                holds: 0,
            })
            .collect();
        let keep = Keep {
            frequent: 0,
            hourly: 0,
            daily: 0,
            weekly: 4,
            monthly: 3,
            yearly: 2,
        };
        let destroy = to_destroy(&snaps, &keep);
        let kept: Vec<&str> = snaps
            .iter()
            .filter(|s| !destroy.contains(&s.name))
            .map(|s| s.name.as_str())
            .collect();
        // Weeks: today (Monday) and the three previous Sundays. Months:
        // today (also 30 November), 31 October, 30 September. Years: today
        // and 31 December 2025.
        assert_eq!(
            kept,
            [
                "ztb-2026-11-30_0000",
                "ztb-2026-11-29_0000",
                "ztb-2026-11-22_0000",
                "ztb-2026-11-15_0000",
                "ztb-2026-10-31_0000",
                "ztb-2026-09-30_0000",
                "ztb-2025-12-31_0000",
            ]
        );
    }

    fn point(name: &str, guid: u64, creation: i64) -> Point {
        Point {
            name: name.into(),
            guid,
            creation,
        }
    }

    #[test]
    fn plans_transfers() {
        let source = [point("a", 1, 10), point("b", 2, 20), point("c", 3, 30)];
        assert_eq!(
            plan_transfer(&source, None),
            Transfer::Full {
                snapshot: "c".into()
            }
        );
        assert_eq!(
            plan_transfer(&source, Some(&[point("a", 1, 10)])),
            Transfer::Incremental {
                from: "a".into(),
                to: "c".into()
            }
        );
        assert_eq!(
            plan_transfer(&source, Some(&[point("a", 1, 10), point("c", 3, 30)])),
            Transfer::Nothing
        );
        // Same name, different GUID: not the same snapshot.
        assert_eq!(
            plan_transfer(&source, Some(&[point("a", 99, 10)])),
            Transfer::NoCommonBase
        );
        assert_eq!(plan_transfer(&[], None), Transfer::Nothing);
    }

    #[test]
    fn parses_points() {
        let out = "tank/a@ztb-2026-11-30_0700\t1234\t1796281200\t1\n";
        let points = parse_points(out).unwrap();
        assert_eq!(points[0].0.name, "ztb-2026-11-30_0700");
        assert_eq!(points[0].0.guid, 1234);
        assert_eq!(points[0].1, 1);
        assert!(parse_points("tank/a\t1\t2\t0").is_err());
    }

    #[test]
    fn round_trips_and_edits_the_configuration() {
        let text = r#"
[[snapshot]]
dataset = "rpool/home"
recursive = true
interval = 15
keep = { frequent = 4, hourly = 24, daily = 7 }

[[replication]]
name = "home-to-nas"
source = "rpool/home"
target = "backup/home"
host = "nas.example.org"
identity = "/root/.ssh/id_ed25519"

[notify]
on = "changes"
email = "admin@example.org"
"#;
        let mut automation = Automation::parse(text).unwrap();
        assert_eq!(automation.snapshots[0].keep.weekly, 0);
        assert!(automation.replications[0].raw);
        assert_eq!(automation.replications[0].interval, 60);
        let again = Automation::parse(&automation.to_toml()).unwrap();
        assert_eq!(again, automation);

        let mut policy = automation.snapshots[0].clone();
        policy.interval = 60;
        automation.apply(&Edit::SetSnapshot(policy)).unwrap();
        assert_eq!(automation.snapshots.len(), 1);
        assert_eq!(automation.snapshots[0].interval, 60);
        assert!(automation
            .apply(&Edit::RemoveReplication("other".into()))
            .is_err());
        automation
            .apply(&Edit::RemoveReplication("home-to-nas".into()))
            .unwrap();
        assert!(automation.replications.is_empty());
    }

    #[test]
    fn parses_the_example() {
        let text = include_str!("../../../data/examples/automation.toml");
        let automation = Automation::parse(text).unwrap();
        assert_eq!(automation.snapshots.len(), 1);
        assert_eq!(automation.replications[0].keep.hourly, 0);
    }

    #[test]
    fn rejects_bad_configurations() {
        let bad = [
            "[[snapshot]]\ndataset = \"-o\"\n",
            "[[snapshot]]\ndataset = \"tank\"\ninterval = 5\n",
            "[[snapshot]]\ndataset = \"tank\"\nkeep = { frequent = 0, hourly = 0, daily = 0, weekly = 0, monthly = 0 }\n",
            "[[replication]]\nname = \"x y\"\nsource = \"a\"\ntarget = \"b\"\n",
            "[[replication]]\nname = \"x\"\nsource = \"a\"\ntarget = \"a/b\"\n",
            "[[replication]]\nname = \"x\"\nsource = \"a\"\ntarget = \"b\"\nhost = \"-oProxyCommand=x\"\n",
            "[[replication]]\nname = \"x\"\nsource = \"a\"\ntarget = \"b\"\nport = 22\n",
            "[notify]\nemail = \"a@b.c\\nBcc: x@y.z\"\n",
            "[notify]\non = \"sometimes\"\n",
            "unknown = 1\n",
            "[[snapshot]]\ndataset = \"b/x\"\n[[replication]]\nname = \"x\"\nsource = \"a\"\ntarget = \"b\"\n",
        ];
        for text in bad {
            assert!(Automation::parse(text).is_err(), "{text}");
        }
        assert!(validate_webhook("https://hooks.example.org/T0/abc").is_ok());
        assert!(validate_webhook("file:///etc/shadow").is_err());
        assert!(validate_webhook("https://x\" -o /tmp/y").is_err());
    }
}
