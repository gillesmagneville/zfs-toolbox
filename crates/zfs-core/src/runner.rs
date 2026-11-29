// SPDX-License-Identifier: GPL-3.0-only
//! Execution of commands, locally or on a remote server over SSH.
//!
//! Every interface (GTK, TUI) goes through a [`Runner`], so that the same
//! information and actions are available whatever the way of working.

use crate::command::Command;
use crate::server::SshTarget;
use crate::{Error, Result};

/// Fixed search path for `zfs` and `zpool`, locally and on remote servers.
/// On Debian, `/usr/sbin` is not in the `PATH` of ordinary users.
const ZFS_PATH: &str = "/usr/local/sbin:/usr/sbin:/sbin:/usr/local/bin:/usr/bin:/bin";

/// Runs a [`Command`] and returns its standard output.
pub trait Runner: Send + Sync {
    fn run(&self, command: &Command) -> Result<String>;

    /// Short description of where commands run, for messages and logs.
    fn location(&self) -> String;
}

fn check_status(program: &str, output: std::process::Output) -> Result<String> {
    if !output.status.success() {
        return Err(Error::CommandFailed {
            program: program.to_owned(),
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Runs commands on the local system, with a minimal fixed environment.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalRunner;

impl Runner for LocalRunner {
    fn run(&self, command: &Command) -> Result<String> {
        let program = command.tool.program();
        let path = command.tool.locate().ok_or(Error::ToolNotFound(program))?;
        let output = std::process::Command::new(&path)
            .args(&command.args)
            .env_clear()
            .env("PATH", ZFS_PATH)
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|source| Error::Spawn {
                program: program.to_owned(),
                source,
            })?;
        check_status(program, output)
    }

    fn location(&self) -> String {
        "local".to_owned()
    }
}

/// Quotes one word for a POSIX shell (the remote side of `ssh`).
pub fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./,:=@%+".contains(c))
    {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// Runs commands on a remote server with the system `ssh` client.
///
/// Authentication relies on the user's SSH setup (keys, agent,
/// `~/.ssh/config`). `BatchMode` is enabled: the runner never waits for a
/// password prompt that nobody could answer.
#[derive(Debug, Clone)]
pub struct SshRunner {
    target: SshTarget,
}

impl SshRunner {
    pub fn new(target: SshTarget) -> Self {
        Self { target }
    }

    /// The `ssh` arguments placed before the remote command.
    pub fn ssh_args(&self) -> Vec<String> {
        let t = &self.target;
        let mut args = vec![
            "-o".to_owned(),
            "BatchMode=yes".to_owned(),
            "-o".to_owned(),
            "ConnectTimeout=10".to_owned(),
        ];
        if let Some(port) = t.port {
            args.extend(["-p".to_owned(), port.to_string()]);
        }
        if let Some(jump) = &t.jump {
            args.extend(["-J".to_owned(), jump.clone()]);
        }
        if let Some(identity) = &t.identity {
            args.extend(["-i".to_owned(), identity.display().to_string()]);
        }
        args.push("--".to_owned());
        args.push(t.destination());
        args
    }

    /// The command line run by the remote shell.
    pub fn remote_command(command: &Command) -> String {
        let mut words = vec![
            "env".to_owned(),
            format!("PATH={ZFS_PATH}"),
            "LC_ALL=C".to_owned(),
            command.tool.program().to_owned(),
        ];
        words.extend(command.args.iter().map(|a| shell_quote(a)));
        words.join(" ")
    }
}

impl Runner for SshRunner {
    fn run(&self, command: &Command) -> Result<String> {
        self.target.validate()?;
        let output = std::process::Command::new("ssh")
            .args(self.ssh_args())
            .arg(Self::remote_command(command))
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|source| Error::Spawn {
                program: "ssh".to_owned(),
                source,
            })?;
        // ssh exits with 255 when the connection itself fails.
        if output.status.code() == Some(255) {
            return Err(Error::Connection {
                host: self.target.destination(),
                detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        // 127: the remote shell did not find the program.
        if output.status.code() == Some(127) {
            return Err(Error::ToolNotFound(command.tool.program()));
        }
        check_status(command.tool.program(), output)
    }

    fn location(&self) -> String {
        self.target.destination()
    }
}

/// A runner that replays canned output, for tests.
#[cfg(test)]
pub struct FakeRunner(pub std::collections::HashMap<Vec<String>, String>);

#[cfg(test)]
impl FakeRunner {
    pub fn with(outputs: &[(Command, &str)]) -> Self {
        Self(
            outputs
                .iter()
                .map(|(cmd, out)| {
                    let mut key = vec![cmd.tool.program().to_owned()];
                    key.extend(cmd.args.iter().cloned());
                    (key, (*out).to_owned())
                })
                .collect(),
        )
    }
}

#[cfg(test)]
impl Runner for FakeRunner {
    fn run(&self, command: &Command) -> Result<String> {
        let mut key = vec![command.tool.program().to_owned()];
        key.extend(command.args.iter().cloned());
        self.0.get(&key).cloned().ok_or(Error::CommandFailed {
            program: key.join(" "),
            code: Some(1),
            stderr: "no canned output".into(),
        })
    }

    fn location(&self) -> String {
        "fake".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command;

    #[test]
    fn quotes_for_the_remote_shell() {
        assert_eq!(shell_quote("tank/home"), "tank/home");
        assert_eq!(shell_quote("name,used"), "name,used");
        assert_eq!(shell_quote("My Documents"), "'My Documents'");
        assert_eq!(shell_quote("a'b"), r"'a'\''b'");
        assert_eq!(shell_quote("$(reboot)"), "'$(reboot)'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn builds_remote_command() {
        let line = SshRunner::remote_command(&command::list_pools());
        assert!(line.starts_with("env PATH=/usr/local/sbin:"));
        assert!(line.contains(" LC_ALL=C zpool list -H -p -o "));
    }

    #[test]
    fn builds_ssh_arguments() {
        let runner = SshRunner::new(SshTarget {
            host: "nas.example.org".into(),
            user: Some("admin".into()),
            port: Some(2222),
            jump: Some("bastion".into()),
            identity: None,
        });
        let args = runner.ssh_args();
        assert_eq!(args.last().unwrap(), "admin@nas.example.org");
        assert!(args.windows(2).any(|w| w == ["-p", "2222"]));
        assert!(args.windows(2).any(|w| w == ["-J", "bastion"]));
        assert_eq!(args[args.len() - 2], "--");
    }
}
