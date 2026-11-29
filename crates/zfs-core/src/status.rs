// SPDX-License-Identifier: GPL-3.0-only
//! Detailed pool health, from `zpool status -p`.
//!
//! The text output is parsed because the JSON output (`-j`) only exists
//! from OpenZFS 2.3, newer than the supported distributions. `-v` is never
//! used: it lists the files affected by errors, which is data content.

use crate::command::{self, Command};
use crate::pool::Health;
use crate::runner::Runner;
use crate::Result;

/// What the last or current scan of a pool is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanKind {
    /// No scrub or resilver ever ran.
    Never,
    ScrubRunning,
    ScrubPaused,
    ScrubFinished,
    ScrubCanceled,
    ResilverRunning,
    ResilverFinished,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    pub kind: ScanKind,
    /// Completion in percent, while running.
    pub progress: Option<f32>,
    /// The `scan:` text as printed by `zpool status`.
    pub text: String,
}

impl Scan {
    pub fn parse(text: &str) -> Self {
        let lower = text.to_ascii_lowercase();
        let kind = if lower.starts_with("none requested") {
            ScanKind::Never
        } else if lower.starts_with("scrub") {
            if lower.contains("paused") {
                ScanKind::ScrubPaused
            } else if lower.contains("in progress") {
                ScanKind::ScrubRunning
            } else if lower.contains("canceled") {
                ScanKind::ScrubCanceled
            } else {
                ScanKind::ScrubFinished
            }
        } else if lower.starts_with("resilver") {
            if lower.contains("in progress") {
                ScanKind::ResilverRunning
            } else {
                ScanKind::ResilverFinished
            }
        } else {
            ScanKind::Other
        };
        let progress = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .find(|w| w[1].starts_with("done"))
            .and_then(|w| w[0].trim_end_matches('%').parse().ok());
        Scan {
            kind,
            progress,
            text: text.to_owned(),
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.kind,
            ScanKind::ScrubRunning | ScanKind::ResilverRunning
        )
    }
}

/// Role of a device in the pool layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceClass {
    Data,
    Log,
    Cache,
    Spare,
    Special,
    Dedup,
}

impl DeviceClass {
    fn from_header(word: &str) -> Option<Self> {
        Some(match word {
            "logs" => DeviceClass::Log,
            "cache" => DeviceClass::Cache,
            "spares" => DeviceClass::Spare,
            "special" => DeviceClass::Special,
            "dedup" => DeviceClass::Dedup,
            _ => return None,
        })
    }
}

/// One line of the device tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub name: String,
    /// 0 for the pool itself, 1 for top-level vdevs, 2 for their disks...
    pub depth: usize,
    pub class: DeviceClass,
    /// `true` for a class heading such as `logs` or `cache`.
    pub is_heading: bool,
    /// State, e.g. ONLINE, or AVAIL/INUSE for spares.
    pub state: Option<String>,
    pub read_errors: Option<u64>,
    pub write_errors: Option<u64>,
    pub checksum_errors: Option<u64>,
    /// Remarks printed after the counters, e.g. `(resilvering)`.
    pub note: Option<String>,
}

impl Device {
    pub fn health(&self) -> Option<Health> {
        self.state.as_deref().map(Health::parse)
    }

    pub fn error_count(&self) -> u64 {
        self.read_errors.unwrap_or(0)
            + self.write_errors.unwrap_or(0)
            + self.checksum_errors.unwrap_or(0)
    }

