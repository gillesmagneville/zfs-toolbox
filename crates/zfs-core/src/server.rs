// SPDX-License-Identifier: GPL-3.0-only
//! Servers managed by the application and how to reach them.
//!
//! The list is read from `/etc/zfs-toolbox/servers.toml` (set up by an
//! administrator, e.g. on a bastion) and then from
//! `$XDG_CONFIG_HOME/zfs-toolbox/servers.toml` (the user's own list). The
//! local machine is always available, as the first entry.
//!
//! ```toml
//! [[server]]
//! name = "nas"
//! transport = "ssh"
//! host = "nas.example.org"
//! user = "admin"          # optional
//! port = 2222             # optional
//! jump = "bastion"        # optional, ssh -J
//! elevation = "sudo-helper"
//!
//! [[server]]
//! name = "backup"
//! transport = "ssh"
//! host = "backup.example.org"
//! elevation = "custom"
//! elevation_command = "pbrun"
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::runner::{LocalRunner, Runner, SshRunner};
use crate::{Error, Result};

/// How administrator rights are obtained on a server, for the operations
/// that change it. Reading never needs elevation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Elevation {
    /// Read-only: no change is possible.
    #[default]
    None,
    /// Rights delegated with `zfs allow`; commands run as the user.
    ZfsAllow,
    /// `sudo` restricted to `zfs-toolbox-helper`.
    SudoHelper,
    /// SSH account whose `authorized_keys` forces the helper as command.
    ForcedCommand,
    /// `pkexec` and polkit (local desktop session).
    Polkit,
    /// The account is root already (e.g. `ssh root@server`, or the
    /// terminal interface started as root): the helper runs directly.
    Direct,
    /// The site's own elevation command (see `elevation_command`).
    Custom,
}

impl Elevation {
    pub const ALL: [Elevation; 7] = [
        Elevation::None,
        Elevation::ZfsAllow,
        Elevation::SudoHelper,
        Elevation::ForcedCommand,
        Elevation::Polkit,
        Elevation::Direct,
        Elevation::Custom,
    ];
}

/// Where an SSH server is and how to log in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTarget {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Jump host, passed to `ssh -J`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<PathBuf>,
}

fn is_ssh_word(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:@,[]%".contains(c))
}

impl SshTarget {
    /// `user@host`, or `host`.
    pub fn destination(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// Rejects values that `ssh` could take for options.
    pub fn validate(&self) -> Result<()> {
        let bad = |field: &'static str, value: &str| Error::InvalidConfig {
            reason: format!("invalid SSH {field} `{value}`"),
        };
        if !is_ssh_word(&self.host) || self.host.contains('@') {
            return Err(bad("host", &self.host));
        }
        if let Some(user) = &self.user {
            if !is_ssh_word(user) || user.contains('@') {
                return Err(bad("user", user));
            }
        }
        if let Some(jump) = &self.jump {
            if !is_ssh_word(jump) {
                return Err(bad("jump host", jump));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "kebab-case")]
pub enum Transport {
    Local,
    Ssh(SshTarget),
}

/// One server of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    #[serde(flatten)]
    pub transport: Transport,
    #[serde(default)]
    pub elevation: Elevation,
    /// Command placed before the helper when `elevation = "custom"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation_command: Option<String>,
}

impl Server {
    /// The local machine, elevated through polkit.
    pub fn local() -> Self {
        Self {
            name: "local".to_owned(),
            transport: Transport::Local,
            elevation: Elevation::Polkit,
            elevation_command: None,
        }
    }

