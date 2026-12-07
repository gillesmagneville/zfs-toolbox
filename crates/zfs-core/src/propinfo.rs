// SPDX-License-Identifier: GPL-3.0-only
//! What every native property of a pool or a dataset is: whether it can
//! be changed, which values it takes, and what changing it risks.
//!
//! One table, used by every interface (descriptions are translated in
//! `zfs_toolbox_common::propinfo`) and by [`crate::ops::Request::class`]:
//! a change that can lose data, make data unavailable or cannot be
//! undone is a sensitive operation, in the helper as everywhere else.

use crate::units::parse_size;

/// Pool (`zpool get`) or dataset (`zfs get`) property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Pool,
    Dataset,
}

/// Whether and how a property can be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Editable {
    /// With `zfs set` / `zpool set`, kept in the pool itself.
    Yes,
    /// Chosen when the dataset or pool is created, fixed afterwards.
    CreateOnly,
    /// Chosen when the pool is imported (`zpool import -o`).
    ImportOnly,
    /// Changed with “Change the passphrase” (`zfs change-key`).
    ChangeKey,
    /// Statistic or state computed by ZFS.
    ReadOnly,
}

/// The values a property takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Values {
    /// One of a short list.
    Choice(&'static [&'static str]),
    /// One of a long list, typed (compression, checksum...).
    Typed(&'static [&'static str]),
    /// A size such as `100G`, or one of the given words (`none`...).
    Size(&'static [&'static str]),
    /// A whole number, or one of the given words.
    Number(&'static [&'static str]),
    /// A path, or one of the given words.
    Path(&'static [&'static str]),
    /// Free text.
    Text,
}

impl Values {
    /// The values offered in a list, if the set is closed.
    pub fn choices(self) -> Option<&'static [&'static str]> {
        match self {
            Values::Choice(list) => Some(list),
            _ => None,
        }
    }

    /// Words accepted besides sizes, numbers or paths, or the typed list.
    pub fn words(self) -> &'static [&'static str] {
        match self {
            Values::Choice(list)
            | Values::Typed(list)
            | Values::Size(list)
            | Values::Number(list)
            | Values::Path(list) => list,
            Values::Text => &[],
        }
    }
}

/// How serious a consequence is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Good to know (only new data is affected...).
    Info,
    /// A visible effect: remount, slower, space taken...
    Caution,
    /// Data lost or unreachable, writes refused, cannot be undone, the
    /// system may not boot, data exposed: a sensitive operation.
    Danger,
}

/// A consequence of changing a property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// Only data written from now on uses the new value.
    NewDataOnly,
    /// The dataset is unmounted and mounted again: briefly unavailable,
    /// and open files can make it fail.
    Remount,
    /// The dataset is unmounted (or no longer mounted at boot): its data
    /// is unreachable until this is changed back.
    Unmount,
    /// Not mounted automatically at boot any more.
    NoAutoMount,
    /// Writes are refused at once.
    WritesRefused,
    /// Writes are refused once the limit is reached.
    Limit,
    /// The last seconds of writes can be lost in a crash or power cut,
    /// and applications that rely on fsync can corrupt their files.
    LossOnCrash,
    /// Data beyond the new end of the volume is erased.
    Shrink,
    /// Cannot be undone.
    Irreversible,
    /// The pool may not be imported at boot, or the system not boot.
    Boot,
    /// The data becomes reachable over the network or by more programs.
    Exposure,
    /// Slower, or uses much more memory.
    Performance,
    /// Corruption is no longer detected.
    NoChecksum,
    /// Less metadata is duplicated: damage is harder to repair.
    LessRedundancy,
    /// Space is set aside, other datasets have less.
    Space,
    /// The system stops (kernel panic) when the pool fails.
    Panic,
    /// Device nodes (/dev/zvol) appear or disappear.
    Devices,
    /// The key may no longer be found at boot.
    KeyAccess,
    /// Older systems may no longer read the pool or receive its data.
    Compatibility,
    /// A new disk put in the slot of a failed one is formatted and used
    /// without asking: what it holds is erased.
    AutoFormat,
    /// Rights on files change.
    AccessRights,
    /// Permissions given with `zfs allow` stop working.
    Delegation,
    /// The value becomes that of the parent or the default.
    Inherited,
    /// Access depends on the security labels (SELinux).
    Labels,
    /// No Unicode normalization: two names that look the same (é composed
    /// or decomposed) can name two different files.
    LookAlikeNames,
    /// Compatibility normalization (formKC, formKD): characters that
    /// differ (ﬁ and fi, ² and 2) give the same name.
    CompatibilityFolding,
    /// A thin-provisioned volume can promise more space than the pool
    /// has: writes to it fail once the pool is full.
    Overcommit,
}

