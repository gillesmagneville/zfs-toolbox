// SPDX-License-Identifier: GPL-3.0-only
//! How changes reach a server, and which ones are possible there.
//!
//! The elevation configured for a server ([`Elevation`]) gives a route:
//!
//! - `none`: read-only, no change is offered;
//! - `zfs-allow`: `zfs` runs as the user, within the permissions delegated
//!   with `zfs allow`; pool changes and mounting are not possible;
//! - every other elevation starts `zfs-toolbox-helper` with administrator
//!   rights (through `pkexec`, `sudo -n`, a forced-command SSH account, the
//!   site's command, or directly for root), which checks the request,
//!   enforces the ticket policy and writes the audit log.
//!
//! [`Capabilities::probe`] finds out, before anything is offered, whether
//! the route works on the server, so that the interfaces can grey out what
//! is impossible and say why.

use std::collections::{BTreeMap, BTreeSet};

use crate::helper::{
    AuditRecord, Envelope, ErrorCode, HelperPolicy, Response, HELPER_PATH, POLICY_FILE,
};
use crate::ops::{OperationClass, Request, Step};
use crate::runner::Runner;
use crate::server::{Elevation, Server};
use crate::Error;

/// Why an operation cannot be offered on a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// The server is configured without elevation.
    ReadOnly,
    /// Polkit only works on this computer.
    PolkitNeedsLocal,
    /// A forced-command account only exists over SSH.
    ForcedCommandNeedsSsh,
    /// A program is missing (`pkexec`, `sudo`, the helper...).
    Missing(String),
    /// `sudo -n` does not allow the helper without a password.
    SudoRefused(String),
    /// `direct` elevation, but the account is not root.
    NotRoot,
    /// The helper could not be reached or answered with an error.
    HelperFailed(String),
    /// The server could not be checked (connection...).
    ProbeFailed(String),
    /// Cannot be delegated with `zfs allow` (pool changes, mounting...).
    NotDelegable,
    /// A `zfs allow` permission is missing.
    MissingPermission { permission: String, dataset: String },
}

/// How changes are made on a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    ReadOnly,
    /// `zfs` as the user, with `zfs allow` permissions.
    Delegated,
    /// The helper, started by this command line.
    Helper(Vec<String>),
}

impl Route {
    pub fn for_server(server: &Server) -> Route {
        let helper = HELPER_PATH.to_owned();
        match server.elevation {
            Elevation::None => Route::ReadOnly,
            Elevation::ZfsAllow => Route::Delegated,
            Elevation::Polkit => Route::Helper(vec!["pkexec".into(), helper]),
            Elevation::SudoHelper => Route::Helper(vec!["sudo".into(), "-n".into(), helper]),
            // The account's forced command ignores the requested command.
            Elevation::ForcedCommand => Route::Helper(vec!["zfs-toolbox-helper".into()]),
            Elevation::Direct => Route::Helper(vec![helper]),
            Elevation::Custom => {
                let mut argv: Vec<String> = server
                    .elevation_command
                    .as_deref()
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                argv.push(helper);
                Route::Helper(argv)
            }
        }
    }
}

/// Whether the route of a server works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    /// Cannot be checked without side effects (the site's command may ask
    /// for a password): tried at the first change.
    Unverified,
    Unavailable(Unavailable),
}

/// Who the user is on the server, and what `zfs allow` gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Delegation {
    pub user: String,
    pub groups: Vec<String>,
    /// Effective permissions per dataset.
    pub permissions: BTreeMap<String, BTreeSet<String>>,
}

impl Delegation {
    pub fn allows(&self, dataset: &str, permission: &str) -> bool {
        self.permissions
            .get(dataset)
            .is_some_and(|set| set.contains(permission))
    }

    /// Whether anything at all is delegated on this dataset.
    pub fn any_on(&self, dataset: &str) -> bool {
        self.permissions
            .get(dataset)
            .is_some_and(|set| !set.is_empty())
    }
}

