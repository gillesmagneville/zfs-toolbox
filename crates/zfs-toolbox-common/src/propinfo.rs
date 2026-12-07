// SPDX-License-Identifier: GPL-3.0-only
//! What each property means, in the user's language: the help shown in
//! the tooltips and information popovers of the GTK application and in
//! the help panel of the terminal interface. The facts (values, whether
//! it can be changed, risks) come from `zfs_core::propinfo`.

use gettextrs::gettext;
use zfs_core::properties::Property;
use zfs_core::propinfo::{self, Change, Editable, Info, Level, Risk, Scope, Values};

use crate::i18n::gettext_f;

/// What the property is for, if it is known.
pub fn description(scope: Scope, name: &str) -> Option<String> {
    if propinfo::is_user_property(name) {
        return Some(gettext("User property: free text that ZFS stores and copies with the data (send/receive) but does not use. Tools and scripts use them as labels (com.example:backup=daily)."));
    }
    if scope == Scope::Pool {
        if let Some(feature) = name.strip_prefix("feature@") {
            return Some(gettext_f("Pool feature “{}”: disabled (not usable), enabled (usable, not used yet) or active (in use). Once enabled, older OpenZFS versions that do not know it may no longer import the pool.", &[feature]));
        }
    }
    if scope == Scope::Dataset {
        for (prefix, text) in [
            (
                "userquota@",
                gettext("Maximum space the files of this user may use in the dataset."),
            ),
            (
                "groupquota@",
                gettext("Maximum space the files of this group may use in the dataset."),
            ),
            (
                "projectquota@",
                gettext("Maximum space the files of this project may use in the dataset."),
            ),
            (
                "userobjquota@",
                gettext(
                    "Maximum number of files and directories this user may own in the dataset.",
                ),
            ),
            (
                "groupobjquota@",
                gettext(
                    "Maximum number of files and directories this group may own in the dataset.",
                ),
            ),
            (
                "projectobjquota@",
                gettext("Maximum number of files and directories of this project in the dataset."),
            ),
            (
                "userused@",
                gettext("Space used by the files of this user in the dataset."),
            ),
            (
                "groupused@",
                gettext("Space used by the files of this group in the dataset."),
            ),
            (
                "projectused@",
                gettext("Space used by the files of this project in the dataset."),
            ),
        ] {
            if name.starts_with(prefix) {
                return Some(text);
            }
        }
    }
    let text = match (scope, name) {
        // ----- Datasets: statistics.
        (Scope::Dataset, "type") => gettext("Kind of dataset: filesystem, volume (block device) or snapshot."),
        (Scope::Dataset, "creation") => gettext("When the dataset was created."),
        (Scope::Dataset, "used") => gettext("Space used by the dataset, its snapshots, the datasets below it and its reservation."),
        (Scope::Dataset, "available") => gettext("Space the dataset and those below it can still use, given the free space of the pool, quotas and reservations."),
        (Scope::Dataset, "referenced") => gettext("Space of the data this dataset gives access to (possibly shared with snapshots)."),
        (Scope::Dataset, "compressratio") => gettext("Compression achieved on the data used by the dataset (1.00x: none)."),
        (Scope::Dataset, "refcompressratio") => gettext("Compression achieved on the referenced data."),
        (Scope::Dataset, "mounted") => gettext("Whether the filesystem is mounted now."),
        (Scope::Dataset, "origin") => gettext("For a clone, the snapshot it was created from."),
        (Scope::Dataset, "clones") => gettext("For a snapshot, the clones created from it."),
        (Scope::Dataset, "usedbysnapshots") => gettext("Space that destroying every snapshot of this dataset would free."),
        (Scope::Dataset, "usedbydataset") => gettext("Space used by the data of the dataset itself."),
        (Scope::Dataset, "usedbychildren") => gettext("Space used by the datasets below this one."),
        (Scope::Dataset, "usedbyrefreservation") => gettext("Space set aside by the refreservation and not used yet."),
        (Scope::Dataset, "logicalused" | "logicalreferenced") => gettext("Space before compression."),
        (Scope::Dataset, "written") => gettext("Data written since the latest snapshot."),
        (Scope::Dataset, "defer_destroy") => gettext("The snapshot will be destroyed when its last hold or clone goes away."),
        (Scope::Dataset, "userrefs") => gettext("Number of holds on the snapshot: it cannot be destroyed while held."),
        (Scope::Dataset, "guid") => gettext("Unique identifier, kept by send/receive."),
        (Scope::Dataset, "createtxg") => gettext("Transaction group in which the dataset was created."),
        (Scope::Dataset, "objsetid") => gettext("Internal identifier of the dataset in the pool."),
        (Scope::Dataset, "encryptionroot") => gettext("Dataset whose key unlocks this one."),
        (Scope::Dataset, "keystatus") => gettext("Whether the encryption key is loaded (data accessible) or not."),
        (Scope::Dataset, "receive_resume_token") => gettext("Token to resume an interrupted receive."),
        (Scope::Dataset, "snapshot_count" | "filesystem_count") => gettext("Count checked against snapshot_limit or filesystem_limit."),
        (Scope::Dataset, "snapshots_changed") => gettext("When a snapshot of this dataset was last created or destroyed."),
        (Scope::Dataset, "redact_snaps") => gettext("Snapshots this redaction bookmark was made with."),
        (Scope::Dataset, "inconsistent") => gettext("The dataset is partly received and cannot be used yet."),
        // ----- Datasets: fixed at creation.
        (Scope::Dataset, "casesensitivity") => gettext("Whether file names differing only in case are different files."),
        (Scope::Dataset, "normalization") => gettext("Unicode normalization of file names when comparing them. formD is recommended with utf8only=on: é typed composed or decomposed is then the same file, as on macOS (Samba, NFS). formC: composed form, same effect. formKC and formKD: compatibility forms, which also merge different characters (ﬁ and fi, ² and 2): avoid unless an application needs them. none: two names that look the same can be two files."),
        (Scope::Dataset, "utf8only") => gettext("Refuses file names that are not valid UTF-8. With on, choose formD as normalization. A normalization other than none turns it on."),
        (Scope::Dataset, "encryption") => gettext("Encryption algorithm; off when the dataset is not encrypted."),
        (Scope::Dataset, "volblocksize") => gettext("Block size of a volume."),
        (Scope::Dataset, "keyformat") => gettext("Form of the encryption key: passphrase, hex or raw."),
        (Scope::Dataset, "pbkdf2iters") => gettext("Rounds used to turn the passphrase into a key: more is slower to guess."),
        // ----- Datasets: changeable.
        (Scope::Dataset, "aclinherit") => gettext("How NFSv4 access lists are passed to new files and directories."),
        (Scope::Dataset, "aclmode") => gettext("How an NFSv4 access list changes when chmod is used."),
        (Scope::Dataset, "acltype") => gettext("Kind of access control lists: off, posix (Linux, getfacl/setfacl) or nfsv4."),
        (Scope::Dataset, "atime") => gettext("Records the time each file was last read. Off saves many small writes."),
        (Scope::Dataset, "relatime") => gettext("With atime on, updates the access time at most once a day (like most Linux filesystems)."),
        (Scope::Dataset, "canmount") => gettext("Whether the filesystem can be mounted: on, off (never; its children still can) or noauto (only by hand, not at boot)."),
        (Scope::Dataset, "checksum") => gettext("Algorithm that detects corrupted data; on uses the default (fletcher4)."),
        (Scope::Dataset, "compression") => gettext("Compresses the data. lz4 and zstd are good default choices; on uses the default algorithm."),
        (Scope::Dataset, "context" | "fscontext" | "defcontext" | "rootcontext") => gettext("SELinux security label given to the files of the filesystem when it is mounted."),
        (Scope::Dataset, "copies") => gettext("Number of copies of each block, on top of the redundancy of the pool."),
        (Scope::Dataset, "dedup") => gettext("Stores identical blocks once. Needs a lot of memory (about 5 GB per TB of data) and slows writes down."),
        (Scope::Dataset, "devices") => gettext("Whether device files in the filesystem can be used."),
        (Scope::Dataset, "dnodesize") => gettext("Size of the file metadata blocks; auto suits extended attributes stored with xattr=sa."),
        (Scope::Dataset, "exec") => gettext("Whether programs stored in the filesystem can be run."),
        (Scope::Dataset, "filesystem_limit") => gettext("Maximum number of datasets below this one."),
        (Scope::Dataset, "snapshot_limit") => gettext("Maximum number of snapshots of this dataset and those below it."),
        (Scope::Dataset, "keylocation") => gettext("Where the encryption key is read from: prompt (asked), file:///path or https://address."),
        (Scope::Dataset, "logbias") => gettext("Synchronous writes: latency uses the log device (SLOG) if any, throughput writes straight to the pool."),
        (Scope::Dataset, "mountpoint") => gettext("Directory where the filesystem is mounted; none: not mounted; legacy: mounted by /etc/fstab."),
        (Scope::Dataset, "nbmand") => gettext("Non-blocking mandatory locks (for SMB sharing)."),
        (Scope::Dataset, "overlay") => gettext("Allows mounting over a directory that is not empty."),
        (Scope::Dataset, "primarycache") => gettext("What the memory cache (ARC) keeps for this dataset: all, metadata or none."),
        (Scope::Dataset, "secondarycache") => gettext("What the cache device (L2ARC) keeps for this dataset: all, metadata or none."),
        (Scope::Dataset, "prefetch") => gettext("Reading ahead of what is asked: all, metadata or none."),
        (Scope::Dataset, "direct") => gettext("Direct I/O (O_DIRECT) that bypasses the memory cache: disabled, standard (when asked) or always."),
        (Scope::Dataset, "quota") => gettext("Maximum space the dataset, its snapshots and the datasets below it may use."),
        (Scope::Dataset, "refquota") => gettext("Maximum space the data of the dataset itself may use (snapshots and children not counted)."),
        (Scope::Dataset, "readonly") => gettext("Refuses every change to the data."),
        (Scope::Dataset, "recordsize") => gettext("Largest block of a file: 128K by default, 1M for large files (videos, backups), 16K for databases."),
        (Scope::Dataset, "redundant_metadata") => gettext("How many extra copies of the metadata are kept: all (default), most, some or none."),
        (Scope::Dataset, "reservation") => gettext("Space guaranteed to the dataset, its snapshots and the datasets below it."),
        (Scope::Dataset, "refreservation") => gettext("Space guaranteed to the data of the dataset itself; auto for a volume: its whole size."),
        (Scope::Dataset, "setuid") => gettext("Whether set-user-ID programs of the filesystem take the rights of their owner."),
        (Scope::Dataset, "sharenfs") => gettext("Shares the filesystem over NFS: off, on, or the export options."),
        (Scope::Dataset, "sharesmb") => gettext("Shares the filesystem over SMB (Samba): off, on, or options."),
        (Scope::Dataset, "snapdev") => gettext("Whether the snapshots of a volume appear as devices in /dev/zvol."),
        (Scope::Dataset, "snapdir") => gettext("Whether the .zfs directory, which gives access to the snapshots, is shown in listings."),
        (Scope::Dataset, "special_small_blocks") => gettext("Blocks up to this size go to the special vdev (fast disks) instead of the data disks; 0: none."),
        (Scope::Dataset, "sync") => gettext("Synchronous writes: standard (as asked by programs), always (every write) or disabled (never: faster, unsafe)."),
        (Scope::Dataset, "version") => gettext("On-disk version of the filesystem."),
        (Scope::Dataset, "volmode") => gettext("How a volume is shown to the system: full (disk with partitions), dev (disk only) or none (hidden)."),
        (Scope::Dataset, "volsize") => gettext("Size of the volume, as seen by its users."),
        (Scope::Dataset, "vscan") => gettext("Virus scanning of files when opened (not used on Linux)."),
        (Scope::Dataset, "xattr") => gettext("Extended attributes: sa (stored with the file, fast), dir/on (hidden directories) or off."),
        (Scope::Dataset, "zoned" | "jailed") => gettext("The dataset is managed from inside a container (zone, jail): the host no longer mounts it."),
        (Scope::Dataset, "mlslabel") => gettext("Security label (Trusted Extensions); not used on Linux."),
        // ----- Pools: statistics.
        (Scope::Pool, "size") => gettext("Raw size of the pool, parity included."),
        (Scope::Pool, "capacity") => gettext("Raw fill rate of the pool. Datasets may already be full earlier, because of reservations."),
        (Scope::Pool, "allocated") => gettext("Raw space written on the disks."),
        (Scope::Pool, "free") => gettext("Raw free space, parity and reservations not deducted."),
        (Scope::Pool, "freeing") => gettext("Space still being freed after a destroy."),
        (Scope::Pool, "leaked") => gettext("Space lost by an error and no longer usable."),
        (Scope::Pool, "expandsize") => gettext("Space the pool can gain by growing onto larger disks (zpool online -e)."),
        (Scope::Pool, "fragmentation") => gettext("Fragmentation of the free space: high values slow writes down."),
        (Scope::Pool, "health") => gettext("State of the pool: ONLINE, DEGRADED, FAULTED…"),
        (Scope::Pool, "guid" | "load_guid") => gettext("Unique identifier of the pool."),
        (Scope::Pool, "dedupratio") => gettext("Space saved by deduplication."),
        (Scope::Pool, "checkpoint") => gettext("Space held by the checkpoint of the pool, if any."),
        (Scope::Pool, "bcloneused" | "bclonesaved" | "bcloneratio") => gettext("Block cloning (copies sharing their blocks): space used, saved and ratio."),
        (Scope::Pool, "dedup_table_size" | "dedupcached") => gettext("Size of the deduplication table, on disk and in memory."),
        (Scope::Pool, "maxblocksize" | "maxdnodesize") => gettext("Largest block or file metadata size the pool supports."),
        // ----- Pools: chosen at import.
        (Scope::Pool, "altroot") => gettext("Directory every mount point of the pool is placed under (for rescue)."),
        (Scope::Pool, "readonly") => gettext("The pool was imported read-only."),
        // ----- Pools: changeable.
        (Scope::Pool, "ashift") => gettext("Sector size used for disks added from now on (12: 4096 bytes). Existing disks keep theirs."),
        (Scope::Pool, "autoexpand") => gettext("Grows the pool by itself when all the disks of a group are replaced by larger ones."),
        (Scope::Pool, "autoreplace") => gettext("Uses a new disk put in the slot of a failed one automatically."),
        (Scope::Pool, "autotrim") => gettext("Tells SSDs which blocks are free, continuously."),
        (Scope::Pool, "bootfs") => gettext("Dataset the system boots from."),
        (Scope::Pool, "cachefile") => gettext("File that lists the pools to import at boot (default /etc/zfs/zpool.cache); none: not imported at boot."),
        (Scope::Pool, "comment") => gettext("Free text stored in the pool, shown when importing it."),
        (Scope::Pool, "compatibility") => gettext("Limits the features to those of the listed releases, to keep the pool readable by them."),
        (Scope::Pool, "delegation") => gettext("Whether permissions given with zfs allow are used."),
        (Scope::Pool, "failmode") => gettext("What happens when the pool can no longer write: wait (until repaired), continue (errors to programs) or panic (the system stops)."),
        (Scope::Pool, "listsnapshots") => gettext("Whether zfs list shows the snapshots without -t snapshot."),
        (Scope::Pool, "multihost") => gettext("Protects a pool on shared disks from being imported by two hosts at once (needs a unique hostid)."),
        (Scope::Pool, "dedup_table_quota") => gettext("Maximum size of the deduplication table."),
        (Scope::Pool, "version") => gettext("Legacy on-disk version; feature flags replace it."),
        _ => return None,
    };
    Some(text)
}

