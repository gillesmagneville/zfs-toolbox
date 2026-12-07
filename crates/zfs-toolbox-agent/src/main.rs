// SPDX-License-Identifier: GPL-3.0-only
//! `zfs-toolbox-agent`: runs the automation of ZFS Toolbox on a server.
//!
//! Started as root every 15 minutes by `zfs-toolbox-agent.timer` (and on
//! demand from the application, through the helper). Each run:
//! 1. takes the scheduled snapshots that are due, then applies their
//!    retention (only to the agent's own `ztb-…` snapshots, never to held
//!    ones);
//! 2. runs the replications that are due: incremental `zfs send | zfs
//!    receive`, locally or over SSH, resumable, with a hold that keeps the
//!    base snapshot on the source, then retention on the receiving side;
//! 3. checks the health of the pools (state, disk errors, space, age of
//!    the last scrub) against the limits of `[alerts]`;
//! 4. writes what happened to `/var/lib/zfs-toolbox/agent-state.json`,
//!    the audit log and the journal, and sends the notifications.
//!
//! `zfs-toolbox-agent --dry-run` shows what would be done;
//! `zfs-toolbox-agent --test-notify` sends a test message.

use std::io::Write;
use std::process::{Command as Process, ExitCode, Stdio};

use gettextrs::gettext;
use zfs_core::alerts::{self, Transition};
use zfs_core::automation::{
    self, is_due, is_ours, job_key, parse_points, plan_transfer, snapshot_name, to_destroy,
    AgentState, Automation, Candidate, JobKind, JobState, Keep, NotifyOn, Point, Replication,
    SnapshotPolicy, Transfer, AUTOMATION_FILE, STATE_FILE, WEBHOOK_FILE,
};
use zfs_core::command::{Command, Tool};
use zfs_core::helper::{rfc3339, AuditRecord, HelperPolicy, DEFAULT_AUDIT_LOG, POLICY_FILE};
use zfs_core::runner::{LocalRunner, Runner, SshRunner};
use zfs_toolbox_common::i18n::{self, gettext_f};
use zfs_toolbox_common::labels;