/// What a server allows, found by [`Capabilities::probe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub elevation: Elevation,
    pub route: Route,
    pub readiness: Readiness,
    /// With `zfs allow` only.
    pub delegation: Option<Delegation>,
    /// The helper's policy as read on the server (default when absent).
    pub policy: HelperPolicy,
}

impl Capabilities {
    /// Read-only capabilities, before the probe has run.
    pub fn read_only(server: &Server) -> Self {
        Self {
            elevation: server.elevation,
            route: Route::ReadOnly,
            readiness: Readiness::Unavailable(Unavailable::ReadOnly),
            delegation: None,
            policy: HelperPolicy::default(),
        }
    }

    /// Checks the route of a server. `datasets` are the datasets whose
    /// `zfs allow` permissions are read (with delegation only).
    ///
    /// This never asks for a password: polkit is only checked for its
    /// programs, and the site's command is not run.
    pub fn probe(server: &Server, runner: &dyn Runner, datasets: &[String]) -> Self {
        let route = Route::for_server(server);
        let mut caps = Self {
            elevation: server.elevation,
            route: route.clone(),
            readiness: Readiness::Ready,
            delegation: None,
            policy: read_policy(runner),
        };
        let unavailable = |reason| Readiness::Unavailable(reason);
        caps.readiness = match server.elevation {
            Elevation::None => unavailable(Unavailable::ReadOnly),
            Elevation::Polkit => {
                if !server.is_local() {
                    unavailable(Unavailable::PolkitNeedsLocal)
                } else if crate::runner::locate_program("pkexec").is_none() {
                    unavailable(Unavailable::Missing("pkexec".into()))
                } else if !std::path::Path::new(&local_helper_path()).is_file() {
                    unavailable(Unavailable::Missing(local_helper_path()))
                } else {
                    Readiness::Ready
                }
            }
            Elevation::Direct => match runner.exec(&["id".into(), "-u".into()], None) {
                Ok(out) if out.stdout_text().trim() == "0" => match helper_installed(runner) {
                    Ok(true) => Readiness::Ready,
                    Ok(false) => unavailable(Unavailable::Missing(HELPER_PATH.into())),
                    Err(e) => unavailable(Unavailable::ProbeFailed(e.to_string())),
                },
                Ok(_) => unavailable(Unavailable::NotRoot),
                Err(e) => unavailable(Unavailable::ProbeFailed(e.to_string())),
            },
            Elevation::SudoHelper => {
                let argv = ["sudo", "-n", "-l", HELPER_PATH].map(str::to_owned);
                match runner.exec(&argv, None) {
                    Ok(out) if out.success() => Readiness::Ready,
                    Ok(out) => unavailable(Unavailable::SudoRefused(out.stderr)),
                    Err(Error::Spawn { .. }) => unavailable(Unavailable::Missing("sudo".into())),
                    Err(e) => unavailable(Unavailable::ProbeFailed(e.to_string())),
                }
            }
            Elevation::ForcedCommand => {
                if server.is_local() {
                    unavailable(Unavailable::ForcedCommandNeedsSsh)
                } else {
                    match call_helper(runner, &route, &Envelope::new(Request::Ping {}), None) {
                        Ok(_) => Readiness::Ready,
                        Err(e) => unavailable(Unavailable::HelperFailed(e.detail())),
                    }
                }
            }
            Elevation::Custom => Readiness::Unverified,
            Elevation::ZfsAllow => match read_delegation(runner, datasets) {
                Ok(delegation) => {
                    caps.delegation = Some(delegation);
                    Readiness::Ready
                }
                Err(e) => unavailable(Unavailable::ProbeFailed(e.to_string())),
            },
        };
        caps
    }

    /// Whether changes can be made at all.
    pub fn can_change(&self) -> bool {
        !matches!(self.readiness, Readiness::Unavailable(_))
    }