/// The values a property takes, in a sentence.
pub fn values_text(values: Values) -> String {
    let words = values.words().join(", ");
    match values {
        Values::Choice(_) | Values::Typed(_) => gettext_f("Values: {}.", &[&words]),
        Values::Size([]) => gettext("Value: a size, such as 128K, 1M or 100G."),
        Values::Size(_) => gettext_f("Value: a size, such as 100G, or {}.", &[&words]),
        Values::Number([]) => gettext("Value: a whole number."),
        Values::Number(_) => gettext_f("Value: a whole number, or {}.", &[&words]),
        Values::Path([]) => gettext("Value: a path."),
        Values::Path(_) => gettext_f("Value: a path, or {}.", &[&words]),
        Values::Text => gettext("Value: text."),
    }
}

/// How the property is changed.
pub fn editable_text(scope: Scope, editable: Editable) -> String {
    match (editable, scope) {
        (Editable::Yes, Scope::Dataset) => gettext("Can be changed (zfs set). The value is stored in the pool: it stays after a reboot, an export or an import, and the datasets below inherit it unless they set their own."),
        (Editable::Yes, Scope::Pool) => gettext("Can be changed (zpool set). The value is stored in the pool: it stays after a reboot, an export or an import."),
        (Editable::CreateOnly, _) => gettext("Chosen at creation, cannot be changed afterwards."),
        (Editable::ImportOnly, _) => gettext("Chosen when the pool is imported, for that import only."),
        (Editable::ChangeKey, _) => gettext("Changed with “Change the passphrase…” (zfs change-key)."),
        (Editable::ReadOnly, _) => gettext("Computed by ZFS, read-only."),
    }
}

