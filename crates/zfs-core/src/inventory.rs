// SPDX-License-Identifier: GPL-3.0-only
//! Everything the read-only views show about a server, gathered at once.
//!
//! Every interface uses this same snapshot of the server, so they all show
//! the same information. Reading needs no administrator rights and never
//! touches the content of the data (no `zfs diff`, no `zpool status -v`).

use crate::dataset::Dataset;
use crate::pool::Pool;
use crate::runner::Runner;
use crate::snapshot::{Hold, Snapshot};
use crate::status::PoolStatus;
use crate::tunables::{ArcSummary, Tunable};
use crate::version::ZfsVersion;
use crate::{
    automation, dataset, metrics, pool, snapshot, status, tunables, version, Error, Result,
};

/// A section that failed to load carries the error message instead, so
/// that one failure does not hide the rest.
pub type Section<T> = std::result::Result<T, String>;

#[derive(Debug, Clone)]
pub struct Inventory {
    /// Where the commands ran (`local` or `user@host`).
    pub location: String,
    pub version: Option<ZfsVersion>,
    pub pools: Section<Vec<Pool>>,
    pub statuses: Section<Vec<PoolStatus>>,
    pub datasets: Section<Vec<Dataset>>,
    pub snapshots: Section<Vec<Snapshot>>,
    pub holds: Section<Vec<Hold>>,
    /// Module parameters (empty when the module is not loaded).
    pub tunables: Section<Vec<Tunable>>,
    pub arc: Section<ArcSummary>,
    /// Scheduled snapshots, replications and what the agent did.
    pub automation: Section<automation::Overview>,
    /// The Prometheus metrics exporter.
    pub exporter: Section<metrics::ExporterStatus>,
}

impl Inventory {
    pub fn status_of(&self, pool: &str) -> Option<&PoolStatus> {
        self.statuses.as_ref().ok()?.iter().find(|s| s.name == pool)
    }

    pub fn holds_of<'a>(&'a self, snapshot: &'a str) -> impl Iterator<Item = &'a Hold> + 'a {
        self.holds
            .as_ref()
            .map(|h| h.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(move |h| h.snapshot == snapshot)
    }

    pub fn dataset(&self, name: &str) -> Option<&crate::dataset::Dataset> {
        self.datasets.as_ref().ok()?.iter().find(|d| d.name == name)
    }

    /// Names of every dataset, for the `zfs allow` check.
    pub fn dataset_names(&self) -> Vec<String> {
        self.datasets
            .as_ref()
            .map(|list| list.iter().map(|d| d.name.clone()).collect())
            .unwrap_or_default()
    }
}

/// Reads the whole state of a server.
///
/// Fails only when ZFS cannot be reached at all (not installed, SSH
/// connection refused); other problems are reported per section.
pub fn load(runner: &dyn Runner) -> Result<Inventory> {
    let version = match version::detect(runner) {
        Ok(v) => v,
        Err(e @ (Error::ToolNotFound(_) | Error::Connection { .. } | Error::Spawn { .. })) => {
            return Err(e)
        }
        // An old `zfs` without the `version` subcommand.
        Err(_) => None,
    };
    let text = |e: Error| e.to_string();
    let snapshots = snapshot::list(runner, None).map_err(text);
    let holds = match &snapshots {
        Ok(snaps) => {
            let held: Vec<&str> = snaps
                .iter()
                .filter(|s| s.holds > 0)
                .map(|s| s.name.as_str())
                .collect();
            if held.is_empty() {
                Ok(Vec::new())
            } else {
                snapshot::holds(runner, &held).map_err(text)
            }
        }
        Err(e) => Err(e.clone()),
    };
    Ok(Inventory {
        location: runner.location(),
        version,
        pools: pool::list(runner).map_err(text),
        statuses: status::status(runner).map_err(text),
        datasets: dataset::list(runner).map_err(text),
        snapshots,
        holds,
        tunables: tunables::list(runner).map_err(text),
        arc: tunables::arc(runner).map_err(text),
        automation: automation::load(runner).map_err(text),
        exporter: metrics::load_status(runner).map_err(text),
    })
}
