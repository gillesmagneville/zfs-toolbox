// SPDX-License-Identifier: GPL-3.0-only
//! Administrator session: one password per window.
//!
//! Without a session, every change on the local machine starts the helper
//! through `pkexec`, and polkit asks for the password again once its own
//! short delay (`auth_admin_keep`, about 5 minutes) has passed.
//!
//! With a session, the first change starts `zfs-toolbox-helper --session`
//! through `pkexec`: one authentication. That process then starts the
//! ordinary helper for each later request, so the requests themselves,
//! their checks, the site policy (tickets) and the audit log are exactly
//! those of a helper started by `pkexec`. Sensitive operations keep their
//! confirmation in the application.
//!
//! The password is never seen nor kept by the application: polkit asks
//! for it. The session process is reached only through an unnamed socket
//! pair created by the application, and receives only the standard input,
//! output and error of the helper it must start (no command, no argument).
//!
//! The session ends:
//! - when the window (GTK) or the program (TUI) is closed — the socket
//!   closes with the application, even after a crash;
//! - when the user locks it (button of the window, key of the TUI);
//! - after [`IDLE_LIMIT`] without any change;
//! - when the screen is locked (logind `LockedHint`);
//! - when the site forbids sessions (`admin_session = false` in
//!   `/etc/zfs-toolbox/helper.toml`): the helper then refuses, and every
//!   change asks polkit again, as before.
//!
//! Wire format, on a `SOCK_SEQPACKET` socket pair (stdin of the session
//! process):
//! - session → application, once: [`READY`] or [`REFUSED`];
//! - application → session: 8-byte request id (little endian) with three
//!   file descriptors (`SCM_RIGHTS`): stdin, stdout and stderr of the
//!   helper to start;
//! - session → application: 8-byte id, then the 4-byte exit code of that
//!   helper (`-1` when it could not start or was killed).

use std::collections::HashMap;
use std::io::{PipeReader, PipeWriter, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::access::ActionError;

/// Argument that starts the helper as a session.
pub const SESSION_ARG: &str = "--session";
/// Set by the session in the environment of each helper it starts, so
/// that the audit log tells such requests apart (`via = "pkexec-session"`).
pub const SESSION_ENV: &str = "ZFS_TOOLBOX_SESSION";
/// First message of a session that accepts requests.
pub const READY: &[u8] = b"zfs-toolbox-session 1 ready";
/// First message of a session the site policy forbids.
pub const REFUSED: &[u8] = b"zfs-toolbox-session 1 refused";
/// The session ends after this long without any change.
pub const IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);
/// How often the idle limit and the screen lock are checked.
const WATCH_EVERY: Duration = Duration::from_secs(5);

// ----- Socket helpers (shared with the helper) ------------------------------

/// Creates a pair of connected `SOCK_SEQPACKET` Unix sockets.
pub fn socket_pair() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: fds has room for the two descriptors socketpair writes.
    let rc = unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both descriptors were just created and belong to us.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Sends one message, with file descriptors when `fds` is not empty.