    /// Whether this is a physical device (a leaf of the tree).
    pub fn is_leaf(&self, next: Option<&Device>) -> bool {
        !self.is_heading && self.depth > 0 && next.is_none_or(|n| n.depth <= self.depth)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoolStatus {
    pub name: String,
    pub state: Health,
    /// Explanation of a problem (`status:`).
    pub status: Option<String>,
    /// Recommended action (`action:`).
    pub action: Option<String>,
    /// Link to the documentation (`see:`).
    pub see: Option<String>,
    pub scan: Option<Scan>,
    pub devices: Vec<Device>,
    /// The `errors:` line, e.g. `No known data errors`.
    pub errors: Option<String>,
}

impl PoolStatus {
    fn new(name: String) -> Self {
        Self {
            name,
            state: Health::Other(String::new()),
            status: None,
            action: None,
            see: None,
            scan: None,
            devices: Vec::new(),
            errors: None,
        }
    }

    /// Whether `zpool status` reports data errors.
    pub fn has_data_errors(&self) -> bool {
        self.errors
            .as_deref()
            .is_some_and(|e| !e.starts_with("No known data errors"))
    }

    /// Sum of the error counters of the physical devices.
    pub fn device_errors(&self) -> u64 {
        self.devices
            .iter()
            .enumerate()
            .filter(|(i, d)| d.is_leaf(self.devices.get(i + 1)))
            .map(|(_, d)| d.error_count())
            .sum()
    }
}

const KEYS: &[&str] = &[
    "pool",
    "id",
    "state",
    "status",
    "action",
    "see",
    "scan",
    "remove",
    "checkpoint",
    "config",
    "errors",
];

/// Splits `  key: value` header lines. Device lines start with a tab.
fn header(line: &str) -> Option<(&str, &str)> {
    if line.starts_with('\t') {
        return None;
    }
    let (key, value) = line.trim_start_matches(' ').split_once(':')?;
    KEYS.contains(&key).then(|| (key, value.trim()))
}

fn parse_device(line: &str, class: &mut DeviceClass) -> Option<Device> {
    let body = line.strip_prefix('\t')?;
    let indent = body.len() - body.trim_start_matches(' ').len();
    let depth = indent / 2;
    let words: Vec<&str> = body.split_whitespace().collect();
    let name = (*words.first()?).to_owned();
    if name == "NAME" && words.get(1) == Some(&"STATE") {
        return None;
    }
    if depth == 0 && words.len() == 1 {
        if let Some(c) = DeviceClass::from_header(&name) {
            *class = c;
            return Some(Device {
                name,
                depth,
                class: c,
                is_heading: true,
                state: None,
                read_errors: None,
                write_errors: None,
                checksum_errors: None,
                note: None,
            });
        }
    }
    if depth == 0 {
        // The pool's root line: back to data devices.
        *class = DeviceClass::Data;
    }
    let counter = |i: usize| words.get(i).and_then(|w| w.parse::<u64>().ok());
    let counters = counter(2).is_some() && counter(3).is_some() && counter(4).is_some();
    let note_from = if counters { 5 } else { 2 };
    let note = (words.len() > note_from).then(|| words[note_from..].join(" "));
    Some(Device {
        name,
        depth,
        class: *class,
        is_heading: false,
        state: words.get(1).map(|s| (*s).to_owned()),
        read_errors: if counters { counter(2) } else { None },
        write_errors: if counters { counter(3) } else { None },
        checksum_errors: if counters { counter(4) } else { None },
        note,
    })
}

/// Parses the output of `zpool status -p` for one or several pools.
pub fn parse_status(output: &str) -> Vec<PoolStatus> {
    let mut pools: Vec<PoolStatus> = Vec::new();
    let mut key = "";
    let mut class = DeviceClass::Data;
    for line in output.lines() {
        if let Some((k, value)) = header(line) {
            key = k;
            if k == "pool" {
                pools.push(PoolStatus::new(value.to_owned()));
                class = DeviceClass::Data;
                continue;
            }
            let Some(pool) = pools.last_mut() else {
                continue;
            };
            let value = (!value.is_empty()).then(|| value.to_owned());
            match k {
                "state" => pool.state = Health::parse(value.as_deref().unwrap_or("")),
                "status" => pool.status = value,
                "action" => pool.action = value,
                "see" => pool.see = value,
                "scan" => pool.scan = value.as_deref().map(Scan::parse),
                "errors" => pool.errors = value,
                _ => {}
            }
            continue;
        }
        let Some(pool) = pools.last_mut() else {
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        if key == "config" {
            if let Some(device) = parse_device(line, &mut class) {
                pool.devices.push(device);
            }
            continue;
        }
        // Continuation of a multi-line value.
        let extra = line.trim();
        let append = |field: &mut Option<String>| match field {
            Some(text) => {
                text.push(' ');
                text.push_str(extra);
            }
            None => *field = Some(extra.to_owned()),
        };
        match key {
            "status" => append(&mut pool.status),
            "action" => append(&mut pool.action),
            "errors" => append(&mut pool.errors),
            "scan" => {
                let mut text = pool.scan.take().map(|s| s.text);
                append(&mut text);
                pool.scan = text.as_deref().map(Scan::parse);
            }
            _ => {}
        }
    }
    pools
}

/// `zpool status -p`, optionally for one pool.
pub fn status_command(pool: Option<&str>) -> Command {
    let mut cmd = command::Command {
        tool: command::Tool::Zpool,
        args: vec!["status".into(), "-p".into()],
    };
    if let Some(pool) = pool {
        cmd.args.push(pool.to_owned());
    }
    cmd
}

/// Reads the status of every imported pool.
pub fn status(runner: &dyn Runner) -> Result<Vec<PoolStatus>> {
    Ok(parse_status(&runner.run(&status_command(None))?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEALTHY: &str = "  pool: rpool
 state: ONLINE
  scan: scrub repaired 0B in 00:01:23 with 0 errors on Sun Nov  9 00:25:24 2026
config:

\tNAME        STATE     READ WRITE CKSUM
\trpool       ONLINE       0     0     0
\t  mirror-0  ONLINE       0     0     0
\t    sda3    ONLINE       0     0     0
\t    sdb3    ONLINE       0     0     0
\tlogs\t
\t  nvme0n1p1  ONLINE       0     0     0
\tcache
\t  nvme0n1p2  ONLINE       0     0     0
\tspares
\t  sdc       AVAIL

errors: No known data errors

  pool: backup
 state: DEGRADED
status: One or more devices could not be used because the label is missing or
\tinvalid.  Sufficient replicas exist for the pool to continue
\tfunctioning in a degraded state.
action: Replace the device using 'zpool replace'.
   see: https://openzfs.github.io/openzfs-docs/msg/ZFS-8000-4J
  scan: resilver in progress since Thu Nov 27 21:02:11 2026
\t1.21T / 3.26T scanned at 512M/s, 800G / 3.26T issued at 340M/s
\t200G resilvered, 23.96% done, 02:06:38 to go
config:

\tNAME                      STATE     READ WRITE CKSUM
\tbackup                    DEGRADED     0     0     0
\t  raidz1-0                DEGRADED     0     0     0
\t    sdd                   ONLINE       0     0     2
\t    12345678901234567890  UNAVAIL      0     0     0  was /dev/sde1
\t    sdf                   ONLINE       0     0     0  (resilvering)

errors: 3 data errors, use '-v' for a list
";

    #[test]
    fn parses_healthy_pool() {
        let pools = parse_status(HEALTHY);
        assert_eq!(pools.len(), 2);
        let rpool = &pools[0];
        assert_eq!(rpool.name, "rpool");
        assert_eq!(rpool.state, Health::Online);
        let scan = rpool.scan.as_ref().unwrap();
        assert_eq!(scan.kind, ScanKind::ScrubFinished);
        assert!(!rpool.has_data_errors());
        let names: Vec<_> = rpool.devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "rpool",
                "mirror-0",
                "sda3",
                "sdb3",
                "logs",
                "nvme0n1p1",
                "cache",
                "nvme0n1p2",
                "spares",
                "sdc"
            ]
        );
        assert_eq!(rpool.devices[2].depth, 2);
        assert_eq!(rpool.devices[5].class, DeviceClass::Log);
        assert!(rpool.devices[6].is_heading);
        assert_eq!(rpool.devices[9].class, DeviceClass::Spare);
        assert_eq!(rpool.devices[9].state.as_deref(), Some("AVAIL"));
        assert_eq!(rpool.devices[9].read_errors, None);
        assert_eq!(rpool.device_errors(), 0);
    }

    #[test]
    fn parses_degraded_pool() {
        let backup = &parse_status(HEALTHY)[1];
        assert_eq!(backup.state, Health::Degraded);
        assert!(backup
            .status
            .as_ref()
            .unwrap()
            .ends_with("in a degraded state."));
        assert!(backup.see.as_ref().unwrap().starts_with("https://"));
        let scan = backup.scan.as_ref().unwrap();
        assert_eq!(scan.kind, ScanKind::ResilverRunning);
        assert_eq!(scan.progress, Some(23.96));
        assert!(scan.is_running());
        assert!(backup.has_data_errors());
        let missing = &backup.devices[3];
        assert_eq!(missing.state.as_deref(), Some("UNAVAIL"));
        assert_eq!(missing.note.as_deref(), Some("was /dev/sde1"));
        assert_eq!(backup.devices[4].note.as_deref(), Some("(resilvering)"));
        assert_eq!(backup.device_errors(), 2);
    }

    #[test]
    fn scan_kinds() {
        assert_eq!(Scan::parse("none requested").kind, ScanKind::Never);
        assert_eq!(
            Scan::parse("scrub canceled on Mon Nov 24 10:00:00 2026").kind,
            ScanKind::ScrubCanceled
        );
        let paused = Scan::parse("scrub paused since Mon Nov 24 2026 1.2T scanned, 45.0% done");
        assert_eq!(paused.kind, ScanKind::ScrubPaused);
        assert_eq!(paused.progress, Some(45.0));
    }

    #[test]
    fn no_pools() {
        assert!(parse_status("no pools available\n").is_empty());
    }
}