    /// Whether this request can be made on the server, and why not.
    pub fn check(&self, request: &Request) -> Result<(), Unavailable> {
        if let Readiness::Unavailable(reason) = &self.readiness {
            return Err(reason.clone());
        }
        if self.route != Route::Delegated {
            return Ok(());
        }
        let needs = request.delegation().ok_or(Unavailable::NotDelegable)?;
        let delegation = self.delegation.as_ref().ok_or(Unavailable::NotDelegable)?;
        for (dataset, permission) in needs {
            if !delegation.allows(&dataset, &permission) {
                return Err(Unavailable::MissingPermission {
                    permission,
                    dataset,
                });
            }
        }
        Ok(())
    }

    /// Whether the site wants a ticket number for this class.
    pub fn ticket_required(&self, class: OperationClass) -> bool {
        self.policy.require_ticket.requires_ticket(class)
    }
}

fn local_helper_path() -> String {
    std::env::var("ZFS_TOOLBOX_HELPER").unwrap_or_else(|_| HELPER_PATH.to_owned())
}

fn helper_installed(runner: &dyn Runner) -> crate::Result<bool> {
    let argv = ["test", "-x", HELPER_PATH].map(str::to_owned);
    Ok(runner.exec(&argv, None)?.success())
}

/// Reads the helper's policy; a missing or unreadable file gives the
/// default policy (tickets for sensitive operations).
fn read_policy(runner: &dyn Runner) -> HelperPolicy {
    let argv = ["cat", POLICY_FILE].map(str::to_owned);
    match runner.exec(&argv, None) {
        Ok(out) if out.success() => HelperPolicy::parse(&out.stdout_text()).unwrap_or_default(),
        _ => HelperPolicy::default(),
    }
}

// ----- zfs allow -----------------------------------------------------------

/// Which datasets a block of `zfs allow` output applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Local,
    Descendent,
    Both,
    Sets,
    Create,
}

/// Parses `zfs allow DATASET` and returns the permissions that apply to
/// `dataset` for this user and groups.
pub fn parse_allow(output: &str, dataset: &str, user: &str, groups: &[String]) -> BTreeSet<String> {
    let mut sets: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut grants: Vec<Vec<String>> = Vec::new();
    let mut on = String::new();
    let mut scope = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("---- Permissions on ") {
            on = rest.trim_end_matches(['-', ' ']).to_owned();
            scope = None;
            continue;
        }
        scope = match trimmed {
            "Permission sets:" => Some(Scope::Sets),
            "Local permissions:" => Some(Scope::Local),
            "Descendent permissions:" => Some(Scope::Descendent),
            "Local+Descendent permissions:" => Some(Scope::Both),
            "Create time permissions:" => Some(Scope::Create),
            _ => {
                let Some(current) = scope else { continue };
                let mut parts = trimmed.split_whitespace();
                let list = |text: Option<&str>| -> Vec<String> {
                    text.unwrap_or_default()
                        .split(',')
                        .filter(|p| !p.is_empty())
                        .map(str::to_owned)
                        .collect()
                };
                // Blocks are about the dataset itself or its ancestors;
                // anything else is ignored.
                let is_self = on == dataset;
                let is_ancestor = dataset
                    .strip_prefix(on.as_str())
                    .is_some_and(|rest| rest.starts_with('/'));
                let applies_here = match current {
                    Scope::Local => is_self,
                    Scope::Descendent => is_ancestor,
                    Scope::Both => is_self || is_ancestor,
                    Scope::Sets => is_self || is_ancestor,
                    Scope::Create => false,
                };
                match (current, parts.next()) {
                    (Scope::Sets, Some(name)) if name.starts_with('@') && applies_here => {
                        sets.insert(name.to_owned(), list(parts.next()));
                    }
                    (_, Some(kind)) if applies_here => {
                        let who = match kind {
                            "everyone" => true,
                            "user" => parts.next() == Some(user),
                            "group" => parts.next().is_some_and(|g| groups.iter().any(|x| x == g)),
                            _ => false,
                        };
                        if who {
                            grants.push(list(parts.next()));
                        }
                    }
                    _ => {}
                }
                Some(current)
            }
        };
    }
    let mut permissions = BTreeSet::new();
    for grant in grants {
        for permission in grant {
            match sets.get(&permission) {
                Some(members) => permissions.extend(members.iter().cloned()),
                None => {
                    permissions.insert(permission);
                }
            }
        }
    }
    permissions
}

