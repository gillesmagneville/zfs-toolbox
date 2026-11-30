// SPDX-License-Identifier: GPL-3.0-only
//! The space datasets can really use.
//!
//! `zpool list` counts raw blocks: its FREE ignores the space set aside
//! by reservations (`refreservation` of volumes, `reservation`), the
//! space ZFS keeps back for itself (about 3 %, the "slop space") and, on
//! RAIDZ, the parity still to be written. What datasets can still write
//! is the AVAIL of the pool's root dataset, which accounts for all of it.
//! A dataset limited by its own `quota` or `refquota` has a smaller space
//! of its own, and fills up before the pool.
//!
//! Everything here is pure.

use crate::dataset::{Dataset, DatasetKind};
use crate::pool::Pool;

/// What limits the space of a dataset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// The pool (the root dataset).
    Pool,
    /// The dataset's `quota` (it and everything below it).
    Quota,
    /// The dataset's `refquota` (its own data only).
    Refquota,
}

impl Limit {
    pub fn name(self) -> &'static str {
        match self {
            Limit::Pool => "pool",
            Limit::Quota => "quota",
            Limit::Refquota => "refquota",
        }
    }
}

/// The space of a pool's root dataset, or of a dataset with its own limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub dataset: String,
    pub pool: String,
    pub limit: Limit,
    /// Space counted against the limit (`used`, or `referenced` for a
    /// `refquota`).
    pub used: u64,
    /// Space that can still be written.
    pub available: u64,
}

impl Usage {
    /// Share of the space in use, in percent (rounded down).
    pub fn percent(&self) -> u8 {
        percent(self.used, self.available)
    }

    pub fn ratio(&self) -> f64 {
        let total = self.used.saturating_add(self.available);
        if total == 0 {
            0.0
        } else {
            self.used as f64 / total as f64
        }
    }

    pub fn is_pool(&self) -> bool {
        self.limit == Limit::Pool
    }
}

/// `used / (used + available)` in percent, rounded down.
pub fn percent(used: u64, available: u64) -> u8 {
    let total = u128::from(used) + u128::from(available);
    if total == 0 {
        return 0;
    }
    (u128::from(used) * 100 / total).min(100) as u8
}

/// The usage of every pool (from its root dataset), then of every
/// dataset whose own quota is what limits it, in the order of `datasets`.
pub fn usages(datasets: &[Dataset]) -> Vec<Usage> {
    let mut list = Vec::new();
    for d in datasets {
        if d.depth() == 0 {
            list.push(Usage {
                dataset: d.name.clone(),
                pool: d.pool().to_owned(),
                limit: Limit::Pool,
                used: d.used,
                available: d.available,
            });
            continue;
        }
        if d.kind != DatasetKind::Filesystem {
            continue;
        }
        // A quota limits the dataset when what it leaves is what the
        // dataset can still write (otherwise a parent or the pool is
        // smaller, and is reported itself). The fuller one wins.
        let quota = d
            .quota
            .filter(|&q| d.available >= q.saturating_sub(d.used))
            .map(|_| (Limit::Quota, d.used));
        let refquota = d
            .refquota
            .filter(|&q| d.available >= q.saturating_sub(d.referenced))
            .map(|_| (Limit::Refquota, d.referenced));
        let best = [quota, refquota]
            .into_iter()
            .flatten()
            .max_by_key(|&(_, used)| percent(used, d.available));
        if let Some((limit, used)) = best {
            list.push(Usage {
                dataset: d.name.clone(),
                pool: d.pool().to_owned(),
                limit,
                used,
                available: d.available,
            });
        }
    }
    list
}

/// The space of a pool as its datasets see it, next to `zpool list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolSpace {
    /// Space used by the datasets, reservations included (`used` of the
    /// root dataset).
    pub used: u64,
    /// Space the datasets can still write (`avail` of the root dataset).
    pub available: u64,
    /// Raw free space of the pool (`zpool list` FREE).
    pub raw_free: u64,
    /// Free in the pool but not available to the datasets: reservations,
    /// space kept back by ZFS, RAIDZ parity.
    pub set_aside: u64,
}

impl PoolSpace {
    pub fn percent(&self) -> u8 {
        percent(self.used, self.available)
    }
}

/// The space of `pool`, when its root dataset is listed.
pub fn pool_space(pool: &Pool, datasets: &[Dataset]) -> Option<PoolSpace> {
    let root = datasets.iter().find(|d| d.name == pool.name)?;
    Some(PoolSpace {
        used: root.used,
        available: root.available,
        raw_free: pool.free,
        set_aside: pool.free.saturating_sub(root.available),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataset::parse_dataset_list;
    use crate::pool::Health;

    const G: u64 = 1 << 30;

    fn line(
        name: &str,
        kind: &str,
        used: u64,
        avail: u64,
        refer: u64,
        quota: u64,
        refquota: u64,
    ) -> String {
        format!("{name}\t{kind}\t{used}\t{avail}\t{refer}\t-\tyes\toff\t-\t-\tnone\tnone\t-\t{quota}\t{refquota}\n")
    }

    fn sample() -> Vec<Dataset> {
        let text = [
            // Like a pool with large reserved volumes: 1.11 TiB left.
            line("tank", "filesystem", 2900 * G, 1136 * G, G, 0, 0),
            line("tank/vm", "volume", 1600 * G, 2700 * G, 50 * G, 0, 0),
            // Quota of 100 GiB, 95 used: limited by its quota.
            line("tank/home", "filesystem", 95 * G, 5 * G, 10 * G, 100 * G, 0),
            // Below it, limited by the parent's quota only.
            line("tank/home/a", "filesystem", 85 * G, 5 * G, 85 * G, 0, 0),
            // Quota larger than what the pool has left: the pool limits.
            line(
                "tank/big",
                "filesystem",
                10 * G,
                1136 * G,
                10 * G,
                5000 * G,
                0,
            ),
            // Refquota of 50 GiB, 30 referenced, 60 used with snapshots.
            line("tank/ref", "filesystem", 60 * G, 20 * G, 30 * G, 0, 50 * G),
        ]
        .concat();
        parse_dataset_list(&text).unwrap()
    }

    #[test]
    fn finds_the_limited_datasets() {
        let list = usages(&sample());
        let names: Vec<&str> = list.iter().map(|u| u.dataset.as_str()).collect();
        assert_eq!(names, ["tank", "tank/home", "tank/ref"]);
        assert_eq!(list[0].limit, Limit::Pool);
        assert_eq!(list[0].percent(), 71);
        assert_eq!(list[1].limit, Limit::Quota);
        assert_eq!(list[1].percent(), 95);
        assert_eq!(list[2].limit, Limit::Refquota);
        assert_eq!(list[2].used, 30 * G);
        assert_eq!(list[2].percent(), 60);
        assert!((list[1].ratio() - 0.95).abs() < 1e-9);
    }

    #[test]
    fn compares_with_the_pool() {
        let pool = Pool {
            name: "tank".into(),
            size: 7000 * G,
            allocated: 4700 * G,
            free: 2300 * G,
            fragmentation: None,
            capacity: 67,
            health: Health::Online,
        };
        let space = pool_space(&pool, &sample()).unwrap();
        assert_eq!(space.available, 1136 * G);
        assert_eq!(space.set_aside, 1164 * G);
        assert_eq!(space.percent(), 71);
        assert!(pool_space(&pool, &[]).is_none());
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(u64::MAX, 0), 100);
    }
}
