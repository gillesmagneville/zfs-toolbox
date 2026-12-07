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

/// Locale of the commands run, locally and on remote servers.
///
/// Messages stay in untranslated English and numbers keep their plain
/// format, as with `C`, so that the output can be parsed; but the character
/// set is UTF-8. With plain `C`, `zfs` cannot create a mount point whose
/// name has a non-ASCII character such as `é` (`failed to create
/// mountpoint: Invalid or incomplete multibyte or wide character`).
/// `C.UTF-8` is built into glibc 2.35 and shipped by Debian, Ubuntu and
/// RHEL 9; where it is missing, the programs fall back to `C`.
pub const COMMAND_LOCALE: &str = "C.UTF-8";

/// What a program printed and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// Runs a [`Command`] and returns its standard output.
pub trait Runner: Send + Sync {
    /// Runs `zfs` or `zpool`, writing `input` on its standard input.
    fn run_with_input(&self, command: &Command, input: Option<&[u8]>) -> Result<String>;

    /// Runs another program (`id`, `sudo`, the helper...) given as an
    /// argument vector, and returns its output whatever its exit code.
    fn exec(&self, argv: &[String], input: Option<&[u8]>) -> Result<Output>;

    /// Short description of where commands run, for messages and logs.
    fn location(&self) -> String;

    /// Prepares `zfs` or `zpool` without starting it, for the commands
    /// whose standard input or output is a stream (`zfs send`...). The
    /// caller chooses the standard streams.
    fn zfs_process(&self, command: &Command) -> Result<std::process::Command>;

    /// Prepares another program (the helper...) without starting it.
    fn process(&self, argv: &[String]) -> Result<std::process::Command>;

    fn run(&self, command: &Command) -> Result<String> {
        self.run_with_input(command, None)
    }

    /// Runs several commands; over SSH they share one connection.
    fn run_batch(&self, commands: &[Command]) -> Vec<Result<String>> {
        commands.iter().map(|c| self.run(c)).collect()
    }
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

/// Starts a process, writes `input` and collects its output.
fn spawn(
    mut command: std::process::Command,
    program: &str,
    input: Option<&[u8]>,
) -> Result<std::process::Output> {
    use std::io::Write;
    use std::process::Stdio;
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|source| Error::Spawn {
        program: program.to_owned(),
        source,
    })?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        // A write error means the program exited early; its status says why.
        let _ = stdin.write_all(data);
    }
    child.wait_with_output().map_err(|source| Error::Spawn {
        program: program.to_owned(),
        source,
    })
}