fn read_delegation(runner: &dyn Runner, datasets: &[String]) -> crate::Result<Delegation> {
    let id = |flag: &str| -> crate::Result<String> {
        Ok(runner
            .exec(&["id".to_owned(), flag.to_owned()], None)?
            .stdout_text()
            .trim()
            .to_owned())
    };
    let user = id("-un")?;
    let groups: Vec<String> = id("-Gn")?.split_whitespace().map(str::to_owned).collect();
    let commands: Vec<crate::command::Command> = datasets
        .iter()
        .map(|d| crate::command::Command {
            tool: crate::command::Tool::Zfs,
            args: vec!["allow".into(), d.clone()],
        })
        .collect();
    let mut permissions = BTreeMap::new();
    for (dataset, result) in datasets.iter().zip(runner.run_batch(&commands)) {
        if let Ok(output) = result {
            permissions.insert(
                dataset.clone(),
                parse_allow(&output, dataset, &user, &groups),
            );
        }
    }
    Ok(Delegation {
        user,
        groups,
        permissions,
    })
}

// ----- Execution -----------------------------------------------------------

/// Why a change failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    Unavailable(Unavailable),
    /// The user closed the authentication dialog.
    Cancelled,
    /// Authentication failed, or polkit or sudo refused.
    NotAuthorized(String),
    /// The helper reported an error.
    Helper {
        code: ErrorCode,
        detail: String,
    },
    /// `zfs` or `zpool` failed (delegation), or anything else.
    Failed(String),
    /// The user stopped a transfer.
    Interrupted,
}

impl ActionError {
    /// The technical detail, untranslated.
    pub fn detail(&self) -> String {
        match self {
            ActionError::Unavailable(reason) => format!("{reason:?}"),
            ActionError::Cancelled => "cancelled".into(),
            ActionError::Interrupted => "interrupted".into(),
            ActionError::NotAuthorized(detail)
            | ActionError::Helper { detail, .. }
            | ActionError::Failed(detail) => detail.clone(),
        }
    }
}

/// The command line that starts the helper on a server.
pub(crate) fn helper_argv(runner: &dyn Runner, route: &Route) -> Result<Vec<String>, ActionError> {
    let Route::Helper(argv) = route else {
        return Err(ActionError::Unavailable(Unavailable::ReadOnly));
    };
    let mut argv = argv.clone();
    // Development builds can point at another helper (still started
    // through the same elevation, so this grants nothing).
    if runner.location() == "local" {
        if let Some(last) = argv.last_mut() {
            if last == HELPER_PATH {
                *last = local_helper_path();
            }
        }
    }
    Ok(argv)
}

/// The request as the helper reads it: one line of JSON.
pub(crate) fn envelope_line(envelope: &Envelope) -> Result<Vec<u8>, ActionError> {
    let mut payload =
        serde_json::to_vec(envelope).map_err(|e| ActionError::Failed(e.to_string()))?;
    payload.push(b'\n');
    Ok(payload)
}

/// Why the helper gave no answer: the elevation command itself stopped.
pub(crate) fn elevation_failure(program: &str, code: Option<i32>, stderr: String) -> ActionError {
    match (program, code) {
        ("pkexec", Some(126)) => ActionError::Cancelled,
        ("pkexec", Some(127)) => ActionError::NotAuthorized(stderr),
        ("sudo", Some(1)) => ActionError::NotAuthorized(stderr),
        _ => ActionError::Failed(if stderr.is_empty() {
            format!("exit code {code:?}")
        } else {
            stderr
        }),
    }
}