fn now() -> i64 {
    // For tests only: runs the agent as if it were that time.
    if let Some(t) = std::env::var("ZFS_TOOLBOX_AGENT_NOW")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return t;
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn zfs(args: Vec<String>) -> Command {
    Command {
        tool: Tool::Zfs,
        args,
    }
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// One line per error, for the state file and the notifications.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Agent {
    dry_run: bool,
    now: i64,
    /// What was done, for the journal and the audit log.
    done: Vec<String>,
}

impl Agent {
    /// Runs a command that changes something (not in a dry run).
    fn change(&mut self, runner: &dyn Runner, command: Command) -> Result<(), String> {
        let line = format!("{} {}", command.tool.program(), command.args.join(" "));
        println!(
            "{}{line} ({})",
            if self.dry_run { "[dry run] " } else { "" },
            runner.location()
        );
        if !self.dry_run {
            runner.run(&command).map_err(|e| one_line(&e.to_string()))?;
        }
        self.done.push(format!("{line} ({})", runner.location()));
        Ok(())
    }

    /// The agent's snapshots of a dataset, with GUID and holds, or `None`
    /// when the dataset does not exist.
    fn points(
        &self,
        runner: &dyn Runner,
        dataset: &str,
    ) -> Result<Option<Vec<(Point, u32)>>, String> {
        let list = zfs([
            "list",
            "-H",
            "-p",
            "-t",
            "snapshot",
            "-o",
            "name,guid,creation,userrefs",
            "-d",
            "1",
            dataset,
        ]
        .map(str::to_owned)
        .to_vec());
        match runner.run(&list) {
            Ok(text) => parse_points(&text).map(Some).map_err(|e| e.to_string()),
            Err(e) if e.to_string().contains("does not exist") => Ok(None),
            Err(e) => Err(one_line(&e.to_string())),
        }
    }

    fn snapshot(
        &mut self,
        runner: &dyn Runner,
        dataset: &str,
        recursive: bool,
        points: &[(Point, u32)],
        interval: u32,
    ) -> Result<Option<String>, String> {
        let newest = points
            .iter()
            .filter(|(p, _)| is_ours(&p.name))
            .map(|(p, _)| p.creation)
            .max();
        if !is_due(newest, interval, self.now) {
            return Ok(None);
        }
        let name = snapshot_name(self.now);
        let mut args = words(&["snapshot"]);
        if recursive {
            args.push("-r".into());
        }
        args.push(format!("{dataset}@{name}"));
        self.change(runner, zfs(args))?;
        Ok(Some(name))
    }

    /// Applies the retention; returns how many snapshots were destroyed.
    fn prune(
        &mut self,
        runner: &dyn Runner,
        dataset: &str,
        recursive: bool,
        points: &[(Point, u32)],
        keep: &Keep,
    ) -> Result<usize, String> {
        let candidates: Vec<Candidate> = points
            .iter()
            .map(|(p, holds)| Candidate {
                name: p.name.clone(),
                creation: p.creation,
                holds: *holds,
            })
            .collect();
        let destroy = to_destroy(&candidates, keep);
        for name in &destroy {
            let mut args = words(&["destroy"]);
            if recursive {
                args.push("-r".into());
            }
            args.push(format!("{dataset}@{name}"));
            self.change(runner, zfs(args))?;
        }
        Ok(destroy.len())
    }

    fn run_policy(&mut self, policy: &SnapshotPolicy) -> Result<String, String> {
        let runner = LocalRunner;
        let points = self
            .points(&runner, &policy.dataset)?
            .ok_or_else(|| gettext_f("The dataset {} does not exist.", &[&policy.dataset]))?;
        let created = self.snapshot(
            &runner,
            &policy.dataset,
            policy.recursive,
            &points,
            policy.interval,
        )?;
        let mut points = points;
        if let Some(name) = &created {
            points.push((
                Point {
                    name: name.clone(),
                    guid: 0,
                    creation: self.now,
                },
                0,
            ));
        }
        let destroyed = self.prune(
            &runner,
            &policy.dataset,
            policy.recursive,
            &points,
            &policy.keep,
        )?;
        Ok(summary(created.as_deref(), destroyed))
    }

    fn run_replication(
        &mut self,
        job: &Replication,
        config: &Automation,
    ) -> Result<String, String> {
        let source = LocalRunner;
        let remote = job.ssh_target().map(SshRunner::new);
        let target: &dyn Runner = match &remote {
            Some(runner) => runner,
            None => &LocalRunner,
        };
        let mut points = self
            .points(&source, &job.source)?
            .ok_or_else(|| gettext_f("The dataset {} does not exist.", &[&job.source]))?;

        // Without a schedule of its own, the source gets its snapshots from
        // the replication, at the replication's pace.
        let scheduled = config.policy(&job.source).is_some_and(|p| p.enabled);
        if !scheduled {
            if let Some(name) =
                self.snapshot(&source, &job.source, job.recursive, &points, job.interval)?
            {
                points.push((
                    Point {
                        name,
                        guid: 0,
                        creation: self.now,
                    },
                    0,
                ));
                if !self.dry_run {
                    points = self.points(&source, &job.source)?.unwrap_or_default();
                }
            }
        }

        let resumed = self.resume(job, target)?;
        let ours: Vec<Point> = points
            .iter()
            .filter(|(p, _)| is_ours(&p.name))
            .map(|(p, _)| p.clone())
            .collect();
        let remote_points = self.points(target, &job.target)?;
        let remote_list: Option<Vec<Point>> = remote_points
            .as_ref()
            .map(|list| list.iter().map(|(p, _)| p.clone()).collect());
        let transfer = plan_transfer(&ours, remote_list.as_deref());
        let sent = match &transfer {
            Transfer::Nothing => None,
            Transfer::NoCommonBase => {
                return Err(gettext_f(
                    "{} and {} have no snapshot in common: the target was not filled by this replication. Rename or destroy it to start again.",
                    &[&job.source, &job.destination()],
                ))
            }
            Transfer::Full { snapshot } => {
                self.send(job, target, None, snapshot)?;
                Some(snapshot.clone())
            }
            Transfer::Incremental { from, to } => {
                self.send(job, target, Some(from), to)?;
                Some(to.clone())
            }
        };

        if let Some(base) = &sent {
            self.move_hold(job, &source, &points, base)?;
        }
        if !scheduled && !self.dry_run {
            let points = self.points(&source, &job.source)?.unwrap_or_default();
            self.prune(&source, &job.source, job.recursive, &points, &job.keep)?;
        }
        let mut destroyed = 0;
        if !self.dry_run {
            if let Some(points) = self.points(target, &job.target)? {
                destroyed = self.prune(target, &job.target, job.recursive, &points, &job.keep)?;
            }
        }
        Ok(match (resumed, sent) {
            (_, Some(snapshot)) => {
                let mut text = gettext_f("Sent {} to {}.", &[&snapshot, &job.destination()]);
                if destroyed > 0 {
                    text.push(' ');
                    text.push_str(&gettext_f(
                        "{} old snapshots removed on the target.",
                        &[&destroyed.to_string()],
                    ));
                }
                text
            }
            (true, None) => gettext("Interrupted transfer completed."),
            (false, None) => gettext("Up to date."),
        })
    }

    /// Finishes an interrupted transfer first, if the target kept a resume
    /// token (`zfs receive -s`).
    fn resume(&mut self, job: &Replication, target: &dyn Runner) -> Result<bool, String> {
        let get = zfs(words(&[
            "get",
            "-H",
            "-p",
            "-o",
            "value",
            "receive_resume_token",
            &job.target,
        ]));
        let token = match target.run(&get) {
            Ok(text) => text.trim().to_owned(),
            Err(_) => return Ok(false),
        };
        if token.is_empty() || token == "-" {
            return Ok(false);
        }
        let send = words(&["send", "-t", &token]);
        self.pipe(job, send, &format!("{} (resume)", job.source))?;
        Ok(true)
    }

    fn send(
        &mut self,
        job: &Replication,
        _target: &dyn Runner,
        from: Option<&str>,
        to: &str,
    ) -> Result<(), String> {
        let mut args = words(&["send"]);
        if job.raw {
            args.push("-w".into());
        }
        if job.recursive {
            args.push("-R".into());
        }
        if let Some(from) = from {
            args.push("-I".into());
            args.push(format!("@{from}"));
        }
        args.push(format!("{}@{to}", job.source));
        self.pipe(job, args, &format!("{}@{to}", job.source))
    }

    /// `zfs send … | zfs receive -s -u <target>`, the receiving end being
    /// local or behind `ssh`.
    fn pipe(&mut self, job: &Replication, send: Vec<String>, what: &str) -> Result<(), String> {
        let receive = words(&["receive", "-s", "-u", &job.target]);
        let line = format!(
            "zfs {} | zfs {} ({})",
            send.join(" "),
            receive.join(" "),
            job.destination()
        );
        println!("{}{line}", if self.dry_run { "[dry run] " } else { "" });
        self.done.push(line);
        if self.dry_run {
            return Ok(());
        }
        let zfs_path = Tool::Zfs
            .locate()
            .ok_or_else(|| gettext("The zfs command was not found."))?;
        let mut sender = Process::new(&zfs_path)
            .args(&send)
            .env("LC_ALL", zfs_core::runner::COMMAND_LOCALE)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("zfs send: {e}"))?;
        let stream = sender.stdout.take().expect("piped");
        let mut receiver = match job.ssh_target() {
            None => {
                let mut p = Process::new(&zfs_path);
                p.args(&receive);
                p
            }
            Some(target) => {
                let ssh = SshRunner::new(target);
                let mut p = Process::new("ssh");
                p.args(ssh.ssh_args())
                    .arg(SshRunner::remote_command(&zfs(receive)));
                p
            }
        };
        let receiver = receiver
            .env("LC_ALL", zfs_core::runner::COMMAND_LOCALE)
            .stdin(stream)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("zfs receive: {e}"))?;
        let received = receiver.wait_with_output().map_err(|e| e.to_string())?;
        let sent = sender.wait_with_output().map_err(|e| e.to_string())?;
        if !received.status.success() || !sent.status.success() {
            let mut detail = String::new();
            for (label, out) in [("send", &sent.stderr), ("receive", &received.stderr)] {
                let text = String::from_utf8_lossy(out);
                if !text.trim().is_empty() {
                    detail.push_str(&format!("{label}: {} ", one_line(&text)));
                }
            }
            return Err(gettext_f(
                "Transfer of {} failed: {}",
                &[what, detail.trim()],
            ));
        }
        Ok(())
    }

    /// Moves the job's hold to the new base, so that retention on the
    /// source never destroys the snapshot the next transfer starts from.
    fn move_hold(
        &mut self,
        job: &Replication,
        source: &dyn Runner,
        points: &[(Point, u32)],
        base: &str,
    ) -> Result<(), String> {
        let tag = job.hold_tag();
        let flag = |args: &mut Vec<String>| {
            if job.recursive {
                args.push("-r".into());
            }
        };
        let mut args = words(&["hold"]);
        flag(&mut args);
        args.push(tag.clone());
        args.push(format!("{}@{base}", job.source));
        if let Err(e) = self.change(source, zfs(args)) {
            // Already held by an earlier run that stopped half-way.
            if !e.contains("tag already exists") {
                return Err(e);
            }
        }
        for (point, holds) in points {
            if *holds == 0 || point.name == base || !is_ours(&point.name) {
                continue;
            }
            let mut args = words(&["release"]);
            flag(&mut args);
            args.push(tag.clone());
            args.push(format!("{}@{}", job.source, point.name));
            // Another job's hold, or none of ours: nothing to release.
            let _ = self.change(source, zfs(args));
        }
        Ok(())
    }
}

