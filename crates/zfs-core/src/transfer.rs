// SPDX-License-Identifier: GPL-3.0-only
//! Running `zfs send` and `zfs receive` by hand, with their progress and a
//! way to stop them.
//!
//! A [`Job`] is what the user asked for: send a snapshot to another
//! dataset of the same server, to a dataset of another server of the list,
//! to a host reached by the server's own `ssh`, or to a file (on the
//! server or on this computer); or receive a stream from a file.
//!
//! [`run`] turns it into requests for the servers involved. When the data
//! stays on one server, a single request does everything there. Between
//! two servers of the list, the data goes through this computer: the
//! helper of the source server writes the stream on its standard output,
//! the application copies it to the standard input of the helper of the
//! target server, each through its own elevation (polkit, sudo, SSH...).
//! With `zfs allow` delegation, `zfs send` and `zfs receive` run as the
//! user in the same way.
//!
//! Stopping a transfer closes the standard input of the helper (which
//! then stops `zfs send`), or the stream itself. With `zfs receive -s`,
//! what was received is kept and the transfer can be resumed later from
//! the `receive_resume_token` of the target.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::access::{
    audit_delegated, elevation_failure, envelope_line, helper_argv, ActionError, Capabilities,
    Route, Unavailable,
};
use crate::command::{Command, Tool};
use crate::helper::{Envelope, ErrorCode, Report, Response};
use crate::ops::{Request, Step};
use crate::runner::Runner;
use crate::sendrecv::{ReceiveFrom, ReceiveOptions, SendOptions, SendTo, Sink, Source};
use crate::server::{Server, SshTarget};

/// Where the data of a send goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// Another dataset of the same server.
    SameServer(ReceiveOptions),
    /// A dataset of another server of the list, through this computer.
    OtherServer {
        server: Box<Server>,
        receive: ReceiveOptions,
    },
    /// A host reached by the server's own `ssh` (root's keys).
    Ssh {
        target: SshTarget,
        receive: ReceiveOptions,
    },
    /// A new file on the server.
    ServerFile(String),
    /// A new file on this computer.
    LocalFile(PathBuf),
}

/// Where the data of a receive comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    ServerFile(String),
    LocalFile(PathBuf),
}

/// A transfer asked by the user, on the current server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    Send {
        send: SendOptions,
        to: Destination,
        /// Resume: read the token from the target before sending.
        read_token: bool,
    },
    Receive {
        receive: ReceiveOptions,
        from: Origin,
    },
}

impl Job {
    /// The request made on the current server (with a placeholder token
    /// when it is read at run time).
    pub fn request(&self) -> Request {
        match self {
            Job::Send {
                send,
                to,
                read_token,
            } => {
                let mut send = send.clone();
                if *read_token {
                    send.resume_token = Some("0".into());
                }
                Request::Send {
                    send,
                    to: match to {
                        Destination::SameServer(receive) => SendTo::Receive {
                            receive: receive.clone(),
                        },
                        Destination::OtherServer { .. } | Destination::LocalFile(_) => {
                            SendTo::Stream {}
                        }
                        Destination::Ssh { target, receive } => SendTo::Ssh {
                            host: target.host.clone(),
                            user: target.user.clone(),
                            port: target.port,
                            identity: target.identity.as_ref().map(|p| p.display().to_string()),
                            receive: receive.clone(),
                        },
                        Destination::ServerFile(path) => SendTo::File { path: path.clone() },
                    },
                }
            }
            Job::Receive { receive, from } => Request::Receive {
                receive: receive.clone(),
                from: match from {
                    Origin::ServerFile(path) => ReceiveFrom::File { path: path.clone() },
                    Origin::LocalFile(_) => ReceiveFrom::Stream {},
                },
            },
        }
    }

    /// The receiving side, when it is `zfs receive`.
    pub fn receive(&self) -> Option<&ReceiveOptions> {
        match self {
            Job::Send { to, .. } => match to {
                Destination::SameServer(receive)
                | Destination::OtherServer { receive, .. }
                | Destination::Ssh { receive, .. } => Some(receive),
                Destination::ServerFile(_) | Destination::LocalFile(_) => None,
            },
            Job::Receive { receive, .. } => Some(receive),
        }
    }
}