impl Risk {
    pub fn level(self) -> Level {
        use Risk::*;
        match self {
            NewDataOnly | Inherited | LookAlikeNames => Level::Info,
            Remount | NoAutoMount | Limit | Performance | Space | Devices | KeyAccess
            | Compatibility | AccessRights | Delegation | Labels | Overcommit
            | CompatibilityFolding => Level::Caution,
            Unmount | WritesRefused | LossOnCrash | Shrink | Irreversible | Boot | Exposure
            | NoChecksum | LessRedundancy | Panic | AutoFormat => Level::Danger,
        }
    }
}

/// One property of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub name: &'static str,
    pub scope: Scope,
    pub editable: Editable,
    pub values: Values,
}

const ON_OFF: &[&str] = &["on", "off"];
const NONE: &[&str] = &["none"];

const fn ds(name: &'static str, editable: Editable, values: Values) -> Info {
    Info {
        name,
        scope: Scope::Dataset,
        editable,
        values,
    }
}

const fn pool(name: &'static str, editable: Editable, values: Values) -> Info {
    Info {
        name,
        scope: Scope::Pool,
        editable,
        values,
    }
}

use Editable::{ChangeKey, CreateOnly, ImportOnly, ReadOnly, Yes};
use Values::{Choice, Number, Path, Size, Text, Typed};

