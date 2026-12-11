// SPDX-License-Identifier: GPL-3.0-only
//! Translated labels for everything the interfaces display.
//!
//! Rust strings are extracted for translation with xgettext's C parser:
//! keep each translatable string on one line, as a plain literal.

use gettextrs::{gettext, pgettext};
use zfs_core::access::{ActionError, Capabilities, Readiness, Unavailable};
use zfs_core::alerts::{Alerts, Problem};
use zfs_core::automation::{JobState, Keep, NotifyOn, Replication, SnapshotPolicy};
use zfs_core::dataset::{Dataset, DatasetKind, KeyStatus};
use zfs_core::helper::{ErrorCode, TicketPolicy};
use zfs_core::ops::OperationClass;
use zfs_core::pool::Health;
use zfs_core::properties::Source;
use zfs_core::server::{Elevation, Server, Transport};
use zfs_core::space::PoolSpace;
use zfs_core::status::{DeviceClass, Scan, ScanKind};
use zfs_core::units::format_bytes_with;

use crate::i18n::{decimal_separator, gettext_f};
use crate::tone::Tone;

/// A size with the units and decimal separator of the user's language
/// (`2,73 Tio` in French, `2.73 TiB` in English).
pub fn size(bytes: u64) -> String {
    let units = [
        pgettext("unit of size", "B"),
        pgettext("unit of size", "KiB"),
        pgettext("unit of size", "MiB"),
        pgettext("unit of size", "GiB"),
        pgettext("unit of size", "TiB"),
        pgettext("unit of size", "PiB"),
        pgettext("unit of size", "EiB"),
    ];
    let units: [&str; 7] = std::array::from_fn(|i| units[i].as_str());
    format_bytes_with(bytes, decimal_separator(), &units)
}

/// A percentage in the user's language (`45,5 %` in French).
pub fn percent(value: f32) -> String {
    let number = if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}").replace('.', &decimal_separator().to_string())
    };
    gettext_f("{}%", &[&number])
}

/// A date and time (seconds since the Unix epoch) in the local time zone,
/// formatted the way the user's language does.
pub fn date_time(epoch: i64) -> String {
    // SAFETY: localtime_r and strftime write into buffers we own; the
    // format string is a NUL-terminated literal.
    unsafe {
        let time: libc::time_t = epoch as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&time, &mut tm).is_null() {
            return epoch.to_string();
        }
        let mut buffer = [0u8; 64];
        let len = libc::strftime(
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            c"%x %H:%M".as_ptr(),
            &tm,
        );
        String::from_utf8_lossy(&buffer[..len]).into_owned()
    }
}

pub fn yes_no(value: bool) -> String {
    if value {
        gettext("Yes")
    } else {
        gettext("No")
    }
}

pub fn health(health: &Health) -> String {
    match health {
        Health::Online => gettext("Online"),
        Health::Degraded => gettext("Degraded"),
        Health::Faulted => gettext("Faulted"),
        Health::Offline => gettext("Offline"),
        Health::Unavail => gettext("Unavailable"),
        Health::Removed => gettext("Removed"),
        Health::Suspended => gettext("Suspended"),
        Health::Other(raw) => match raw.as_str() {
            "AVAIL" => gettext("Available spare"),
            "INUSE" => gettext("Spare in use"),
            _ => raw.clone(),
        },
    }
}

/// State of a device line of `zpool status` (also spares: AVAIL, INUSE).
pub fn device_state(state: &str) -> String {
    health(&Health::parse(state))
}

pub fn device_class(class: DeviceClass) -> String {
    match class {
        DeviceClass::Data => gettext("Data"),
        DeviceClass::Log => gettext("Intent log (SLOG)"),
        DeviceClass::Cache => gettext("Read cache (L2ARC)"),
        DeviceClass::Spare => gettext("Spares"),
        DeviceClass::Special => gettext("Special (metadata)"),
        DeviceClass::Dedup => gettext("Deduplication table"),
    }
}

/// Translated heading for a class line (`logs`, `cache`...) of the tree.
pub fn device_heading(name: &str, class: DeviceClass) -> String {
    match class {
        DeviceClass::Data => name.to_owned(),
        other => device_class(other),
    }
}