/// Why the value of a property cannot be changed here, if it cannot.
pub fn not_editable_reason(scope: Scope, name: &str) -> Option<String> {
    let info = propinfo::info(scope, name)?;
    match info.editable {
        Editable::Yes => None,
        other => Some(editable_text(scope, other)),
    }
}

pub fn level_title(level: Level) -> String {
    match level {
        Level::Info => gettext("Good to know"),
        Level::Caution => gettext("Caution"),
        Level::Danger => gettext("Risk"),
    }
}

/// One consequence, in a sentence.
pub fn risk_text(risk: Risk) -> String {
    match risk {
        Risk::NewDataOnly => gettext("Only data written from now on uses the new value; existing data stays as it is until rewritten."),
        Risk::Remount => gettext("The filesystem is unmounted and mounted again: briefly unavailable, and it fails if files are in use."),
        Risk::Unmount => gettext("The filesystem is unmounted and no longer mounted at boot: its data is unreachable until this is changed back."),
        Risk::NoAutoMount => gettext("The filesystem is no longer mounted at boot: it must be mounted by hand."),
        Risk::WritesRefused => gettext("Writes are refused from now on: programs writing there will fail."),
        Risk::Limit => gettext("Writes are refused once the limit is reached."),
        Risk::LossOnCrash => gettext("The last seconds of writes are lost in a crash or a power cut, and databases or virtual machines can end up corrupted."),
        Risk::Shrink => gettext("Shrinking a volume erases what is beyond its new end: the filesystem or partitions inside are damaged unless they were shrunk first."),
        Risk::Irreversible => gettext("This cannot be undone."),
        Risk::Boot => gettext("The pool may not be imported at boot, or the system may not start."),
        Risk::Exposure => gettext("The data becomes reachable over the network or by more programs: check who can access it."),
        Risk::Performance => gettext("Can make reads or writes much slower, or use much more memory."),
        Risk::NoChecksum => gettext("Corrupted data is no longer detected nor repaired."),
        Risk::LessRedundancy => gettext("Less metadata is duplicated: damage to a disk is harder to repair."),
        Risk::Space => gettext("Space is set aside: the other datasets of the pool have less."),
        Risk::Panic => gettext("The whole system stops (kernel panic) if the pool can no longer write."),
        Risk::Devices => gettext("Device files in /dev/zvol appear or disappear: programs using them may lose them."),
        Risk::KeyAccess => gettext("If the key is not found there, the dataset cannot be unlocked at boot."),
        Risk::Compatibility => gettext("Older systems may no longer import the pool or receive its data."),
        Risk::AutoFormat => gettext("A disk put in the slot of a failed one is formatted and used without asking: what it holds is erased."),
        Risk::AccessRights => gettext("Access rights to files change: some users or programs may lose or gain access."),
        Risk::Delegation => gettext("Permissions given with zfs allow stop working (ZFS Toolbox may rely on them on this server)."),
        Risk::Inherited => gettext("The value becomes that of the parent dataset, or the default: check it first."),
        Risk::Labels => gettext("Access then depends on the SELinux labels: a wrong label blocks programs."),
        Risk::LookAlikeNames => gettext("No normalization: two names that look the same (é typed composed or decomposed) can be two different files, which Samba, NFS or macOS clients confuse. formD is recommended."),
        Risk::CompatibilityFolding => gettext("Compatibility form: characters that differ (ﬁ and fi, ² and 2) give the same name, so files can collide. Avoid unless an application needs it; formD is recommended."),
        Risk::Overcommit => gettext("Thin provisioning: the volume can promise more space than the pool has. Once the pool is full, writes to the volume fail and the filesystem inside can be damaged."),
    }
}

