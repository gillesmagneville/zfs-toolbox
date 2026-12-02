// SPDX-License-Identifier: GPL-3.0-only
//! Filesystems and volumes, as listed by `zfs list -H -p`.

use crate::command::{self, DATASET_COLUMNS};
use crate::pool::parse_required;
use crate::runner::Runner;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatasetKind {
    Filesystem,
    Volume,
}

/// State of the encryption key of an encrypted dataset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStatus {
    /// The dataset is not encrypted.
    None,
    Available,
    Unavailable,
}

/// One line of `zfs list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dataset {
    pub name: String,
    pub kind: DatasetKind,
    pub used: u64,
    pub available: u64,
    pub referenced: u64,
    /// Mount point, or `None` for volumes and `none`/`legacy`/`-` values.
    pub mountpoint: Option<String>,
    pub mounted: bool,
    /// Encryption algorithm, or `None` when not encrypted.
    pub encryption: Option<String>,
    pub key_status: KeyStatus,
    /// Dataset whose key protects this one (itself for an encryption root).
    pub encryption_root: Option<String>,
    /// `passphrase`, `hex` or `raw`.
    pub key_format: Option<String>,
    /// Where the key is read from: `prompt`, `file:///...`, `https://...`.
    /// Only set on encryption roots.
    pub key_location: Option<String>,
    /// Snapshot this dataset was cloned from.
    pub origin: Option<String>,
    /// `quota`: limit on the dataset and everything below it.
    pub quota: Option<u64>,
    /// `refquota`: limit on the data the dataset itself references.
    pub refquota: Option<u64>,
    /// Token left by an interrupted `zfs receive -s`, to resume it.
    pub resume_token: Option<String>,
}

impl Dataset {
    /// Name of the pool that holds this dataset.
    pub fn pool(&self) -> &str {
        self.name.split('/').next().unwrap_or(&self.name)
    }

    /// Nesting depth: 0 for the pool's root dataset.
    pub fn depth(&self) -> usize {
        self.name.matches('/').count()
    }

    /// Whether this dataset holds the key of its encryption hierarchy.
    pub fn is_encryption_root(&self) -> bool {
        self.encryption_root.as_deref() == Some(self.name.as_str())
    }
}

/// Parses the output of [`command::list_datasets`].
pub fn parse_dataset_list(output: &str) -> Result<Vec<Dataset>> {
    let expected = DATASET_COLUMNS.split(',').count();
    output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(i, line)| {
            let n = i + 1;
            let f: Vec<&str> = line.split('\t').collect();
            // The last column (resume token) may be missing in older
            // outputs.
            if f.len() != expected && f.len() != expected - 1 {
                return Err(Error::Parse {
                    program: "zfs",
                    line: n,
                    reason: format!("expected {expected} columns, found {}", f.len()),
                });
            }
            let kind = match f[1] {
                "filesystem" => DatasetKind::Filesystem,
                "volume" => DatasetKind::Volume,
                other => {
                    return Err(Error::Parse {
                        program: "zfs",
                        line: n,
                        reason: format!("unknown dataset type `{other}`"),
                    })
                }
            };
            let mountpoint = match f[5] {
                "-" | "none" | "legacy" => None,
                path => Some(path.to_owned()),
            };
            let encryption = match f[7] {
                "-" | "off" => None,
                algo => Some(algo.to_owned()),
            };
            let key_status = match f[8] {
                "available" => KeyStatus::Available,
                "unavailable" => KeyStatus::Unavailable,
                _ => KeyStatus::None,
            };
            let optional = |v: &str| match v {
                "-" | "" | "none" => None,
                v => Some(v.to_owned()),
            };
            Ok(Dataset {
                name: f[0].to_owned(),
                kind,
                used: parse_required("zfs", n, "used", f[2])?,
                available: parse_required("zfs", n, "available", f[3])?,
                referenced: parse_required("zfs", n, "referenced", f[4])?,
                mountpoint,
                mounted: f[6] == "yes",
                encryption,
                key_status,
                encryption_root: optional(f[9]),
                key_format: optional(f[10]),
                key_location: optional(f[11]),
                origin: optional(f[12]),
                quota: limit(f[13]),
                refquota: limit(f[14]),
                resume_token: f.get(15).copied().and_then(optional),
            })
        })
        .collect()
}

/// A quota: `0`, `none` and `-` (volumes) mean no limit.
fn limit(value: &str) -> Option<u64> {
    value.parse().ok().filter(|&v| v > 0)
}

/// Lists every filesystem and volume of the imported pools.
pub fn list(runner: &dyn Runner) -> Result<Vec<Dataset>> {
    parse_dataset_list(&runner.run(&command::list_datasets())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
rpool\tfilesystem\t412316860416\t1500000000000\t98304\t/\tno\toff\t-\t-\tnone\tnone\t-\t0\t0
rpool/home\tfilesystem\t20000000\t1500000000000\t20000000\t/home\tyes\toff\t-\t-\tnone\tnone\t-\t100000000\tnone
rpool/secret\tfilesystem\t4096\t1500000000000\t4096\t/secret\tno\taes-256-gcm\tunavailable\trpool/secret\tpassphrase\tprompt\t-\t0\t0
rpool/vm\tvolume\t10737418240\t1500000000000\t5000000\t-\t-\toff\t-\t-\tnone\tnone\t-\t-\t-\t-
rpool/copy\tfilesystem\t4096\t1500000000000\t4096\t/copy\tno\toff\t-\t-\tnone\tnone\t-\t0\t0\t1-e3f3c8c36-f8-789c
";

    #[test]
    fn parses_datasets() {
        let ds = parse_dataset_list(SAMPLE).unwrap();
        assert_eq!(ds.len(), 5);
        assert_eq!(ds[3].resume_token, None);
        assert_eq!(ds[4].resume_token.as_deref(), Some("1-e3f3c8c36-f8-789c"));
        assert_eq!(ds[1].resume_token, None);
        assert_eq!(ds[1].mountpoint.as_deref(), Some("/home"));
        assert!(ds[1].mounted);
        assert_eq!(ds[1].depth(), 1);
        assert_eq!(ds[2].encryption.as_deref(), Some("aes-256-gcm"));
        assert_eq!(ds[2].key_status, KeyStatus::Unavailable);
        assert!(ds[2].is_encryption_root());
        assert_eq!(ds[2].key_location.as_deref(), Some("prompt"));
        assert_eq!(ds[1].key_format, None);
        assert_eq!(ds[3].kind, DatasetKind::Volume);
        assert_eq!(ds[3].mountpoint, None);
        assert_eq!(ds[3].pool(), "rpool");
        assert_eq!(ds[1].quota, Some(100_000_000));
        assert_eq!(ds[1].refquota, None);
        assert_eq!(ds[0].quota, None);
        assert_eq!(ds[3].quota, None);
    }

    #[test]
    fn rejects_unknown_type() {
        let line = "rpool@s\tsnapshot\t1\t1\t1\t-\t-\toff\t-\t-\t-\t-\n";
        assert!(parse_dataset_list(line).is_err());
    }
}