/// Sends an envelope to the helper and reads its answer.
fn call_helper(
    runner: &dyn Runner,
    route: &Route,
    envelope: &Envelope,
    progress: Option<Progress<'_>>,
) -> Result<String, ActionError> {
    let argv = helper_argv(runner, route)?;
    let payload = envelope_line(envelope)?;
    let output = if crate::session::applies(&runner.location(), &argv) {
        match crate::session::spawn(&argv)? {
            Some(mut child) => {
                let stdin = child.stdin.take();
                let stdout = child.stdout.take();
                let stderr = child.stderr.take();
                let output = exchange(stdin, stdout, stderr, &payload, progress);
                let code = child.wait();
                output.map(|(stdout, stderr)| {
                    Ok(crate::runner::Output {
                        code,
                        stdout,
                        stderr,
                    })
                })?
            }
            None => direct(runner, &argv, &payload, progress)?,
        }
    } else {
        direct(runner, &argv, &payload, progress)?
    }
    .map_err(|e| ActionError::Failed(e.to_string()))?;
    if let Ok(response) = serde_json::from_slice::<Response>(&output.stdout) {
        return match response {
            Response::Ok { output } => Ok(output),
            Response::Error { code, detail } => Err(ActionError::Helper { code, detail }),
        };
    }
    Err(elevation_failure(&argv[0], output.code, output.stderr))
}

/// Starts the helper without a session; with `progress`, its standard
/// error is read as it comes.
fn direct(
    runner: &dyn Runner,
    argv: &[String],
    payload: &[u8],
    progress: Option<Progress<'_>>,
) -> Result<crate::Result<crate::runner::Output>, ActionError> {
    if progress.is_none() {
        return Ok(runner.exec(argv, Some(payload)));
    }
    let mut process = match runner.process(argv) {
        Ok(process) => process,
        Err(e) => return Ok(Err(e)),
    };
    use std::process::Stdio;
    let mut child = match process
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(source) => {
            return Ok(Err(Error::Spawn {
                program: argv[0].clone(),
                source,
            }))
        }
    };
    let (stdout, stderr) = exchange(
        child.stdin.take(),
        child.stdout.take(),
        child.stderr.take(),
        payload,
        progress,
    )?;
    let code = child.wait().ok().and_then(|s| s.code());
    Ok(Ok(crate::runner::Output {
        code,
        stdout,
        stderr,
    }))
}

/// Gives the request to a started helper and collects what it answers;
/// the steps and lines it reports on its standard error go to `progress`
/// as they come, the other lines are kept for an error message.
fn exchange(
    stdin: Option<impl std::io::Write>,
    stdout: Option<impl std::io::Read>,
    stderr: Option<impl std::io::Read + Send>,
    payload: &[u8],
    progress: Option<Progress<'_>>,
) -> Result<(Vec<u8>, String), ActionError> {
    use std::io::BufRead;
    let failed = |e: std::io::Error| ActionError::Failed(e.to_string());
    std::thread::scope(|scope| {
        let errors = scope.spawn(move || {
            let mut text = String::new();
            let Some(stderr) = stderr else {
                return text;
            };
            for line in std::io::BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                match (progress, crate::helper::Report::parse(&line)) {
                    (
                        Some(progress),
                        Some(
                            report @ (crate::helper::Report::Stage(_)
                            | crate::helper::Report::Log(_)),
                        ),
                    ) => progress(report),
                    _ => {
                        if text.len() < 64 * 1024 {
                            text.push_str(&line);
                            text.push('\n');
                        }
                    }
                }
            }
            text
        });
        if let Some(mut stdin) = stdin {
            // A helper that refuses early may close its input: not an error.
            let _ = stdin.write_all(payload);
        }
        let mut out = Vec::new();
        if let Some(mut stdout) = stdout {
            stdout.read_to_end(&mut out).map_err(failed)?;
        }
        let text = errors.join().unwrap_or_default();
        Ok((out, text.trim().to_owned()))
    })
}

