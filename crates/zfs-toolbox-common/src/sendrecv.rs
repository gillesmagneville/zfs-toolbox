// SPDX-License-Identifier: GPL-3.0-only
//! The forms of `zfs send` and `zfs receive`, shared by every interface:
//! their fields with lists of choices, the request and the transfer they
//! give, what they risk, and how the progress reads.
//!
//! Rust strings are extracted for translation with xgettext's C parser:
//! keep each translatable string on one line, as a plain literal.

use std::collections::HashMap;
use std::sync::Arc;

use gettextrs::gettext;
use zfs_core::dataset::Dataset;
use zfs_core::inventory::Inventory;
use zfs_core::ops::{Properties, Request};
use zfs_core::propinfo::Level;
use zfs_core::sendrecv::{Naming, ReceiveOptions, SendOptions};
use zfs_core::server::{Server, SshTarget, Transport};
use zfs_core::snapshot::Snapshot;
use zfs_core::transfer::{Destination, Done, Job, Origin, Progress};

use crate::actions::{
    choice, flag, optional, required, text, toggle, value, when, with_help, ActionId, Draft,
    Earlier, Field, Subject, Values,
};
use crate::i18n::gettext_f;
use crate::labels;
use crate::propinfo::Assessment;

/// What the subjects of the snapshots need, read once from the inventory:
/// the snapshots of each dataset in order, the tags of the holds, and
/// whether each dataset is encrypted.
///
/// Looking these up again for every snapshot was quadratic: with tens of
/// thousands of snapshots, building the Snapshots page took minutes, and
/// the window (menus included) did not respond meanwhile.
pub struct SnapshotIndex<'a> {
    /// Per snapshot: the shared list of its dataset, and where its
    /// earlier snapshots start in it.
    earlier: HashMap<&'a str, (Arc<[String]>, usize)>,
    holds: HashMap<&'a str, Vec<String>>,
    encrypted: HashMap<&'a str, bool>,
}

impl<'a> SnapshotIndex<'a> {
    pub fn new(inventory: &'a Inventory) -> Self {
        let snapshots = inventory.snapshots.as_deref().unwrap_or_default();
        let mut by_dataset: HashMap<&str, Vec<&Snapshot>> = HashMap::new();
        for snapshot in snapshots {
            by_dataset
                .entry(snapshot.dataset())
                .or_default()
                .push(snapshot);
        }
        let mut earlier = HashMap::with_capacity(snapshots.len());
        for list in by_dataset.values_mut() {
            // Most recent first; snapshots of the same second by name, so
            // that each one has a place.
            list.sort_by(|a, b| {
                b.creation
                    .cmp(&a.creation)
                    .then_with(|| b.name.cmp(&a.name))
            });
            let names: Arc<[String]> = list.iter().map(|s| s.short_name().to_owned()).collect();
            for (position, snapshot) in list.iter().enumerate() {
                earlier.insert(snapshot.name.as_str(), (Arc::clone(&names), position + 1));
            }
        }
        let mut holds: HashMap<&str, Vec<String>> = HashMap::new();
        for hold in inventory.holds.as_deref().unwrap_or_default() {
            holds
                .entry(hold.snapshot.as_str())
                .or_default()
                .push(hold.tag.clone());
        }
        let encrypted = inventory
            .datasets
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|d| (d.name.as_str(), d.encryption.is_some()))
            .collect();
        Self {
            earlier,
            holds,
            encrypted,
        }
    }

    /// The tags of the holds of a snapshot.
    pub fn holds(&self, snapshot: &str) -> &[String] {
        self.holds.get(snapshot).map_or(&[], Vec::as_slice)
    }

    /// The subject of a snapshot, with what its send form offers: the
    /// earlier snapshots of its dataset (bases of an incremental send),
    /// whether the data is encrypted, and the other servers of the list.
    pub fn subject(&self, snapshot: &Snapshot, peers: Vec<String>) -> Subject {
        let earlier = match self.earlier.get(snapshot.name.as_str()) {
            Some((names, start)) => Earlier::shared(Arc::clone(names), *start),
            None => Earlier::default(),
        };
        Subject::Snapshot {
            name: snapshot.name.clone(),
            holds: self.holds(&snapshot.name).to_vec(),
            earlier,
            encrypted: self
                .encrypted
                .get(snapshot.dataset())
                .copied()
                .unwrap_or(false),
            peers,
        }
    }
}