/// Where a transfer stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub bytes: u64,
    /// Estimated size of the stream, when known.
    pub total: Option<u64>,
    pub elapsed: Duration,
}

impl Progress {
    /// Average speed, in bytes per second.
    pub fn rate(&self) -> u64 {
        let secs = self.elapsed.as_secs_f64();
        if secs < 0.5 {
            0
        } else {
            (self.bytes as f64 / secs) as u64
        }
    }

    /// Fraction done, between 0 and 1, when the size is known.
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total.filter(|&t| t > 0)?;
        Some((self.bytes as f64 / total as f64).clamp(0.0, 1.0))
    }

    /// Time left at the average speed, when the size is known.
    pub fn remaining(&self) -> Option<Duration> {
        let total = self.total?;
        let rate = self.rate();
        (rate > 0).then(|| Duration::from_secs(total.saturating_sub(self.bytes) / rate))
    }
}

/// Asks a running transfer to stop. Clones share the same flag.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// A finished transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    pub bytes: u64,
    pub elapsed: Duration,
}

/// A server and how changes are made there.
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub server: Server,
    pub caps: Capabilities,
}

/// What runs where.
#[allow(clippy::large_enum_variant)] // Built once per transfer.
enum Plan {
    /// One request does everything on one server.
    Single(Endpoint, Envelope),
    /// The stream of one server goes to another one through this computer.
    Relay {
        from: Endpoint,
        send: Envelope,
        to: Endpoint,
        receive: Envelope,
    },
    /// The stream of a server goes to a file on this computer.
    ToFile(Endpoint, Envelope, PathBuf),
    /// A file of this computer goes to a server.
    FromFile(PathBuf, Endpoint, Envelope),
}

fn envelope(request: Request, ticket: &Option<String>) -> Envelope {
    let envelope = Envelope::new(request);
    match ticket {
        Some(ticket) => envelope.with_ticket(ticket.clone()),
        None => envelope,
    }
}

/// Reads the resume token kept by an interrupted `zfs receive -s`.
pub fn read_resume_token(runner: &dyn Runner, dataset: &str) -> Result<Option<String>, String> {
    let command = Command {
        tool: Tool::Zfs,
        args: [
            "get",
            "-H",
            "-p",
            "-o",
            "value",
            "receive_resume_token",
            dataset,
        ]
        .map(str::to_owned)
        .to_vec(),
    };
    let text = runner.run(&command).map_err(|e| e.to_string())?;
    let token = text.trim();
    Ok((!token.is_empty() && token != "-").then(|| token.to_owned()))
}

/// Why a request cannot be made on a server.
fn check(endpoint: &Endpoint, request: &Request) -> Result<(), ActionError> {
    request.validate().map_err(|e| ActionError::Helper {
        code: ErrorCode::from(&e),
        detail: e.to_string(),
    })?;
    endpoint
        .caps
        .check(request)
        .map_err(ActionError::Unavailable)
}

