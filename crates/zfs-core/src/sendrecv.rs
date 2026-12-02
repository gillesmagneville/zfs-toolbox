// SPDX-License-Identifier: GPL-3.0-only
//! `zfs send` and `zfs receive` by hand: their options, validated, and the
//! streams that connect them.
//!
//! A transfer always has a source of data (`zfs send`, a file, or the
//! standard input of the helper) and a sink (`zfs receive` on the same
//! server, `zfs receive` on another host reached by `ssh`, a file, or the
//! standard output of the helper). The privileged helper copies the data
//! from one to the other itself, so that it can count the bytes, report
//! the progress and stop when asked (see [`crate::transfer`]).

use serde::{Deserialize, Serialize};

use crate::command::{Command, Tool};
use crate::names;
use crate::ops::{validate_property_name, validate_property_value, Properties};
use crate::server::SshTarget;
use crate::{Error, Result};

fn is_false(value: &bool) -> bool {
    !*value
}

fn invalid(name: &str, reason: &'static str) -> Error {
    Error::InvalidName {
        name: name.to_owned(),
        reason,
    }
}

/// What `zfs send` sends, and how.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendOptions {
    /// The snapshot sent, `pool/dataset@name`. Ignored when resuming.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub snapshot: String,
    /// Base of an incremental send: `@name`, `pool/dataset@name`, or a
    /// bookmark `pool/dataset#name`. `None` sends everything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Also send the snapshots between the base and the snapshot (`-I`
    /// instead of `-i`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub intermediates: bool,
    /// Resumes an interrupted transfer (`zfs send -t TOKEN`); the token
    /// says what to send, every other option is then ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_token: Option<String>,
    /// The dataset, its descendants, their snapshots and properties
    /// (`-R`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub replicate: bool,
    /// Encrypted data as it is on disk (`-w`): the receiving side never
    /// needs the key.
    #[serde(default, skip_serializing_if = "is_false")]
    pub raw: bool,
    /// Blocks compressed as on disk (`-c`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub compressed: bool,
    /// Blocks larger than 128 KiB kept as they are (`-L`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub large_blocks: bool,
    /// Small blocks embedded in their pointers kept as they are (`-e`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub embedded: bool,
    /// The properties of the dataset (`-p`; always with `-R`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub properties: bool,
    /// The holds of the snapshots (`-h`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub holds: bool,
}

/// How `zfs receive` names what it creates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Naming {
    /// The target is the name of the received dataset.
    #[default]
    Exact,
    /// Below the target, with the sent name except its pool (`-d`).
    KeepPath,
    /// Below the target, with the last element of the sent name (`-e`).
    LastElement,
}

/// How `zfs receive` writes the stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiveOptions {
    /// The receiving dataset (or the parent, see [`Naming`]).
    pub target: String,
    #[serde(default, skip_serializing_if = "is_exact")]
    pub naming: Naming,
    /// Rolls the target back to its last snapshot first, and with `-R`
    /// destroys what the source no longer has (`-F`): changes made on the
    /// target are lost.
    #[serde(default, skip_serializing_if = "is_false")]
    pub force: bool,
    /// Do not mount what is received (`-u`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_mount: bool,
    /// Keep a partly received stream, to resume it (`-s`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub resumable: bool,
    /// Properties set on what is received (`-o name=value`).
    #[serde(default, skip_serializing_if = "Properties::is_empty")]
    pub set: Properties,
    /// Properties of the stream that are not received (`-x name`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Do not receive the holds of the stream (`-h`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_holds: bool,
}

fn is_exact(naming: &Naming) -> bool {
    *naming == Naming::Exact
}

/// Where the data of `zfs send` goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SendTo {
    /// The standard output of the helper: the application passes it on
    /// to another server, or writes it to a file on its own computer.
    Stream {},
    /// A new file on the server.
    File { path: String },
    /// `zfs receive` on the same server.
    Receive { receive: ReceiveOptions },
    /// `zfs receive` on another host, reached by the server's own `ssh`
    /// (the keys of root on the server, like the replications).
    Ssh {
        host: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        /// Private key on the server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity: Option<String>,
        receive: ReceiveOptions,
    },
}

/// Where the data of `zfs receive` comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ReceiveFrom {
    /// The standard input of the helper, after the request.
    Stream {},
    /// A file on the server.
    File { path: String },
}

/// Where a transfer reads its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// `zfs send`.
    Zfs(Command),
    /// The standard input, after the request.
    Stdin,
    /// An existing regular file.
    File(String),
}