/// One-line summary of the last or current scrub or resilver.
pub fn scan(scan: Option<&Scan>) -> String {
    let Some(scan) = scan else {
        return gettext("Never scrubbed");
    };
    let progress = scan.progress.map(percent).unwrap_or_default();
    match scan.kind {
        ScanKind::Never => gettext("Never scrubbed"),
        ScanKind::ScrubRunning => gettext_f("Scrub in progress ({})", &[&progress]),
        ScanKind::ScrubPaused => gettext_f("Scrub paused ({})", &[&progress]),
        ScanKind::ScrubFinished => gettext("Last scrub finished"),
        ScanKind::ScrubCanceled => gettext("Last scrub canceled"),
        ScanKind::ResilverRunning => gettext_f("Resilver in progress ({})", &[&progress]),
        ScanKind::ResilverFinished => gettext("Last resilver finished"),
        ScanKind::Other => scan.text.clone(),
    }
}

/// The last scrub or resilver as the health pages show it: like
/// [`scan`], with its age and the limit when it is older than the scrub
/// limit of the alerts (the reason it is orange).
pub fn scan_with_age(scan_state: Option<&Scan>, limits: &Alerts, now: i64) -> String {
    let label = scan(scan_state);
    let Some(state) = scan_state else {
        return label;
    };
    if !matches!(
        state.kind,
        ScanKind::ScrubFinished | ScanKind::ResilverFinished
    ) || limits.scrub_days == 0
    {
        return label;
    }
    match zfs_core::metrics::scan_end(&state.text) {
        Some(end) if now - end > i64::from(limits.scrub_days) * 86_400 => gettext_f(
            "{}, {} days ago (more than {})",
            &[
                &label,
                &((now - end) / 86_400).to_string(),
                &limits.scrub_days.to_string(),
            ],
        ),
        _ => label,
    }
}

/// The `errors:` line of `zpool status`, translated when it is the usual
/// "No known data errors".
pub fn data_errors(text: Option<&str>) -> String {
    match text {
        None => "-".to_owned(),
        Some("No known data errors") => gettext("No known data errors"),
        Some(other) => other.to_owned(),
    }
}

pub fn property_source(source: &Source) -> String {
    match source {
        // Statistics, state, and values fixed at creation.
        Source::None => gettext("read-only"),
        Source::Default => gettext("default"),
        Source::Local => gettext("local"),
        Source::Inherited(from) => gettext_f("inherited from {}", &[from]),
        Source::Received => gettext("received"),
        Source::Temporary => gettext("temporary"),
        Source::Other(raw) => raw.clone(),
    }
}

pub fn dataset_kind(kind: DatasetKind) -> String {
    match kind {
        DatasetKind::Filesystem => gettext("Filesystem"),
        DatasetKind::Volume => gettext("Volume (zvol)"),
    }
}

pub fn key_status(status: KeyStatus) -> String {
    match status {
        KeyStatus::None => gettext("Not encrypted"),
        KeyStatus::Available => gettext("Key loaded"),
        KeyStatus::Unavailable => gettext("Key not loaded"),
    }
}

/// Where a key comes from: `prompt`, a file or a URL.
pub fn key_location(location: &str) -> String {
    match location {
        "prompt" => gettext("Asked when loading"),
        other => other.to_owned(),
    }
}

/// Encryption of a dataset in one line, e.g. "aes-256-gcm, key loaded,
/// inherits from tank/secret".
pub fn encryption(dataset: &Dataset) -> String {
    let Some(algorithm) = &dataset.encryption else {
        return gettext("Not encrypted");
    };
    let mut parts = vec![algorithm.clone(), key_status(dataset.key_status)];
    if let Some(root) = &dataset.encryption_root {
        if !dataset.is_encryption_root() {
            parts.push(gettext_f("key of {}", &[root]));
        }
    }
    parts.join(", ")
}

pub fn elevation(elevation: Elevation) -> String {
    match elevation {
        Elevation::None => gettext("None (read-only)"),
        Elevation::ZfsAllow => gettext("Delegation (zfs allow)"),
        Elevation::SudoHelper => gettext("sudo, restricted to the helper"),
        Elevation::ForcedCommand => gettext("SSH account with forced command"),
        Elevation::Polkit => gettext("polkit"),
        Elevation::Direct => gettext("Administrator account (root)"),
        Elevation::Custom => gettext("Site command"),
    }
}