/// The names of the other servers of the list.
pub fn peers(servers: &[Server], current: &Server) -> Vec<String> {
    servers
        .iter()
        .filter(|s| s.name != current.name)
        .map(|s| s.name.clone())
        .collect()
}

// ----- Forms ---------------------------------------------------------------

/// The destinations that a receiving dataset applies to.
const TO_DATASET: &str = "same|server|ssh";

fn receive_fields(target: String, visible: &'static str, mount_default: bool) -> Vec<Field> {
    vec![
        when(
            with_help(
                text("target", gettext("Target dataset"), target),
                gettext("Created by the first full send; an incremental send needs it to hold the base snapshot."),
            ),
            "destination",
            visible,
        ),
        when(
            choice(
                "naming",
                gettext("Name of what is received"),
                vec![
                    ("exact", gettext("Exactly the target")),
                    ("keep-path", gettext("Below the target, with the sent name without its pool (-d)")),
                    ("last", gettext("Below the target, with the last part of the sent name (-e)")),
                ],
                "exact",
            ),
            "destination",
            visible,
        ),
        when(
            with_help(
                toggle("force", gettext("Overwrite the target (-F)"), false),
                gettext("Rolls the target back to its last snapshot before receiving; with a recursive send, also destroys there the datasets and snapshots that the source no longer has. Changes made on the target are lost."),
            ),
            "destination",
            visible,
        ),
        when(
            with_help(
                toggle("no_mount", gettext("Do not mount what is received (-u)"), mount_default),
                gettext("Recommended for a backup copy: it stays out of the way of the files of the server."),
            ),
            "destination",
            visible,
        ),
        when(
            with_help(
                toggle("resumable", gettext("Keep an interrupted transfer to resume it (-s)"), true),
                gettext("If the transfer stops, what was received is kept on the target and the transfer can resume where it stopped (mode “Resume an interrupted transfer”)."),
            ),
            "destination",
            visible,
        ),
        when(
            with_help(
                text("set", gettext("Properties set on what is received (-o)"), ""),
                gettext("name=value pairs separated by spaces, e.g. readonly=on canmount=noauto. origin=pool/dataset@snapshot receives as a clone."),
            ),
            "destination",
            visible,
        ),
        when(
            with_help(
                text("exclude", gettext("Properties of the stream not received (-x)"), ""),
                gettext("Names separated by spaces or commas, e.g. mountpoint sharenfs: the target keeps its own or inherited value."),
            ),
            "destination",
            visible,
        ),
        when(
            toggle("no_holds", gettext("Do not receive the holds (-h)"), false),
            "destination",
            visible,
        ),
    ]
}

