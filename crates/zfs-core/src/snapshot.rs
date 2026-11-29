// SPDX-License-Identifier: GPL-3.0-only
//! Snapshots and their holds.

use crate::command::{Command, Tool};
use crate::pool::{parse_optional, parse_required};
use crate::runner::Runner;
use crate::{names, Error, Result};

/// Columns requested from `zfs list -t snapshot`.
pub const SNAPSHOT_COLUMNS: &str = "name,used,referenced,creation,userrefs";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Full name, `dataset@snapshot`.
    pub name: String,
    pub used: u64,
    pub referenced: u64,
    /// Creation time, in seconds since the Unix epoch.
    pub creation: i64,
    /// Number of holds; a held snapshot cannot be destroyed.
    pub holds: u32,
}

impl Snapshot {
    pub fn dataset(&self) -> &str {
        self.name.split('@').next().unwrap_or(&self.name)
    }

    pub fn short_name(&self) -> &str {
        self.name.split_once('@').map_or("", |(_, s)| s)
    }
}

/// One hold placed on a snapshot (`zfs holds`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    pub snapshot: String,
    pub tag: String,
    /// As printed by `zfs holds`, e.g. `Thu Nov 27 21:02 2026`.
    pub since: String,
}

pub fn list_command(dataset: Option<&str>) -> Command {
    let mut args: Vec<String> = ["list", "-H", "-p", "-t", "snapshot", "-o", SNAPSHOT_COLUMNS]
        .map(str::to_owned)
        .to_vec();
    if let Some(dataset) = dataset {
        args.extend([
            "-r".to_owned(),
            "-d".to_owned(),
            "1".to_owned(),
            dataset.to_owned(),
        ]);
    }
    Command {
        tool: Tool::Zfs,
        args,
    }
}

pub fn parse_snapshot_list(output: &str) -> Result<Vec<Snapshot>> {
    output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(i, line)| {
            let n = i + 1;
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() != 5 {
                return Err(Error::Parse {
                    program: "zfs",
                    line: n,
                    reason: format!("expected 5 columns, found {}", f.len()),
                });
            }
            Ok(Snapshot {
                name: f[0].to_owned(),
                used: parse_required("zfs", n, "used", f[1])?,
                referenced: parse_required("zfs", n, "referenced", f[2])?,
                creation: parse_required("zfs", n, "creation", f[3])?,
                holds: parse_optional(f[4]).unwrap_or(0),
            })
        })
        .collect()
}

/// Lists the snapshots of every dataset, or of one dataset.
pub fn list(runner: &dyn Runner, dataset: Option<&str>) -> Result<Vec<Snapshot>> {
    if let Some(dataset) = dataset {
        names::validate_dataset_name(dataset)?;
    }
    parse_snapshot_list(&runner.run(&list_command(dataset))?)
}

pub fn parse_holds(output: &str) -> Vec<Hold> {
    output
        .lines()
        .filter_map(|line| {
            let mut f = line.splitn(3, '\t');
            Some(Hold {
                snapshot: f.next()?.to_owned(),
                tag: f.next()?.to_owned(),
                since: f.next().unwrap_or_default().trim().to_owned(),
            })
        })
        .collect()
}

/// Lists the holds of the given snapshots (by batches, to keep command
/// lines short).
pub fn holds(runner: &dyn Runner, snapshots: &[&str]) -> Result<Vec<Hold>> {
    let mut all = Vec::new();
    for batch in snapshots.chunks(100) {
        for name in batch {
            names::validate_snapshot_name(name)?;
        }
        let mut args = vec!["holds".to_owned(), "-H".to_owned()];
        args.extend(batch.iter().map(|s| (*s).to_owned()));
        let output = runner.run(&Command {
            tool: Tool::Zfs,
            args,
        })?;
        all.extend(parse_holds(&output));
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_snapshots() {
        let out = "rpool/home@daily-1\t1024\t20000000\t1764270000\t0\n\
                   rpool/home@keep\t0\t19000000\t1764000000\t2\n";
        let snaps = parse_snapshot_list(out).unwrap();
        assert_eq!(snaps.len(), 2);
        assert_eq!(snaps[0].dataset(), "rpool/home");
        assert_eq!(snaps[0].short_name(), "daily-1");
        assert_eq!(snaps[1].holds, 2);
        assert!(parse_snapshot_list("a\t1\n").is_err());
    }

    #[test]
    fn parses_holds() {
        let out = "rpool/home@keep\tbackup\tThu Nov 27 21:02 2026\n\
                   rpool/home@keep\tlegal\tFri Nov 28 09:00 2026\n";
        let holds = parse_holds(out);
        assert_eq!(holds.len(), 2);
        assert_eq!(holds[1].tag, "legal");
        assert_eq!(holds[0].since, "Thu Nov 27 21:02 2026");
    }

    #[test]
    fn list_command_for_one_dataset() {
        let cmd = list_command(Some("rpool/home"));
        assert_eq!(
            cmd.args[cmd.args.len() - 4..],
            ["-r", "-d", "1", "rpool/home"]
        );
    }
}