/// Runs a transfer from the current server. Blocks until it is done:
/// call it from a background thread. `progress` is called a few times a
/// second.
pub fn run(
    job: &Job,
    server: &Server,
    caps: &Capabilities,
    ticket: Option<String>,
    cancel: &Cancel,
    progress: &mut dyn FnMut(&Progress),
) -> Result<Done, ActionError> {
    let here = Endpoint {
        server: server.clone(),
        caps: caps.clone(),
    };
    let mut request = job.request();

    // The other server, and how changes are made there.
    let there = match job {
        Job::Send {
            to: Destination::OtherServer { server, receive },
            ..
        } => {
            let runner = server.runner();
            let parent = receive.delegation_dataset().to_owned();
            let caps = Capabilities::probe(server, runner.as_ref(), &[parent]);
            Some(Endpoint {
                server: (**server).clone(),
                caps,
            })
        }
        _ => None,
    };

    // Resuming: the token is on the receiving side.
    if let (
        Job::Send {
            to,
            read_token: true,
            ..
        },
        Request::Send { send, .. },
    ) = (job, &mut request)
    {
        let (runner, target) = match to {
            Destination::SameServer(receive) => (server.runner(), &receive.target),
            Destination::OtherServer { server, receive } => (server.runner(), &receive.target),
            _ => {
                return Err(ActionError::Failed(
                    "the resume token must be typed for this destination".into(),
                ))
            }
        };
        match read_resume_token(runner.as_ref(), target) {
            Ok(Some(token)) => send.resume_token = Some(token),
            Ok(None) => {
                return Err(ActionError::Failed(format!(
                    "{target}: no interrupted transfer to resume (receive_resume_token is empty)"
                )))
            }
            Err(detail) => return Err(ActionError::Failed(detail)),
        }
    }

    let delegated = here.caps.route == Route::Delegated;
    let plan = match (job, request) {
        // With delegation, `zfs` alone cannot connect the two commands:
        // the stream goes through this computer.
        (
            Job::Send {
                to: Destination::SameServer(receive),
                ..
            },
            Request::Send { send, .. },
        ) if delegated => Plan::Relay {
            from: here.clone(),
            send: envelope(
                Request::Send {
                    send,
                    to: SendTo::Stream {},
                },
                &ticket,
            ),
            to: here,
            receive: envelope(
                Request::Receive {
                    receive: receive.clone(),
                    from: ReceiveFrom::Stream {},
                },
                &ticket,
            ),
        },
        (
            Job::Send {
                to: Destination::OtherServer { receive, .. },
                ..
            },
            send,
        ) => Plan::Relay {
            from: here,
            send: envelope(send, &ticket),
            to: there.expect("target server"),
            receive: envelope(
                Request::Receive {
                    receive: receive.clone(),
                    from: ReceiveFrom::Stream {},
                },
                &ticket,
            ),
        },
        (
            Job::Send {
                to: Destination::LocalFile(path),
                ..
            },
            send,
        ) => Plan::ToFile(here, envelope(send, &ticket), path.clone()),
        (
            Job::Receive {
                from: Origin::LocalFile(path),
                ..
            },
            receive,
        ) => Plan::FromFile(path.clone(), here, envelope(receive, &ticket)),
        (_, request) => Plan::Single(here, envelope(request, &ticket)),
    };

    match &plan {
        Plan::Single(at, e) | Plan::ToFile(at, e, _) | Plan::FromFile(_, at, e) => {
            check(at, &e.request)?
        }
        Plan::Relay {
            from,
            send,
            to,
            receive,
        } => {
            check(from, &send.request)?;
            check(to, &receive.request)?;
        }
    }

    let started = Instant::now();
    let result = execute(plan, cancel, &mut |bytes, total| {
        progress(&Progress {
            bytes,
            total,
            elapsed: started.elapsed(),
        })
    });
    result.map(|bytes| Done {
        bytes,
        elapsed: started.elapsed(),
    })
}

// ----- Execution ---------------------------------------------------------

/// What the standard error of one side said.
#[derive(Debug, Default)]
struct SideState {
    size: Option<u64>,
    copied: u64,
    response: Option<Response>,
    /// Other lines, kept for the error messages.
    other: String,
}

/// What a side does with the data.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Data {
    /// Nothing: the side does the whole transfer itself.
    None,
    /// The side writes the stream on its standard output.
    Out,
    /// The side reads the stream on its standard input.
    In,
}

/// One running side of a transfer: the helper, or `zfs` itself with
/// delegation.
struct Side {
    endpoint: Endpoint,
    request: Request,
    child: Proc,
    /// The program started (`pkexec`, `sudo`, `ssh`...), to explain an
    /// exit without answer.
    program: String,
    helper: bool,
    stdin: Option<Box<dyn Write + Send>>,
    stdout: Option<Box<dyn Read + Send>>,
    state: Arc<Mutex<SideState>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

/// A started side: its process, standard input, output and error.
type Started = (
    Proc,
    Option<Box<dyn Write + Send>>,
    Option<Box<dyn Read + Send>>,
    Box<dyn Read + Send>,
);

/// The process of a side: started here, or by the administrator session.
enum Proc {
    Child(Child),
    Session(crate::session::SessionChild),
}

impl Proc {
    fn kill(&mut self) {
        // A helper of the session runs as root: it stops through its
        // standard input instead.
        if let Proc::Child(child) = self {
            let _ = child.kill();
        }
    }