/// The form of `zfs send`, on a snapshot.
pub(crate) fn send_draft(
    name: &str,
    earlier: &[String],
    encrypted: bool,
    peers: &[String],
) -> Draft {
    let dataset = name.split('@').next().unwrap_or_default();
    let mut destinations = vec![("same", gettext("Another dataset of this server"))];
    if !peers.is_empty() {
        destinations.push((
            "server",
            gettext("A dataset of another server of the list (through this computer)"),
        ));
    }
    destinations.extend([
        (
            "ssh",
            gettext("Another host, with the SSH keys of the server (root)"),
        ),
        ("server_file", gettext("A file on the server")),
        ("local_file", gettext("A file on this computer")),
    ]);
    let base = match earlier.first() {
        Some(first) => choice(
            "from",
            gettext("Base snapshot"),
            earlier.iter().map(|s| (s.as_str(), s.clone())).collect(),
            first,
        ),
        None => with_help(
            text("from", gettext("Base snapshot"), ""),
            gettext("Name of an earlier snapshot of the same dataset, e.g. daily-2026-12-01."),
        ),
    };
    let file = |key: &'static str, shown: &'static str, default: String| {
        when(
            with_help(
                text(key, gettext("File"), default),
                gettext("Absolute path of a new file: an existing file is never overwritten."),
            ),
            "destination",
            shown,
        )
    };
    let short = name.split_once('@').map_or("", |(_, s)| s);
    let file_name = format!("{}@{short}.zfs", dataset.replace('/', "_"));
    let mut fields = vec![
        choice(
            "mode",
            gettext("What to send"),
            vec![
                ("full", gettext("Everything, up to this snapshot (full send)")),
                ("incremental", gettext("The changes since an earlier snapshot (incremental)")),
                ("resume", gettext("Resume an interrupted transfer")),
            ],
            "full",
        ),
        when(base, "mode", "incremental"),
        when(
            with_help(
                text("bookmark", gettext("Or a bookmark as base"), ""),
                gettext("Name of a bookmark of the same dataset; it replaces the base snapshot. Kept when the snapshot was destroyed."),
            ),
            "mode",
            "incremental",
        ),
        when(
            with_help(
                toggle("intermediates", gettext("Also the snapshots in between (-I)"), true),
                gettext("Off: only the difference between the two snapshots (-i); the snapshots in between are not created on the target."),
            ),
            "mode",
            "incremental",
        ),
        when(
            with_help(
                text("token", gettext("Resume token"), ""),
                gettext("The receive_resume_token of the target. Empty: read on the target, when it is on this server or on a server of the list."),
            ),
            "mode",
            "resume",
        ),
        choice("destination", gettext("Destination"), destinations, "same"),
    ];
    if !peers.is_empty() {
        fields.push(when(
            choice(
                "peer",
                gettext("Server"),
                peers.iter().map(|p| (p.as_str(), p.clone())).collect(),
                &peers[0],
            ),
            "destination",
            "server",
        ));
    }
    fields.extend([
        when(
            with_help(
                text("host", gettext("Host"), ""),
                gettext("Name or address of the receiving host. The SSH connection is made by root on this server, with its keys and ~/.ssh/config (as the replications of the agent)."),
            ),
            "destination",
            "ssh",
        ),
        when(text("user", gettext("SSH user"), "root"), "destination", "ssh"),
        when(text("port", gettext("SSH port"), ""), "destination", "ssh"),
        when(
            with_help(
                text("identity", gettext("Private key on the server"), ""),
                gettext("Empty: the default keys of root."),
            ),
            "destination",
            "ssh",
        ),
        file("server_path", "server_file", format!("/var/tmp/{file_name}")),
        file("local_path", "local_file", local_default(&file_name)),
    ]);
    fields.extend(receive_fields(format!("{dataset}-copy"), TO_DATASET, true));
    let options = |field: Field| when(field, "mode", "full|incremental");
    fields.extend([
        options(with_help(
            toggle("replicate", gettext("With the datasets below, their snapshots and properties (-R)"), false),
            gettext("A replication stream: the whole tree as it is. With an incremental send, snapshots destroyed on the source are destroyed on the target only with “Overwrite the target”."),
        )),
        options(with_help(
            toggle("raw", gettext("Encrypted data as it is (raw, -w)"), encrypted),
            gettext("The target receives the encrypted blocks and never needs the key; its copy stays encrypted with the key of the source. Without it, an encrypted dataset is sent decrypted."),
        )),
        options(with_help(
            toggle("compressed", gettext("Blocks compressed as on disk (-c)"), true),
            gettext("Less data to transfer; the target keeps the compression of the source."),
        )),
        options(with_help(
            toggle("large_blocks", gettext("Large blocks as they are (-L)"), true),
            gettext("Needed to keep a recordsize above 128K; the target must support large blocks."),
        )),
        options(toggle("embedded", gettext("Small embedded blocks as they are (-e)"), true)),
        options(with_help(
            toggle("properties", gettext("With the properties of the dataset (-p)"), false),
            gettext("Always with -R."),
        )),
        options(toggle("holds", gettext("With the holds of the snapshots (-h)"), false)),
        with_help(
            toggle("dry_run", gettext("Only estimate the size (nothing is sent)"), false),
            gettext("zfs send -n -v -P: shows what would be sent and its size."),
        ),
    ]);
    crate::actions::draft(
        ActionId::Send,
        gettext("Send…"),
        gettext("Sends this snapshot (zfs send) to another dataset, another server or a file, with its progress; the transfer can be stopped and, with -s, resumed."),
    )
    .fields(fields)
}

fn local_default(file_name: &str) -> String {
    let dir = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_owned());
    format!("{dir}/{file_name}")
}