fn summary(created: Option<&str>, destroyed: usize) -> String {
    let mut parts = Vec::new();
    if let Some(name) = created {
        parts.push(gettext_f("Snapshot {} taken.", &[name]));
    }
    if destroyed > 0 {
        parts.push(gettext_f(
            "{} old snapshots removed.",
            &[&destroyed.to_string()],
        ));
    }
    if parts.is_empty() {
        gettext("Nothing due.")
    } else {
        parts.join(" ")
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_owned())
        .unwrap_or_else(|_| "localhost".to_owned())
}

/// Writes a file atomically, readable by everyone (the interfaces read
/// the state without administrator rights).
fn write_public(path: &str, content: &str) -> std::io::Result<()> {
    let path = std::path::Path::new(path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("new");
    std::fs::write(&temporary, content)?;
    std::fs::rename(&temporary, path)
}

fn audit(log: &str, operation: &str, targets: Vec<String>, outcome: &str, detail: String) {
    let record = AuditRecord {
        time: rfc3339(now()),
        operator_uid: Some(0),
        operator: Some("root".into()),
        via: "agent".into(),
        operation: operation.into(),
        class: None,
        targets,
        ticket: None,
        outcome: outcome.into(),
        detail,
    };
    let Ok(line) = serde_json::to_string(&record) else {
        return;
    };
    use std::os::unix::fs::OpenOptionsExt;
    let opened = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(log);
    match opened {
        Ok(mut file) => {
            let _ = writeln!(file, "{line}");
        }
        Err(e) => eprintln!("{log}: {e}"),
    }
}

/// One finished job, for the notifications.
struct Report {
    title: String,
    ok: bool,
    message: String,
    changed: bool,
}

/// Sends the reports by e-mail and to the webhook. `test` sends them
/// whatever the configuration says, and fails when nothing could be sent.
fn notify(config: &Automation, reports: &[Report], test: bool) -> Result<Vec<String>, String> {
    let notify = &config.notify;
    let wanted: Vec<&Report> = reports
        .iter()
        .filter(|r| match notify.on {
            _ if test => true,
            NotifyOn::Never => false,
            NotifyOn::Changes => r.changed,
            NotifyOn::Always => true,
        })
        .collect();
    let mut sent = Vec::new();
    if wanted.is_empty() {
        return Ok(sent);
    }
    let mut errors = Vec::new();
    let host = hostname();
    let failures = wanted.iter().filter(|r| !r.ok).count();
    let subject = if test {
        gettext_f("[ZFS Toolbox] {}: test message", &[&host])
    } else if failures > 0 {
        gettext_f(
            "[ZFS Toolbox] {}: {} problem(s)",
            &[&host, &failures.to_string()],
        )
    } else {
        gettext_f("[ZFS Toolbox] {}: automation report", &[&host])
    };
    let mut body = String::new();
    for r in &wanted {
        let status = if r.ok {
            gettext("OK")
        } else {
            gettext("FAILED")
        };
        body.push_str(&format!("{status} · {}\n  {}\n", r.title, r.message));
    }

    if let Some(email) = &notify.email {
        let message = format!(
            "To: {email}\nSubject: {subject}\nContent-Type: text/plain; charset=utf-8\n\n{body}"
        );
        let sendmail = ["/usr/sbin/sendmail", "/usr/lib/sendmail"]
            .into_iter()
            .find(|p| std::path::Path::new(p).is_file());
        match sendmail {
            None => errors.push(gettext(
                "sendmail was not found (install a mail transfer agent such as postfix or msmtp-mta): no e-mail sent.",
            )),
            Some(program) => match feed(Process::new(program).args(["-t", "-oi"]), &message) {
                Ok(()) => sent.push(gettext_f("E-mail sent to {}.", &[email])),
                Err(e) => errors.push(format!("sendmail: {e}")),
            },
        }
    }

    if let Ok(url) = std::fs::read_to_string(WEBHOOK_FILE) {
        let url = url.trim();
        if automation::validate_webhook(url).is_ok() {
            let payload = serde_json::json!({
                "host": host,
                "subject": subject,
                "text": format!("{subject}\n{body}"),
                "failures": failures,
            })
            .to_string();
            // Given on standard input, so that the URL and its token never
            // show in the process list.
            let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let config = format!(
                "url = \"{}\"\nheader = \"Content-Type: application/json\"\ndata = \"{}\"\nmax-time = 20\nfail\nsilent\nshow-error\n",
                quote(url),
                quote(&payload)
            );
            match feed(Process::new("curl").args(["-K", "-"]), &config) {
                Ok(()) => sent.push(gettext("Posted to the webhook.")),
                Err(e) => errors.push(format!("webhook: {e}")),
            }
        }
    }
    for e in &errors {
        eprintln!("{e}");
    }
    if test && (sent.is_empty() || !errors.is_empty()) {
        if errors.is_empty() {
            errors.push(gettext(
                "No e-mail address and no webhook are set: nothing was sent.",
            ));
        }
        return Err(errors.join("\n"));
    }
    Ok(sent)
}

/// Runs the health checks, updates `state` and returns the reports of
/// what changed (and, for the "after every run" setting, of what stays).
fn check_health(
    config: &Automation,
    previous: &AgentState,
    state: &mut AgentState,
    now: i64,
) -> Vec<Report> {
    let runner = LocalRunner;
    let pools = match zfs_core::pool::list(&runner) {
        Ok(pools) => pools,
        Err(e) => {
            // ZFS not loaded: keep what was known.
            eprintln!("zpool list: {e}");
            state.alerts = previous.alerts.clone();
            state.pools_seen = previous.pools_seen.clone();
            return Vec::new();
        }
    };
    let statuses = zfs_core::status::status(&runner).unwrap_or_default();
    let datasets = zfs_core::dataset::list(&runner)
        .map_err(|e| eprintln!("zfs list: {e}"))
        .ok();
    state.pools_seen = pools
        .iter()
        .map(|p| {
            let seen = previous.pools_seen.get(&p.name).copied().unwrap_or(now);
            (p.name.clone(), seen)
        })
        .collect();
    let evaluation = alerts::evaluate(
        &config.alerts,
        &pools,
        &statuses,
        datasets.as_deref(),
        now,
        zfs_core::metrics::utc_offset(&runner),
        &state.pools_seen,
    );
    let (mut active, changes) = alerts::update(&previous.alerts, &evaluation, now);
    if datasets.is_none() {
        // The space could not be read: keep what was known.
        for (key, before) in &previous.alerts {
            if matches!(before.problem, alerts::Problem::Space { .. }) {
                active.insert(key.clone(), before.clone());
            }
        }
    }
    let mut reports = Vec::new();
    for change in &changes {
        let (problem, ok) = match change {
            Transition::Raised(p) => (p, false),
            Transition::Cleared(p) => (p, true),
        };
        let message = if ok {
            gettext("Resolved.")
        } else {
            gettext("New problem.")
        };
        println!(
            "{} {}: {message}",
            if ok { "ok" } else { "ALERT" },
            labels::problem(problem)
        );
        reports.push(Report {
            title: labels::problem(problem),
            ok,
            message,
            changed: true,
        });
    }
    let raised: Vec<String> = changes
        .iter()
        .filter_map(|c| match c {
            Transition::Raised(p) => Some(p.key()),
            Transition::Cleared(_) => None,
        })
        .collect();
    for a in active.values() {
        if !raised.contains(&a.problem.key()) {
            reports.push(Report {
                title: labels::problem(&a.problem),
                ok: false,
                message: gettext_f("Present since {}.", &[&labels::date_time(a.since)]),
                changed: false,
            });
        }
    }
    state.alerts = active;
    reports
}

fn feed(process: &mut Process, input: &str) -> Result<(), String> {
    let mut child = process
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(one_line(&String::from_utf8_lossy(&out.stderr)))
    }
}