pub fn transport(server: &Server) -> String {
    match &server.transport {
        Transport::Local => gettext("This computer"),
        Transport::Ssh(target) => gettext_f("SSH: {}", &[&target.destination()]),
    }
}

/// Name shown for a server: the local machine gets a translated name.
pub fn server_name(server: &Server) -> String {
    if server.is_local() && server.name == "local" {
        gettext("This computer")
    } else {
        server.name.clone()
    }
}

/// Why an action cannot be made on a server.
pub fn unavailable(reason: &Unavailable) -> String {
    match reason {
        Unavailable::ReadOnly => gettext("This server is configured as read-only (no elevation)."),
        Unavailable::PolkitNeedsLocal => gettext("polkit only works on this computer. Choose another elevation for this server."),
        Unavailable::ForcedCommandNeedsSsh => gettext("A forced-command account is reached over SSH. Choose another elevation for this computer."),
        Unavailable::Missing(program) => gettext_f("{} is not installed on the server.", &[program]),
        Unavailable::SudoRefused(detail) => gettext_f("sudo does not allow the helper without a password: {}", &[detail]),
        Unavailable::NotRoot => gettext("The account is not root, as the “direct” elevation requires."),
        Unavailable::HelperFailed(detail) => gettext_f("The administration helper does not answer: {}", &[detail]),
        Unavailable::ProbeFailed(detail) => gettext_f("The administrator access could not be checked: {}", &[detail]),
        Unavailable::NotDelegable => gettext("Not possible with zfs allow delegation: this operation needs administrator rights (pools, mounting, keys with mounting, module parameters)."),
        Unavailable::MissingPermission { permission, dataset } => gettext_f("The “{}” permission on {} is not delegated to you (zfs allow).", &[permission, dataset]),
    }
}

/// How changes are made on a server, or why they are not possible.
pub fn changes_summary(caps: &Capabilities) -> String {
    match &caps.readiness {
        Readiness::Unavailable(reason) => unavailable(reason),
        Readiness::Unverified => gettext(
            "Changes go through the site's elevation command; it is checked at the first change.",
        ),
        Readiness::Ready => match caps.elevation {
            Elevation::Polkit if caps.policy.admin_session => gettext(
                "Changes ask for an administrator password (polkit) once per window, kept until the window is closed, the screen is locked or 30 minutes pass without changes.",
            ),
            Elevation::Polkit => gettext("Changes ask for an administrator password (polkit)."),
            Elevation::ZfsAllow => {
                gettext("Changes run with your own rights, within what zfs allow delegates to you.")
            }
            Elevation::SudoHelper => gettext("Changes go through sudo, restricted to the helper."),
            Elevation::ForcedCommand => {
                gettext("Changes go through the SSH account dedicated to the helper.")
            }
            Elevation::Direct => gettext("Changes run with the administrator account."),
            Elevation::Custom => gettext("Changes go through the site's elevation command."),
            Elevation::None => gettext("This server is configured as read-only (no elevation)."),
        },
    }
}

/// Which operations need a ticket number on this server.
pub fn ticket_policy(policy: TicketPolicy) -> String {
    match policy {
        TicketPolicy::None => gettext("Optional"),
        TicketPolicy::Sensitive => gettext("Required for sensitive operations"),
        TicketPolicy::Changes => gettext("Required for every change"),
    }
}

pub fn operation_class(class: OperationClass) -> String {
    match class {
        OperationClass::Read => gettext("Reading"),
        OperationClass::Standard => gettext("Change"),
        OperationClass::Sensitive => gettext("Sensitive change"),
    }
}