/// The consequences a change of this property can have, whatever value
/// is chosen, for the help text.
pub fn possible_risks(info: &Info) -> Vec<Risk> {
    let samples: Vec<&str> = match info.values {
        Values::Choice(list) | Values::Typed(list) => list.to_vec(),
        Values::Size(words) | Values::Number(words) => {
            let mut list = vec!["1"];
            list.extend(words);
            list
        }
        Values::Path(words) => {
            let mut list = vec!["/sample"];
            list.extend(words);
            list
        }
        Values::Text => vec!["sample"],
    };
    let mut risks: Vec<Risk> = samples
        .into_iter()
        .flat_map(|value| propinfo::risks(&Change::blind(info.scope, info.name, Some(value))))
        .collect();
    risks.sort_by_key(|r| (std::cmp::Reverse(r.level()), *r));
    risks.dedup();
    risks
}

/// The complete help of a property: what it is, its values, how it is
/// changed and what changing it can do. One paragraph per line.
pub fn help(scope: Scope, name: &str) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(description(scope, name).unwrap_or_else(|| {
        gettext("No description for this property: see man zfsprops or man zpoolprops.")
    }));
    if propinfo::is_user_property(name) {
        lines.push(editable_text(scope, Editable::Yes));
        return lines;
    }
    let Some(info) = propinfo::info(scope, name) else {
        return lines;
    };
    if info.editable != Editable::ReadOnly {
        lines.push(values_text(info.values));
    }
    lines.push(editable_text(scope, info.editable));
    if info.editable == Editable::Yes {
        for risk in possible_risks(info) {
            lines.push(format!(
                "{} · {}",
                level_title(risk.level()),
                risk_text(risk)
            ));
        }
    }
    lines
}