/// The forms of `zfs receive` on a dataset.
pub(crate) fn dataset_drafts(dataset: &Dataset) -> Vec<Draft> {
    let mut fields = vec![
        choice(
            "destination",
            gettext("Stream"),
            vec![
                ("server_file", gettext("A file on the server")),
                ("local_file", gettext("A file on this computer")),
            ],
            "server_file",
        ),
        when(
            with_help(
                text("server_path", gettext("File"), ""),
                gettext("Absolute path of a stream written by zfs send."),
            ),
            "destination",
            "server_file",
        ),
        when(
            with_help(
                text("local_path", gettext("File"), ""),
                gettext("Absolute path of a stream written by zfs send."),
            ),
            "destination",
            "local_file",
        ),
    ];
    fields.extend(receive_fields(
        format!("{}/received", dataset.name),
        "server_file|local_file",
        false,
    ));
    let mut list = vec![crate::actions::draft(
        ActionId::Receive,
        gettext("Receive a stream…"),
        gettext("Receives a stream written by zfs send (a file on the server or on this computer) into a dataset, with its progress."),
    )
    .fields(fields)];
    if dataset.resume_token.is_some() {
        list.push(
            crate::actions::draft(
                ActionId::ReceiveAbort,
                gettext("Abandon the interrupted transfer…"),
                gettext("Deletes what an interrupted transfer left on this dataset (zfs receive -A). It can no longer be resumed: the next transfer starts over."),
            )
            .confirm(&dataset.name),
        );
    }
    list
}

// ----- Building the requests -------------------------------------------------

fn receive_options(values: &Values) -> Result<ReceiveOptions, String> {
    let mut set = Properties::new();
    for word in value(values, "set").split_whitespace() {
        let (name, val) = word
            .split_once('=')
            .ok_or_else(|| gettext_f("“{}” is not of the form name=value.", &[word]))?;
        set.insert(name.to_owned(), val.to_owned());
    }
    Ok(ReceiveOptions {
        target: required(values, "target", &gettext("Target dataset"))?,
        naming: match value(values, "naming") {
            "keep-path" => Naming::KeepPath,
            "last" => Naming::LastElement,
            _ => Naming::Exact,
        },
        force: flag(values, "force"),
        no_mount: flag(values, "no_mount"),
        resumable: flag(values, "resumable"),
        set,
        exclude: value(values, "exclude")
            .split([',', ' '])
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect(),
        no_holds: flag(values, "no_holds"),
    })
}

fn absolute(values: &Values, key: &str) -> Result<String, String> {
    let path = required(values, key, &gettext("File"))?;
    Ok(match path.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", std::env::var("HOME").unwrap_or_default()),
        None => path,
    })
}

fn placeholder_server(name: &str) -> Server {
    Server {
        name: name.to_owned(),
        transport: Transport::Local,
        elevation: Default::default(),
        elevation_command: None,
    }
}

/// The transfer that the form gives. `servers` are the servers of the
/// list, to find the receiving one; without them a placeholder stands in
/// (enough to build the request of the current server).
pub fn job(
    subject: &Subject,
    id: ActionId,
    values: &Values,
    servers: Option<&[Server]>,
) -> Result<Job, String> {
    match (id, subject) {
        (ActionId::Send, Subject::Snapshot { name, .. }) => {
            let mode = value(values, "mode");
            let mut send = SendOptions {
                snapshot: name.clone(),
                ..Default::default()
            };
            let mut read_token = false;
            match mode {
                "resume" => match optional(values, "token") {
                    Some(token) => send.resume_token = Some(token),
                    None => read_token = true,
                },
                "incremental" => {
                    send.from = match optional(values, "bookmark") {
                        Some(mark) => Some(format!("#{}", mark.trim_start_matches('#'))),
                        None => Some(format!(
                            "@{}",
                            required(values, "from", &gettext("Base snapshot"))?
                                .trim_start_matches('@')
                        )),
                    };
                    send.intermediates = flag(values, "intermediates");
                }
                _ => {}
            }
            if mode != "resume" {
                send.replicate = flag(values, "replicate");
                send.raw = flag(values, "raw");
                send.compressed = flag(values, "compressed");
                send.large_blocks = flag(values, "large_blocks");
                send.embedded = flag(values, "embedded");
                send.properties = flag(values, "properties");
                send.holds = flag(values, "holds");
            }
            let to = match value(values, "destination") {
                "server" => {
                    let peer = required(values, "peer", &gettext("Server"))?;
                    let server = match servers {
                        Some(list) => list
                            .iter()
                            .find(|s| s.name == peer)
                            .cloned()
                            .ok_or_else(|| gettext_f("Unknown server “{}”.", &[&peer]))?,
                        None => placeholder_server(&peer),
                    };
                    Destination::OtherServer {
                        server: Box::new(server),
                        receive: receive_options(values)?,
                    }
                }
                "ssh" => {
                    let port = match optional(values, "port") {
                        Some(port) => Some(port.parse::<u16>().map_err(|_| {
                            gettext_f("“{}” must be a whole number.", &[&gettext("SSH port")])
                        })?),
                        None => None,
                    };
                    Destination::Ssh {
                        target: SshTarget {
                            host: required(values, "host", &gettext("Host"))?,
                            user: optional(values, "user"),
                            port,
                            jump: None,
                            identity: optional(values, "identity").map(Into::into),
                        },
                        receive: receive_options(values)?,
                    }
                }
                "server_file" => Destination::ServerFile(absolute(values, "server_path")?),
                "local_file" => Destination::LocalFile(absolute(values, "local_path")?.into()),
                _ => Destination::SameServer(receive_options(values)?),
            };
            if read_token
                && !matches!(
                    to,
                    Destination::SameServer(_) | Destination::OtherServer { .. }
                )
            {
                return Err(gettext("Type the resume token: it can only be read on a target of this server or of a server of the list."));
            }
            Ok(Job::Send {
                send,
                to,
                read_token,
            })
        }
        (ActionId::Receive, Subject::Dataset(_)) => Ok(Job::Receive {
            receive: receive_options(values)?,
            from: match value(values, "destination") {
                "local_file" => Origin::LocalFile(absolute(values, "local_path")?.into()),
                _ => Origin::ServerFile(absolute(values, "server_path")?),
            },
        }),
        _ => Err(String::new()),
    }
}