/// An error of reading a server, in the user's language (the details
/// given by the programs stay as they wrote them).
pub fn core_error(error: &zfs_core::Error) -> String {
    use zfs_core::Error;
    match error {
        Error::ToolNotFound(program) => gettext_f(
            "The command “{}” was not found: is OpenZFS installed?",
            &[program],
        ),
        Error::Spawn { program, source } => {
            gettext_f("Could not run “{}”: {}", &[program, &source.to_string()])
        }
        Error::CommandFailed {
            program,
            code,
            stderr,
        } => {
            let code = code.map_or_else(|| "?".to_owned(), |c| c.to_string());
            gettext_f(
                "“{}” failed (exit code {}): {}",
                &[program, &code, stderr.trim()],
            )
        }
        Error::Parse {
            program,
            line,
            reason,
        } => gettext_f(
            "Unexpected output of “{}” at line {}: {}",
            &[program, &line.to_string(), reason],
        ),
        Error::Connection { host, detail } => {
            gettext_f("Cannot connect to “{}”: {}", &[host, detail])
        }
        Error::InvalidConfig { reason } => gettext_f("Invalid configuration: {}", &[reason]),
        Error::InvalidName { name, reason } => gettext_f("Invalid name “{}”: {}", &[name, reason]),
    }
}

/// Why a change failed.
pub fn action_error(error: &ActionError) -> String {
    let with = |reason: String, detail: &str| {
        if detail.is_empty() {
            reason
        } else {
            format!("{reason}\n{detail}")
        }
    };
    match error {
        ActionError::Unavailable(reason) => unavailable(reason),
        ActionError::Cancelled => gettext("Authentication was cancelled."),
        ActionError::Interrupted => gettext("The transfer was stopped. With “Keep an interrupted transfer” (-s), it can be resumed from the snapshot's Send menu, mode “Resume an interrupted transfer”."),
        ActionError::NotAuthorized(detail) => {
            with(gettext("Administrator authentication failed."), detail)
        }
        ActionError::Helper { code, detail } => {
            let reason = match code {
                ErrorCode::InvalidRequest => gettext("The request was rejected."),
                ErrorCode::InvalidName => gettext("The name is not valid."),
                ErrorCode::NotAuthorized => gettext("Administrator rights are required."),
                ErrorCode::ToolNotFound => gettext("OpenZFS is not installed."),
                ErrorCode::CommandFailed => gettext("The command failed."),
                ErrorCode::TicketRequired => {
                    gettext("This operation requires a valid ticket number.")
                }
            };
            with(reason, detail)
        }
        ActionError::Failed(detail) => with(gettext("The operation failed."), detail),
    }
}

// ----- Automation ----------------------------------------------------------

/// A frequency in minutes: “every hour”, “every 45 minutes”.
pub fn interval(minutes: u32) -> String {
    match minutes {
        15 => gettext("Every 15 minutes"),
        30 => gettext("Every 30 minutes"),
        60 => gettext("Every hour"),
        1440 => gettext("Every day"),
        10080 => gettext("Every week"),
        m if m % 1440 == 0 => gettext_f("Every {} days", &[&(m / 1440).to_string()]),
        m if m % 60 == 0 => gettext_f("Every {} hours", &[&(m / 60).to_string()]),
        m => gettext_f("Every {} minutes", &[&m.to_string()]),
    }
}

/// The retention rules that keep something: “4 latest, 24 hourly, 31 daily”.
pub fn keep(keep: &Keep) -> String {
    let rules = [
        (keep.frequent, gettext("{} latest")),
        (keep.hourly, gettext("{} hourly")),
        (keep.daily, gettext("{} daily")),
        (keep.weekly, gettext("{} weekly")),
        (keep.monthly, gettext("{} monthly")),
        (keep.yearly, gettext("{} yearly")),
    ];
    rules
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, text)| crate::i18n::fill(text, &[&n.to_string()]))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn notify_on(on: NotifyOn) -> String {
    match on {
        NotifyOn::Never => gettext("Never"),
        NotifyOn::Changes => {
            gettext("When a job fails or a problem appears, and when it is resolved")
        }
        NotifyOn::Always => gettext("After every run"),
    }
}

/// One line about a snapshot schedule.
pub fn snapshot_policy(policy: &SnapshotPolicy) -> String {
    let mut parts = vec![interval(policy.interval)];
    if policy.recursive {
        parts.push(gettext("with the datasets below"));
    }
    parts.push(gettext_f("keeps {}", &[&keep(&policy.keep)]));
    if !policy.enabled {
        parts.push(gettext("paused"));
    }
    parts.join(" · ")
}