    fn finished(&mut self) -> bool {
        match self {
            Proc::Child(child) => matches!(child.try_wait(), Ok(Some(_))),
            Proc::Session(child) => child.try_wait().is_some(),
        }
    }

    /// The exit code; `None` when the process was killed.
    fn wait(&mut self) -> Result<Option<i32>, ActionError> {
        match self {
            Proc::Child(child) => child.wait().map(|s| s.code()).map_err(spawn_error),
            Proc::Session(child) => Ok(child.wait()),
        }
    }
}

fn spawn_error(error: impl std::fmt::Display) -> ActionError {
    ActionError::Failed(error.to_string())
}

impl Side {
    fn start(endpoint: &Endpoint, envelope: &Envelope, data: Data) -> Result<Side, ActionError> {
        let runner = endpoint.server.runner();
        let state = Arc::new(Mutex::new(SideState::default()));
        let (process, program, helper) = match &endpoint.caps.route {
            Route::ReadOnly => return Err(ActionError::Unavailable(Unavailable::ReadOnly)),
            Route::Helper(_) => {
                let argv = helper_argv(runner.as_ref(), &endpoint.caps.route)?;
                let session = if crate::session::applies(&runner.location(), &argv) {
                    crate::session::spawn(&argv)?
                } else {
                    None
                };
                let process = match session {
                    Some(child) => Err(child),
                    None => Ok(runner.process(&argv).map_err(spawn_error)?),
                };
                (process, argv[0].clone(), true)
            }
            Route::Delegated => {
                if endpoint.caps.ticket_required(envelope.request.class())
                    && envelope.ticket.is_none()
                {
                    return Err(ActionError::Helper {
                        code: ErrorCode::TicketRequired,
                        detail: String::new(),
                    });
                }
                let Some(Step::Transfer {
                    source,
                    sink,
                    estimate,
                }) = envelope.request.plan().into_iter().next()
                else {
                    return Err(ActionError::Unavailable(Unavailable::NotDelegable));
                };
                let command = match (source, sink, data) {
                    (Source::Zfs(send), Sink::Stdout, Data::Out) => send,
                    (Source::Stdin, Sink::Zfs(receive), Data::In) => receive,
                    _ => return Err(ActionError::Unavailable(Unavailable::NotDelegable)),
                };
                if let Some(estimate) = estimate {
                    if let Ok(text) = runner.run(&estimate) {
                        state.lock().expect("state").size = crate::sendrecv::parse_estimate(&text);
                    }
                }
                let process = runner.zfs_process(&command).map_err(spawn_error)?;
                (Ok(process), "zfs".to_owned(), false)
            }
        };
        let (child, mut stdin, stdout, stderr): Started = match process {
            Ok(mut process) => {
                let stdin = if helper || data == Data::In {
                    Stdio::piped()
                } else {
                    Stdio::null()
                };
                let stdout = if helper || data == Data::Out {
                    Stdio::piped()
                } else {
                    Stdio::null()
                };
                let mut child = process
                    .stdin(stdin)
                    .stdout(stdout)
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| ActionError::Failed(format!("{program}: {e}")))?;
                let stdin = child
                    .stdin
                    .take()
                    .map(|s| Box::new(s) as Box<dyn Write + Send>);
                let stdout = child
                    .stdout
                    .take()
                    .map(|s| Box::new(s) as Box<dyn Read + Send>);
                let stderr = Box::new(child.stderr.take().expect("piped"));
                (Proc::Child(child), stdin, stdout, stderr)
            }
            Err(mut child) => {
                let stdin = child
                    .stdin
                    .take()
                    .map(|s| Box::new(s) as Box<dyn Write + Send>);
                let stdout = child
                    .stdout
                    .take()
                    .map(|s| Box::new(s) as Box<dyn Read + Send>);
                let stderr = Box::new(child.stderr.take().expect("piped"));
                (Proc::Session(child), stdin, stdout, stderr)
            }
        };
        if helper {
            // The request first, on one line; the stream (if any) after.
            let line = envelope_line(envelope)?;
            if let Some(input) = stdin.as_mut() {
                let _ = input.write_all(&line).and_then(|()| input.flush());
            }
        }
        let reader = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || read_reports(stderr, &state, helper))
        };
        Ok(Side {
            endpoint: endpoint.clone(),
            request: envelope.request.clone(),
            stdout,
            child,
            program,
            helper,
            stdin,
            state,
            reader: Some(reader),
        })
    }

    /// Stops the side: closes its standard input (the helper then stops
    /// its own commands) and ends the process when it is ours.
    fn stop(&mut self) {
        self.stdin = None;
        // `pkexec` and `sudo` run as root: they cannot be ended by the
        // user, and stop through their standard input instead.
        self.child.kill();
    }

    fn finished(&mut self) -> bool {
        self.child.finished()
    }

    fn size(&self) -> Option<u64> {
        self.state.lock().expect("state").size
    }

    fn copied(&self) -> u64 {
        self.state.lock().expect("state").copied
    }

    /// Waits for the end of the side and reads its answer.
    fn finish(mut self) -> Result<String, ActionError> {
        self.stdin = None;
        let mut stdout = Vec::new();
        if let Some(mut out) = self.stdout.take() {
            let _ = out.read_to_end(&mut stdout);
        }
        let code = self.child.wait()?;
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        let state = std::mem::take(&mut *self.state.lock().expect("state"));
        let other = state.other.trim().to_owned();
        if !self.helper {
            let result = if code == Some(0) {
                Ok(String::new())
            } else if other.is_empty() {
                Err(ActionError::Failed(format!("zfs: exit code {code:?}")))
            } else {
                Err(ActionError::Failed(other))
            };
            let audited = result.as_ref().map(|_| ()).map_err(Clone::clone);
            audit_delegated(
                &self.endpoint.server,
                &self.endpoint.caps,
                &Envelope::new(self.request.clone()),
                &audited,
            );
            return result;
        }
        let response = state
            .response
            .or_else(|| serde_json::from_slice::<Response>(&stdout).ok());
        match response {
            Some(Response::Ok { output }) => Ok(output),
            Some(Response::Error { code, detail }) => Err(ActionError::Helper { code, detail }),
            None => Err(elevation_failure(&self.program, code, other)),
        }
    }
}