/// The request of the current server for a transfer form (or the size
/// estimate when only that is asked).
pub(crate) fn request(subject: &Subject, id: ActionId, values: &Values) -> Result<Request, String> {
    match (id, subject) {
        (ActionId::ReceiveAbort, Subject::Dataset(dataset)) => Ok(Request::ReceiveAbort {
            dataset: dataset.name.clone(),
        }),
        (ActionId::Send, _) if flag(values, "dry_run") => match job(subject, id, values, None)? {
            Job::Send {
                send, read_token, ..
            } => {
                if read_token {
                    return Err(gettext(
                        "Type the resume token to estimate the size of a resumed transfer.",
                    ));
                }
                Ok(Request::SendEstimate { send })
            }
            Job::Receive { .. } => Err(String::new()),
        },
        _ => Ok(job(subject, id, values, None)?.request()),
    }
}

/// What a transfer form risks with these values.
pub(crate) fn assessment(subject: &Subject, id: ActionId, values: &Values) -> Option<Assessment> {
    if id == ActionId::Send && flag(values, "dry_run") {
        return None;
    }
    let job = job(subject, id, values, None).ok()?;
    let mut lines = Vec::new();
    let mut level = Level::Info;
    let mut raise = |at: Level, line: String, lines: &mut Vec<String>| {
        if at > level {
            level = at;
        }
        lines.push(line);
    };
    if let Some(receive) = job.receive() {
        if receive.force {
            raise(Level::Danger, gettext_f("“{}” is rolled back to its last snapshot before receiving: changes made there are lost. With -R, datasets and snapshots that the source no longer has are destroyed there.", &[&receive.target]), &mut lines);
        }
        if !receive.resumable {
            raise(
                Level::Info,
                gettext("If the transfer stops, it starts over from the beginning."),
                &mut lines,
            );
        }
    }
    if let Job::Send { send, to, .. } = &job {
        if let (
            Subject::Snapshot {
                encrypted: true, ..
            },
            false,
            None,
        ) = (subject, send.raw, &send.resume_token)
        {
            raise(Level::Caution, gettext("The dataset is encrypted: without raw (-w), the data is sent decrypted, and stored unencrypted on the target unless it is received below an encrypted dataset."), &mut lines);
        }
        match to {
            Destination::OtherServer { .. } => raise(Level::Caution, gettext("The data leaves this server and goes through this computer: the connection of this computer must stay up until the end."), &mut lines),
            Destination::Ssh { .. } => raise(Level::Caution, gettext("The data leaves this server, to a host chosen here: check its name before sending."), &mut lines),
            Destination::ServerFile(_) | Destination::LocalFile(_) => raise(Level::Caution, gettext("A stream file has no redundancy: a single damaged byte makes it unreadable by zfs receive. It also holds all the data in clear unless sent raw from an encrypted dataset: keep it in a safe place."), &mut lines),
            Destination::SameServer(_) => {}
        }
    }
    (!lines.is_empty()).then_some(Assessment { level, lines })
}

