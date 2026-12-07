// SPDX-License-Identifier: GPL-3.0-only
//! `zfs-toolbox-helper`: performs the privileged operations of ZFS Toolbox.
//!
//! It is started as root by `pkexec` (polkit action
//! `io.github.gillesmagneville.ZfsToolbox.manage`), by `sudo` restricted to
//! this program, or as the forced command of a dedicated SSH account. It
//! reads exactly one request on the first line of its standard input,
//! performs it, writes one response on standard output and exits.
//!
//! With `--session`, it is the administrator session of a window instead:
//! started once through `pkexec`, it starts this program again for each
//! request of the application (see `session.rs`).
//!
//! Transfers (`zfs send`, `zfs receive`) report their progress and their
//! response on the standard error instead, because the standard input and
//! output may carry the stream (see `zfs_core::helper::Report`).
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

mod monitoring;
mod session;

use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::FromRawFd;
use std::process::{ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use zfs_core::automation::{
    Automation, Edit, AGENT_PATH, AGENT_SERVICE, AUTOMATION_FILE, WEBHOOK_FILE,
};
use zfs_core::command::{Command, Tool};
use zfs_core::helper::{
    rfc3339, validate_ticket, AuditRecord, Envelope, ErrorCode, HelperPolicy, Report, Request,
    Response, DEFAULT_AUDIT_LOG, MAX_REQUEST_BYTES, POLICY_FILE, PROTOCOL_VERSION,
};
use zfs_core::metrics::{ExporterConfig, EXPORTER_FILE, EXPORTER_SERVICE};
use zfs_core::ops::{Step, TUNABLES_DIR};
use zfs_core::runner::{locate_program, LocalRunner, Runner};
use zfs_core::sendrecv::{parse_estimate, Sink, Source};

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
        if std::env::var_os(zfs_core::session::SESSION_ENV).is_some() {
            (Some(uid), "pkexec-session")
        } else {
            (Some(uid), "pkexec")
        }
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

/// The standard input or output itself, unbuffered: the buffered
/// `std::io::stdin()` would read ahead into the stream that follows the
/// request.
struct Fd(ManuallyDrop<std::fs::File>);

fn raw_fd(fd: i32) -> Fd {
    // SAFETY: 0 and 1 are open for the whole life of the process, and
    // ManuallyDrop never closes them.
    Fd(ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) }))
}