/// Native properties, as listed by `man zfsprops` and `man zpoolprops`
/// (OpenZFS 2.1 to 2.3).
pub const TABLE: &[Info] = &[
    // ----- Datasets: statistics and state.
    ds("type", ReadOnly, Text),
    ds("creation", ReadOnly, Text),
    ds("used", ReadOnly, Text),
    ds("available", ReadOnly, Text),
    ds("referenced", ReadOnly, Text),
    ds("compressratio", ReadOnly, Text),
    ds("refcompressratio", ReadOnly, Text),
    ds("mounted", ReadOnly, Text),
    ds("origin", ReadOnly, Text),
    ds("clones", ReadOnly, Text),
    ds("usedbysnapshots", ReadOnly, Text),
    ds("usedbydataset", ReadOnly, Text),
    ds("usedbychildren", ReadOnly, Text),
    ds("usedbyrefreservation", ReadOnly, Text),
    ds("logicalused", ReadOnly, Text),
    ds("logicalreferenced", ReadOnly, Text),
    ds("written", ReadOnly, Text),
    ds("defer_destroy", ReadOnly, Text),
    ds("userrefs", ReadOnly, Text),
    ds("guid", ReadOnly, Text),
    ds("createtxg", ReadOnly, Text),
    ds("objsetid", ReadOnly, Text),
    ds("encryptionroot", ReadOnly, Text),
    ds("keystatus", ReadOnly, Text),
    ds("receive_resume_token", ReadOnly, Text),
    ds("snapshot_count", ReadOnly, Text),
    ds("filesystem_count", ReadOnly, Text),
    ds("snapshots_changed", ReadOnly, Text),
    ds("redact_snaps", ReadOnly, Text),
    ds("inconsistent", ReadOnly, Text),
    // ----- Datasets: fixed at creation.
    ds(
        "casesensitivity",
        CreateOnly,
        Choice(&["sensitive", "insensitive", "mixed"]),
    ),
    ds(
        "normalization",
        CreateOnly,
        Choice(&["none", "formC", "formD", "formKC", "formKD"]),
    ),
    ds("utf8only", CreateOnly, Choice(ON_OFF)),
    ds(
        "encryption",
        CreateOnly,
        Typed(&["off", "on", "aes-256-gcm", "aes-256-ccm", "aes-128-gcm"]),
    ),
    ds("volblocksize", CreateOnly, Size(&[])),
    ds(
        "keyformat",
        ChangeKey,
        Choice(&["passphrase", "hex", "raw"]),
    ),
    ds("pbkdf2iters", ChangeKey, Number(&[])),
    // ----- Datasets: changeable.
    ds(
        "aclinherit",
        Yes,
        Choice(&[
            "discard",
            "noallow",
            "restricted",
            "passthrough",
            "passthrough-x",
        ]),
    ),
    ds(
        "aclmode",
        Yes,
        Choice(&["discard", "groupmask", "passthrough", "restricted"]),
    ),
    ds("acltype", Yes, Choice(&["off", "nfsv4", "posix"])),
    ds("atime", Yes, Choice(ON_OFF)),
    ds("relatime", Yes, Choice(ON_OFF)),
    ds("canmount", Yes, Choice(&["on", "off", "noauto"])),
    ds(
        "checksum",
        Yes,
        Typed(&[
            "on",
            "off",
            "fletcher2",
            "fletcher4",
            "sha256",
            "noparity",
            "sha512",
            "skein",
            "edonr",
            "blake3",
        ]),
    ),
    ds(
        "compression",
        Yes,
        Typed(&[
            "on",
            "off",
            "lz4",
            "zstd",
            "zstd-1…19",
            "zstd-fast",
            "gzip",
            "gzip-1…9",
            "zle",
            "lzjb",
        ]),
    ),
    ds("context", Yes, Text),
    ds("fscontext", Yes, Text),
    ds("defcontext", Yes, Text),
    ds("rootcontext", Yes, Text),
    ds("copies", Yes, Choice(&["1", "2", "3"])),
    ds(
        "dedup",
        Yes,
        Typed(&[
            "off", "on", "verify", "sha256", "sha512", "skein", "edonr", "blake3",
        ]),
    ),
    ds("devices", Yes, Choice(ON_OFF)),
    ds(
        "dnodesize",
        Yes,
        Choice(&["legacy", "auto", "1k", "2k", "4k", "8k", "16k"]),
    ),
    ds("exec", Yes, Choice(ON_OFF)),
    ds("filesystem_limit", Yes, Number(NONE)),
    ds("snapshot_limit", Yes, Number(NONE)),
    ds(
        "keylocation",
        Yes,
        Path(&["prompt", "file:///…", "https://…"]),
    ),
    ds("logbias", Yes, Choice(&["latency", "throughput"])),
    ds("mountpoint", Yes, Path(&["none", "legacy"])),
    ds("nbmand", Yes, Choice(ON_OFF)),
    ds("overlay", Yes, Choice(ON_OFF)),
    ds("primarycache", Yes, Choice(&["all", "none", "metadata"])),
    ds("secondarycache", Yes, Choice(&["all", "none", "metadata"])),
    ds("prefetch", Yes, Choice(&["all", "none", "metadata"])),
    ds("direct", Yes, Choice(&["disabled", "standard", "always"])),
    ds("quota", Yes, Size(NONE)),
    ds("refquota", Yes, Size(NONE)),
    ds("readonly", Yes, Choice(ON_OFF)),
    ds("recordsize", Yes, Size(&[])),
    ds(
        "redundant_metadata",
        Yes,
        Choice(&["all", "most", "some", "none"]),
    ),
    ds("reservation", Yes, Size(NONE)),
    ds("refreservation", Yes, Size(&["none", "auto"])),
    ds("setuid", Yes, Choice(ON_OFF)),
    ds("sharenfs", Yes, Typed(&["off", "on", "options"])),
    ds("sharesmb", Yes, Typed(&["off", "on", "options"])),
    ds("snapdev", Yes, Choice(&["hidden", "visible"])),
    ds("snapdir", Yes, Choice(&["hidden", "visible", "disabled"])),
    ds("special_small_blocks", Yes, Size(&[])),
    ds("sync", Yes, Choice(&["standard", "always", "disabled"])),
    ds("version", Yes, Number(&["current"])),
    ds(
        "volmode",
        Yes,
        Choice(&["default", "full", "geom", "dev", "none"]),
    ),
    ds("volsize", Yes, Size(&[])),
    ds("vscan", Yes, Choice(ON_OFF)),
    ds("xattr", Yes, Choice(&["on", "off", "sa", "dir"])),
    ds("zoned", Yes, Choice(ON_OFF)),
    ds("jailed", Yes, Choice(ON_OFF)),
    ds("mlslabel", Yes, Text),
    // ----- Pools: statistics and state.
    pool("size", ReadOnly, Text),
    pool("capacity", ReadOnly, Text),
    pool("allocated", ReadOnly, Text),
    pool("free", ReadOnly, Text),
    pool("freeing", ReadOnly, Text),
    pool("leaked", ReadOnly, Text),
    pool("expandsize", ReadOnly, Text),
    pool("fragmentation", ReadOnly, Text),
    pool("health", ReadOnly, Text),
    pool("guid", ReadOnly, Text),
    pool("load_guid", ReadOnly, Text),
    pool("dedupratio", ReadOnly, Text),
    pool("checkpoint", ReadOnly, Text),
    pool("bcloneused", ReadOnly, Text),
    pool("bclonesaved", ReadOnly, Text),
    pool("bcloneratio", ReadOnly, Text),
    pool("dedup_table_size", ReadOnly, Text),
    pool("dedupcached", ReadOnly, Text),
    pool("maxblocksize", ReadOnly, Text),
    pool("maxdnodesize", ReadOnly, Text),
    // ----- Pools: chosen at import.
    pool("altroot", ImportOnly, Path(&[])),
    pool("readonly", ImportOnly, Choice(ON_OFF)),
    // ----- Pools: changeable.
    pool("ashift", Yes, Number(&[])),
    pool("autoexpand", Yes, Choice(ON_OFF)),
    pool("autoreplace", Yes, Choice(ON_OFF)),
    pool("autotrim", Yes, Choice(ON_OFF)),
    pool("bootfs", Yes, Text),
    pool("cachefile", Yes, Path(&["none"])),
    pool("comment", Yes, Text),
    pool(
        "compatibility",
        Yes,
        Typed(&["off", "legacy", "openzfs-2.1-linux"]),
    ),
    pool("delegation", Yes, Choice(ON_OFF)),
    pool("failmode", Yes, Choice(&["wait", "continue", "panic"])),
    pool("listsnapshots", Yes, Choice(ON_OFF)),
    pool("multihost", Yes, Choice(ON_OFF)),
    pool("dedup_table_quota", Yes, Size(&["auto", "none"])),
    pool("version", Yes, Number(&[])),
];