/// One line about a replication.
pub fn replication(job: &Replication) -> String {
    let mut parts = vec![
        gettext_f("{} → {}", &[&job.source, &job.destination()]),
        interval(job.interval),
    ];
    if job.raw {
        parts.push(gettext("raw"));
    }
    if !job.enabled {
        parts.push(gettext("paused"));
    }
    parts.join(" · ")
}

/// What happened the last time a job ran.
pub fn job_state(state: Option<&JobState>) -> String {
    match state {
        None => gettext("Not run yet"),
        Some(s) if s.ok => gettext_f("OK on {}: {}", &[&date_time(s.last_run), &s.message]),
        Some(s) => {
            let mut text = gettext_f("Failed on {}: {}", &[&date_time(s.last_run), &s.message]);
            if let Some(success) = s.last_success {
                text.push(' ');
                text.push_str(&gettext_f("Last success: {}.", &[&date_time(success)]));
            }
            text
        }
    }
}

/// Whether the agent runs on the server.
pub fn agent_status(overview: &zfs_core::automation::Overview) -> String {
    if !overview.installed {
        return gettext("The agent is not installed on this server (package zfs-toolbox): nothing runs automatically.");
    }
    if !overview.timer_active {
        return gettext("The agent is installed but its timer is stopped: run “systemctl enable --now zfs-toolbox-agent.timer” on the server.");
    }
    match overview.state.last_run {
        Some(t) => gettext_f(
            "The agent runs every 15 minutes. Last run: {}.",
            &[&date_time(t)],
        ),
        None => gettext("The agent runs every 15 minutes; it has not run yet."),
    }
}

/// One sentence on the metrics exporter of a server.
pub fn exporter_status(status: &zfs_core::metrics::ExporterStatus) -> String {
    if !status.installed {
        return gettext("The exporter is not installed on this server (package zfs-toolbox).");
    }
    match (status.active, status.enabled) {
        (true, _) if zfs_core::metrics::is_loopback(&status.listen) => gettext_f(
            "Serving the metrics at http://{}/metrics (from this server only).",
            &[&status.listen],
        ),
        (true, _) => gettext_f(
            "Serving the metrics at http://{}/metrics (reachable from the network).",
            &[&status.listen],
        ),
        (false, true) => gettext("The exporter is enabled but not running: see “journalctl -u zfs-toolbox-exporter” on the server."),
        (false, false) => gettext("Off. Start it to let Prometheus collect the state of the pools, disks, scrubs, datasets, snapshots, ARC and automation."),
    }
}

/// One problem found by the health checks: `tank: 85% full (limit 80%)`.
pub fn problem(problem: &Problem) -> String {
    let text = match problem {
        Problem::PoolHealth { state, .. } => gettext_f(
            "the pool is {}",
            &[&health(&Health::parse(state)).to_lowercase()],
        ),
        Problem::DeviceErrors {
            errors,
            data_errors,
            ..
        } => match (errors, data_errors) {
            (0, _) => gettext("data errors (zpool status -v lists the files)"),
            (n, false) => gettext_f(
                "{} read, write or checksum error(s) on the disks",
                &[&n.to_string()],
            ),
            (n, true) => gettext_f(
                "{} error(s) on the disks, and data errors",
                &[&n.to_string()],
            ),
        },
        Problem::Capacity { percent, limit, .. } => gettext_f(
            "pool {}% full (raw, limit: {}%)",
            &[&percent.to_string(), &limit.to_string()],
        ),
        Problem::Space {
            limited_by,
            percent,
            available,
            limit,
            critical,
            ..
        } => {
            let args: [&str; 3] = [&percent.to_string(), &size(*available), &limit.to_string()];
            match (limited_by.as_str(), critical) {
                ("pool", false) => gettext_f(
                    "{}% of the space usable by the datasets used, {} left (warning from {}%)",
                    &args,
                ),
                ("pool", true) => gettext_f(
                    "{}% of the space usable by the datasets used, {} left (critical from {}%)",
                    &args,
                ),
                (_, false) => gettext_f("{}% of its quota used, {} left (warning from {}%)", &args),
                (_, true) => gettext_f("{}% of its quota used, {} left (critical from {}%)", &args),
            }
        }
        Problem::Scrub {
            days: Some(days),
            limit,
            ..
        } => gettext_f(
            "last scrub {} days ago (limit: {} days)",
            &[&days.to_string(), &limit.to_string()],
        ),
        Problem::Scrub { days: None, .. } => gettext("never scrubbed"),
    };
    format!("{}: {text}", problem.subject())
}