/// Receives what the helper reports while it works: the steps of an
/// installation and the lines of the commands it runs.
pub type Progress<'a> = &'a (dyn Fn(crate::helper::Report) + Sync);

/// Performs a request on a server, through the route of its elevation.
///
/// Blocks while an authentication dialog is open: never call it from a
/// user interface thread.
pub fn execute(
    server: &Server,
    caps: &Capabilities,
    envelope: &Envelope,
) -> Result<String, ActionError> {
    execute_with_progress(server, caps, envelope, None)
}

/// [`execute`], with what the helper reports while it works given to
/// `progress` (from another thread) as it comes.
pub fn execute_with_progress(
    server: &Server,
    caps: &Capabilities,
    envelope: &Envelope,
    progress: Option<Progress<'_>>,
) -> Result<String, ActionError> {
    let request = &envelope.request;
    if request.is_transfer() {
        return Err(ActionError::Failed(
            "transfers are run by zfs_core::transfer".into(),
        ));
    }
    request.validate().map_err(|e| ActionError::Helper {
        code: ErrorCode::from(&e),
        detail: e.to_string(),
    })?;
    caps.check(request).map_err(ActionError::Unavailable)?;
    let runner = server.runner();
    match &caps.route {
        Route::ReadOnly => Err(ActionError::Unavailable(Unavailable::ReadOnly)),
        Route::Helper(_) => call_helper(runner.as_ref(), &caps.route, envelope, progress),
        Route::Delegated => {
            if caps.ticket_required(request.class()) && envelope.ticket.is_none() {
                return Err(ActionError::Helper {
                    code: ErrorCode::TicketRequired,
                    detail: String::new(),
                });
            }
            let mut output = String::new();
            let mut result = Ok(());
            for step in request.plan() {
                match step {
                    Step::Run { command, input } => {
                        match runner.run_with_input(&command, input.as_deref().map(str::as_bytes)) {
                            Ok(text) => output.push_str(&text),
                            Err(e) => {
                                result = Err(ActionError::Failed(e.to_string()));
                                break;
                            }
                        }
                    }
                    Step::WriteTunable { .. }
                    | Step::PersistTunable { .. }
                    | Step::EditAutomation(_)
                    | Step::WriteWebhook(_)
                    | Step::StartAgent
                    | Step::TestNotify
                    | Step::ConfigureExporter(_)
                    | Step::InstallMonitoring { .. }
                    | Step::InstallContainerTool { .. }
                    | Step::Transfer { .. } => {
                        result = Err(ActionError::Unavailable(Unavailable::NotDelegable));
                        break;
                    }
                }
            }
            audit_delegated(server, caps, envelope, &result);
            result.map(|()| output)
        }
    }
}