fn main() -> ExitCode {
    i18n::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dry_run = args.iter().any(|a| a == "--dry-run" || a == "-n");
    let test = args.iter().any(|a| a == "--test-notify");
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("Usage: zfs-toolbox-agent [--dry-run | --test-notify]\n\nRuns the automation configured in {AUTOMATION_FILE}.");
        return ExitCode::SUCCESS;
    }

    let config = match std::fs::read_to_string(AUTOMATION_FILE) {
        Ok(text) => match Automation::parse(&text) {
            Ok(config) => config,
            Err(e) => {
                eprintln!("{AUTOMATION_FILE}: {e}");
                return ExitCode::FAILURE;
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Automation::default(),
        Err(e) => {
            eprintln!("{AUTOMATION_FILE}: {e}");
            return ExitCode::FAILURE;
        }
    };
    if test {
        let report = Report {
            title: gettext("Test message"),
            ok: true,
            message: gettext("The notifications of ZFS Toolbox reach you."),
            changed: true,
        };
        return match notify(&config, &[report], true) {
            Ok(sent) => {
                println!("{}", sent.join("\n"));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    let audit_log = std::fs::read_to_string(POLICY_FILE)
        .ok()
        .and_then(|t| HelperPolicy::parse(&t).ok())
        .map_or(DEFAULT_AUDIT_LOG.to_owned(), |p| p.audit_log);
    let previous = std::fs::read_to_string(STATE_FILE)
        .ok()
        .and_then(|t| AgentState::parse(&t).ok())
        .unwrap_or_default();

    let mut agent = Agent {
        dry_run,
        now: now(),
        done: Vec::new(),
    };
    let mut state = AgentState {
        last_run: Some(agent.now),
        ..AgentState::default()
    };
    let mut reports = Vec::new();

    let jobs: Vec<(JobKind, String, String)> = config
        .snapshots
        .iter()
        .filter(|p| p.enabled)
        .map(|p| {
            (
                JobKind::Snapshot,
                p.dataset.clone(),
                gettext_f("Snapshots of {}", &[&p.dataset]),
            )
        })
        .chain(config.replications.iter().filter(|r| r.enabled).map(|r| {
            (
                JobKind::Replication,
                r.name.clone(),
                gettext_f(
                    "Replication {} ({} → {})",
                    &[&r.name, &r.source, &r.destination()],
                ),
            )
        }))
        .collect();

    for (kind, id, title) in jobs {
        agent.done.clear();
        let result = match kind {
            JobKind::Snapshot => agent.run_policy(config.policy(&id).expect("listed")),
            JobKind::Replication => {
                agent.run_replication(config.replication(&id).expect("listed"), &config)
            }
        };
        let ok = result.is_ok();
        let message = match &result {
            Ok(m) | Err(m) => m.clone(),
        };
        println!("{} {title}: {message}", if ok { "ok" } else { "FAILED" });
        let key = job_key(kind, &id);
        let before = previous.jobs.get(&key);
        if !dry_run && (!agent.done.is_empty() || !ok) {
            let operation = match kind {
                JobKind::Snapshot => "agent-snapshot",
                JobKind::Replication => "agent-replication",
            };
            let outcome = if ok { "ok" } else { "command-failed" };
            let detail = if ok {
                agent.done.join("; ")
            } else {
                message.clone()
            };
            audit(&audit_log, operation, vec![id.clone()], outcome, detail);
        }
        reports.push(Report {
            title,
            ok,
            message: message.clone(),
            changed: before.map_or(!ok, |b| b.ok != ok),
        });
        let last_success = if ok {
            Some(agent.now)
        } else {
            before.and_then(|b| b.last_success)
        };
        state.jobs.insert(
            key,
            JobState {
                last_run: agent.now,
                ok,
                message,
                last_success,
            },
        );
    }

    let job_failures = reports.iter().any(|r| !r.ok);
    reports.extend(check_health(&config, &previous, &mut state, agent.now));
    if dry_run {
        return ExitCode::SUCCESS;
    }
    let text = serde_json::to_string_pretty(&state).unwrap_or_default();
    if let Err(e) = write_public(STATE_FILE, &text) {
        eprintln!("{STATE_FILE}: {e}");
    }
    let _ = notify(&config, &reports, false);
    // A problem of a pool is reported, not a failure of the agent.
    if !job_failures {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