/// The name to type to confirm: the target when it is overwritten.
pub(crate) fn confirm_name(subject: &Subject, id: ActionId, values: &Values) -> Option<String> {
    let job = job(subject, id, values, None).ok()?;
    let receive = job.receive()?;
    receive.force.then(|| receive.target.clone())
}

// ----- Progress --------------------------------------------------------------

/// A duration as `1 h 05 min`, `3 min 20 s` or `12 s`.
pub fn duration(d: std::time::Duration) -> String {
    let secs = d.as_secs();
    if secs >= 3600 {
        format!("{} h {:02} min", secs / 3600, secs % 3600 / 60)
    } else if secs >= 60 {
        format!("{} min {:02} s", secs / 60, secs % 60)
    } else {
        format!("{secs} s")
    }
}

/// One line on the progress of a transfer.
pub fn progress_line(progress: &Progress) -> String {
    let mut line = match progress.total {
        Some(total) if total > 0 => gettext_f(
            "{} of about {} ({}%)",
            &[
                &labels::size(progress.bytes),
                &labels::size(total),
                &format!("{:.0}", progress.fraction().unwrap_or(0.0) * 100.0),
            ],
        ),
        _ => gettext_f("{} transferred", &[&labels::size(progress.bytes)]),
    };
    let rate = progress.rate();
    if rate > 0 {
        line.push_str(" · ");
        line.push_str(&gettext_f("{}/s", &[&labels::size(rate)]));
    }
    line.push_str(" · ");
    line.push_str(&duration(progress.elapsed));
    if let Some(left) = progress.remaining() {
        line.push_str(" · ");
        line.push_str(&gettext_f("about {} left", &[&duration(left)]));
    }
    line
}

/// The message at the end of a transfer.
pub fn done_message(done: &Done) -> String {
    gettext_f(
        "Transfer done: {} in {}.",
        &[&labels::size(done.bytes), &duration(done.elapsed)],
    )
}