/// The table entry of a property. Pool features (`feature@name`) share
/// one entry; user properties (`com.example:name`) have none.
pub fn info(scope: Scope, name: &str) -> Option<&'static Info> {
    if scope == Scope::Pool && name.starts_with("feature@") {
        return Some(&FEATURE);
    }
    if scope == Scope::Dataset && is_quota_for(name) {
        return Some(&QUOTA_FOR);
    }
    TABLE.iter().find(|i| i.scope == scope && i.name == name)
}

/// `feature@...`: only `enabled` can be set, and never undone.
pub const FEATURE: Info = pool("feature@", Yes, Choice(&["enabled"]));
/// `userquota@user` and the like.
pub const QUOTA_FOR: Info = ds("userquota@", Yes, Size(NONE));

/// `userquota@alice`, `groupobjquota@staff`...
fn is_quota_for(name: &str) -> bool {
    [
        "userquota@",
        "groupquota@",
        "projectquota@",
        "userobjquota@",
        "groupobjquota@",
        "projectobjquota@",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

/// User properties hold free text that ZFS ignores.
pub fn is_user_property(name: &str) -> bool {
    name.contains(':')
}

/// A change of property to assess.
#[derive(Debug, Clone, Copy)]
pub struct Change<'a> {
    pub scope: Scope,
    pub name: &'a str,
    /// Current value (exact, as `get -p` gives it), when known.
    pub current: Option<&'a str>,
    /// New value; `None` to inherit.
    pub new: Option<&'a str>,
    /// Space used by the dataset, when known (to compare a quota).
    pub used: Option<u64>,
}

impl<'a> Change<'a> {
    /// A change whose current state is unknown (in the helper).
    pub fn blind(scope: Scope, name: &'a str, new: Option<&'a str>) -> Self {
        Self {
            scope,
            name,
            current: None,
            new,
            used: None,
        }
    }
}

fn size_of(value: &str) -> Option<u64> {
    match value {
        "none" | "0" => Some(0),
        other => parse_size(other),
    }
}

/// What a change can cause, most serious first. Empty for a harmless
/// change (and for user properties).
pub fn risks(change: &Change) -> Vec<Risk> {
    use Risk::*;
    let mut list = Vec::new();
    if is_user_property(change.name) {
        return list;
    }
    let Some(new) = change.new else {
        // Inheriting: the value is that of the parent, unknown here.
        list.push(Inherited);
        if change.scope == Scope::Dataset
            && matches!(
                change.name,
                "mountpoint"
                    | "canmount"
                    | "nbmand"
                    | "acltype"
                    | "context"
                    | "fscontext"
                    | "defcontext"
                    | "rootcontext"
            )
        {
            list.insert(0, Remount);
        }
        return list;
    };
    let same = change.current == Some(new);
    if same {
        return list;
    }
    let lower = new.to_ascii_lowercase();
    let off = matches!(lower.as_str(), "off" | "none" | "disabled" | "0");
    match (change.scope, change.name) {
        (Scope::Pool, name) if name.starts_with("feature@") => {
            list.extend([Irreversible, Compatibility])
        }
        (Scope::Pool, "version") => list.extend([Irreversible, Compatibility]),
        (Scope::Pool, "ashift") => list.extend([NewDataOnly, Performance]),
        (Scope::Pool, "autoreplace") if !off => list.push(AutoFormat),
        (Scope::Pool, "autotrim") if !off => list.push(Performance),
        (Scope::Pool, "bootfs" | "cachefile") => list.push(Boot),
        (Scope::Pool, "compatibility") => list.push(Compatibility),
        (Scope::Pool, "delegation") if off => list.push(Delegation),
        (Scope::Pool, "failmode") => match lower.as_str() {
            "panic" => list.push(Panic),
            "continue" => list.push(WritesRefused),
            _ => {}
        },
        (Scope::Pool, "multihost") => list.push(Boot),
        (Scope::Pool, "dedup_table_quota") => list.push(Performance),
        (Scope::Dataset, "mountpoint") => {
            if matches!(lower.as_str(), "none" | "legacy") {
                list.push(Unmount);
            } else {
                list.push(Remount);
            }
        }
        (Scope::Dataset, "canmount") => match lower.as_str() {
            "off" => list.push(Unmount),
            "noauto" => list.push(NoAutoMount),
            _ => {}
        },
        (Scope::Dataset, "readonly") if !off => list.push(WritesRefused),
        (Scope::Dataset, "sync") => match lower.as_str() {
            "disabled" => list.push(LossOnCrash),
            "always" => list.push(Performance),
            _ => {}
        },
        (Scope::Dataset, "checksum") => {
            if off || lower == "noparity" {
                list.push(NoChecksum);
            }
            list.push(NewDataOnly);
        }
        (Scope::Dataset, "redundant_metadata") => {
            if matches!(lower.as_str(), "some" | "none") {
                list.push(LessRedundancy);
            }
            list.push(NewDataOnly);
        }
        (Scope::Dataset, "compression" | "recordsize" | "copies" | "dnodesize") => {
            list.push(NewDataOnly);
            if change.name == "dnodesize" && lower != "legacy" {
                list.push(Compatibility);
            }
        }
        (Scope::Dataset, "dedup") => {
            if !off {
                list.push(Performance);
            }
            list.push(NewDataOnly);
        }
        (Scope::Dataset, "special_small_blocks") => list.extend([NewDataOnly, Space]),
        (Scope::Dataset, "quota" | "refquota") => match (size_of(new), change.used) {
            (Some(0), _) => {}
            (Some(limit), Some(used)) if limit <= used => list.push(WritesRefused),
            _ => list.push(Limit),
        },
        (Scope::Dataset, name) if is_quota_for(name) => {
            if !off {
                list.push(Limit)
            }
        }
        (Scope::Dataset, "filesystem_limit" | "snapshot_limit") if !off => list.push(Limit),
        (Scope::Dataset, "reservation" | "refreservation") if !off => list.push(Space),
        (Scope::Dataset, "volsize") => match (change.current.and_then(size_of), parse_size(new)) {
            (Some(current), Some(new)) if new >= current => list.push(Space),
            _ => list.push(Shrink),
        },
        (Scope::Dataset, "sharenfs" | "sharesmb") if !off => list.push(Exposure),
        (Scope::Dataset, "exec" | "setuid" | "devices") if !off => list.push(Exposure),
        (Scope::Dataset, "exec") => list.push(AccessRights),
        (Scope::Dataset, "snapdir") if lower == "visible" => list.push(Exposure),
        (Scope::Dataset, "primarycache" | "secondarycache" | "prefetch" | "logbias" | "direct") => {
            list.push(Performance)
        }
        (Scope::Dataset, "keylocation") => list.push(KeyAccess),
        (Scope::Dataset, "acltype" | "aclinherit" | "aclmode" | "xattr") => {
            list.push(AccessRights);
            if change.name == "acltype" {
                list.push(Remount);
            }
        }
        (Scope::Dataset, "nbmand") => list.push(Remount),
        (Scope::Dataset, "context" | "fscontext" | "defcontext" | "rootcontext") => {
            list.extend([Labels, Remount])
        }
        (Scope::Dataset, "volmode" | "snapdev") => list.push(Devices),
        (Scope::Dataset, "zoned" | "jailed") => list.push(Unmount),
        (Scope::Dataset, "overlay") if off => list.push(Remount),
        (Scope::Dataset, "version") => list.extend([Irreversible, Compatibility]),
        (Scope::Dataset, "normalization") => match lower.as_str() {
            "none" => list.push(LookAlikeNames),
            "formkc" | "formkd" => list.push(CompatibilityFolding),
            _ => {}
        },
        _ => {}
    }
    list.sort_by_key(|r| std::cmp::Reverse(r.level()));
    list.dedup();
    list
}

/// The most serious level of a list of risks.
pub fn level(risks: &[Risk]) -> Option<Level> {
    risks.iter().map(|r| r.level()).max()
}

/// Whether setting these values, current state unknown, can be
/// dangerous (used to class the request).
pub fn dangerous<'a>(scope: Scope, values: impl IntoIterator<Item = (&'a str, &'a str)>) -> bool {
    values.into_iter().any(|(name, value)| {
        level(&risks(&Change::blind(scope, name, Some(value)))) == Some(Level::Danger)
    })
}