/// Where a transfer writes its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sink {
    /// `zfs receive` on this server.
    Zfs(Command),
    /// The standard output.
    Stdout,
    /// A new file (never an existing one).
    File(String),
    /// `ssh`, with its arguments; the remote side runs `zfs receive`.
    Ssh(Vec<String>),
}

/// Validates a path given for a stream file: absolute, without `..`,
/// without control characters.
pub fn validate_path(path: &str) -> Result<()> {
    if !path.starts_with('/') {
        return Err(invalid(path, "a file is given by its absolute path"));
    }
    if path.len() > 4096 {
        return Err(invalid(path, "the path is too long"));
    }
    if path.split('/').any(|part| part == "..") {
        return Err(invalid(path, "`..` is not allowed"));
    }
    if path.chars().any(char::is_control) {
        return Err(invalid(path, "contains a control character"));
    }
    if path.ends_with('/') {
        return Err(invalid(path, "the path names a directory"));
    }
    Ok(())
}

/// Resume tokens are long hexadecimal words with dashes.
pub fn validate_token(token: &str) -> Result<()> {
    if token.is_empty()
        || token.len() > 16 * 1024
        || !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(invalid(
            &token.chars().take(40).collect::<String>(),
            "not a resume token",
        ));
    }
    Ok(())
}

fn dataset_of(snapshot: &str) -> &str {
    snapshot.split(['@', '#']).next().unwrap_or(snapshot)
}

impl SendOptions {
    /// The base of an incremental send, written in full
    /// (`pool/dataset@name` or `pool/dataset#name`).
    pub fn full_base(&self) -> Option<String> {
        let from = self.from.as_deref()?.trim();
        if from.is_empty() {
            return None;
        }
        Some(if from.starts_with(['@', '#']) {
            format!("{}{from}", dataset_of(&self.snapshot))
        } else {
            from.to_owned()
        })
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(token) = &self.resume_token {
            return validate_token(token);
        }
        names::validate_snapshot_name(&self.snapshot)?;
        if let Some(base) = self.full_base() {
            if base.contains('#') {
                crate::ops::validate_bookmark(&base)?;
                if self.intermediates {
                    return Err(invalid(
                        &base,
                        "intermediate snapshots need a snapshot as base, not a bookmark",
                    ));
                }
                if self.replicate {
                    return Err(invalid(
                        &base,
                        "a recursive send needs a snapshot as base, not a bookmark",
                    ));
                }
            } else {
                names::validate_snapshot_name(&base)?;
            }
            if base == self.snapshot {
                return Err(invalid(&base, "the base is the snapshot itself"));
            }
        }
        Ok(())
    }

    /// `zfs send` with these options.
    pub fn command(&self, dry_run: bool) -> Command {
        let mut args = vec!["send".to_owned()];
        if dry_run {
            args.extend(["-n", "-v", "-P"].map(str::to_owned));
        }
        if let Some(token) = &self.resume_token {
            args.push("-t".into());
            args.push(token.clone());
            return Command {
                tool: Tool::Zfs,
                args,
            };
        }
        for (on, flag) in [
            (self.replicate, "-R"),
            (self.raw, "-w"),
            (self.compressed, "-c"),
            (self.large_blocks, "-L"),
            (self.embedded, "-e"),
            (self.properties && !self.replicate, "-p"),
            (self.holds, "-h"),
        ] {
            if on {
                args.push(flag.to_owned());
            }
        }
        if let Some(base) = self.full_base() {
            args.push(if self.intermediates { "-I" } else { "-i" }.to_owned());
            args.push(base);
        }
        args.push(self.snapshot.clone());
        Command {
            tool: Tool::Zfs,
            args,
        }
    }

    /// The dataset the data comes from (for the audit log and the
    /// delegated permissions); empty when resuming.
    pub fn dataset(&self) -> &str {
        dataset_of(&self.snapshot)
    }

    /// What is sent, for the audit log.
    pub fn describe(&self) -> String {
        match (&self.resume_token, self.full_base()) {
            (Some(_), _) => "resume-token".to_owned(),
            (None, Some(base)) => format!("{base}..{}", self.snapshot),
            (None, None) => self.snapshot.clone(),
        }
    }
}

impl ReceiveOptions {
    pub fn validate(&self) -> Result<()> {
        if self.target.contains('@') {
            names::validate_snapshot_name(&self.target)?;
            if self.naming != Naming::Exact {
                return Err(invalid(
                    &self.target,
                    "below a dataset, the target is a dataset, not a snapshot",
                ));
            }
        } else {
            names::validate_dataset_name(&self.target)?;
        }
        for (name, value) in &self.set {
            validate_property_name(name)?;
            validate_property_value(value)?;
        }
        for name in &self.exclude {
            validate_property_name(name)?;
            if self.set.contains_key(name) {
                return Err(invalid(name, "a property is either set or excluded"));
            }
        }
        Ok(())
    }