/// Reads the standard error of a side: the reports of the helper, or the
/// messages of `zfs`.
fn read_reports(stderr: impl Read, state: &Mutex<SideState>, helper: bool) {
    use std::io::BufRead;
    for line in std::io::BufReader::new(stderr).lines() {
        let Ok(line) = line else { break };
        let mut state = state.lock().expect("state");
        match helper.then(|| Report::parse(&line)).flatten() {
            Some(Report::Size(size)) => state.size = Some(size),
            Some(Report::Progress(bytes)) => state.copied = bytes,
            Some(Report::Response(response)) => state.response = Some(response),
            Some(Report::Stage(_) | Report::Log(_)) | None => {
                if state.other.len() < 16 * 1024 {
                    state.other.push_str(&line);
                    state.other.push('\n');
                }
            }
        }
    }
}

/// Copies a stream in a thread, counting the bytes. Ends at the end of
/// the stream or at the first error; the write end is closed then.
fn copy_thread(
    mut from: Box<dyn Read + Send>,
    mut to: Box<dyn Write + Send>,
    counter: Arc<AtomicU64>,
) -> std::thread::JoinHandle<Result<(), String>> {
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            let n = match from.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("read: {e}")),
            };
            to.write_all(&buffer[..n])
                .map_err(|e| format!("write: {e}"))?;
            counter.fetch_add(n as u64, Ordering::Relaxed);
        }
        to.flush().map_err(|e| format!("write: {e}"))
    })
}