/// The health checks that run, in one line.
pub fn alerts(alerts: &Alerts) -> String {
    let mut parts = Vec::new();
    if alerts.pool_health {
        parts.push(gettext("pool state"));
    }
    if alerts.device_errors {
        parts.push(gettext("disk errors"));
    }
    if alerts.capacity > 0 {
        parts.push(gettext_f(
            "raw pool fill above {}%",
            &[&alerts.capacity.to_string()],
        ));
    }
    match (alerts.space_warning, alerts.space_critical) {
        (0, 0) => {}
        (w, 0) => parts.push(gettext_f("usable space above {}%", &[&w.to_string()])),
        (0, c) => parts.push(gettext_f(
            "usable space above {}% (critical)",
            &[&c.to_string()],
        )),
        (w, c) => parts.push(gettext_f(
            "usable space above {}% (critical: {}%)",
            &[&w.to_string(), &c.to_string()],
        )),
    }
    if alerts.scrub_days > 0 {
        parts.push(gettext_f(
            "scrub older than {} days",
            &[&alerts.scrub_days.to_string()],
        ));
    }
    if parts.is_empty() {
        gettext("No check")
    } else {
        parts.join(", ")
    }
}

/// Whether this desktop shows the problems of a server.
pub fn desktop_status(followed: bool, timer_active: bool, paused: bool) -> String {
    match (followed, timer_active, paused) {
        (false, _, _) => gettext("Not shown on this desktop."),
        (true, _, true) => gettext("Paused: ZFS Toolbox was quit with “Quit and stop the desktop notifications”. Open it again, or choose “Show on this desktop”, to resume."),
        (true, true, false) => gettext("Shown on this desktop (checked every 5 minutes)."),
        (true, false, false) => gettext("Followed, but the user timer zfs-toolbox-notify.timer is not running: choose “Show on this desktop” again, or run “systemctl --user enable --now zfs-toolbox-notify.timer”."),
    }
}

/// Offered when the window is closed while this desktop follows no
/// server: the icon in the notification area needs one.
pub fn tray_offer(server: &str) -> String {
    gettext_f(
        "ZFS Toolbox stays in the notification area only while this desktop follows servers, and none is followed yet. Follow {} now? Its problems will then be shown on this desktop, even when ZFS Toolbox is closed, and the icon will stay in the top bar. You can change this later on the Automation page, in “Desktop notifications”.",
        &[server],
    )
}

/// How the application starts when it is opened.
pub fn start_mode(start_hidden: bool) -> String {
    if start_hidden {
        gettext("In the notification area only (when a server is followed)")
    } else {
        gettext("With its window")
    }
}

/// Whether ZFS Toolbox can stay in the notification area.
pub fn tray_status(available: bool) -> String {
    if available {
        gettext("Available: while this desktop follows servers, ZFS Toolbox stays there when its window is closed, and starts there at login. Right-click its icon to open the window or to quit. Quitting keeps the desktop notifications; “Quit and stop the desktop notifications” pauses them until ZFS Toolbox is opened again. The agents and the metrics exporters of the servers keep running.")
    } else {
        gettext("Not available on this desktop: the notifications still work, but closing the window quits ZFS Toolbox. On GNOME, install and enable the AppIndicator extension (package gnome-shell-extension-appindicator); Ubuntu has it already.")
    }
}

/// The space of a pool as its datasets see it: `1.11 TiB available (71%
/// used)`.
pub fn pool_available(space: &PoolSpace) -> String {
    gettext_f(
        "{} available ({} used)",
        &[&size(space.available), &percent(f32::from(space.percent()))],
    )
}