/// A short help for a tooltip: the description and the values.
pub fn tooltip(scope: Scope, name: &str) -> Option<String> {
    let description = description(scope, name)?;
    match propinfo::info(scope, name) {
        Some(info) if info.editable != Editable::ReadOnly => {
            Some(format!("{description}\n{}", values_text(info.values)))
        }
        _ => Some(description),
    }
}

/// Whether the value of the property can be changed with `zfs set` or
/// `zpool set` (user properties included).
pub fn is_editable(scope: Scope, name: &str) -> bool {
    propinfo::is_user_property(name)
        || propinfo::info(scope, name).is_some_and(|i| i.editable == Editable::Yes)
}

/// The properties that can be changed, then the others (statistics,
/// values fixed at creation), each in the order ZFS lists them.
pub fn split_editable(scope: Scope, properties: &[Property]) -> (Vec<&Property>, Vec<&Property>) {
    properties.iter().partition(|p| is_editable(scope, &p.name))
}

/// Properties whose exact value (`get -p`) is a number of bytes.
const SIZES: &[&str] = &[
    "used",
    "available",
    "referenced",
    "usedbysnapshots",
    "usedbydataset",
    "usedbychildren",
    "usedbyrefreservation",
    "logicalused",
    "logicalreferenced",
    "written",
    "quota",
    "refquota",
    "reservation",
    "refreservation",
    "volsize",
    "volblocksize",
    "recordsize",
    "special_small_blocks",
    "size",
    "allocated",
    "free",
    "freeing",
    "leaked",
    "expandsize",
    "checkpoint",
    "bcloneused",
    "bclonesaved",
    "dedup_table_size",
    "dedup_table_quota",
    "dedupcached",
    "maxblocksize",
];