/// With delegation there is no helper: the record is kept in the user's
/// own audit log (`~/.local/state/zfs-toolbox/audit.log`).
pub(crate) fn audit_delegated(
    server: &Server,
    caps: &Capabilities,
    envelope: &Envelope,
    result: &Result<(), ActionError>,
) {
    let request = &envelope.request;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let record = AuditRecord {
        time: crate::helper::rfc3339(secs),
        operator_uid: None,
        operator: caps.delegation.as_ref().map(|d| d.user.clone()),
        via: format!("zfs-allow@{}", server.name),
        operation: request.operation().to_owned(),
        class: Some(request.class()),
        targets: request.targets(),
        ticket: envelope.ticket.clone(),
        outcome: if result.is_ok() {
            "ok"
        } else {
            "command-failed"
        }
        .to_owned(),
        detail: result
            .as_ref()
            .err()
            .map(ActionError::detail)
            .unwrap_or_default(),
    };
    let dir = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".local/state"))
        });
    let (Some(dir), Ok(line)) = (dir, serde_json::to_string(&record)) else {
        return;
    };
    let dir = dir.join("zfs-toolbox");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join("audit.log"))
    {
        let _ = writeln!(file, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{SshTarget, Transport};

    const ALLOW: &str = "\
---- Permissions on tank/home ----------------------------------------
Local+Descendent permissions:
\tuser alice @backup,mount
---- Permissions on tank ---------------------------------------------
Permission sets:
\t@backup hold,send,snapshot
Local permissions:
\tuser alice destroy
Descendent permissions:
\tgroup staff rollback
\tuser bob create
Local+Descendent permissions:
\teveryone userprop
";

    #[test]
    fn parses_zfs_allow() {
        let groups = vec!["staff".to_owned()];
        let perms = parse_allow(ALLOW, "tank/home", "alice", &groups);
        let expected: BTreeSet<String> =
            ["hold", "send", "snapshot", "mount", "rollback", "userprop"]
                .map(str::to_owned)
                .into();
        assert_eq!(perms, expected);
        // `destroy` is local to tank: not inherited by tank/home.
        assert!(!perms.contains("destroy"));
        let on_tank = parse_allow(ALLOW, "tank", "alice", &[]);
        assert!(on_tank.contains("destroy"));
        assert!(!on_tank.contains("rollback"));
        // A block about a descendant never applies to its parent.
        assert!(!on_tank.contains("mount"));
        // Nor to a sibling with a common prefix.
        assert!(parse_allow(ALLOW, "tank/homework", "alice", &[])
            .is_disjoint(&["mount".to_owned()].into()));
    }

    fn server(elevation: Elevation) -> Server {
        Server {
            name: "nas".into(),
            transport: Transport::Ssh(SshTarget {
                host: "nas".into(),
                user: None,
                port: None,
                jump: None,
                identity: None,
            }),
            elevation,
            elevation_command: Some("doas -n".into()),
        }
    }

    #[test]
    fn routes_follow_the_elevation() {
        assert_eq!(Route::for_server(&server(Elevation::None)), Route::ReadOnly);
        assert_eq!(
            Route::for_server(&server(Elevation::Custom)),
            Route::Helper(vec!["doas".into(), "-n".into(), HELPER_PATH.into()])
        );
        assert_eq!(
            Route::for_server(&server(Elevation::SudoHelper)),
            Route::Helper(vec!["sudo".into(), "-n".into(), HELPER_PATH.into()])
        );
    }

    #[test]
    fn delegation_checks_permissions() {
        let mut delegation = Delegation::default();
        delegation.permissions.insert(
            "tank/home".into(),
            ["snapshot".to_owned(), "mount".to_owned()].into(),
        );
        let caps = Capabilities {
            elevation: Elevation::ZfsAllow,
            route: Route::Delegated,
            readiness: Readiness::Ready,
            delegation: Some(delegation),
            policy: HelperPolicy::default(),
        };
        let snapshot = Request::SnapshotCreate {
            dataset: "tank/home".into(),
            name: "a".into(),
            recursive: false,
            properties: Default::default(),
        };
        assert!(caps.check(&snapshot).is_ok());
        let destroy = Request::DatasetDestroy {
            dataset: "tank/home".into(),
            recursive: false,
        };
        assert_eq!(
            caps.check(&destroy),
            Err(Unavailable::MissingPermission {
                permission: "destroy".into(),
                dataset: "tank/home".into()
            })
        );
        let scrub = Request::Scrub {
            pool: "tank".into(),
            action: crate::ops::ScrubAction::Start,
        };
        assert_eq!(caps.check(&scrub), Err(Unavailable::NotDelegable));
        assert!(caps.ticket_required(OperationClass::Sensitive));
        assert!(!caps.ticket_required(OperationClass::Standard));
    }

    #[test]
    fn read_only_server_offers_nothing() {
        let caps = Capabilities::read_only(&server(Elevation::None));
        assert!(!caps.can_change());
        assert_eq!(caps.check(&Request::Ping {}), Err(Unavailable::ReadOnly));
    }
}