/// What giving this value to a property of a new dataset risks: the
/// risks of a change, without those that only concern existing data or
/// a mounted filesystem (a new dataset holds nothing yet).
pub fn creation_risks(name: &str, value: &str) -> Vec<Risk> {
    use Risk::*;
    risks(&Change::blind(Scope::Dataset, name, Some(value)))
        .into_iter()
        .filter(|r| {
            !matches!(
                r,
                NewDataOnly | Remount | Unmount | NoAutoMount | Inherited | Shrink
            )
        })
        .collect()
}

/// Whether creating a dataset with these properties can be dangerous
/// (used to class the request).
pub fn dangerous_at_creation<'a>(values: impl IntoIterator<Item = (&'a str, &'a str)>) -> bool {
    values
        .into_iter()
        .any(|(name, value)| level(&creation_risks(name, value)) == Some(Level::Danger))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change<'a>(name: &'a str, current: Option<&'a str>, new: &'a str) -> Vec<Risk> {
        risks(&Change {
            scope: Scope::Dataset,
            name,
            current,
            new: Some(new),
            used: Some(10 << 30),
        })
    }

    #[test]
    fn every_entry_is_unique_and_found() {
        for (i, entry) in TABLE.iter().enumerate() {
            assert!(
                !TABLE[..i]
                    .iter()
                    .any(|e| e.name == entry.name && e.scope == entry.scope),
                "{} twice",
                entry.name
            );
            assert_eq!(info(entry.scope, entry.name), Some(entry));
        }
        assert_eq!(
            info(Scope::Pool, "feature@zstd_compress").map(|i| i.editable),
            Some(Editable::Yes)
        );
        assert!(info(Scope::Dataset, "userquota@alice").is_some());
        assert!(info(Scope::Dataset, "com.example:backup").is_none());
    }

    #[test]
    fn assesses_dataset_changes() {
        assert_eq!(change("mountpoint", Some("/a"), "/b"), vec![Risk::Remount]);
        assert_eq!(
            change("mountpoint", Some("/a"), "none"),
            vec![Risk::Unmount]
        );
        assert_eq!(change("canmount", Some("on"), "off"), vec![Risk::Unmount]);
        assert_eq!(
            change("readonly", Some("off"), "on"),
            vec![Risk::WritesRefused]
        );
        assert!(change("readonly", Some("on"), "off").is_empty());
        assert_eq!(change("sync", None, "disabled"), vec![Risk::LossOnCrash]);
        assert_eq!(change("compression", None, "zstd"), vec![Risk::NewDataOnly]);
        assert_eq!(change("checksum", None, "off")[0], Risk::NoChecksum);
        // Unchanged value: nothing to say.
        assert!(change("readonly", Some("on"), "on").is_empty());
        // Quotas: below what is used, writes stop at once.
        assert_eq!(change("quota", None, "5G"), vec![Risk::WritesRefused]);
        assert_eq!(change("quota", None, "50G"), vec![Risk::Limit]);
        assert!(change("quota", Some("53687091200"), "none").is_empty());
        // Volumes: growing is fine, shrinking erases the end.
        assert_eq!(
            change("volsize", Some("10737418240"), "20G"),
            vec![Risk::Space]
        );
        assert_eq!(
            change("volsize", Some("10737418240"), "5G"),
            vec![Risk::Shrink]
        );
        assert_eq!(change("sharenfs", None, "on"), vec![Risk::Exposure]);
        assert!(change("sharenfs", None, "off").is_empty());
        assert!(change("com.example:note", None, "x").is_empty());
    }

    #[test]
    fn assesses_pool_changes_and_inheritance() {
        let pool = |name, new| risks(&Change::blind(Scope::Pool, name, Some(new)));
        assert_eq!(
            pool("feature@zstd_compress", "enabled")[0],
            Risk::Irreversible
        );
        assert_eq!(pool("failmode", "panic"), vec![Risk::Panic]);
        assert_eq!(pool("autoreplace", "on"), vec![Risk::AutoFormat]);
        assert!(pool("autoreplace", "off").is_empty());
        assert!(pool("comment", "rack 3").is_empty());
        let inherit = risks(&Change::blind(Scope::Dataset, "mountpoint", None));
        assert_eq!(inherit, vec![Risk::Remount, Risk::Inherited]);
    }

    #[test]
    fn creation_risks_leave_out_existing_data() {
        assert!(creation_risks("compression", "zstd").is_empty());
        assert!(creation_risks("mountpoint", "none").is_empty());
        assert!(creation_risks("canmount", "off").is_empty());
        assert_eq!(creation_risks("sync", "disabled"), vec![Risk::LossOnCrash]);
        assert_eq!(creation_risks("checksum", "off"), vec![Risk::NoChecksum]);
        assert_eq!(creation_risks("quota", "10G"), vec![Risk::Limit]);
        assert!(dangerous_at_creation([("sync", "disabled")]));
        assert!(!dangerous_at_creation([
            ("mountpoint", "none"),
            ("atime", "off")
        ]));
    }

    #[test]
    fn normalization_values() {
        assert!(creation_risks("normalization", "formD").is_empty());
        assert!(creation_risks("normalization", "formC").is_empty());
        assert_eq!(
            creation_risks("normalization", "none"),
            vec![Risk::LookAlikeNames]
        );
        assert_eq!(
            creation_risks("normalization", "formKD"),
            vec![Risk::CompatibilityFolding]
        );
        assert!(!dangerous_at_creation([("normalization", "formKC")]));
    }

    #[test]
    fn dangerous_values() {
        assert!(dangerous(Scope::Dataset, [("readonly", "on")]));
        assert!(dangerous(Scope::Dataset, [("volsize", "10G")]));
        assert!(!dangerous(
            Scope::Dataset,
            [("compression", "zstd"), ("atime", "off")]
        ));
        assert!(dangerous(Scope::Pool, [("feature@large_dnode", "enabled")]));
        assert!(!dangerous(Scope::Pool, [("comment", "x")]));
    }
}