impl Read for Fd {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Fd {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Reads the request: the first line of the standard input (or all of it
/// when it has no line break), never more.
fn read_envelope() -> Result<Envelope, Response> {
    let mut buffer = Vec::new();
    let mut stdin = raw_fd(0);
    let mut byte = [0u8; 1];
    loop {
        match stdin.read(&mut byte) {
            Ok(0) => break,
            Ok(_) if byte[0] == b'\n' => break,
            Ok(_) => buffer.push(byte[0]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Response::error(ErrorCode::InvalidRequest, e.to_string())),
        }
        if buffer.len() > MAX_REQUEST_BYTES {
            return Err(Response::error(
                ErrorCode::InvalidRequest,
                "request too large",
            ));
        }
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
            Step::PersistTunable { name, value } => persist_tunable(&name, &value),
            Step::EditAutomation(edit) => edit_automation(&edit),
            Step::WriteWebhook(url) => write_webhook(url.as_deref()),
            Step::StartAgent => systemctl(&["start", "--no-block", AGENT_SERVICE]),
            Step::TestNotify => test_notify(),
            Step::ConfigureExporter(listen) => configure_exporter(listen.as_deref()),
            Step::InstallMonitoring { add_repository } => monitoring::install(add_repository),
            Step::InstallContainerTool { add_repository } => {
                monitoring::install_container_tool(add_repository)
            }
            Step::Transfer {
                source,
                sink,
                estimate,
            } => transfer(&source, &sink, estimate.as_ref()),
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

/// Module parameters kept across reboots by ZFS Toolbox.
const MODPROBE_FILE: &str = "/etc/modprobe.d/zfs-toolbox.conf";

/// Keeps a module parameter at every boot: one `options zfs NAME=VALUE`
/// line per parameter, replaced when it is set again. When the root is on
/// ZFS, the initramfs must be rebuilt for the boot value to apply.
fn persist_tunable(name: &str, value: &str) -> Result<String, Response> {
    let current = match std::fs::read_to_string(MODPROBE_FILE) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(failed(format!("{MODPROBE_FILE}: {e}"))),
    };
    let text = zfs_core::tunables::persist_line(&current, name, value);
    write_atomically(MODPROBE_FILE, text.as_bytes(), 0o644)?;
    Ok(String::new())
}

fn failed(detail: impl Into<String>) -> Response {
    Response::error(ErrorCode::CommandFailed, detail)
}

/// Replaces a file atomically: written next to it, then renamed.
fn write_atomically(path: &str, content: &[u8], mode: u32) -> Result<(), Response> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = std::path::Path::new(path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
    }
    let temporary = path.with_extension("new");
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .map_err(|e| failed(format!("{}: {e}", temporary.display())))?;
    file.write_all(content)
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(|e| failed(format!("{}: {e}", path.display())))
}

/// Sends a test message with the agent, and returns what it says.
fn test_notify() -> Result<String, Response> {
    let out = std::process::Command::new(AGENT_PATH)
        .arg("--test-notify")
        .output()
        .map_err(|e| failed(format!("{AGENT_PATH}: {e}")))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(text)
    } else {
        Err(failed(format!(
            "{}{}",
            text,
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Applies one change to the automation file. A file that does not parse
/// is never overwritten: it may hold a change made by hand.
fn edit_automation(edit: &Edit) -> Result<String, Response> {
    let mut automation = match std::fs::read_to_string(AUTOMATION_FILE) {
        Ok(text) => Automation::parse(&text).map_err(|e| {
            Response::error(ErrorCode::InvalidRequest, format!("{AUTOMATION_FILE}: {e}"))
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Automation::default(),
        Err(e) => return Err(failed(format!("{AUTOMATION_FILE}: {e}"))),
    };
    automation
        .apply(edit)
        .map_err(|e| Response::error(ErrorCode::InvalidRequest, e.to_string()))?;
    write_atomically(AUTOMATION_FILE, automation.to_toml().as_bytes(), 0o644)?;
    Ok(String::new())
}

/// The webhook often carries a token: readable by root only.
fn write_webhook(url: Option<&str>) -> Result<String, Response> {
    match url {
        Some(url) => write_atomically(WEBHOOK_FILE, format!("{url}\n").as_bytes(), 0o600),
        None => match std::fs::remove_file(WEBHOOK_FILE) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(failed(format!("{WEBHOOK_FILE}: {e}"))),
        },
    }
    .map(|()| String::new())
}

/// Runs `systemctl` (the agent's service is started without waiting:
/// a replication can take hours, and its result appears in the state
/// file).
fn systemctl(args: &[&str]) -> Result<String, Response> {
    let systemctl = ["/usr/bin/systemctl", "/bin/systemctl"]
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file())
        .ok_or_else(|| failed("systemctl was not found"))?;
    let output = std::process::Command::new(systemctl)
        .args(args)
        .env_clear()
        .output()
        .map_err(|e| failed(format!("{systemctl}: {e}")))?;
    if output.status.success() {
        Ok(String::new())
    } else {
        Err(failed(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

/// Serves the metrics on `listen` from now on and at boot, or stops
/// serving them. The address was validated.
fn configure_exporter(listen: Option<&str>) -> Result<String, Response> {
    match listen {
        Some(listen) => {
            let config = ExporterConfig {
                listen: listen.to_owned(),
            };
            write_atomically(EXPORTER_FILE, config.to_toml().as_bytes(), 0o644)?;
            systemctl(&["enable", EXPORTER_SERVICE])?;
            systemctl(&["restart", EXPORTER_SERVICE])
        }
        None => systemctl(&["disable", "--now", EXPORTER_SERVICE]),
    }
}

// ----- Transfers -----------------------------------------------------------

/// Writes a report line on the standard error.
fn report(report: &Report) {
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(stderr, "{}", report.line());
    let _ = stderr.flush();
}

/// Collects the standard error of a command in the background (at most
/// 64 KiB).
fn collect(stream: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stream.take(64 * 1024).read_to_end(&mut text);
        String::from_utf8_lossy(&text).trim().to_owned()
    })
}

fn zfs_process(command: &Command) -> Result<std::process::Command, Response> {
    let path = Tool::Zfs
        .locate()
        .ok_or_else(|| Response::error(ErrorCode::ToolNotFound, "zfs"))?;
    let mut process = std::process::Command::new(path);
    process
        .args(&command.args)
        .env_clear()
        .env(
            "PATH",
            "/usr/local/sbin:/usr/sbin:/sbin:/usr/local/bin:/usr/bin:/bin",
        )
        .env("LC_ALL", zfs_core::runner::COMMAND_LOCALE);
    Ok(process)
}

/// A started command of a transfer, with its standard error.
struct Running {
    label: &'static str,
    child: std::process::Child,
    errors: std::thread::JoinHandle<String>,
}

impl Running {
    /// Its error message, when it failed.
    fn finish(mut self) -> Option<String> {
        let status = self.child.wait().ok();
        let errors = self.errors.join().unwrap_or_default();
        match status {
            Some(status) if status.success() => None,
            _ if !errors.is_empty() => Some(format!("{}: {errors}", self.label)),
            Some(status) => Some(format!("{}: exit code {:?}", self.label, status.code())),
            None => Some(format!("{}: lost", self.label)),
        }
    }
}

/// Copies a stream from `source` to `sink`, reporting the bytes copied
/// every second. While the standard input does not carry the stream, its
/// end (the application closed it) stops the transfer.
fn transfer(source: &Source, sink: &Sink, estimate: Option<&Command>) -> Result<String, Response> {
    if let Some(command) = estimate {
        // An estimate that fails is not an error: the transfer says why.
        if let Some(size) = LocalRunner
            .run(command)
            .ok()
            .and_then(|t| parse_estimate(&t))
        {
            report(&Report::Size(size));
        }
    }

    let cancelled = Arc::new(AtomicBool::new(false));
    let pids: Arc<Mutex<Vec<u32>>> = Arc::default();
    if *source != Source::Stdin {
        let cancelled = Arc::clone(&cancelled);
        let pids = Arc::clone(&pids);
        std::thread::spawn(move || {
            let mut stdin = raw_fd(0);
            let mut buffer = [0u8; 256];
            while matches!(stdin.read(&mut buffer), Ok(n) if n > 0) {}
            cancelled.store(true, Ordering::SeqCst);
            for pid in pids.lock().expect("pids").iter() {
                // SAFETY: kill has no memory effects; the pids are our
                // children, not reaped before the end of the transfer.
                unsafe { libc::kill(*pid as libc::pid_t, libc::SIGTERM) };
            }
        });
    }
    let track = |child: &std::process::Child| pids.lock().expect("pids").push(child.id());

    // Where the data comes from.
    let mut sender = None;
    let reader: Box<dyn Read> = match source {
        Source::Zfs(command) => {
            let mut child = zfs_process(command)?
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| failed(format!("zfs send: {e}")))?;
            track(&child);
            let stdout = child.stdout.take().expect("piped");
            let errors = collect(child.stderr.take().expect("piped"));
            sender = Some(Running {
                label: "send",
                child,
                errors,
            });
            Box::new(stdout)
        }
        Source::Stdin => Box::new(raw_fd(0)),
        Source::File(path) => {
            use std::os::unix::fs::OpenOptionsExt;
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)
                .map_err(|e| failed(format!("{path}: {e}")))?;
            let meta = file
                .metadata()
                .map_err(|e| failed(format!("{path}: {e}")))?;
            if !meta.is_file() {
                return Err(failed(format!("{path}: not a regular file")));
            }
            report(&Report::Size(meta.len()));
            Box::new(file)
        }
    };

    // Where it goes.
    let mut receiver = None;
    let mut created = None;
    let writer: Result<Box<dyn Write>, Response> = match sink {
        Sink::Zfs(command) => zfs_process(command).and_then(|mut process| {
            let mut child = process
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| failed(format!("zfs receive: {e}")))?;
            track(&child);
            let stdin = child.stdin.take().expect("piped");
            let errors = collect(child.stderr.take().expect("piped"));
            receiver = Some(Running {
                label: "receive",
                child,
                errors,
            });
            Ok(Box::new(stdin) as Box<dyn Write>)
        }),
        Sink::Ssh(argv) => {
            let ssh = locate_program("ssh").ok_or_else(|| failed("ssh was not found"));
            ssh.and_then(|ssh| {
                let mut child = std::process::Command::new(ssh)
                    .args(&argv[1..])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| failed(format!("ssh: {e}")))?;
                track(&child);
                let stdin = child.stdin.take().expect("piped");
                let errors = collect(child.stderr.take().expect("piped"));
                receiver = Some(Running {
                    label: "receive",
                    child,
                    errors,
                });
                Ok(Box::new(stdin) as Box<dyn Write>)
            })
        }
        Sink::Stdout => Ok(Box::new(raw_fd(1))),
        Sink::File(path) => {
            use std::os::unix::fs::OpenOptionsExt;
            // Never an existing file: a device or a system file would be
            // overwritten.
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)
                .map(|file| {
                    created = Some(path.clone());
                    Box::new(file) as Box<dyn Write>
                })
                .map_err(|e| failed(format!("{path}: {e}")))
        }
    };
    let mut writer = match writer {
        Ok(writer) => writer,
        Err(response) => {
            if let Some(sender) = sender {
                // SAFETY: as above.
                unsafe { libc::kill(sender.child.id() as libc::pid_t, libc::SIGTERM) };
                let _ = sender.finish();
            }
            return Err(response);
        }
    };
    if cancelled.load(Ordering::SeqCst) {
        for pid in pids.lock().expect("pids").iter() {
            // SAFETY: as above.
            unsafe { libc::kill(*pid as libc::pid_t, libc::SIGTERM) };
        }
    }

    let mut reader = reader;
    let mut buffer = vec![0u8; 1 << 20];
    let mut copied: u64 = 0;
    let mut last = std::time::Instant::now();
    let mut problem = None;
    loop {
        let n = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                problem = Some(format!("read: {e}"));
                break;
            }
        };
        if let Err(e) = writer.write_all(&buffer[..n]) {
            problem = Some(format!("write: {e}"));
            break;
        }
        copied += n as u64;
        if last.elapsed() >= std::time::Duration::from_secs(1) {
            report(&Report::Progress(copied));
            last = std::time::Instant::now();
        }
    }
    if let Err(e) = writer.flush() {
        problem.get_or_insert(format!("write: {e}"));
    }
    // Closes the input of `zfs receive` or `ssh`: the end of the stream.
    drop(writer);
    drop(reader);
    report(&Report::Progress(copied));
    if problem.is_some() {
        if let Some(sender) = &sender {
            // SAFETY: as above.
            unsafe { libc::kill(sender.child.id() as libc::pid_t, libc::SIGTERM) };
        }
    }
    let mut errors: Vec<String> = Vec::new();
    // The receiving side first: its message explains a broken stream.
    if let Some(message) = receiver.and_then(Running::finish) {
        errors.push(message);
    }
    if let Some(message) = sender.and_then(Running::finish) {
        errors.push(message);
    }
    if cancelled.load(Ordering::SeqCst) {
        // The commands were stopped on purpose: their messages say no more.
        errors = vec!["cancelled".into()];
    } else if errors.is_empty() {
        if let Some(problem) = problem {
            errors.push(problem);
        }
    }
    if errors.is_empty() {
        Ok(copied.to_string())
    } else {
        if let Some(path) = created {
            // A partial stream cannot be received: do not keep it.
            let _ = std::fs::remove_file(path);
        }
        Err(failed(errors.join("\n")))
    }
}

fn main() -> ExitCode {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let is_root = unsafe { libc::geteuid() } == 0;
    let policy = load_policy();
    if std::env::args().nth(1).as_deref() == Some(zfs_core::session::SESSION_ARG) {
        return session::serve(is_root, &policy);
    }
    let envelope = read_envelope();
    let is_transfer = envelope.as_ref().is_ok_and(|e| e.request.is_transfer());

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
                // The number of bytes copied.
                Response::Ok { output } if is_transfer => format!("{output} bytes"),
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

    if is_transfer {
        report(&Report::Response(response.clone()));
        return match response {
            Response::Ok { .. } => ExitCode::SUCCESS,
            Response::Error { .. } => ExitCode::from(1),
        };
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