const TICK: Duration = Duration::from_millis(200);

fn execute(
    plan: Plan,
    cancel: &Cancel,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<u64, ActionError> {
    match plan {
        Plan::Single(at, envelope) => {
            let mut side = Side::start(&at, &envelope, Data::None)?;
            let mut stopped = false;
            while !side.finished() {
                if cancel.is_cancelled() && !stopped {
                    side.stop();
                    stopped = true;
                }
                progress(side.copied(), side.size());
                std::thread::sleep(TICK);
            }
            progress(side.copied(), side.size());
            let copied = side.copied();
            let result = side.finish();
            if cancel.is_cancelled() {
                return Err(ActionError::Interrupted);
            }
            result.map(|output| output.trim().parse().unwrap_or(copied))
        }
        Plan::Relay {
            from,
            send,
            to,
            receive,
        } => {
            let mut sender = Side::start(&from, &send, Data::Out)?;
            let mut receiver = match Side::start(&to, &receive, Data::In) {
                Ok(side) => side,
                Err(error) => {
                    sender.stop();
                    let _ = sender.finish();
                    return Err(error);
                }
            };
            let counter = Arc::new(AtomicU64::new(0));
            let stream = sender.stdout.take().expect("stream");
            let input = receiver.stdin.take().expect("stream");
            let copy = copy_thread(Box::new(stream), Box::new(input), Arc::clone(&counter));
            let mut stopped = false;
            while !copy.is_finished() {
                if cancel.is_cancelled() && !stopped {
                    // The receiving side then sees the stream end early
                    // and keeps what it got (`-s`).
                    sender.stop();
                    stopped = true;
                }
                progress(counter.load(Ordering::Relaxed), sender.size());
                std::thread::sleep(TICK);
            }
            let copied = copy.join().unwrap_or_else(|_| Err("copy failed".into()));
            if copied.is_err() {
                // The receiving side failed: stop sending.
                sender.stop();
            }
            progress(counter.load(Ordering::Relaxed), sender.size());
            let sent = sender.finish();
            let received = receiver.finish();
            if cancel.is_cancelled() {
                return Err(ActionError::Interrupted);
            }
            match (sent, received) {
                (Ok(_), Ok(_)) => Ok(counter.load(Ordering::Relaxed)),
                // The receiving side's error explains a broken stream.
                (_, Err(error)) => Err(error),
                (Err(error), Ok(_)) => Err(error),
            }
        }
        Plan::ToFile(from, send, path) => {
            let file = create_new(&path)?;
            let mut sender = Side::start(&from, &send, Data::Out)?;
            let counter = Arc::new(AtomicU64::new(0));
            let stream = sender.stdout.take().expect("stream");
            let copy = copy_thread(Box::new(stream), Box::new(file), Arc::clone(&counter));
            let mut stopped = false;
            while !copy.is_finished() {
                if cancel.is_cancelled() && !stopped {
                    sender.stop();
                    stopped = true;
                }
                progress(counter.load(Ordering::Relaxed), sender.size());
                std::thread::sleep(TICK);
            }
            let copied = copy.join().unwrap_or_else(|_| Err("copy failed".into()));
            if copied.is_err() {
                sender.stop();
            }
            progress(counter.load(Ordering::Relaxed), sender.size());
            let sent = sender.finish();
            let result = match (cancel.is_cancelled(), sent, copied) {
                (true, _, _) => Err(ActionError::Interrupted),
                (false, Err(error), _) => Err(error),
                (false, Ok(_), Err(detail)) => {
                    Err(ActionError::Failed(format!("{}: {detail}", path.display())))
                }
                (false, Ok(_), Ok(())) => Ok(counter.load(Ordering::Relaxed)),
            };
            if result.is_err() {
                // A partial stream cannot be received: do not keep it.
                let _ = std::fs::remove_file(&path);
            }
            result
        }
        Plan::FromFile(path, to, receive) => {
            let file = std::fs::File::open(&path)
                .map_err(|e| ActionError::Failed(format!("{}: {e}", path.display())))?;
            let total = file.metadata().ok().map(|m| m.len());
            let mut receiver = Side::start(&to, &receive, Data::In)?;
            let counter = Arc::new(AtomicU64::new(0));
            let input = receiver.stdin.take().expect("stream");
            let copy = copy_thread(Box::new(file), Box::new(input), Arc::clone(&counter));
            let mut stopped = false;
            while !copy.is_finished() {
                if cancel.is_cancelled() && !stopped {
                    receiver.stop();
                    stopped = true;
                }
                progress(counter.load(Ordering::Relaxed), total);
                std::thread::sleep(TICK);
            }
            let _ = copy.join();
            progress(counter.load(Ordering::Relaxed), total);
            let received = receiver.finish();
            if cancel.is_cancelled() {
                return Err(ActionError::Interrupted);
            }
            received.map(|_| counter.load(Ordering::Relaxed))
        }
    }
}

/// Creates a file that does not exist yet, readable by its owner only.
fn create_new(path: &Path) -> Result<std::fs::File, ActionError> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| ActionError::Failed(format!("{}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sendrecv::Naming;

    fn receive(target: &str) -> ReceiveOptions {
        ReceiveOptions {
            target: target.into(),
            resumable: true,
            ..Default::default()
        }
    }

    fn send() -> SendOptions {
        SendOptions {
            snapshot: "tank/home@b".into(),
            ..Default::default()
        }
    }

    #[test]
    fn jobs_give_the_request_of_the_current_server() {
        let job = Job::Send {
            send: send(),
            to: Destination::SameServer(receive("backup/home")),
            read_token: false,
        };
        let request = job.request();
        assert!(matches!(
            &request,
            Request::Send {
                to: SendTo::Receive { .. },
                ..
            }
        ));
        assert!(request.validate().is_ok());
        assert_eq!(request.class(), crate::ops::OperationClass::Standard);

        let job = Job::Send {
            send: send(),
            to: Destination::LocalFile("/tmp/home.zfs".into()),
            read_token: false,
        };
        assert!(matches!(
            job.request(),
            Request::Send {
                to: SendTo::Stream {},
                ..
            }
        ));
        assert_eq!(job.request().class(), crate::ops::OperationClass::Sensitive);
        assert!(job.receive().is_none());

        // The token is read at run time: the request stays valid.
        let job = Job::Send {
            send: SendOptions::default(),
            to: Destination::SameServer(receive("backup/home")),
            read_token: true,
        };
        assert!(job.request().validate().is_ok());

        let mut forced = receive("backup/home");
        forced.force = true;
        forced.naming = Naming::KeepPath;
        let job = Job::Receive {
            receive: forced,
            from: Origin::ServerFile("/srv/home.zfs".into()),
        };
        assert_eq!(job.request().class(), crate::ops::OperationClass::Sensitive);
        assert!(job.receive().unwrap().force);
    }

    #[test]
    fn progress_figures() {
        let progress = Progress {
            bytes: 50,
            total: Some(200),
            elapsed: Duration::from_secs(5),
        };
        assert_eq!(progress.rate(), 10);
        assert_eq!(progress.fraction(), Some(0.25));
        assert_eq!(progress.remaining(), Some(Duration::from_secs(15)));
        assert_eq!(Progress::default().fraction(), None);
    }

    #[test]
    fn copies_and_counts() {
        let counter = Arc::new(AtomicU64::new(0));
        let data = vec![7u8; 3 << 20];
        let sink = Arc::new(Mutex::new(Vec::new()));
        struct Shared(Arc<Mutex<Vec<u8>>>);
        impl Write for Shared {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let copy = copy_thread(
            Box::new(std::io::Cursor::new(data.clone())),
            Box::new(Shared(Arc::clone(&sink))),
            Arc::clone(&counter),
        );
        assert!(copy.join().unwrap().is_ok());
        assert_eq!(counter.load(Ordering::Relaxed), data.len() as u64);
        assert_eq!(*sink.lock().unwrap(), data);
    }
}
