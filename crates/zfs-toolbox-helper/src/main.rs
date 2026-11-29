// SPDX-License-Identifier: GPL-3.0-only
//! `zfs-toolbox-helper`: performs the privileged operations of ZFS Toolbox.
//!
//! It is started as root by `pkexec` (polkit action
//! `io.github.gillesmagneville.ZfsToolbox.manage`), by `sudo` restricted to
//! this program, or as the forced command of a dedicated SSH account. It
//! reads exactly one request on standard input, performs it, writes one
//! response on standard output and exits.
//!
//! Security rules:
//! - only the operations of `zfs_core::ops::Request` exist, and their
//!   command lines are built from validated fields;
//! - every name is validated before use;
//! - `zfs`/`zpool` are looked up in fixed system directories and run without
//!   a shell, with a cleared environment;
//! - every request is recorded in the audit log, accepted or not;
//! - the site policy (`/etc/zfs-toolbox/helper.toml`) can require a ticket
//!   number for sensitive operations or for every change.

use std::io::{Read, Write};
use std::process::ExitCode;

use zfs_core::helper::{
    rfc3339, validate_ticket, AuditRecord, Envelope, ErrorCode, HelperPolicy, Request, Response,
    DEFAULT_AUDIT_LOG, MAX_REQUEST_BYTES, POLICY_FILE, PROTOCOL_VERSION,
};
use zfs_core::ops::{Step, TUNABLES_DIR};
use zfs_core::runner::{LocalRunner, Runner};

/// Reads the policy. A broken policy file is an error, never a silent
/// fall-back to defaults that could be weaker than what the site wants.
fn load_policy() -> Result<HelperPolicy, String> {
    match std::fs::read_to_string(POLICY_FILE) {
        Ok(text) => HelperPolicy::parse(&text).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HelperPolicy::default()),
        Err(e) => Err(format!("{POLICY_FILE}: {e}")),
    }
}

/// Who asked for the operation, and through which channel.
struct Operator {
    uid: Option<u32>,
    name: Option<String>,
    via: &'static str,
}

fn user_name(uid: u32) -> Option<String> {
    // SAFETY: getpwuid returns NULL or a pointer to a static record that
    // stays valid until the next call; it is copied at once.
    unsafe {
        let pw = libc::getpwuid(uid);
        if pw.is_null() || (*pw).pw_name.is_null() {
            return None;
        }
        Some(
            std::ffi::CStr::from_ptr((*pw).pw_name)
                .to_string_lossy()
                .into_owned(),
        )
    }
}

fn operator() -> Operator {
    let env_uid = |var: &str| std::env::var(var).ok().and_then(|v| v.parse::<u32>().ok());
    let (uid, via) = if let Some(uid) = env_uid("PKEXEC_UID") {
        (Some(uid), "pkexec")
    } else if let Some(uid) = env_uid("SUDO_UID") {
        (Some(uid), "sudo")
    } else if std::env::var_os("SSH_CONNECTION").is_some() {
        // SAFETY: getuid has no preconditions and cannot fail.
        (Some(unsafe { libc::getuid() }), "ssh")
    } else {
        // SAFETY: as above.
        (Some(unsafe { libc::getuid() }), "direct")
    };
    Operator {
        uid,
        name: uid.and_then(user_name),
        via,
    }
}

fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    rfc3339(secs)
}