    pub fn runner(&self) -> Box<dyn Runner> {
        match &self.transport {
            Transport::Local => Box::new(LocalRunner),
            Transport::Ssh(target) => Box::new(SshRunner::new(target.clone())),
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self.transport, Transport::Local)
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct ServerFile {
    #[serde(default, rename = "server")]
    servers: Vec<Server>,
}

/// Parses the content of a `servers.toml` file.
pub fn parse_servers(content: &str) -> Result<Vec<Server>> {
    let file: ServerFile = toml::from_str(content).map_err(|e| Error::InvalidConfig {
        reason: e.to_string(),
    })?;
    for server in &file.servers {
        if let Transport::Ssh(target) = &server.transport {
            target.validate()?;
        }
        if server.elevation == Elevation::Custom && server.elevation_command.is_none() {
            return Err(Error::InvalidConfig {
                reason: format!("server `{}`: elevation_command is missing", server.name),
            });
        }
    }
    Ok(file.servers)
}

/// Standard locations of the server lists, system first.
pub fn config_files() -> Vec<PathBuf> {
    let mut files = vec![PathBuf::from("/etc/zfs-toolbox/servers.toml")];
    let user_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")));
    if let Some(dir) = user_dir {
        files.push(dir.join("zfs-toolbox/servers.toml"));
    }
    files
}

/// Loads every server list. The local machine always comes first; a file
/// may redefine it (for instance to change its elevation). Later entries
/// replace earlier ones with the same name.
///
/// Returns the servers and the problems met, so that one broken file does
/// not hide the others.
pub fn load_servers(files: &[PathBuf]) -> (Vec<Server>, Vec<String>) {
    let mut servers = vec![Server::local()];
    let mut problems = Vec::new();
    for file in files {
        let content = match std::fs::read_to_string(file) {
            Ok(content) => content,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                problems.push(format!("{}: {e}", file.display()));
                continue;
            }
        };
        match parse_servers(&content) {
            Ok(list) => {
                for server in list {
                    match servers.iter_mut().find(|s| s.name == server.name) {
                        Some(existing) => *existing = server,
                        None => servers.push(server),
                    }
                }
            }
            Err(e) => problems.push(format!("{}: {e}", file.display())),
        }
    }
    (servers, problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[[server]]
name = "nas"
transport = "ssh"
host = "nas.example.org"
user = "admin"
port = 2222
jump = "bastion"
elevation = "sudo-helper"

[[server]]
name = "backup"
transport = "ssh"
host = "backup"
elevation = "custom"
elevation_command = "pbrun"

[[server]]
name = "local"
transport = "local"
elevation = "zfs-allow"
"#;

    #[test]
    fn parses_server_list() {
        let servers = parse_servers(SAMPLE).unwrap();
        assert_eq!(servers.len(), 3);
        let Transport::Ssh(nas) = &servers[0].transport else {
            panic!("ssh expected")
        };
        assert_eq!(nas.destination(), "admin@nas.example.org");
        assert_eq!(nas.port, Some(2222));
        assert_eq!(servers[0].elevation, Elevation::SudoHelper);
        assert_eq!(servers[1].elevation_command.as_deref(), Some("pbrun"));
        assert_eq!(servers[2].transport, Transport::Local);
    }

    #[test]
    fn rejects_dangerous_hosts() {
        let bad = "[[server]]\nname='x'\ntransport='ssh'\nhost='-oProxyCommand=sh'\n";
        assert!(parse_servers(bad).is_err());
        let bad = "[[server]]\nname='x'\ntransport='ssh'\nhost='a b'\n";
        assert!(parse_servers(bad).is_err());
        let missing = "[[server]]\nname='x'\ntransport='local'\nelevation='custom'\n";
        assert!(parse_servers(missing).is_err());
    }

    #[test]
    fn merges_files_and_keeps_local_first() {
        let dir = std::env::temp_dir().join(format!("zfs-toolbox-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("servers.toml");
        std::fs::write(&file, SAMPLE).unwrap();
        let (servers, problems) = load_servers(&[dir.join("missing.toml"), file]);
        assert!(problems.is_empty());
        assert_eq!(servers.len(), 3);
        assert_eq!(servers[0].name, "local");
        assert_eq!(servers[0].elevation, Elevation::ZfsAllow);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