/// Limits for which 0 means “none”.
const NONE_WHEN_ZERO: &[&str] = &["quota", "refquota", "reservation", "refreservation"];

/// The value of a property as people read it: sizes in KiB/GiB/TiB,
/// dates in full. The exact value stays what is changed and exported.
pub fn display_value(scope: Scope, name: &str, value: &str) -> String {
    let _ = scope;
    if value == "-" || value.is_empty() {
        return value.to_owned();
    }
    let quota_for = [
        "userquota@",
        "groupquota@",
        "projectquota@",
        "userused@",
        "groupused@",
        "projectused@",
    ]
    .iter()
    .any(|p| name.starts_with(p));
    if SIZES.contains(&name) || quota_for {
        if let Ok(bytes) = value.parse::<u64>() {
            if bytes == 0 && (NONE_WHEN_ZERO.contains(&name) || name.contains("quota@")) {
                return gettext("none");
            }
            return crate::labels::size(bytes);
        }
    }
    if matches!(name, "creation" | "snapshots_changed") {
        if let Ok(epoch) = value.parse::<i64>() {
            return crate::labels::date_time(epoch);
        }
    }
    value.to_owned()
}

/// The assessment of a change, for the confirmation: most serious level
/// and one sentence per consequence.
pub struct Assessment {
    pub level: Level,
    pub lines: Vec<String>,
}