/// Appends the record to the audit log and sends it to syslog
/// (`authpriv`), so that it reaches a central log server if one is set up.
fn audit(path: &str, record: &AuditRecord) -> Result<(), String> {
    let line = serde_json::to_string(record).map_err(|e| e.to_string())?;

    if let Ok(message) = std::ffi::CString::new(format!("zfs-toolbox-helper: {line}")) {
        // SAFETY: the format string is a literal and the message is a valid
        // NUL-terminated string.
        unsafe {
            libc::syslog(
                libc::LOG_AUTHPRIV | libc::LOG_NOTICE,
                c"%s".as_ptr(),
                message.as_ptr(),
            );
        }
    }

    let path = std::path::Path::new(path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(file, "{line}").map_err(|e| format!("{}: {e}", path.display()))
}

fn read_envelope() -> Result<Envelope, Response> {
    let mut buffer = Vec::new();
    std::io::stdin()
        .take(MAX_REQUEST_BYTES as u64 + 1)
        .read_to_end(&mut buffer)
        .map_err(|e| Response::error(ErrorCode::InvalidRequest, e.to_string()))?;
    if buffer.len() > MAX_REQUEST_BYTES {
        return Err(Response::error(
            ErrorCode::InvalidRequest,
            "request too large",
        ));
    }
    let envelope: Envelope = serde_json::from_slice(&buffer)
        .map_err(|e| Response::error(ErrorCode::InvalidRequest, e.to_string()))?;
    if envelope.version != PROTOCOL_VERSION {
        return Err(Response::error(
            ErrorCode::InvalidRequest,
            format!(
                "protocol version {} is not supported (expected {PROTOCOL_VERSION})",
                envelope.version
            ),
        ));
    }
    Ok(envelope)
}

/// Checks the request against the policy, then performs it.
fn handle(envelope: &Envelope, policy: &HelperPolicy) -> Response {
    let request = &envelope.request;
    if let Some(ticket) = &envelope.ticket {
        if !validate_ticket(ticket) {
            return Response::error(ErrorCode::TicketRequired, "invalid ticket number");
        }
    }
    if policy.require_ticket.requires_ticket(request.class()) && envelope.ticket.is_none() {
        return Response::error(
            ErrorCode::TicketRequired,
            format!("`{}` requires a ticket number", request.operation()),
        );
    }
    if let Err(error) = request.validate() {
        return Response::error(ErrorCode::from(&error), error.to_string());
    }
    if let Request::Ping {} = request {
        return Response::Ok {
            // SAFETY: geteuid has no preconditions and cannot fail.
            output: format!("uid={}", unsafe { libc::geteuid() }),
        };
    }
    let runner = LocalRunner;
    let mut output = String::new();
    for step in request.plan() {
        let result = match step {
            Step::Run { command, input } => runner
                .run_with_input(&command, input.as_deref().map(str::as_bytes))
                .map_err(|e| Response::error(ErrorCode::from(&e), e.to_string())),
            Step::WriteTunable { name, value } => write_tunable(&name, &value),
        };
        match result {
            Ok(text) => output.push_str(&text),
            // `zpool import` without importable pool exits with an error.
            Err(Response::Error { detail, .. })
                if matches!(request, Request::ImportList {})
                    && detail.contains("no pools available") =>
            {
                return Response::Ok {
                    output: String::new(),
                }
            }
            Err(response) => return response,
        }
    }
    Response::Ok { output }
}

/// Changes a module parameter. The name was validated (letters, digits
/// and `_` only) and must be an existing parameter.
fn write_tunable(name: &str, value: &str) -> Result<String, Response> {
    let path = std::path::Path::new(TUNABLES_DIR).join(name);
    if !path.is_file() {
        return Err(Response::error(
            ErrorCode::InvalidName,
            format!("unknown module parameter `{name}`"),
        ));
    }
    std::fs::write(&path, value)
        .map(|()| String::new())
        .map_err(|e| Response::error(ErrorCode::CommandFailed, format!("{}: {e}", path.display())))
}

fn main() -> ExitCode {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let is_root = unsafe { libc::geteuid() } == 0;
    let policy = load_policy();
    let envelope = read_envelope();

    let response = match (&policy, &envelope) {
        _ if !is_root => Response::error(
            ErrorCode::NotAuthorized,
            "zfs-toolbox-helper must be started with administrator rights",
        ),
        (Err(problem), _) => Response::error(ErrorCode::InvalidRequest, problem.clone()),
        (_, Err(response)) => response.clone(),
        (Ok(policy), Ok(envelope)) => handle(envelope, policy),
    };

    // Audit before answering: an operation that cannot be recorded is
    // reported as failed.
    let mut response = response;
    if is_root {
        let request = envelope.as_ref().ok().map(|e| &e.request);
        let outcome = match &response {
            Response::Ok { .. } => "ok".to_owned(),
            Response::Error { code, .. } => serde_json::to_value(code)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "error".to_owned()),
        };
        let who = operator();
        let record = AuditRecord {
            time: now(),
            operator_uid: who.uid,
            operator: who.name,
            via: who.via.to_owned(),
            operation: request.map_or("invalid", Request::operation).to_owned(),
            class: request.map(Request::class),
            targets: request.map(Request::targets).unwrap_or_default(),
            ticket: envelope.as_ref().ok().and_then(|e| e.ticket.clone()),
            outcome,
            detail: match &response {
                Response::Error { detail, .. } => detail.clone(),
                Response::Ok { .. } => String::new(),
            },
        };
        let log = policy
            .as_ref()
            .map_or(DEFAULT_AUDIT_LOG, |p| p.audit_log.as_str());
        if let Err(problem) = audit(log, &record) {
            if matches!(response, Response::Ok { .. }) {
                response = Response::error(
                    ErrorCode::CommandFailed,
                    format!("cannot write the audit log: {problem}"),
                );
            }
        }
    }

    let mut stdout = std::io::stdout().lock();
    let written = serde_json::to_writer(&mut stdout, &response)
        .map_err(std::io::Error::from)
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush());
    match (written, &response) {
        (Err(_), _) => ExitCode::from(2),
        (Ok(()), Response::Ok { .. }) => ExitCode::SUCCESS,
        (Ok(()), Response::Error { .. }) => ExitCode::from(1),
    }
}