fn to_output(output: std::process::Output) -> Output {
    Output {
        code: output.status.code(),
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}

/// Finds a program in the fixed system directories (never `$PATH`).
pub fn locate_program(name: &str) -> Option<std::path::PathBuf> {
    if name.starts_with('/') {
        let path = std::path::PathBuf::from(name);
        return path.is_file().then_some(path);
    }
    ZFS_PATH
        .split(':')
        .map(|dir| std::path::Path::new(dir).join(name))
        .find(|path| path.is_file())
}

/// Runs commands on the local system, with a minimal fixed environment.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalRunner;

impl Runner for LocalRunner {
    fn run_with_input(&self, command: &Command, input: Option<&[u8]>) -> Result<String> {
        let program = command.tool.program();
        let path = command.tool.locate().ok_or(Error::ToolNotFound(program))?;
        let mut process = std::process::Command::new(&path);
        process
            .args(&command.args)
            .env_clear()
            .env("PATH", ZFS_PATH)
            .env("LC_ALL", COMMAND_LOCALE);
        check_status(program, spawn(process, program, input)?)
    }

    fn exec(&self, argv: &[String], input: Option<&[u8]>) -> Result<Output> {
        let (program, args) = argv.split_first().ok_or(Error::InvalidConfig {
            reason: "empty command".into(),
        })?;
        let path = locate_program(program).ok_or_else(|| Error::Spawn {
            program: program.clone(),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        })?;
        // The environment is kept: pkexec and sudo clean it themselves, and
        // a site's elevation command may need it.
        let mut process = std::process::Command::new(path);
        process.args(args).env("LC_ALL", COMMAND_LOCALE);
        Ok(to_output(spawn(process, program, input)?))
    }

    fn location(&self) -> String {
        "local".to_owned()
    }

    fn zfs_process(&self, command: &Command) -> Result<std::process::Command> {
        let program = command.tool.program();
        let path = command.tool.locate().ok_or(Error::ToolNotFound(program))?;
        let mut process = std::process::Command::new(&path);
        process
            .args(&command.args)
            .env_clear()
            .env("PATH", ZFS_PATH)
            .env("LC_ALL", COMMAND_LOCALE);
        Ok(process)
    }

    fn process(&self, argv: &[String]) -> Result<std::process::Command> {
        let (program, args) = argv.split_first().ok_or(Error::InvalidConfig {
            reason: "empty command".into(),
        })?;
        let path = locate_program(program).ok_or_else(|| Error::Spawn {
            program: program.clone(),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        })?;
        let mut process = std::process::Command::new(path);
        process.args(args).env("LC_ALL", COMMAND_LOCALE);
        Ok(process)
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
        let mut argv = vec![command.tool.program().to_owned()];
        argv.extend(command.args.iter().cloned());
        Self::remote_argv(&argv)
    }

    /// Any program, with the same fixed environment.
    pub fn remote_argv(argv: &[String]) -> String {
        let mut words = vec![
            "env".to_owned(),
            format!("PATH={ZFS_PATH}"),
            format!("LC_ALL={COMMAND_LOCALE}"),
        ];
        words.extend(argv.iter().map(|a| shell_quote(a)));
        words.join(" ")
    }

    fn ssh(&self, remote: &str, input: Option<&[u8]>) -> Result<std::process::Output> {
        self.target.validate()?;
        let mut process = std::process::Command::new("ssh");
        process.args(self.ssh_args()).arg(remote);
        let output = spawn(process, "ssh", input)?;
        // ssh exits with 255 when the connection itself fails.
        if output.status.code() == Some(255) {
            return Err(Error::Connection {
                host: self.target.destination(),
                detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        Ok(output)
    }
}

/// Separates the outputs of batched commands.
const BATCH_MARKER: &str = "@@zfs-toolbox-exit@@";

impl Runner for SshRunner {
    fn run_with_input(&self, command: &Command, input: Option<&[u8]>) -> Result<String> {
        let output = self.ssh(&Self::remote_command(command), input)?;
        // 127: the remote shell did not find the program.
        if output.status.code() == Some(127) {
            return Err(Error::ToolNotFound(command.tool.program()));
        }
        check_status(command.tool.program(), output)
    }

    fn exec(&self, argv: &[String], input: Option<&[u8]>) -> Result<Output> {
        Ok(to_output(self.ssh(&Self::remote_argv(argv), input)?))
    }

    fn run_batch(&self, commands: &[Command]) -> Vec<Result<String>> {
        if commands.len() < 2 {
            return commands.iter().map(|c| self.run(c)).collect();
        }
        let script: Vec<String> = commands
            .iter()
            .map(|c| {
                format!(
                    "{} 2>/dev/null; printf '\\n{BATCH_MARKER} %d\\n' $?",
                    Self::remote_command(c)
                )
            })
            .collect();
        let output = match self.ssh(&script.join("; "), None) {
            Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
            Err(e) => {
                let text = e.to_string();
                return commands
                    .iter()
                    .map(|_| {
                        Err(Error::Connection {
                            host: self.target.destination(),
                            detail: text.clone(),
                        })
                    })
                    .collect();
            }
        };
        split_batch(&output, commands)
    }

    fn location(&self) -> String {
        self.target.destination()
    }

    fn zfs_process(&self, command: &Command) -> Result<std::process::Command> {
        self.target.validate()?;
        let mut process = std::process::Command::new("ssh");
        process
            .args(self.ssh_args())
            .arg(Self::remote_command(command));
        Ok(process)
    }

    fn process(&self, argv: &[String]) -> Result<std::process::Command> {
        self.target.validate()?;
        let mut process = std::process::Command::new("ssh");
        process.args(self.ssh_args()).arg(Self::remote_argv(argv));
        Ok(process)
    }
}

/// Splits the output of a batch into one result per command.
fn split_batch(output: &str, commands: &[Command]) -> Vec<Result<String>> {
    let mut results = Vec::new();
    let mut current = String::new();
    for line in output.split_inclusive('\n') {
        if let Some(code) = line.trim_end().strip_prefix(BATCH_MARKER) {
            let command = &commands[results.len().min(commands.len() - 1)];
            // printf added a line break before the marker.
            if current.ends_with('\n') {
                current.pop();
            }
            results.push(match code.trim() {
                "0" => Ok(std::mem::take(&mut current)),
                other => {
                    current.clear();
                    Err(Error::CommandFailed {
                        program: command.tool.program().to_owned(),
                        code: other.parse().ok(),
                        stderr: String::new(),
                    })
                }
            });
            if results.len() == commands.len() {
                break;
            }
        } else {
            current.push_str(line);
        }
    }
    while results.len() < commands.len() {
        results.push(Err(Error::CommandFailed {
            program: commands[results.len()].tool.program().to_owned(),
            code: None,
            stderr: "no output".into(),
        }));
    }
    results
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
    fn run_with_input(&self, command: &Command, _input: Option<&[u8]>) -> Result<String> {
        let mut key = vec![command.tool.program().to_owned()];
        key.extend(command.args.iter().cloned());
        self.0.get(&key).cloned().ok_or(Error::CommandFailed {
            program: key.join(" "),
            code: Some(1),
            stderr: "no canned output".into(),
        })
    }

    fn exec(&self, argv: &[String], _input: Option<&[u8]>) -> Result<Output> {
        Ok(match self.0.get(argv) {
            Some(out) => Output {
                code: Some(0),
                stdout: out.clone().into_bytes(),
                stderr: String::new(),
            },
            None => Output {
                code: Some(1),
                stdout: Vec::new(),
                stderr: "no canned output".into(),
            },
        })
    }

    fn location(&self) -> String {
        "fake".to_owned()
    }

    fn zfs_process(&self, _command: &Command) -> Result<std::process::Command> {
        Ok(std::process::Command::new("false"))
    }

    fn process(&self, _argv: &[String]) -> Result<std::process::Command> {
        Ok(std::process::Command::new("false"))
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
        assert!(line.contains(" LC_ALL=C.UTF-8 zpool list -H -p -o "));
    }

    #[test]
    fn keeps_accented_names_intact() {
        // A mount point with a non-ASCII character reaches the remote
        // command unchanged, under a UTF-8 locale.
        let argv = [
            "zfs".to_owned(),
            "set".to_owned(),
            "mountpoint=/home/gilles/Photos-classées".to_owned(),
            "tank/photos".to_owned(),
        ];
        let line = SshRunner::remote_argv(&argv);
        assert!(line.contains(" LC_ALL=C.UTF-8 "));
        assert!(line.ends_with(" zfs set 'mountpoint=/home/gilles/Photos-classées' tank/photos"));
    }

    #[test]
    fn local_commands_use_a_utf8_locale() {
        let process = LocalRunner
            .process(&["sh".to_owned(), "-c".to_owned(), "true".to_owned()])
            .unwrap();
        let locale = process
            .get_envs()
            .find(|(key, _)| *key == "LC_ALL")
            .and_then(|(_, value)| value);
        assert_eq!(locale, Some(std::ffi::OsStr::new("C.UTF-8")));
    }

    #[test]
    fn splits_batched_output() {
        let commands = vec![
            command::version(),
            command::list_pools(),
            command::version(),
        ];
        let output = "a\nb\n\n@@zfs-toolbox-exit@@ 0\n\n@@zfs-toolbox-exit@@ 1\nc\n\n@@zfs-toolbox-exit@@ 0\n";
        let results = split_batch(output, &commands);
        assert_eq!(results[0].as_deref().unwrap(), "a\nb\n");
        assert!(results[1].is_err());
        assert_eq!(results[2].as_deref().unwrap(), "c\n");
        assert!(split_batch("", &commands).iter().all(Result::is_err));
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