/// Reads the result of `zfs send -n -v -P` for display.
pub fn estimate_lines(output: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in output.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["full", snapshot, size] => lines.push(gettext_f(
                "Full send of {}: {}",
                &[
                    snapshot,
                    &size.parse().map(labels::size).unwrap_or_default(),
                ],
            )),
            ["incremental", from, to, size] => lines.push(gettext_f(
                "Changes from {} to {}: {}",
                &[
                    from,
                    to,
                    &size.parse().map(labels::size).unwrap_or_default(),
                ],
            )),
            ["size", size] => lines.push(gettext_f(
                "Estimated size of the stream: {}",
                &[&size.parse().map(labels::size).unwrap_or_default()],
            )),
            _ if !line.trim().is_empty() => lines.push(line.replace('\t', "    ")),
            _ => {}
        }
    }
    if lines.is_empty() {
        lines.push(gettext("Nothing to show."));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{actions, transfer_job, Action};
    use zfs_core::access::{Capabilities, Readiness, Route};
    use zfs_core::helper::HelperPolicy;
    use zfs_core::ops::OperationClass;
    use zfs_core::sendrecv::SendTo;
    use zfs_core::server::Elevation;

    fn caps() -> Capabilities {
        Capabilities {
            elevation: Elevation::Polkit,
            route: Route::Helper(vec!["pkexec".into()]),
            readiness: Readiness::Ready,
            delegation: None,
            policy: HelperPolicy::default(),
        }
    }

    fn send_action(encrypted: bool) -> Action {
        let subject = Subject::Snapshot {
            name: "tank/home@b".into(),
            holds: Vec::new(),
            earlier: vec!["a".to_owned()].into(),
            encrypted,
            peers: vec!["nas".into()],
        };
        actions(&subject, &caps())
            .into_iter()
            .find(|a| a.id == ActionId::Send)
            .expect("send action")
    }

    fn nas() -> Server {
        Server {
            name: "nas".into(),
            transport: Transport::Ssh(SshTarget {
                host: "nas".into(),
                user: None,
                port: None,
                jump: None,
                identity: None,
            }),
            elevation: Elevation::SudoHelper,
            elevation_command: None,
        }
    }

    #[test]
    fn send_form_gives_jobs() {
        let action = send_action(true);
        let mut values = action.defaults();
        // Encrypted data is sent raw by default; the copy stays here.
        assert_eq!(values["raw"], "true");
        let request = action.request(&values).unwrap();
        assert!(matches!(
            &request,
            Request::Send {
                to: SendTo::Receive { .. },
                send,
            } if send.raw && send.from.is_none()
        ));
        assert_eq!(action.class_for(&values), OperationClass::Standard);
        assert!(action.assessment(&values).is_none());
        assert!(action.confirm_for(&values).is_none());

        // Incremental, to another server of the list, overwritten.
        values.insert("mode", "incremental".into());
        values.insert("destination", "server".into());
        values.insert("force", "true".into());
        values.insert("target", "backup/home".into());
        let job = transfer_job(&action, &values, &[nas()]).unwrap().unwrap();
        let Job::Send { send, to, .. } = &job else {
            panic!("send")
        };
        assert_eq!(send.full_base().as_deref(), Some("tank/home@a"));
        assert!(send.intermediates);
        assert!(matches!(to, Destination::OtherServer { server, .. } if server.name == "nas"));
        assert_eq!(action.class_for(&values), OperationClass::Sensitive);
        assert_eq!(action.confirm_for(&values).as_deref(), Some("backup/home"));
        assert_eq!(action.assessment(&values).unwrap().level, Level::Danger);

        // Not raw: the encrypted data would leave in clear.
        values.insert("force", "false".into());
        values.insert("raw", "false".into());
        assert_eq!(action.assessment(&values).unwrap().level, Level::Caution);

        // Estimate only: an ordinary reading request.
        values.insert("dry_run", "true".into());
        assert!(matches!(
            action.request(&values).unwrap(),
            Request::SendEstimate { .. }
        ));
        assert_eq!(action.class_for(&values), OperationClass::Read);
        assert!(transfer_job(&action, &values, &[nas()]).unwrap().is_none());
    }

    #[test]
    fn resume_reads_the_token_or_needs_it() {
        let action = send_action(false);
        let mut values = action.defaults();
        values.insert("mode", "resume".into());
        let job = transfer_job(&action, &values, &[]).unwrap().unwrap();
        assert!(matches!(
            job,
            Job::Send {
                read_token: true,
                ..
            }
        ));
        values.insert("destination", "server_file".into());
        assert!(action.request(&values).is_err());
        values.insert("token", "1-abc-def".into());
        let Some(Job::Send { send, .. }) = transfer_job(&action, &values, &[]).unwrap() else {
            panic!("send")
        };
        assert_eq!(send.resume_token.as_deref(), Some("1-abc-def"));
        // Unknown server.
        values.insert("destination", "server".into());
        values.insert("peer", "nowhere".into());
        assert!(transfer_job(&action, &values, &[nas()]).is_err());
    }

    #[test]
    fn ssh_and_files() {
        let action = send_action(false);
        let mut values = action.defaults();
        values.insert("destination", "ssh".into());
        values.insert("host", "backup.example.org".into());
        values.insert("port", "2222".into());
        values.insert("set", "readonly=on".into());
        values.insert("exclude", "mountpoint, sharenfs".into());
        let request = action.request(&values).unwrap();
        let Request::Send {
            to: SendTo::Ssh { port, receive, .. },
            ..
        } = &request
        else {
            panic!("ssh")
        };
        assert_eq!(*port, Some(2222));
        assert_eq!(receive.set["readonly"], "on");
        assert_eq!(receive.exclude, ["mountpoint", "sharenfs"]);
        assert_eq!(request.class(), OperationClass::Sensitive);
        values.insert("port", "x".into());
        assert!(action.request(&values).is_err());

        values.insert("destination", "server_file".into());
        values.insert("server_path", "relative.zfs".into());
        assert!(action.request(&values).is_err());
        values.insert("server_path", "/var/tmp/home.zfs".into());
        assert!(action.request(&values).is_ok());
    }

    #[test]
    fn receive_forms() {
        let dataset = Dataset {
            name: "backup".into(),
            kind: zfs_core::dataset::DatasetKind::Filesystem,
            used: 0,
            available: 0,
            referenced: 0,
            mountpoint: None,
            mounted: false,
            encryption: None,
            key_status: zfs_core::dataset::KeyStatus::None,
            encryption_root: None,
            key_format: None,
            key_location: None,
            origin: None,
            quota: None,
            refquota: None,
            resume_token: Some("1-abc".into()),
        };
        let list = actions(&Subject::Dataset(Box::new(dataset)), &caps());
        let receive = list.iter().find(|a| a.id == ActionId::Receive).unwrap();
        let abort = list
            .iter()
            .find(|a| a.id == ActionId::ReceiveAbort)
            .unwrap();
        assert_eq!(abort.confirm_name.as_deref(), Some("backup"));
        assert_eq!(abort.class, OperationClass::Sensitive);
        let mut values = receive.defaults();
        values.insert("server_path", "/srv/home.zfs".into());
        let job = transfer_job(receive, &values, &[]).unwrap().unwrap();
        assert!(matches!(
            job,
            Job::Receive {
                from: Origin::ServerFile(_),
                ..
            }
        ));
        assert_eq!(receive.class_for(&values), OperationClass::Standard);
    }

    #[test]
    fn progress_reads_well() {
        let progress = Progress {
            bytes: 512 * 1024 * 1024,
            total: Some(1024 * 1024 * 1024),
            elapsed: std::time::Duration::from_secs(64),
        };
        let line = progress_line(&progress);
        assert!(line.contains("50%"), "{line}");
        assert_eq!(duration(std::time::Duration::from_secs(3725)), "1 h 02 min");
        assert_eq!(duration(std::time::Duration::from_secs(200)), "3 min 20 s");
        let lines = estimate_lines("full\ttank/home@b\t3584\nsize\t3584\n");
        assert_eq!(lines.len(), 2);
    }

    fn inventory(snapshots: Vec<Snapshot>, holds: Vec<zfs_core::snapshot::Hold>) -> Inventory {
        fn missing<T>() -> Result<T, String> {
            Err("-".to_owned())
        }
        Inventory {
            location: "local".into(),
            version: None,
            pools: missing(),
            statuses: missing(),
            datasets: missing(),
            snapshots: Ok(snapshots),
            holds: Ok(holds),
            tunables: missing(),
            arc: missing(),
            automation: missing(),
            exporter: missing(),
        }
    }

    fn snapshot(name: &str, creation: i64) -> Snapshot {
        Snapshot {
            name: name.into(),
            used: 0,
            referenced: 0,
            creation,
            holds: 0,
        }
    }

    #[test]
    fn snapshot_subjects_share_their_dataset_list() {
        let inventory = inventory(
            vec![
                snapshot("tank/a@second", 20),
                snapshot("tank/b@other", 15),
                snapshot("tank/a@first", 10),
                snapshot("tank/a@third", 30),
            ],
            vec![zfs_core::snapshot::Hold {
                snapshot: "tank/a@second".into(),
                tag: "keep".into(),
                since: String::new(),
            }],
        );
        let index = SnapshotIndex::new(&inventory);
        let earlier_of = |name: &str| {
            let snapshot = inventory
                .snapshots
                .as_ref()
                .unwrap()
                .iter()
                .find(|s| s.name == name)
                .unwrap();
            match index.subject(snapshot, Vec::new()) {
                Subject::Snapshot { earlier, holds, .. } => (earlier.to_vec(), holds),
                _ => unreachable!(),
            }
        };
        assert_eq!(earlier_of("tank/a@third").0, ["second", "first"]);
        assert_eq!(
            earlier_of("tank/a@second"),
            (vec!["first".to_owned()], vec!["keep".to_owned()])
        );
        assert!(earlier_of("tank/a@first").0.is_empty());
        assert!(earlier_of("tank/b@other").0.is_empty());
    }

    /// Tens of thousands of snapshots in one dataset: every subject is
    /// built at once (it took minutes when each had its own list).
    #[test]
    fn many_snapshots_stay_fast() {
        let list: Vec<Snapshot> = (0..30_000)
            .map(|i| snapshot(&format!("tank/seedbox@auto-{i:05}"), i))
            .collect();
        let inventory = inventory(list, Vec::new());
        let started = std::time::Instant::now();
        let index = SnapshotIndex::new(&inventory);
        let subjects: Vec<Subject> = inventory
            .snapshots
            .as_ref()
            .unwrap()
            .iter()
            .map(|s| index.subject(s, Vec::new()))
            .collect();
        assert_eq!(subjects.len(), 30_000);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        match &subjects[29_999] {
            Subject::Snapshot { earlier, .. } => {
                assert_eq!(earlier.len(), 29_999);
                assert_eq!(earlier[0], "auto-29998");
            }
            _ => unreachable!(),
        }
    }
}
