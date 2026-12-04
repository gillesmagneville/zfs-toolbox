// SPDX-License-Identifier: GPL-3.0-only
//! `zfs-toolbox-helper --session`: the administrator session.
//!
//! Started once through `pkexec` by the application, it starts this same
//! program, in its ordinary one-request mode, for each request the
//! application sends (see `zfs_core::session`). It receives nothing but
//! the standard input, output and error of that helper: no command, no
//! argument, no environment. It stops when the application closes the
//! socket (window closed, rights given back, idle limit, crash).

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::process::{Command, ExitCode, Stdio};

use zfs_core::helper::HelperPolicy;
use zfs_core::session::{
    receive_message, send_message, status_message, READY, REFUSED, SESSION_ENV,
};

/// Whether descriptor 0 is a `SOCK_SEQPACKET` socket.
fn is_seqpacket(fd: BorrowedFd<'_>) -> bool {
    use std::os::fd::AsRawFd;
    let mut kind: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: kind and len are valid for getsockopt to write.
    let rc = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut kind as *mut libc::c_int).cast(),
            &mut len,
        )
    };
    rc == 0 && kind == libc::SOCK_SEQPACKET
}

pub fn serve(is_root: bool, policy: &Result<HelperPolicy, String>) -> ExitCode {
    // SAFETY: descriptor 0 stays open for the whole life of the process.
    let socket = unsafe { BorrowedFd::borrow_raw(0) };
    if !is_root || !is_seqpacket(socket) {
        eprintln!("zfs-toolbox-helper: --session is started by ZFS Toolbox only");
        return ExitCode::from(2);
    }
    // A broken policy refuses too: each request would fail anyway.
    if !policy.as_ref().is_ok_and(|p| p.admin_session) {
        let _ = send_message(socket, REFUSED, &[]);
        return ExitCode::SUCCESS;
    }
    // The helper started for each request is this very program.
    let Ok(program) = std::env::current_exe() else {
        return ExitCode::from(2);
    };
    if send_message(socket, READY, &[]).is_err() {
        return ExitCode::from(2);
    }
    let mut buffer = [0u8; 16];
    loop {
        let (n, fds) = match receive_message(socket, &mut buffer, 3) {
            Ok((0, _)) | Err(_) => break,
            Ok(message) => message,
        };
        let Ok(id) = <[u8; 8]>::try_from(&buffer[..n]).map(u64::from_le_bytes) else {
            continue;
        };
        let Ok([stdin, stdout, stderr]) = <[OwnedFd; 3]>::try_from(fds) else {
            let _ = send_message(socket, &status_message(id, -1), &[]);
            continue;
        };
        let spawned = Command::new(&program)
            .env(SESSION_ENV, "1")
            .stdin(Stdio::from(stdin))
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .spawn();
        match spawned {
            Ok(mut child) => {
                let socket = socket.try_clone_to_owned();
                std::thread::spawn(move || {
                    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
                    if let Ok(socket) = socket {
                        let _ = send_message(socket.as_fd(), &status_message(id, code), &[]);
                    }
                });
            }
            Err(_) => {
                let _ = send_message(socket, &status_message(id, -1), &[]);
            }
        }
    }
    ExitCode::SUCCESS
}