pub fn assess(change: &Change) -> Option<Assessment> {
    let risks = propinfo::risks(change);
    let level = propinfo::level(&risks)?;
    Some(Assessment {
        level,
        lines: risks.into_iter().map(risk_text).collect(),
    })
}

/// What giving this value to a property of a new dataset risks.
pub fn assess_creation(name: &str, value: &str) -> Option<Assessment> {
    let risks = propinfo::creation_risks(name, value);
    let level = propinfo::level(&risks)?;
    Some(Assessment {
        level,
        lines: risks.into_iter().map(risk_text).collect(),
    })
}

/// How a value is shown in the list of a new dataset: the value itself,
/// with what it means when that helps to choose (normalization).
pub fn creation_choice_label(name: &str, value: &str) -> String {
    let meaning = match (name, value) {
        ("normalization", "none") => gettext("no normalization"),
        ("normalization", "formC") => gettext("composed"),
        ("normalization", "formD") => gettext("decomposed, recommended"),
        ("normalization", "formKC" | "formKD") => gettext("compatibility, avoid"),
        _ => return value.to_owned(),
    };
    format!("{value} · {meaning}")
}

/// Sizes offered in the lists, from 512 bytes to 16M.
const BLOCK_SIZES: &[&str] = &[
    "512", "1K", "2K", "4K", "8K", "16K", "32K", "64K", "128K", "256K", "512K", "1M", "2M", "4M",
    "8M", "16M",
];