    /// `zfs receive` with these options.
    pub fn command(&self) -> Command {
        let mut args = vec!["receive".to_owned()];
        for (on, flag) in [
            (self.force, "-F"),
            (self.no_mount, "-u"),
            (self.resumable, "-s"),
            (self.no_holds, "-h"),
            (self.naming == Naming::KeepPath, "-d"),
            (self.naming == Naming::LastElement, "-e"),
        ] {
            if on {
                args.push(flag.to_owned());
            }
        }
        for (name, value) in &self.set {
            args.push("-o".into());
            args.push(format!("{name}={value}"));
        }
        for name in &self.exclude {
            args.push("-x".into());
            args.push(name.clone());
        }
        args.push(self.target.clone());
        Command {
            tool: Tool::Zfs,
            args,
        }
    }

    /// The dataset whose `zfs allow` permissions apply: the parent of a
    /// new dataset, or the target itself below which it is created.
    pub fn delegation_dataset(&self) -> &str {
        let target = dataset_of(&self.target);
        match self.naming {
            Naming::Exact => target.rsplit_once('/').map_or(target, |(parent, _)| parent),
            Naming::KeepPath | Naming::LastElement => target,
        }
    }
}

impl SendTo {
    pub fn validate(&self) -> Result<()> {
        match self {
            SendTo::Stream {} => Ok(()),
            SendTo::File { path } => validate_path(path),
            SendTo::Receive { receive } => receive.validate(),
            SendTo::Ssh {
                host,
                identity,
                receive,
                ..
            } => {
                self.ssh_target()
                    .expect("ssh destination")
                    .validate()
                    .map_err(|_| invalid(host, "invalid SSH host or user"))?;
                if let Some(identity) = identity {
                    validate_path(identity)?;
                }
                receive.validate()
            }
        }
    }

    pub fn ssh_target(&self) -> Option<SshTarget> {
        match self {
            SendTo::Ssh {
                host,
                user,
                port,
                identity,
                ..
            } => Some(SshTarget {
                host: host.clone(),
                user: user.clone(),
                port: *port,
                jump: None,
                identity: identity.as_ref().map(std::path::PathBuf::from),
            }),
            _ => None,
        }
    }

    /// Where the data goes, for the audit log.
    pub fn describe(&self) -> String {
        match self {
            SendTo::Stream {} => "stream".to_owned(),
            SendTo::File { path } => format!("file:{path}"),
            SendTo::Receive { receive } => receive.target.clone(),
            SendTo::Ssh { receive, .. } => format!(
                "{}:{}",
                self.ssh_target()
                    .map(|t| t.destination())
                    .unwrap_or_default(),
                receive.target
            ),
        }
    }

    /// The receiving side, if it is `zfs receive`.
    pub fn receive(&self) -> Option<&ReceiveOptions> {
        match self {
            SendTo::Receive { receive } | SendTo::Ssh { receive, .. } => Some(receive),
            _ => None,
        }
    }

    pub fn sink(&self) -> Sink {
        match self {
            SendTo::Stream {} => Sink::Stdout,
            SendTo::File { path } => Sink::File(path.clone()),
            SendTo::Receive { receive } => Sink::Zfs(receive.command()),
            SendTo::Ssh { receive, .. } => {
                let runner =
                    crate::runner::SshRunner::new(self.ssh_target().expect("ssh destination"));
                let mut argv = vec!["ssh".to_owned()];
                argv.extend(runner.ssh_args());
                argv.push(crate::runner::SshRunner::remote_command(&receive.command()));
                Sink::Ssh(argv)
            }
        }
    }
}

impl ReceiveFrom {
    pub fn validate(&self) -> Result<()> {
        match self {
            ReceiveFrom::Stream {} => Ok(()),
            ReceiveFrom::File { path } => validate_path(path),
        }
    }

    pub fn source(&self) -> Source {
        match self {
            ReceiveFrom::Stream {} => Source::Stdin,
            ReceiveFrom::File { path } => Source::File(path.clone()),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            ReceiveFrom::Stream {} => "stream".to_owned(),
            ReceiveFrom::File { path } => format!("file:{path}"),
        }
    }
}