/// The space of a pool in one line: what its datasets can still use when
/// known, else the raw allocation.
pub fn pool_summary(pool: &zfs_core::pool::Pool, datasets: Option<&[Dataset]>) -> String {
    match datasets.and_then(|d| zfs_core::space::pool_space(pool, d)) {
        Some(space) => pool_available(&space),
        None => gettext_f("{} used of {}", &[&size(pool.allocated), &size(pool.size)]),
    }
}

/// The raw free space of a pool, and what is set aside from it.
pub fn pool_raw_free(space: &PoolSpace) -> String {
    if space.set_aside == 0 {
        size(space.raw_free)
    } else {
        gettext_f(
            "{}, of which {} set aside",
            &[&size(space.raw_free), &size(space.set_aside)],
        )
    }
}

/// Why the free space of the pool and what the datasets can use differ.
pub fn pool_set_aside_help() -> String {
    gettext("The gap with what the datasets can use is set aside: reservations of datasets and volumes (refreservation, reservation), the space ZFS keeps back for itself (about 3%) and, on RAIDZ, the parity.")
}

/// The problems present on a server, one per line, with their start.
pub fn active_alerts(state: &zfs_core::automation::AgentState) -> Vec<String> {
    state
        .alerts
        .values()
        .map(|a| {
            gettext_f(
                "{} (since {})",
                &[&problem(&a.problem), &date_time(a.since)],
            )
        })
        .collect()
}

/// The overall state of the pools of a server, in one sentence.
pub fn tone_summary(tone: Tone) -> String {
    match tone {
        Tone::Neutral => gettext("No pool to check."),
        Tone::Good => gettext("Everything is fine: the pools are healthy and have room."),
        Tone::Warning => gettext("Some points need attention (in orange below)."),
        Tone::Danger => gettext("Danger: a pool or its data needs action now (in red below)."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_age_is_given_when_it_is_the_reason() {
        let limits = Alerts::default();
        let now = zfs_core::metrics::scan_end("x on Mon Dec  1 00:00:00 2026").unwrap();
        let recent =
            Scan::parse("scrub repaired 0B in 00:01:23 with 0 errors on Sun Nov 30 00:25:24 2026");
        assert_eq!(
            scan_with_age(Some(&recent), &limits, now),
            "Last scrub finished"
        );
        let old =
            Scan::parse("scrub repaired 0B in 00:01:23 with 0 errors on Sun Sep  7 00:25:24 2026");
        assert_eq!(
            scan_with_age(Some(&old), &limits, now),
            "Last scrub finished, 84 days ago (more than 35)"
        );
        let off = Alerts {
            scrub_days: 0,
            ..limits
        };
        assert_eq!(scan_with_age(Some(&old), &off, now), "Last scrub finished");
    }

    #[test]
    fn english_fallback_formats() {
        // Without translations loaded, labels stay in English.
        assert_eq!(size(1536), "1.50 KiB");
        assert_eq!(percent(45.0), "45%");
        assert_eq!(percent(23.96), "24.0%");
        assert_eq!(scan(None), "Never scrubbed");
        assert_eq!(
            property_source(&Source::Inherited("tank".into())),
            "inherited from tank"
        );
    }

    #[test]
    fn describes_the_space() {
        let space = PoolSpace {
            used: 3 << 40,
            available: 1 << 40,
            raw_free: 2 << 40,
            set_aside: 1 << 40,
        };
        assert_eq!(pool_available(&space), "1.00 TiB available (75% used)");
        assert_eq!(
            pool_raw_free(&space),
            "2.00 TiB, of which 1.00 TiB set aside"
        );
        let problem = Problem::Space {
            pool: "tank".into(),
            dataset: "tank/home".into(),
            limited_by: "quota".into(),
            percent: 95,
            available: 1 << 30,
            limit: 90,
            critical: true,
        };
        assert_eq!(
            self::problem(&problem),
            "tank/home: 95% of its quota used, 1.00 GiB left (critical from 90%)"
        );
        assert_eq!(
            alerts(&Alerts::default()),
            "pool state, disk errors, raw pool fill above 80%, usable space above 80% (critical: 90%), scrub older than 35 days"
        );
    }

    #[test]
    fn formats_dates() {
        assert!(!date_time(1_764_365_445).is_empty());
    }
}