/// The values offered in a list when a dataset is created, when they can
/// be listed (`None`: typed). Long lists such as the compression levels
/// are spelt out; sizes are the powers of two that ZFS accepts.
pub fn creation_choices(name: &str) -> Option<Vec<String>> {
    let owned = |list: &[&str]| list.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
    let sizes = |from: &str, to: &str| {
        let start = BLOCK_SIZES.iter().position(|s| *s == from).unwrap_or(0);
        let end = BLOCK_SIZES
            .iter()
            .position(|s| *s == to)
            .unwrap_or(BLOCK_SIZES.len() - 1);
        owned(&BLOCK_SIZES[start..=end])
    };
    let list = match name {
        "compression" => {
            let mut list = owned(&["lz4", "zstd", "on", "off", "zle", "lzjb", "gzip"]);
            list.extend((1..=9).map(|l| format!("gzip-{l}")));
            list.extend((1..=19).map(|l| format!("zstd-{l}")));
            list.push("zstd-fast".to_owned());
            list.extend(
                [
                    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 500, 1000,
                ]
                .iter()
                .map(|l| format!("zstd-fast-{l}")),
            );
            list
        }
        "recordsize" => sizes("512", "16M"),
        "volblocksize" => sizes("512", "128K"),
        "special_small_blocks" => {
            let mut list = vec!["0".to_owned()];
            list.extend(sizes("512", "1M"));
            list
        }
        "encryption" => owned(&[
            "aes-256-gcm",
            "aes-256-ccm",
            "aes-192-gcm",
            "aes-192-ccm",
            "aes-128-gcm",
            "aes-128-ccm",
            "on",
        ]),
        other => {
            let info = propinfo::info(Scope::Dataset, other)?;
            match info.values {
                Values::Choice(list) => owned(list),
                // Typed lists without patterns (checksum, dedup).
                Values::Typed(list) if !list.iter().any(|v| v.contains('…') || *v == "options") => {
                    owned(list)
                }
                _ => return None,
            }
        }
    };
    Some(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_property_of_the_table_is_described() {
        for info in propinfo::TABLE {
            assert!(
                description(info.scope, info.name).is_some(),
                "{} has no description",
                info.name
            );
        }
        assert!(description(Scope::Pool, "feature@zstd_compress").is_some());
        assert!(description(Scope::Dataset, "userquota@alice").is_some());
        assert!(description(Scope::Dataset, "org.example:x").is_some());
        assert!(description(Scope::Dataset, "nonsense").is_none());
    }

    #[test]
    fn help_lists_values_and_risks() {
        let help = help(Scope::Dataset, "sync");
        assert!(help.iter().any(|l| l.contains("disabled")));
        assert!(help.len() >= 4);
        assert!(not_editable_reason(Scope::Dataset, "casesensitivity").is_some());
        assert!(not_editable_reason(Scope::Dataset, "compression").is_none());
        let readonly = assess(&Change::blind(Scope::Dataset, "readonly", Some("on"))).unwrap();
        assert_eq!(readonly.level, Level::Danger);
        assert!(assess(&Change::blind(Scope::Dataset, "atime", Some("off"))).is_none());
    }

    #[test]
    fn creation_lists() {
        let compression = creation_choices("compression").unwrap();
        assert!(compression.contains(&"zstd-19".to_owned()));
        assert!(compression.contains(&"gzip-9".to_owned()));
        assert!(!compression.iter().any(|v| v.contains('…')));
        assert_eq!(
            creation_choices("volblocksize").unwrap().last().unwrap(),
            "128K"
        );
        assert!(creation_choices("recordsize")
            .unwrap()
            .contains(&"1M".to_owned()));
        assert!(creation_choices("checksum")
            .unwrap()
            .contains(&"blake3".to_owned()));
        assert!(creation_choices("copies")
            .unwrap()
            .contains(&"3".to_owned()));
        assert!(creation_choices("quota").is_none());
        assert!(creation_choices("sharenfs").is_none());
        assert!(assess_creation("sync", "disabled").is_some());
        assert!(assess_creation("compression", "zstd").is_none());
    }

    #[test]
    fn readable_values() {
        assert_ne!(
            display_value(Scope::Dataset, "used", "1830735872"),
            "1830735872"
        );
        assert_ne!(
            display_value(Scope::Dataset, "creation", "1590084404"),
            "1590084404"
        );
        assert_eq!(display_value(Scope::Dataset, "compression", "zstd"), "zstd");
        assert_eq!(display_value(Scope::Dataset, "used", "-"), "-");
        assert!(is_editable(Scope::Dataset, "compression"));
        assert!(is_editable(Scope::Dataset, "org.example:note"));
        assert!(!is_editable(Scope::Dataset, "used"));
        assert!(!is_editable(Scope::Dataset, "casesensitivity"));
    }
}
