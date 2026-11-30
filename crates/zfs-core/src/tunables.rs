// SPDX-License-Identifier: GPL-3.0-only
//! Parameters of the ZFS kernel module (`/sys/module/zfs/parameters`) and
//! ARC statistics (`/proc/spl/kstat/zfs/arcstats`). Reading them needs no
//! rights; changing a parameter goes through the helper.

use std::collections::BTreeMap;

use crate::ops::TUNABLES_DIR;
use crate::runner::Runner;
use crate::{Error, Result};

/// One module parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tunable {
    pub name: String,
    pub value: String,
}

/// File of the ARC statistics.
pub const ARCSTATS: &str = "/proc/spl/kstat/zfs/arcstats";

/// Parses `grep -r -H '' /sys/module/zfs/parameters` (`path:value`).
pub fn parse_tunables(output: &str) -> Vec<Tunable> {
    let prefix = format!("{TUNABLES_DIR}/");
    let mut list: Vec<Tunable> = output
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix(&prefix)?;
            let (name, value) = rest.split_once(':')?;
            if name.contains('/') {
                return None;
            }
            Some(Tunable {
                name: name.to_owned(),
                value: value.trim().to_owned(),
            })
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

/// Reads every module parameter. An empty list means the module is not
/// loaded.
pub fn list(runner: &dyn Runner) -> Result<Vec<Tunable>> {
    let argv = ["grep", "-r", "-H", "", TUNABLES_DIR].map(str::to_owned);
    let out = runner.exec(&argv, None)?;
    // grep exits with 1 when every file is empty and 2 when one is
    // unreadable; what it could read is still valid.
    if out.stdout.is_empty() && out.code != Some(0) && !out.stderr.is_empty() {
        if out.stderr.contains("No such file") {
            return Ok(Vec::new());
        }
        return Err(Error::CommandFailed {
            program: "grep".into(),
            code: out.code,
            stderr: out.stderr,
        });
    }
    Ok(parse_tunables(&out.stdout_text()))
}

/// The ARC counters (`name type value`, after two header lines).
pub fn parse_arcstats(output: &str) -> BTreeMap<String, u64> {
    output
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let name = f.next()?;
            let _kind = f.next()?;
            let value = f.next()?.parse().ok()?;
            Some((name.to_owned(), value))
        })
        .collect()
}

/// Summary of the ARC shown by the interfaces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArcSummary {
    pub size: u64,
    pub target: u64,
    pub min: u64,
    pub max: u64,
    pub hits: u64,
    pub misses: u64,
    pub l2_size: u64,
    pub l2_hits: u64,
    pub l2_misses: u64,
}

impl ArcSummary {
    pub fn from_stats(stats: &BTreeMap<String, u64>) -> Self {
        let get = |k: &str| stats.get(k).copied().unwrap_or(0);
        Self {
            size: get("size"),
            target: get("c"),
            min: get("c_min"),
            max: get("c_max"),
            hits: get("hits"),
            misses: get("misses"),
            l2_size: get("l2_size"),
            l2_hits: get("l2_hits"),
            l2_misses: get("l2_misses"),
        }
    }

    /// Share of reads served from the ARC, in percent.
    pub fn hit_ratio(&self) -> Option<f32> {
        ratio(self.hits, self.misses)
    }

    pub fn l2_hit_ratio(&self) -> Option<f32> {
        ratio(self.l2_hits, self.l2_misses)
    }
}

fn ratio(hits: u64, misses: u64) -> Option<f32> {
    let total = hits + misses;
    (total > 0).then(|| (hits as f64 * 100.0 / total as f64) as f32)
}

pub fn arc(runner: &dyn Runner) -> Result<ArcSummary> {
    let argv = ["cat", ARCSTATS].map(str::to_owned);
    let out = runner.exec(&argv, None)?;
    if !out.success() {
        return Err(Error::CommandFailed {
            program: "cat".into(),
            code: out.code,
            stderr: out.stderr,
        });
    }
    Ok(ArcSummary::from_stats(&parse_arcstats(&out.stdout_text())))
}

/// The content of `/etc/modprobe.d/zfs-toolbox.conf` once `name` is set
/// to `value`: the line of that parameter is replaced, the others kept.
pub fn persist_line(current: &str, name: &str, value: &str) -> String {
    let prefix = format!("options zfs {name}=");
    let mut lines: Vec<String> = current
        .lines()
        .filter(|l| !l.starts_with(&prefix))
        .map(str::to_owned)
        .collect();
    if lines.is_empty() {
        lines.push("# Module parameters kept by ZFS Toolbox (zfs-toolbox-helper).".into());
    }
    lines.push(format!("{prefix}{value}"));
    lines.join("\n") + "\n"
}

/// The values kept at boot, by name.
pub fn persisted(text: &str) -> std::collections::BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("options zfs "))
        .flat_map(|rest| rest.split_whitespace())
        .filter_map(|pair| pair.split_once('='))
        .map(|(n, v)| (n.to_owned(), v.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_one_line_per_parameter() {
        let first = super::persist_line("", "zfs_arc_max", "1073741824");
        assert_eq!(first, "# Module parameters kept by ZFS Toolbox (zfs-toolbox-helper).\noptions zfs zfs_arc_max=1073741824\n");
        let second = super::persist_line(&first, "zfs_arc_max", "2147483648");
        let third = super::persist_line(&second, "zfs_txg_timeout", "10");
        assert_eq!(third.matches("zfs_arc_max").count(), 1);
        let kept = super::persisted(&third);
        assert_eq!(kept["zfs_arc_max"], "2147483648");
        assert_eq!(kept["zfs_txg_timeout"], "10");
    }

    use super::*;

    #[test]
    fn parses_parameters() {
        let out = "/sys/module/zfs/parameters/zfs_arc_max:0\n\
                   /sys/module/zfs/parameters/zfs_arc_min:1073741824\n\
                   /sys/module/zfs/parameters/zfs_vdev_scheduler:noop\n\
                   garbage\n";
        let list = parse_tunables(out);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, "zfs_arc_max");
        assert_eq!(list[1].value, "1073741824");
    }

    #[test]
    fn parses_arcstats() {
        let out = "13 1 0x01 123 33456 1234 5678\n\
                   name                            type data\n\
                   hits                            4    900\n\
                   misses                          4    100\n\
                   size                            4    2147483648\n\
                   c_max                           4    4294967296\n";
        let arc = ArcSummary::from_stats(&parse_arcstats(out));
        assert_eq!(arc.size, 2 << 30);
        assert_eq!(arc.max, 4 << 30);
        assert_eq!(arc.hit_ratio(), Some(90.0));
        assert_eq!(arc.l2_hit_ratio(), None);
    }
}