pub fn send_message(socket: BorrowedFd<'_>, data: &[u8], fds: &[RawFd]) -> std::io::Result<()> {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr() as *mut libc::c_void,
        iov_len: data.len(),
    };
    let fd_bytes = std::mem::size_of_val(fds) as u32;
    // SAFETY: CMSG_SPACE only computes a size.
    let space = if fds.is_empty() {
        0
    } else {
        unsafe { libc::CMSG_SPACE(fd_bytes) as usize }
    };
    let mut control = vec![0u8; space];
    // SAFETY: msghdr is a plain C struct; all-zero is a valid value.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    if !fds.is_empty() {
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        // SAFETY: the control buffer is CMSG_SPACE(fd_bytes) long, so the
        // first header and its data fit in it.
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(fd_bytes) as _;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr().cast::<u8>(),
                libc::CMSG_DATA(cmsg),
                fd_bytes as usize,
            );
        }
    }
    loop {
        // SAFETY: msg points to buffers that live until the call returns.
        let rc = unsafe { libc::sendmsg(socket.as_raw_fd(), &msg, libc::MSG_NOSIGNAL) };
        if rc >= 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Receives one message and the descriptors that came with it (at most
/// `max_fds`; they are close-on-exec). `Ok((0, _))` means the other side
/// closed the socket.
pub fn receive_message(
    socket: BorrowedFd<'_>,
    buffer: &mut [u8],
    max_fds: usize,
) -> std::io::Result<(usize, Vec<OwnedFd>)> {
    let mut iov = libc::iovec {
        iov_base: buffer.as_mut_ptr().cast(),
        iov_len: buffer.len(),
    };
    let fd_bytes = (max_fds.max(1) * std::mem::size_of::<RawFd>()) as u32;
    // SAFETY: CMSG_SPACE only computes a size.
    let space = unsafe { libc::CMSG_SPACE(fd_bytes) as usize };
    let mut control = vec![0u8; space];
    // SAFETY: msghdr is a plain C struct; all-zero is a valid value.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = space as _;
    let n = loop {
        // SAFETY: msg points to buffers that live until the call returns.
        let rc = unsafe { libc::recvmsg(socket.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if rc >= 0 {
            break rc as usize;
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    };
    let mut fds = Vec::new();
    // SAFETY: the headers are read within msg_controllen, as the kernel
    // filled them; every descriptor received becomes ours (and is closed
    // when dropped, also those beyond max_fds or of a truncated message).
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(cmsg);
                let len = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let count = len / std::mem::size_of::<RawFd>();
                for i in 0..count {
                    let fd = std::ptr::read_unaligned(data.cast::<RawFd>().add(i));
                    fds.push(OwnedFd::from_raw_fd(fd));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }
    if msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "truncated message",
        ));
    }
    Ok((n, fds))
}

/// The reply of the session for one request.
pub fn status_message(id: u64, code: i32) -> [u8; 12] {
    let mut message = [0u8; 12];
    message[..8].copy_from_slice(&id.to_le_bytes());
    message[8..].copy_from_slice(&code.to_le_bytes());
    message
}

fn parse_status(message: &[u8]) -> Option<(u64, i32)> {
    let id = u64::from_le_bytes(message.get(..8)?.try_into().ok()?);
    let code = i32::from_le_bytes(message.get(8..12)?.try_into().ok()?);
    Some((id, code))
}

// ----- Application side ------------------------------------------------------

type Waiters = HashMap<u64, mpsc::Sender<i32>>;

/// A running session.
struct Live {
    socket: Arc<OwnedFd>,
    next: AtomicU64,
    waiters: Arc<Mutex<Waiters>>,
    /// Set when the session process went away.
    dead: Arc<AtomicBool>,
    last_used: Mutex<Instant>,
    pkexec: Mutex<Option<Child>>,
}

impl Live {
    fn touch(&self) {
        *self.last_used.lock().expect("session") = Instant::now();
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // The session process sees the end of its input and exits; it
        // runs as root, so it cannot be killed from here.
        // SAFETY: shutdown on a descriptor we own.
        unsafe {
            libc::shutdown(self.socket.as_raw_fd(), libc::SHUT_RDWR);
        }
        if let Some(mut child) = self.pkexec.lock().ok().and_then(|mut c| c.take()) {
            // Collected aside: a window never waits for it.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

#[derive(Default)]
struct State {
    /// Sessions are used at all (set by the user interfaces).
    enabled: bool,
    /// The site forbids sessions: do not ask again in this process.
    refused: bool,
    live: Option<Arc<Live>>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default)
}

/// Serializes the starts, so that two changes at once ask only once.
fn starting() -> &'static Mutex<()> {
    static STARTING: OnceLock<Mutex<()>> = OnceLock::new();
    STARTING.get_or_init(Mutex::default)
}

/// Lets this process keep administrator rights between changes (the GTK
/// application and the TUI call it; the agent and the command line do not).
pub fn enable() {
    state().lock().expect("session").enabled = true;
}

/// Whether administrator rights are held right now.
pub fn is_active() -> bool {
    current().is_some()
}

/// Gives the administrator rights back. The next change asks for the
/// password again. Changes still running finish first.
pub fn end() {
    let live = state().lock().expect("session").live.take();
    drop(live);
}

fn current() -> Option<Arc<Live>> {
    let mut state = state().lock().expect("session");
    if state
        .live
        .as_ref()
        .is_some_and(|l| l.dead.load(Ordering::SeqCst))
    {
        state.live = None;
    }
    state.live.clone()
}

/// Whether a change through this route goes through a session.
pub(crate) fn applies(location: &str, argv: &[String]) -> bool {
    let state = state().lock().expect("session");
    state.enabled
        && !state.refused
        && location == "local"
        && argv.first().is_some_and(|p| p == "pkexec")
}

/// A helper started by the session.
pub(crate) struct SessionChild {
    pub stdin: Option<PipeWriter>,
    pub stdout: Option<PipeReader>,
    pub stderr: Option<PipeReader>,
    status: mpsc::Receiver<i32>,
    code: Option<Option<i32>>,
    live: Arc<Live>,
}

fn code_of(raw: i32) -> Option<i32> {
    (raw >= 0).then_some(raw)
}

impl SessionChild {
    /// The exit code, once the helper has finished.
    pub fn try_wait(&mut self) -> Option<Option<i32>> {
        if self.code.is_none() {
            match self.status.try_recv() {
                Ok(raw) => self.code = Some(code_of(raw)),
                Err(mpsc::TryRecvError::Disconnected) => self.code = Some(None),
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.code
    }

    /// Waits for the end of the helper; `None` when it was killed or the
    /// session went away.
    pub fn wait(&mut self) -> Option<i32> {
        self.stdin = None;
        if self.code.is_none() {
            self.code = Some(self.status.recv().ok().and_then(code_of));
        }
        self.code.flatten()
    }
}

impl Drop for SessionChild {
    fn drop(&mut self) {
        self.live.touch();
    }
}

/// Starts a helper through the session, opening the session first when
/// needed (`argv` is the route: `pkexec` and the helper). `Ok(None)`: the
/// site forbids sessions, start the helper directly.
pub(crate) fn spawn(argv: &[String]) -> Result<Option<SessionChild>, ActionError> {
    for _ in 0..2 {
        let Some(live) = open(argv)? else {
            return Ok(None);
        };
        match send(&live) {
            Ok(child) => return Ok(Some(child)),
            // The session went away in the meantime: open a new one.
            Err(_) => {
                live.dead.store(true, Ordering::SeqCst);
                let _ = current();
            }
        }
    }
    Err(ActionError::Failed(
        "the administrator session stopped".into(),
    ))
}

fn send(live: &Arc<Live>) -> std::io::Result<SessionChild> {
    let (in_read, in_write) = std::io::pipe()?;
    let (out_read, out_write) = std::io::pipe()?;
    let (err_read, err_write) = std::io::pipe()?;
    let id = live.next.fetch_add(1, Ordering::SeqCst);
    let (sender, receiver) = mpsc::channel();
    live.waiters.lock().expect("session").insert(id, sender);
    live.touch();
    let sent = send_message(
        live.socket.as_fd(),
        &id.to_le_bytes(),
        &[
            in_read.as_raw_fd(),
            out_write.as_raw_fd(),
            err_write.as_raw_fd(),
        ],
    );
    if let Err(error) = sent {
        live.waiters.lock().expect("session").remove(&id);
        return Err(error);
    }
    // Our copies of the helper's ends: closing them lets the readers see
    // the end of the output when the helper exits.
    drop((in_read, out_write, err_write));
    Ok(SessionChild {
        stdin: Some(in_write),
        stdout: Some(out_read),
        stderr: Some(err_read),
        status: receiver,
        code: None,
        live: Arc::clone(live),
    })
}

fn open(argv: &[String]) -> Result<Option<Arc<Live>>, ActionError> {
    let _start = starting().lock().expect("session");
    if let Some(live) = current() {
        return Ok(Some(live));
    }
    if state().lock().expect("session").refused {
        return Ok(None);
    }
    let Some(live) = start(argv)? else {
        return Ok(None);
    };
    let live = Arc::new(live);
    state().lock().expect("session").live = Some(Arc::clone(&live));
    watch(Arc::downgrade(&live));
    Ok(Some(live))
}

fn start(argv: &[String]) -> Result<Option<Live>, ActionError> {
    let failed = |e: std::io::Error| ActionError::Failed(format!("pkexec: {e}"));
    let program = crate::runner::locate_program(&argv[0]).ok_or_else(|| {
        ActionError::Unavailable(crate::access::Unavailable::Missing(argv[0].clone()))
    })?;
    let (ours, theirs) = socket_pair().map_err(failed)?;
    let mut child = {
        let mut command = std::process::Command::new(program);
        command
            .args(&argv[1..])
            .arg(SESSION_ARG)
            .env("LC_ALL", "C")
            .stdin(Stdio::from(theirs))
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        command.spawn().map_err(failed)?
        // The command, and with it our copy of the other end, is dropped
        // here: only the session process keeps it.
    };
    let mut stderr = child.stderr.take().expect("piped");
    let mut buffer = [0u8; 64];
    let first = receive_message(ours.as_fd(), &mut buffer, 0);
    match first {
        Ok((n, _)) if &buffer[..n] == READY => {}
        Ok((n, _)) if &buffer[..n] == REFUSED => {
            state().lock().expect("session").refused = true;
            let _ = child.wait();
            return Ok(None);
        }
        _ => {
            // pkexec stopped before the helper answered: cancelled or
            // refused (126, 127), else an older helper without sessions,
            // which then gets each change directly, as before.
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            let status = child.wait().map_err(failed)?;
            if !matches!(status.code(), Some(126 | 127)) {
                state().lock().expect("session").refused = true;
                return Ok(None);
            }
            return Err(crate::access::elevation_failure(
                "pkexec",
                status.code(),
                text.trim().to_owned(),
            ));
        }
    }
    // Nothing more is expected there, but it must never fill up.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
    });
    let socket = Arc::new(ours);
    let waiters: Arc<Mutex<Waiters>> = Arc::default();
    let dead = Arc::new(AtomicBool::new(false));
    {
        let socket = Arc::clone(&socket);
        let waiters = Arc::clone(&waiters);
        let dead = Arc::clone(&dead);
        std::thread::spawn(move || read_statuses(&socket, &waiters, &dead));
    }
    Ok(Some(Live {
        socket,
        next: AtomicU64::new(1),
        waiters,
        dead,
        last_used: Mutex::new(Instant::now()),
        pkexec: Mutex::new(Some(child)),
    }))
}

fn read_statuses(socket: &OwnedFd, waiters: &Mutex<Waiters>, dead: &AtomicBool) {
    let mut buffer = [0u8; 16];
    loop {
        match receive_message(socket.as_fd(), &mut buffer, 0) {
            Ok((0, _)) | Err(_) => break,
            Ok((n, _)) => {
                if let Some((id, code)) = parse_status(&buffer[..n]) {
                    if let Some(sender) = waiters.lock().expect("session").remove(&id) {
                        let _ = sender.send(code);
                    }
                }
            }
        }
    }
    dead.store(true, Ordering::SeqCst);
    // Whoever still waits learns that the session went away.
    waiters.lock().expect("session").clear();
}

/// Ends the session after the idle limit, or when the screen is locked.
fn watch(live: std::sync::Weak<Live>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(WATCH_EVERY);
        let Some(strong) = live.upgrade() else {
            return;
        };
        if strong.dead.load(Ordering::SeqCst) {
            return;
        }
        // Held by the state, this thread and nothing else: no change runs.
        let idle = Arc::strong_count(&strong) <= 2
            && strong.last_used.lock().expect("session").elapsed() >= IDLE_LIMIT;
        if idle || screen_locked() {
            let mut state = state().lock().expect("session");
            if state.live.as_ref().is_some_and(|l| Arc::ptr_eq(l, &strong)) {
                state.live = None;
            }
            return;
        }
    });
}

/// Whether logind says the session of this user is locked.
fn screen_locked() -> bool {
    let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "self".to_owned());
    let Some(loginctl) = crate::runner::locate_program("loginctl") else {
        return false;
    };
    std::process::Command::new(loginctl)
        .args(["show-session", &session, "-p", "LockedHint", "--value"])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "yes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn messages_carry_descriptors() {
        let (a, b) = socket_pair().unwrap();
        let (reader, mut writer) = std::io::pipe().unwrap();
        send_message(a.as_fd(), &7u64.to_le_bytes(), &[reader.as_raw_fd()]).unwrap();
        drop(reader);
        let mut buffer = [0u8; 16];
        let (n, fds) = receive_message(b.as_fd(), &mut buffer, 3).unwrap();
        assert_eq!(&buffer[..n], &7u64.to_le_bytes());
        assert_eq!(fds.len(), 1);
        writer.write_all(b"hello").unwrap();
        drop(writer);
        let mut text = String::new();
        std::fs::File::from(fds.into_iter().next().unwrap())
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hello");
        drop(a);
        assert_eq!(receive_message(b.as_fd(), &mut buffer, 3).unwrap().0, 0);
    }

    #[test]
    fn statuses_round_trip() {
        assert_eq!(parse_status(&status_message(42, -1)), Some((42, -1)));
        assert_eq!(parse_status(&[1, 2, 3]), None);
    }

    #[test]
    fn only_local_pkexec_routes_use_sessions() {
        let argv = |p: &str| vec![p.to_owned(), "/usr/libexec/x".to_owned()];
        assert!(!applies("local", &argv("pkexec")), "disabled by default");
        enable();
        assert!(applies("local", &argv("pkexec")));
        assert!(!applies("local", &argv("sudo")));
        assert!(!applies("nas", &argv("pkexec")));
    }
}