/// Reads the estimated size from `zfs send -n -v -P` (`size\t12345`).
pub fn parse_estimate(output: &str) -> Option<u64> {
    output
        .lines()
        .rev()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next() == Some("size"))
                .then(|| fields.next())
                .flatten()
                .and_then(|v| v.parse().ok())
        })
        .next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(snapshot: &str) -> SendOptions {
        SendOptions {
            snapshot: snapshot.into(),
            ..Default::default()
        }
    }

    #[test]
    fn builds_send_commands() {
        let full = send("tank/home@b");
        assert!(full.validate().is_ok());
        assert_eq!(full.command(false).args, ["send", "tank/home@b"]);
        let mut incremental = send("tank/home@b");
        incremental.from = Some("@a".into());
        incremental.raw = true;
        incremental.replicate = true;
        incremental.properties = true;
        incremental.intermediates = true;
        assert!(incremental.validate().is_ok());
        assert_eq!(
            incremental.command(false).args,
            ["send", "-R", "-w", "-I", "tank/home@a", "tank/home@b"]
        );
        assert_eq!(
            incremental.command(true).args[..4],
            ["send", "-n", "-v", "-P"]
        );
        let mut bookmark = send("tank/home@b");
        bookmark.from = Some("#a".into());
        assert_eq!(
            bookmark.command(false).args,
            ["send", "-i", "tank/home#a", "tank/home@b"]
        );
        bookmark.intermediates = true;
        assert!(bookmark.validate().is_err());
        let resume = SendOptions {
            resume_token: Some("1-e3f3c8c36-f8-789c".into()),
            raw: true,
            ..Default::default()
        };
        assert!(resume.validate().is_ok());
        assert_eq!(
            resume.command(false).args,
            ["send", "-t", "1-e3f3c8c36-f8-789c"]
        );
        assert!(SendOptions {
            resume_token: Some("1-ab;reboot".into()),
            ..Default::default()
        }
        .validate()
        .is_err());
        // The base must differ from the snapshot.
        let mut same = send("tank/home@b");
        same.from = Some("@b".into());
        assert!(same.validate().is_err());
        assert!(send("-R@x").validate().is_err());
    }

    #[test]
    fn builds_receive_commands() {
        let mut receive = ReceiveOptions {
            target: "backup/home".into(),
            force: true,
            no_mount: true,
            resumable: true,
            ..Default::default()
        };
        receive.set.insert("readonly".into(), "on".into());
        receive.exclude.push("mountpoint".into());
        assert!(receive.validate().is_ok());
        assert_eq!(
            receive.command().args,
            [
                "receive",
                "-F",
                "-u",
                "-s",
                "-o",
                "readonly=on",
                "-x",
                "mountpoint",
                "backup/home"
            ]
        );
        assert_eq!(receive.delegation_dataset(), "backup");
        receive.naming = Naming::KeepPath;
        assert_eq!(receive.delegation_dataset(), "backup/home");
        receive.exclude.push("readonly".into());
        assert!(receive.validate().is_err());
        let snapshot = ReceiveOptions {
            target: "backup/home@x".into(),
            naming: Naming::LastElement,
            ..Default::default()
        };
        assert!(snapshot.validate().is_err());
    }

    #[test]
    fn checks_paths_and_destinations() {
        assert!(validate_path("/srv/backup/home.zfs").is_ok());
        assert!(validate_path("home.zfs").is_err());
        assert!(validate_path("/srv/../etc/shadow").is_err());
        assert!(validate_path("/srv/a\nb").is_err());
        let ssh = SendTo::Ssh {
            host: "-oProxyCommand=x".into(),
            user: None,
            port: None,
            identity: None,
            receive: ReceiveOptions {
                target: "backup/home".into(),
                ..Default::default()
            },
        };
        assert!(ssh.validate().is_err());
        let ssh = SendTo::Ssh {
            host: "nas.example.org".into(),
            user: Some("root".into()),
            port: Some(2222),
            identity: Some("/root/.ssh/id_backup".into()),
            receive: ReceiveOptions {
                target: "backup/home".into(),
                resumable: true,
                ..Default::default()
            },
        };
        assert!(ssh.validate().is_ok());
        let Sink::Ssh(argv) = ssh.sink() else {
            panic!("ssh sink")
        };
        assert_eq!(argv[0], "ssh");
        assert!(argv.windows(2).any(|w| w == ["-p", "2222"]));
        assert!(argv.last().unwrap().ends_with("zfs receive -s backup/home"));
        assert_eq!(ssh.describe(), "root@nas.example.org:backup/home");
    }

    #[test]
    fn reads_estimates() {
        let output = "full\ttank/home@b\t3584\nsize\t3584\n";
        assert_eq!(parse_estimate(output), Some(3584));
        let incremental = "incremental\ttank/home@a\ttank/home@b\t1000\nsize\t1000\n";
        assert_eq!(parse_estimate(incremental), Some(1000));
        assert_eq!(parse_estimate("nothing"), None);
    }
}
