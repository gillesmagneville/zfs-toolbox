// SPDX-License-Identifier: GPL-3.0-only
//! The operations that change a server, as a closed list.
//!
//! Every interface (GTK, terminal) builds a [`Request`]; the same request
//! is either sent to the privileged helper or, with `zfs allow`
//! delegation, run directly as the user. A request never carries a command
//! line: [`Request::plan`] builds the argument vectors from validated
//! fields, so a name can never become an option or another command.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::automation::Edit;
use crate::command::{Command, Tool};
use crate::sendrecv::{ReceiveFrom, ReceiveOptions, SendOptions, SendTo, Sink, Source};
use crate::{names, Error, Result};

/// How much an operation can affect a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OperationClass {
    /// Reads information only.
    Read,
    /// Changes that can be undone (create, mount, set a property...).
    Standard,
    /// Changes that can lose data or access to it (destroy, rollback,
    /// export, key changes...). May require a ticket number.
    Sensitive,
}

/// A passphrase. It is never printed (`Debug` hides it), never written to
/// the audit log, and its memory is cleared when it is dropped.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8.
        unsafe { self.0.as_bytes_mut() }.fill(0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScrubAction {
    Start,
    Pause,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InitializeAction {
    /// Writes a pattern to the unallocated space (`zpool initialize`).
    Start,
    Suspend,
    Cancel,
}

/// Whose space `zfs userspace` (or `groupspace`, `projectspace`) lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpaceKind {
    User,
    Group,
    Project,
}

/// Property assignments, `name = value`.
pub type Properties = BTreeMap<String, String>;

fn is_false(value: &bool) -> bool {
    !*value
}

/// An operation the application may ask for.
///
/// Field names are part of the helper protocol: renaming one requires a
/// new [`crate::helper::PROTOCOL_VERSION`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Request {
    /// Checks that the helper runs and has administrator rights.
    Ping {},
    /// Lists the pools that can be imported (`zpool import`).
    ImportList {},

    // ----- Snapshots -----
    SnapshotCreate {
        dataset: String,
        name: String,
        #[serde(default, skip_serializing_if = "is_false")]
        recursive: bool,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        properties: Properties,
    },
    SnapshotDestroy {
        snapshot: String,
        #[serde(default, skip_serializing_if = "is_false")]
        recursive: bool,
        /// Destroy once the last hold is released (`-d`).
        #[serde(default, skip_serializing_if = "is_false")]
        defer: bool,
    },
    Rollback {
        snapshot: String,
        /// Also destroy the more recent snapshots (`-r`).
        #[serde(default, skip_serializing_if = "is_false")]
        destroy_newer: bool,
    },
    Hold {
        snapshot: String,
        tag: String,
        #[serde(default, skip_serializing_if = "is_false")]
        recursive: bool,
    },
    Release {
        snapshot: String,
        tag: String,
        #[serde(default, skip_serializing_if = "is_false")]
        recursive: bool,
    },
    Clone {
        snapshot: String,
        target: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        properties: Properties,
    },

    // ----- Datasets -----
    DatasetCreate {
        name: String,
        /// Size of a volume (zvol), in bytes; `None` creates a filesystem.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        volume_size: Option<u64>,
        /// Thin-provisioned volume (`-s`).
        #[serde(default, skip_serializing_if = "is_false")]
        sparse: bool,
        /// Create missing parents (`-p`).
        #[serde(default, skip_serializing_if = "is_false")]
        parents: bool,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        properties: Properties,
        /// Passphrase of a new encryption root (`keylocation=prompt`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passphrase: Option<Secret>,
    },
    DatasetDestroy {
        dataset: String,
        #[serde(default, skip_serializing_if = "is_false")]
        recursive: bool,
    },
    /// Renames a dataset, or a snapshot within its dataset.
    Rename {
        name: String,
        new_name: String,
    },
    Promote {
        dataset: String,
    },
    /// Sets properties of a dataset or snapshot.
    Set {
        target: String,
        properties: Properties,
    },
    Inherit {
        target: String,
        property: String,
        #[serde(default, skip_serializing_if = "is_false")]
        recursive: bool,
    },
    Mount {
        dataset: String,
    },
    Unmount {
        dataset: String,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },

    // ----- Encryption -----
    LoadKey {
        dataset: String,
        /// Typed passphrase; `None` reads the key from its `keylocation`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passphrase: Option<Secret>,
        /// Mount the dataset once the key is loaded.
        #[serde(default, skip_serializing_if = "is_false")]
        mount: bool,
    },
    UnloadKey {
        dataset: String,
        /// Unmount the dataset first.
        #[serde(default, skip_serializing_if = "is_false")]
        unmount: bool,
    },
    /// Replaces the passphrase of an encryption root.
    ChangeKey {
        dataset: String,
        passphrase: Secret,
    },

    // ----- Pools -----
    PoolCreate {
        pool: String,
        /// Layout in `zpool create` words: `mirror sda sdb log nvme0n1`.
        vdevs: Vec<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        properties: Properties,
        /// Properties of the root dataset (`-O`).
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        fs_properties: Properties,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mountpoint: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
    PoolDestroy {
        pool: String,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
    Import {
        /// Pool name or numeric identifier.
        pool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_name: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
    Export {
        pool: String,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
    Scrub {
        pool: String,
        action: ScrubAction,
    },
    Trim {
        pool: String,
        #[serde(default, skip_serializing_if = "is_false")]
        stop: bool,
    },
    Clear {
        pool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
    },
    PoolSet {
        pool: String,
        property: String,
        value: String,
    },
    /// Adds devices (data, log, cache, spare, special...).
    Add {
        pool: String,
        vdevs: Vec<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
    Remove {
        pool: String,
        device: String,
    },
    Attach {
        pool: String,
        device: String,
        new_device: String,
    },
    Detach {
        pool: String,
        device: String,
    },
    Replace {
        pool: String,
        device: String,
        /// `None` replaces the device by itself (after a disk swap).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_device: Option<String>,
    },
    Online {
        pool: String,
        device: String,
        /// Use the whole size of a larger device (`-e`).
        #[serde(default, skip_serializing_if = "is_false")]
        expand: bool,
    },
    Offline {
        pool: String,
        device: String,
        /// Until the next reboot only (`-t`).
        #[serde(default, skip_serializing_if = "is_false")]
        temporary: bool,
    },

    /// `zpool checkpoint`: a rewind point of the whole pool, or its
    /// removal (`-d`).
    Checkpoint {
        pool: String,
        #[serde(default, skip_serializing_if = "is_false")]
        discard: bool,
    },
    /// `zpool initialize`, for the whole pool or one device.
    Initialize {
        pool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
        action: InitializeAction,
    },
    /// Enables every supported feature (`zpool upgrade`): older systems
    /// can no longer import the pool.
    PoolUpgrade {
        pool: String,
    },
    /// A new unique identifier for the pool (`zpool reguid`).
    Reguid {
        pool: String,
    },
    /// Detaches one disk of every mirror into a new pool (`zpool split`).
    Split {
        pool: String,
        new_pool: String,
    },
    /// Erases the ZFS label of a device that is no longer in a pool.
    LabelClear {
        device: String,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
    /// `zpool history -l`.
    PoolHistory {
        pool: String,
    },
    /// `zpool iostat -v`: activity of every device since the import.
    PoolIostat {
        pool: String,
    },
    /// `zpool events`: recent events of the ZFS module.
    PoolEvents {},

    // ----- Bookmarks, differences, space, delegation -----
    /// `zfs bookmark pool/ds@snap pool/ds#name`.
    Bookmark {
        snapshot: String,
        bookmark: String,
    },
    BookmarkDestroy {
        bookmark: String,
    },
    /// The bookmarks of a dataset.
    BookmarkList {
        dataset: String,
    },
    /// `zfs diff`: files changed since a snapshot (up to now, or up to a
    /// later snapshot).
    Diff {
        snapshot: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        other: Option<String>,
    },
    /// Space used by each user, group or project (`zfs userspace`...).
    Userspace {
        dataset: String,
        kind: SpaceKind,
    },
    /// The delegated permissions of a dataset (`zfs allow DATASET`).
    AllowList {
        dataset: String,
    },
    /// Delegates permissions (`zfs allow`), or takes them back
    /// (`zfs unallow`).
    Allow {
        dataset: String,
        /// `user:NAME`, `group:NAME` or `everyone`.
        who: String,
        permissions: Vec<String>,
        /// On the dataset only (`-l`), on its descendants only (`-d`),
        /// or on both (neither).
        #[serde(default, skip_serializing_if = "is_false")]
        local_only: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        descendants_only: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        remove: bool,
    },

    // ----- Send and receive -----
    /// `zfs send`, to a file, to `zfs receive` here or over SSH, or to the
    /// standard output (see [`crate::transfer`]).
    Send {
        send: SendOptions,
        to: SendTo,
    },
    /// `zfs receive`, from a file or from the standard input.
    Receive {
        receive: ReceiveOptions,
        from: ReceiveFrom,
    },
    /// `zfs send -n -v -P`: what would be sent and its size.
    SendEstimate {
        send: SendOptions,
    },
    /// `zfs receive -A`: discards a partly received stream.
    ReceiveAbort {
        dataset: String,
    },

    // ----- Kernel module -----
    /// Changes a module parameter (`/sys/module/zfs/parameters`) until the
    /// next reboot, and also at every boot with `persist`
    /// (`/etc/modprobe.d/zfs-toolbox.conf`).
    TunableSet {
        name: String,
        value: String,
        #[serde(default, skip_serializing_if = "is_false")]
        persist: bool,
    },

    // ----- Automation -----
    /// Changes the automation (`/etc/zfs-toolbox/automation.toml`).
    AutomationEdit {
        edit: Edit,
    },
    /// Sets or removes the webhook of the notifications.
    WebhookSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<Secret>,
    },
    /// Starts the agent now, in the background.
    AutomationRun {},
    /// Sends a test message by e-mail and to the webhook.
    NotifyTest {},

    // ----- Metrics -----
    /// Starts the Prometheus exporter on this address (and at boot), or
    /// stops it.
    ExporterSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        listen: Option<String>,
    },
    /// Installs Prometheus and Grafana from the packages of the system and
    /// sets them up for the exporter (see [`crate::monitoring`]). With
    /// `add_repository`, confirmed by the user, the repository of a
    /// package missing from the configured ones is added first (Grafana
    /// Labs' or EPEL); otherwise that package is left out.
    MonitoringInstall {
        #[serde(default, skip_serializing_if = "is_false")]
        add_repository: bool,
    },
    /// Installs Podman and Podman Compose from the packages of the system,
    /// so that the user can run Prometheus and Grafana in containers
    /// (see [`crate::monitoring::Plan::containers`]). With
    /// `add_repository`, confirmed by the user, EPEL is added first on
    /// RHEL (it provides podman-compose).
    ContainerToolInstall {
        #[serde(default, skip_serializing_if = "is_false")]
        add_repository: bool,
    },
}

/// One step of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Runs `zfs` or `zpool`, with optional standard input.
    Run {
        command: Command,
        input: Option<String>,
    },
    /// Writes a module parameter.
    WriteTunable { name: String, value: String },
    /// Keeps a module parameter in `/etc/modprobe.d/zfs-toolbox.conf`.
    PersistTunable { name: String, value: String },
    /// Applies a change to the automation file.
    EditAutomation(Edit),
    /// Writes the webhook file, or removes it.
    WriteWebhook(Option<String>),
    /// `systemctl start --no-block zfs-toolbox-agent.service`.
    StartAgent,
    /// `zfs-toolbox-agent --test-notify`: sends a test message now.
    TestNotify,
    /// Writes the exporter's configuration then enables and restarts it,
    /// or disables and stops it.
    ConfigureExporter(Option<String>),
    /// Installs and sets up Prometheus and Grafana.
    InstallMonitoring { add_repository: bool },
    /// Installs Podman and Podman Compose.
    InstallContainerTool { add_repository: bool },
    /// Copies a stream from a source to a sink, reporting its progress;
    /// `estimate` gives the expected size first.
    Transfer {
        source: Source,
        sink: Sink,
        estimate: Option<Command>,
    },
}

/// Directory of the ZFS module parameters.
pub const TUNABLES_DIR: &str = "/sys/module/zfs/parameters";

/// Words of a pool layout that are not devices.
pub const VDEV_KEYWORDS: &[&str] = &[
    "mirror", "raidz", "raidz1", "raidz2", "raidz3", "log", "cache", "spare", "special", "dedup",
];

// ----- Validation of the fields --------------------------------------------

fn invalid(name: &str, reason: &'static str) -> Error {
    Error::InvalidName {
        name: name.to_owned(),
        reason,
    }
}

/// Property names: `compression`, `com.example:backup`...
pub fn validate_property_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 256 {
        return Err(invalid(name, "invalid property name length"));
    }
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(invalid(name, "a property name must start with a letter"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
    {
        return Err(invalid(name, "contains a forbidden character"));
    }
    Ok(())
}

/// Property values: any printable text up to 8 KiB (the user property
/// limit). The value is passed as `name=value`, never as its own argument.
pub fn validate_property_value(value: &str) -> Result<()> {
    if value.len() > 8192 {
        return Err(invalid(value, "value is too long"));
    }
    if value.chars().any(char::is_control) {
        return Err(invalid(value, "contains a control character"));
    }
    Ok(())
}

fn validate_properties(properties: &Properties) -> Result<()> {
    for (name, value) in properties {
        validate_property_name(name)?;
        validate_property_value(value)?;
    }
    Ok(())
}

/// Hold tags.
pub fn validate_tag(tag: &str) -> Result<()> {
    if tag.is_empty() || tag.len() > 255 {
        return Err(invalid(tag, "invalid tag length"));
    }
    if tag.starts_with('-') {
        return Err(invalid(tag, "a tag cannot start with `-`"));
    }
    if !tag
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
    {
        return Err(invalid(tag, "contains a forbidden character"));
    }
    Ok(())
}

/// Bookmarks: `pool/dataset#name`.
pub fn validate_bookmark(name: &str) -> Result<()> {
    let Some((dataset, mark)) = name.split_once('#') else {
        return Err(invalid(name, "a bookmark is written dataset#name"));
    };
    names::validate_dataset_name(dataset)?;
    // Same rules as the name of a snapshot.
    names::validate_snapshot_name(&format!("{dataset}@{mark}"))
}

/// `user:NAME`, `group:NAME` or `everyone`.
pub fn validate_who(who: &str) -> Result<()> {
    if who == "everyone" {
        return Ok(());
    }
    let ok = who
        .split_once(':')
        .filter(|(kind, _)| matches!(*kind, "user" | "group"))
        .is_some_and(|(_, name)| {
            !name.is_empty()
                && name.len() <= 64
                && !name.starts_with('-')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-$".contains(c))
        });
    if ok {
        Ok(())
    } else {
        Err(invalid(who, "write user:NAME, group:NAME or everyone"))
    }
}

/// Permission names of `zfs allow`: `snapshot`, `mount`, `compression`,
/// `@set`...
pub fn validate_permission(permission: &str) -> Result<()> {
    let body = permission.strip_prefix('@').unwrap_or(permission);
    if body.is_empty()
        || body.len() > 64
        || !body
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-:.".contains(c))
    {
        return Err(invalid(permission, "invalid permission name"));
    }
    Ok(())
}

/// Devices as `zpool` names them: `sda`, `/dev/disk/by-id/ata-...`,
/// `mirror-0`, a GUID, or a file path.
pub fn validate_device(device: &str) -> Result<()> {
    if device.is_empty() || device.len() > 1024 {
        return Err(invalid(device, "invalid device length"));
    }
    if device.starts_with('-') {
        return Err(invalid(device, "a device cannot start with `-`"));
    }
    if device.split('/').any(|part| part == "..") {
        return Err(invalid(device, "`..` is not allowed"));
    }
    if !device
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_.:+@/-".contains(c))
    {
        return Err(invalid(device, "contains a forbidden character"));
    }
    Ok(())
}

/// A pool layout: keywords and devices, starting with a device or a
/// keyword, never empty.
pub fn validate_vdevs(words: &[String]) -> Result<()> {
    if !words.iter().any(|w| !VDEV_KEYWORDS.contains(&w.as_str())) {
        return Err(invalid(&words.join(" "), "the layout has no device"));
    }
    for word in words {
        if !VDEV_KEYWORDS.contains(&word.as_str()) {
            validate_device(word)?;
        }
    }
    Ok(())
}

/// Splits a layout typed by the user (`mirror sda sdb  log nvme0n1`).
pub fn parse_vdevs(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

/// Pool names or the numeric identifiers shown by `zpool import`.
fn validate_pool_or_id(pool: &str) -> Result<()> {
    if !pool.is_empty() && pool.len() <= 20 && pool.chars().all(|c| c.is_ascii_digit()) {
        return Ok(());
    }
    names::validate_pool_name(pool)
}

/// Module parameter names (`zfs_arc_max`).
pub fn validate_tunable_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(invalid(name, "invalid module parameter name"));
    }
    Ok(())
}

pub fn validate_tunable_value(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 256
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.,:-".contains(c))
    {
        return Err(invalid(value, "invalid module parameter value"));
    }
    Ok(())
}

fn validate_passphrase(secret: &Secret) -> Result<()> {
    let length = secret.expose().len();
    // OpenZFS accepts passphrases of 8 to 512 bytes.
    if !(8..=512).contains(&length) {
        return Err(invalid("…", "a passphrase must have 8 to 512 characters"));
    }
    if secret.expose().contains(['\n', '\r', '\0']) {
        return Err(invalid("…", "a passphrase cannot contain a line break"));
    }
    Ok(())
}

/// Validates a dataset or a snapshot name.
fn validate_target(name: &str) -> Result<()> {
    if name.contains('@') {
        names::validate_snapshot_name(name)
    } else {
        names::validate_dataset_name(name)
    }
}

/// Dataset part of a snapshot name.
fn dataset_of(snapshot: &str) -> &str {
    snapshot.split('@').next().unwrap_or(snapshot)
}

/// Parent of a dataset (`tank/a/b` → `tank/a`), or the dataset itself for
/// a pool's root.
fn parent_of(dataset: &str) -> &str {
    dataset
        .rsplit_once('/')
        .map_or(dataset, |(parent, _)| parent)
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| (*w).to_owned()).collect()
}

fn with_properties(args: &mut Vec<String>, flag: &str, properties: &Properties) {
    for (name, value) in properties {
        args.push(flag.to_owned());
        args.push(format!("{name}={value}"));
    }
}

fn zfs(args: Vec<String>) -> Step {
    Step::Run {
        command: Command {
            tool: Tool::Zfs,
            args,
        },
        input: None,
    }
}

fn zfs_step(command: Command) -> Step {
    Step::Run {
        command,
        input: None,
    }
}

fn zpool(args: Vec<String>) -> Step {
    Step::Run {
        command: Command {
            tool: Tool::Zpool,
            args,
        },
        input: None,
    }
}

fn flag(args: &mut Vec<String>, on: bool, flag: &str) {
    if on {
        args.push(flag.to_owned());
    }
}

impl Request {
    /// Whether the request streams data: the helper then answers on its
    /// standard error (see [`crate::helper`]) and its standard input and
    /// output may carry the data.
    pub fn is_transfer(&self) -> bool {
        matches!(self, Request::Send { .. } | Request::Receive { .. })
    }

    /// Name of the operation, as written in the audit log.
    pub fn operation(&self) -> &'static str {
        match self {
            Request::Ping {} => "ping",
            Request::ImportList {} => "import-list",
            Request::SnapshotCreate { .. } => "snapshot-create",
            Request::SnapshotDestroy { .. } => "snapshot-destroy",
            Request::Rollback { .. } => "rollback",
            Request::Hold { .. } => "hold",
            Request::Release { .. } => "release",
            Request::Clone { .. } => "clone",
            Request::DatasetCreate { .. } => "dataset-create",
            Request::DatasetDestroy { .. } => "dataset-destroy",
            Request::Rename { .. } => "rename",
            Request::Promote { .. } => "promote",
            Request::Set { .. } => "set",
            Request::Inherit { .. } => "inherit",
            Request::Mount { .. } => "mount",
            Request::Unmount { .. } => "unmount",
            Request::LoadKey { .. } => "load-key",
            Request::UnloadKey { .. } => "unload-key",
            Request::ChangeKey { .. } => "change-key",
            Request::PoolCreate { .. } => "pool-create",
            Request::PoolDestroy { .. } => "pool-destroy",
            Request::Import { .. } => "import",
            Request::Export { .. } => "export",
            Request::Scrub { .. } => "scrub",
            Request::Trim { .. } => "trim",
            Request::Clear { .. } => "clear",
            Request::PoolSet { .. } => "pool-set",
            Request::Add { .. } => "add",
            Request::Remove { .. } => "remove",
            Request::Attach { .. } => "attach",
            Request::Detach { .. } => "detach",
            Request::Replace { .. } => "replace",
            Request::Online { .. } => "online",
            Request::Offline { .. } => "offline",
            Request::Checkpoint { discard: false, .. } => "checkpoint",
            Request::Checkpoint { discard: true, .. } => "checkpoint-discard",
            Request::Initialize { .. } => "initialize",
            Request::PoolUpgrade { .. } => "pool-upgrade",
            Request::Reguid { .. } => "reguid",
            Request::Split { .. } => "split",
            Request::LabelClear { .. } => "labelclear",
            Request::PoolHistory { .. } => "pool-history",
            Request::PoolIostat { .. } => "pool-iostat",
            Request::PoolEvents {} => "pool-events",
            Request::Bookmark { .. } => "bookmark",
            Request::BookmarkDestroy { .. } => "bookmark-destroy",
            Request::BookmarkList { .. } => "bookmark-list",
            Request::Diff { .. } => "diff",
            Request::Userspace { .. } => "userspace",
            Request::AllowList { .. } => "allow-list",
            Request::Allow { remove: false, .. } => "allow",
            Request::Allow { remove: true, .. } => "unallow",
            Request::Send { .. } => "send",
            Request::Receive { .. } => "receive",
            Request::SendEstimate { .. } => "send-estimate",
            Request::ReceiveAbort { .. } => "receive-abort",
            Request::TunableSet { .. } => "tunable-set",
            Request::AutomationEdit { edit } => match edit {
                Edit::SetSnapshot(_) => "automation-snapshot-set",
                Edit::RemoveSnapshot(_) => "automation-snapshot-remove",
                Edit::SetReplication(_) => "automation-replication-set",
                Edit::RemoveReplication(_) => "automation-replication-remove",
                Edit::SetNotify(_) => "automation-notify-set",
                Edit::SetAlerts(_) => "automation-alerts-set",
            },
            Request::WebhookSet { .. } => "webhook-set",
            Request::AutomationRun {} => "automation-run",
            Request::NotifyTest {} => "notify-test",
            Request::ExporterSet { listen: Some(_) } => "exporter-enable",
            Request::ExporterSet { listen: None } => "exporter-disable",
            Request::MonitoringInstall { .. } => "monitoring-install",
            Request::ContainerToolInstall { .. } => "container-tool-install",
        }
    }

    pub fn class(&self) -> OperationClass {
        use crate::propinfo::{dangerous, dangerous_at_creation, Scope};
        use OperationClass::*;
        match self {
            // Same for the properties of a new dataset, except those that
            // only matter for existing data.
            Request::DatasetCreate { properties, .. }
                if dangerous_at_creation(
                    properties.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                ) =>
            {
                Sensitive
            }
            // A property that can lose data, make it unreachable or not
            // be undone (see `propinfo`) is sensitive; others are not.
            Request::Set { properties, .. } => {
                let values = properties.iter().map(|(k, v)| (k.as_str(), v.as_str()));
                if dangerous(Scope::Dataset, values) {
                    Sensitive
                } else {
                    Standard
                }
            }
            Request::PoolSet {
                property, value, ..
            } => {
                if dangerous(Scope::Pool, [(property.as_str(), value.as_str())]) {
                    Sensitive
                } else {
                    Standard
                }
            }
            // Copying to another dataset of the same server keeps the
            // data here; anything else lets it leave the server. Forcing
            // a receive rolls the target back and can destroy its
            // snapshots.
            Request::Send {
                to: SendTo::Receive { receive },
                ..
            } if !receive.force => Standard,
            Request::Receive { receive, .. } if !receive.force => Standard,
            Request::Send { .. } | Request::Receive { .. } | Request::ReceiveAbort { .. } => {
                Sensitive
            }
            Request::SendEstimate { .. } => Read,
            Request::Ping {}
            | Request::ImportList {}
            | Request::PoolHistory { .. }
            | Request::PoolIostat { .. }
            | Request::PoolEvents {}
            | Request::Userspace { .. }
            | Request::AllowList { .. }
            | Request::BookmarkList { .. } => Read,
            Request::Checkpoint { discard: false, .. }
            | Request::Initialize { .. }
            | Request::Bookmark { .. } => Standard,
            // Discarding the checkpoint removes the way back; upgrading,
            // changing the identity or splitting a pool cannot be undone;
            // delegating gives rights away; `zfs diff` shows the names of
            // the files, which are part of the content of the data.
            Request::Checkpoint { discard: true, .. }
            | Request::Diff { .. }
            | Request::PoolUpgrade { .. }
            | Request::Reguid { .. }
            | Request::Split { .. }
            | Request::LabelClear { .. }
            | Request::BookmarkDestroy { .. }
            | Request::Allow { .. } => Sensitive,
            Request::SnapshotCreate { .. }
            | Request::Hold { .. }
            | Request::Clone { .. }
            | Request::DatasetCreate { .. }
            | Request::Rename { .. }
            | Request::Promote { .. }
            | Request::Inherit { .. }
            | Request::Mount { .. }
            | Request::Unmount { .. }
            | Request::LoadKey { .. }
            | Request::UnloadKey { .. }
            | Request::Import { .. }
            | Request::Scrub { .. }
            | Request::Trim { .. }
            | Request::Clear { .. }
            | Request::Online { .. }
            | Request::WebhookSet { .. }
            | Request::AutomationRun {}
            | Request::NotifyTest {} => Standard,
            // Sending data elsewhere is sensitive; so is stopping the
            // snapshots or backups of a dataset.
            // Serving the metrics beyond this computer publishes the
            // layout of the server; stopping them hides its problems.
            Request::ExporterSet { listen } => match listen {
                Some(listen) if crate::metrics::is_loopback(listen) => Standard,
                _ => Sensitive,
            },
            // Packages from the configured repositories are a standard
            // change; trusting a new repository (and its key) is not.
            Request::MonitoringInstall { add_repository }
            | Request::ContainerToolInstall { add_repository } => {
                if *add_repository {
                    Sensitive
                } else {
                    Standard
                }
            }
            Request::AutomationEdit { edit } => match edit {
                Edit::SetSnapshot(_) | Edit::SetNotify(_) => Standard,
                // Turning a health check off hides problems.
                Edit::SetAlerts(alerts) if alerts.disables_any() => Sensitive,
                Edit::SetAlerts(_) => Standard,
                Edit::RemoveSnapshot(_) | Edit::SetReplication(_) | Edit::RemoveReplication(_) => {
                    Sensitive
                }
            },
            Request::SnapshotDestroy { .. }
            | Request::Rollback { .. }
            | Request::Release { .. }
            | Request::DatasetDestroy { .. }
            | Request::ChangeKey { .. }
            | Request::PoolCreate { .. }
            | Request::PoolDestroy { .. }
            | Request::Export { .. }
            | Request::Add { .. }
            | Request::Remove { .. }
            | Request::Attach { .. }
            | Request::Detach { .. }
            | Request::Replace { .. }
            | Request::Offline { .. }
            | Request::TunableSet { .. } => Sensitive,
        }
    }

    /// Pools, datasets, snapshots, devices or parameters the request acts
    /// on, for the audit log. Never contains a passphrase.
    pub fn targets(&self) -> Vec<String> {
        let one = |s: &String| vec![s.clone()];
        match self {
            Request::Ping {} | Request::ImportList {} => Vec::new(),
            Request::SnapshotCreate { dataset, name, .. } => vec![format!("{dataset}@{name}")],
            Request::SnapshotDestroy { snapshot, .. }
            | Request::Rollback { snapshot, .. }
            | Request::Hold { snapshot, .. }
            | Request::Release { snapshot, .. } => one(snapshot),
            Request::Clone {
                snapshot, target, ..
            } => vec![snapshot.clone(), target.clone()],
            Request::DatasetCreate { name, .. } => one(name),
            Request::Rename { name, new_name } => vec![name.clone(), new_name.clone()],
            Request::DatasetDestroy { dataset, .. }
            | Request::Promote { dataset }
            | Request::Mount { dataset }
            | Request::Unmount { dataset, .. }
            | Request::LoadKey { dataset, .. }
            | Request::UnloadKey { dataset, .. }
            | Request::ChangeKey { dataset, .. } => one(dataset),
            Request::Set { target, .. } | Request::Inherit { target, .. } => one(target),
            Request::PoolCreate { pool, vdevs, .. } | Request::Add { pool, vdevs, .. } => {
                let mut list = vec![pool.clone()];
                list.extend(
                    vdevs
                        .iter()
                        .filter(|w| !VDEV_KEYWORDS.contains(&w.as_str()))
                        .cloned(),
                );
                list
            }
            Request::PoolDestroy { pool, .. }
            | Request::Export { pool, .. }
            | Request::Scrub { pool, .. }
            | Request::Trim { pool, .. }
            | Request::PoolSet { pool, .. } => one(pool),
            Request::Import { pool, new_name, .. } => {
                let mut list = one(pool);
                list.extend(new_name.clone());
                list
            }
            Request::Clear { pool, device } => {
                let mut list = one(pool);
                list.extend(device.clone());
                list
            }
            Request::Remove { pool, device }
            | Request::Detach { pool, device }
            | Request::Online { pool, device, .. }
            | Request::Offline { pool, device, .. } => vec![pool.clone(), device.clone()],
            Request::Attach {
                pool,
                device,
                new_device,
            } => vec![pool.clone(), device.clone(), new_device.clone()],
            Request::Replace {
                pool,
                device,
                new_device,
            } => {
                let mut list = vec![pool.clone(), device.clone()];
                list.extend(new_device.clone());
                list
            }
            Request::Checkpoint { pool, .. }
            | Request::PoolUpgrade { pool }
            | Request::Reguid { pool }
            | Request::PoolHistory { pool }
            | Request::PoolIostat { pool } => one(pool),
            Request::Initialize { pool, device, .. } => {
                let mut list = one(pool);
                list.extend(device.clone());
                list
            }
            Request::Split { pool, new_pool } => vec![pool.clone(), new_pool.clone()],
            Request::LabelClear { device, .. } => one(device),
            Request::PoolEvents {} => Vec::new(),
            Request::Bookmark { snapshot, bookmark } => vec![snapshot.clone(), bookmark.clone()],
            Request::BookmarkDestroy { bookmark } => one(bookmark),
            Request::Diff { snapshot, other } => {
                let mut list = one(snapshot);
                list.extend(other.clone());
                list
            }
            Request::Userspace { dataset, .. }
            | Request::AllowList { dataset }
            | Request::BookmarkList { dataset } => one(dataset),
            Request::Allow {
                dataset,
                who,
                permissions,
                ..
            } => vec![dataset.clone(), who.clone(), permissions.join(",")],
            Request::Send { send, to } => vec![send.describe(), to.describe()],
            Request::Receive { receive, from } => vec![from.describe(), receive.target.clone()],
            Request::SendEstimate { send } => vec![send.describe()],
            Request::ReceiveAbort { dataset } => one(dataset),
            Request::TunableSet { name, .. } => one(name),
            Request::AutomationEdit { edit } => match edit {
                Edit::SetSnapshot(p) => one(&p.dataset),
                Edit::RemoveSnapshot(d) => one(d),
                Edit::SetReplication(r) => vec![r.name.clone(), r.source.clone(), r.destination()],
                Edit::RemoveReplication(n) => one(n),
                Edit::SetNotify(n) => n.email.iter().cloned().collect(),
                Edit::SetAlerts(_) => Vec::new(),
            },
            Request::WebhookSet { .. } | Request::AutomationRun {} | Request::NotifyTest {} => {
                Vec::new()
            }
            Request::ExporterSet { listen } => listen.iter().cloned().collect(),
            Request::MonitoringInstall { .. } => vec!["prometheus".into(), "grafana".into()],
            Request::ContainerToolInstall { .. } => vec!["podman".into(), "podman-compose".into()],
        }
    }

    /// Validates every field carried by the request.
    pub fn validate(&self) -> Result<()> {
        use names::{validate_dataset_name as dataset, validate_pool_name as pool_name};
        let snapshot = names::validate_snapshot_name;
        match self {
            Request::Ping {} | Request::ImportList {} => Ok(()),
            Request::SnapshotCreate {
                dataset: ds,
                name,
                properties,
                ..
            } => {
                dataset(ds)?;
                snapshot(&format!("{ds}@{name}"))?;
                validate_properties(properties)
            }
            Request::SnapshotDestroy { snapshot: s, .. }
            | Request::Rollback { snapshot: s, .. } => snapshot(s),
            Request::Hold {
                snapshot: s, tag, ..
            }
            | Request::Release {
                snapshot: s, tag, ..
            } => {
                snapshot(s)?;
                validate_tag(tag)
            }
            Request::Clone {
                snapshot: s,
                target,
                properties,
            } => {
                snapshot(s)?;
                dataset(target)?;
                validate_properties(properties)
            }
            Request::DatasetCreate {
                name,
                volume_size,
                sparse,
                properties,
                passphrase,
                ..
            } => {
                dataset(name)?;
                // The root dataset of a pool is created with the pool.
                if !name.contains('/') {
                    return Err(invalid(name, "a dataset must be inside a pool"));
                }
                if *sparse && volume_size.is_none() {
                    return Err(invalid(name, "only a volume can be sparse"));
                }
                if *volume_size == Some(0) {
                    return Err(invalid(name, "a volume needs a size"));
                }
                validate_properties(properties)?;
                if let Some(secret) = passphrase {
                    validate_passphrase(secret)?;
                }
                Ok(())
            }
            Request::DatasetDestroy { dataset: ds, .. }
            | Request::Promote { dataset: ds }
            | Request::Mount { dataset: ds }
            | Request::Unmount { dataset: ds, .. }
            | Request::UnloadKey { dataset: ds, .. } => dataset(ds),
            Request::Rename { name, new_name } => {
                if name.contains('@') {
                    snapshot(name)?;
                    snapshot(new_name)?;
                    if dataset_of(name) != dataset_of(new_name) {
                        return Err(invalid(
                            new_name,
                            "a snapshot stays in its dataset when renamed",
                        ));
                    }
                } else {
                    dataset(name)?;
                    dataset(new_name)?;
                    if name.split('/').next() != new_name.split('/').next() {
                        return Err(invalid(
                            new_name,
                            "a dataset stays in its pool when renamed",
                        ));
                    }
                    if !name.contains('/') {
                        return Err(invalid(
                            name,
                            "the root dataset of a pool cannot be renamed",
                        ));
                    }
                }
                Ok(())
            }
            Request::Set { target, properties } => {
                validate_target(target)?;
                if properties.is_empty() {
                    return Err(invalid(target, "no property to set"));
                }
                validate_properties(properties)
            }
            Request::Inherit {
                target, property, ..
            } => {
                validate_target(target)?;
                validate_property_name(property)
            }
            Request::LoadKey {
                dataset: ds,
                passphrase,
                ..
            } => {
                dataset(ds)?;
                match passphrase {
                    Some(secret) if secret.expose().contains(['\n', '\r', '\0']) => {
                        Err(invalid("…", "a passphrase cannot contain a line break"))
                    }
                    _ => Ok(()),
                }
            }
            Request::ChangeKey {
                dataset: ds,
                passphrase,
            } => {
                dataset(ds)?;
                validate_passphrase(passphrase)
            }
            Request::PoolCreate {
                pool,
                vdevs,
                properties,
                fs_properties,
                mountpoint,
                ..
            } => {
                pool_name(pool)?;
                validate_vdevs(vdevs)?;
                validate_properties(properties)?;
                validate_properties(fs_properties)?;
                if let Some(mp) = mountpoint {
                    if !(mp == "none" || mp == "legacy" || mp.starts_with('/')) {
                        return Err(invalid(mp, "a mount point is an absolute path"));
                    }
                    validate_property_value(mp)?;
                }
                Ok(())
            }
            Request::Add { pool, vdevs, .. } => {
                pool_name(pool)?;
                validate_vdevs(vdevs)
            }
            Request::PoolDestroy { pool, .. }
            | Request::Export { pool, .. }
            | Request::Scrub { pool, .. }
            | Request::Trim { pool, .. } => pool_name(pool),
            Request::Import { pool, new_name, .. } => {
                validate_pool_or_id(pool)?;
                if let Some(new_name) = new_name {
                    pool_name(new_name)?;
                }
                Ok(())
            }
            Request::Clear { pool, device } => {
                pool_name(pool)?;
                if let Some(device) = device {
                    validate_device(device)?;
                }
                Ok(())
            }
            Request::PoolSet {
                pool,
                property,
                value,
            } => {
                pool_name(pool)?;
                validate_property_name(property)?;
                validate_property_value(value)
            }
            Request::Remove { pool, device }
            | Request::Detach { pool, device }
            | Request::Online { pool, device, .. }
            | Request::Offline { pool, device, .. } => {
                pool_name(pool)?;
                validate_device(device)
            }
            Request::Attach {
                pool,
                device,
                new_device,
            } => {
                pool_name(pool)?;
                validate_device(device)?;
                validate_device(new_device)
            }
            Request::Replace {
                pool,
                device,
                new_device,
            } => {
                pool_name(pool)?;
                validate_device(device)?;
                if let Some(new_device) = new_device {
                    validate_device(new_device)?;
                }
                Ok(())
            }
            Request::Checkpoint { pool, .. }
            | Request::PoolUpgrade { pool }
            | Request::Reguid { pool }
            | Request::PoolHistory { pool }
            | Request::PoolIostat { pool } => pool_name(pool),
            Request::Initialize { pool, device, .. } => {
                pool_name(pool)?;
                if let Some(device) = device {
                    validate_device(device)?;
                }
                Ok(())
            }
            Request::Split { pool, new_pool } => {
                pool_name(pool)?;
                pool_name(new_pool)
            }
            Request::LabelClear { device, .. } => validate_device(device),
            Request::PoolEvents {} => Ok(()),
            Request::Bookmark {
                snapshot: s,
                bookmark,
            } => {
                snapshot(s)?;
                validate_bookmark(bookmark)?;
                if dataset_of(s) != bookmark.split('#').next().unwrap_or_default() {
                    return Err(invalid(
                        bookmark,
                        "a bookmark stays in the dataset of its snapshot",
                    ));
                }
                Ok(())
            }
            Request::BookmarkDestroy { bookmark } => validate_bookmark(bookmark),
            Request::Diff { snapshot: s, other } => {
                snapshot(s)?;
                if let Some(other) = other {
                    validate_target(other)?;
                    if dataset_of(other) != dataset_of(s) {
                        return Err(invalid(other, "compare with the same dataset"));
                    }
                }
                Ok(())
            }
            Request::Userspace { dataset: ds, .. }
            | Request::AllowList { dataset: ds }
            | Request::BookmarkList { dataset: ds } => validate_target(ds),
            Request::Allow {
                dataset: ds,
                who,
                permissions,
                local_only,
                descendants_only,
                ..
            } => {
                dataset(ds)?;
                validate_who(who)?;
                if permissions.is_empty() {
                    return Err(invalid(ds, "no permission given"));
                }
                for permission in permissions {
                    validate_permission(permission)?;
                }
                if *local_only && *descendants_only {
                    return Err(invalid(ds, "choose the dataset, its descendants, or both"));
                }
                Ok(())
            }
            Request::Send { send, to } => {
                send.validate()?;
                to.validate()
            }
            Request::Receive { receive, from } => {
                receive.validate()?;
                from.validate()
            }
            Request::SendEstimate { send } => send.validate(),
            Request::ReceiveAbort { dataset: ds } => dataset(ds),
            Request::TunableSet { name, value, .. } => {
                validate_tunable_name(name)?;
                validate_tunable_value(value)
            }
            Request::AutomationEdit { edit } => edit.validate(),
            Request::WebhookSet { url } => match url {
                Some(url) => crate::automation::validate_webhook(url.expose()),
                None => Ok(()),
            },
            Request::AutomationRun {} | Request::NotifyTest {} => Ok(()),
            Request::ExporterSet { listen } => match listen {
                Some(listen) => crate::metrics::validate_listen(listen),
                None => Ok(()),
            },
            Request::MonitoringInstall { .. } | Request::ContainerToolInstall { .. } => Ok(()),
        }
    }

    /// The steps that perform the request. Call [`Request::validate`]
    /// first.
    pub fn plan(&self) -> Vec<Step> {
        match self {
            Request::Ping {} => Vec::new(),
            Request::ImportList {} => vec![zpool(words(&["import"]))],
            Request::SnapshotCreate {
                dataset,
                name,
                recursive,
                properties,
            } => {
                let mut args = words(&["snapshot"]);
                flag(&mut args, *recursive, "-r");
                with_properties(&mut args, "-o", properties);
                args.push(format!("{dataset}@{name}"));
                vec![zfs(args)]
            }
            Request::SnapshotDestroy {
                snapshot,
                recursive,
                defer,
            } => {
                let mut args = words(&["destroy"]);
                flag(&mut args, *recursive, "-r");
                flag(&mut args, *defer, "-d");
                args.push(snapshot.clone());
                vec![zfs(args)]
            }
            Request::Rollback {
                snapshot,
                destroy_newer,
            } => {
                let mut args = words(&["rollback"]);
                flag(&mut args, *destroy_newer, "-r");
                args.push(snapshot.clone());
                vec![zfs(args)]
            }
            Request::Hold {
                snapshot,
                tag,
                recursive,
            }
            | Request::Release {
                snapshot,
                tag,
                recursive,
            } => {
                let verb = if matches!(self, Request::Hold { .. }) {
                    "hold"
                } else {
                    "release"
                };
                let mut args = words(&[verb]);
                flag(&mut args, *recursive, "-r");
                args.push(tag.clone());
                args.push(snapshot.clone());
                vec![zfs(args)]
            }
            Request::Clone {
                snapshot,
                target,
                properties,
            } => {
                let mut args = words(&["clone"]);
                with_properties(&mut args, "-o", properties);
                args.push(snapshot.clone());
                args.push(target.clone());
                vec![zfs(args)]
            }
            Request::DatasetCreate {
                name,
                volume_size,
                sparse,
                parents,
                properties,
                passphrase,
            } => {
                let mut args = words(&["create"]);
                flag(&mut args, *parents, "-p");
                if let Some(size) = volume_size {
                    flag(&mut args, *sparse, "-s");
                    args.push("-V".to_owned());
                    args.push(size.to_string());
                }
                let mut properties = properties.clone();
                if passphrase.is_some() {
                    properties
                        .entry("encryption".to_owned())
                        .or_insert_with(|| "on".to_owned());
                    properties.insert("keyformat".to_owned(), "passphrase".to_owned());
                    properties.insert("keylocation".to_owned(), "prompt".to_owned());
                }
                with_properties(&mut args, "-o", &properties);
                args.push(name.clone());
                vec![Step::Run {
                    command: Command {
                        tool: Tool::Zfs,
                        args,
                    },
                    input: passphrase.as_ref().map(|s| format!("{}\n", s.expose())),
                }]
            }
            Request::DatasetDestroy { dataset, recursive } => {
                let mut args = words(&["destroy"]);
                flag(&mut args, *recursive, "-r");
                args.push(dataset.clone());
                vec![zfs(args)]
            }
            Request::Rename { name, new_name } => {
                vec![zfs(vec!["rename".into(), name.clone(), new_name.clone()])]
            }
            Request::Promote { dataset } => vec![zfs(vec!["promote".into(), dataset.clone()])],
            Request::Set { target, properties } => {
                let mut args = words(&["set"]);
                args.extend(properties.iter().map(|(k, v)| format!("{k}={v}")));
                args.push(target.clone());
                vec![zfs(args)]
            }
            Request::Inherit {
                target,
                property,
                recursive,
            } => {
                let mut args = words(&["inherit"]);
                flag(&mut args, *recursive, "-r");
                args.push(property.clone());
                args.push(target.clone());
                vec![zfs(args)]
            }
            Request::Mount { dataset } => vec![zfs(vec!["mount".into(), dataset.clone()])],
            Request::Unmount { dataset, force } => {
                let mut args = words(&["unmount"]);
                flag(&mut args, *force, "-f");
                args.push(dataset.clone());
                vec![zfs(args)]
            }
            Request::LoadKey {
                dataset,
                passphrase,
                mount,
            } => {
                let mut args = words(&["load-key"]);
                if passphrase.is_some() {
                    args.extend(words(&["-L", "prompt"]));
                }
                args.push(dataset.clone());
                let mut steps = vec![Step::Run {
                    command: Command {
                        tool: Tool::Zfs,
                        args,
                    },
                    input: passphrase.as_ref().map(|s| format!("{}\n", s.expose())),
                }];
                if *mount {
                    steps.push(zfs(vec!["mount".into(), dataset.clone()]));
                }
                steps
            }
            Request::UnloadKey { dataset, unmount } => {
                let mut steps = Vec::new();
                if *unmount {
                    steps.push(zfs(vec!["unmount".into(), dataset.clone()]));
                }
                steps.push(zfs(vec!["unload-key".into(), dataset.clone()]));
                steps
            }
            Request::ChangeKey {
                dataset,
                passphrase,
            } => vec![Step::Run {
                command: Command {
                    tool: Tool::Zfs,
                    args: vec![
                        "change-key".into(),
                        "-o".into(),
                        "keyformat=passphrase".into(),
                        "-o".into(),
                        "keylocation=prompt".into(),
                        dataset.clone(),
                    ],
                },
                input: Some(format!("{}\n", passphrase.expose())),
            }],
            Request::PoolCreate {
                pool,
                vdevs,
                properties,
                fs_properties,
                mountpoint,
                force,
            } => {
                let mut args = words(&["create"]);
                flag(&mut args, *force, "-f");
                if let Some(mp) = mountpoint {
                    args.push("-m".into());
                    args.push(mp.clone());
                }
                with_properties(&mut args, "-o", properties);
                with_properties(&mut args, "-O", fs_properties);
                args.push(pool.clone());
                args.extend(vdevs.iter().cloned());
                vec![zpool(args)]
            }
            Request::PoolDestroy { pool, force } => {
                let mut args = words(&["destroy"]);
                flag(&mut args, *force, "-f");
                args.push(pool.clone());
                vec![zpool(args)]
            }
            Request::Import {
                pool,
                new_name,
                force,
            } => {
                let mut args = words(&["import"]);
                flag(&mut args, *force, "-f");
                args.push(pool.clone());
                args.extend(new_name.clone());
                vec![zpool(args)]
            }
            Request::Export { pool, force } => {
                let mut args = words(&["export"]);
                flag(&mut args, *force, "-f");
                args.push(pool.clone());
                vec![zpool(args)]
            }
            Request::Scrub { pool, action } => {
                let mut args = words(&["scrub"]);
                match action {
                    ScrubAction::Start => {}
                    ScrubAction::Pause => args.push("-p".into()),
                    ScrubAction::Stop => args.push("-s".into()),
                }
                args.push(pool.clone());
                vec![zpool(args)]
            }
            Request::Trim { pool, stop } => {
                let mut args = words(&["trim"]);
                flag(&mut args, *stop, "-s");
                args.push(pool.clone());
                vec![zpool(args)]
            }
            Request::Clear { pool, device } => {
                let mut args = vec!["clear".into(), pool.clone()];
                args.extend(device.clone());
                vec![zpool(args)]
            }
            Request::PoolSet {
                pool,
                property,
                value,
            } => vec![zpool(vec![
                "set".into(),
                format!("{property}={value}"),
                pool.clone(),
            ])],
            Request::Add { pool, vdevs, force } => {
                let mut args = words(&["add"]);
                flag(&mut args, *force, "-f");
                args.push(pool.clone());
                args.extend(vdevs.iter().cloned());
                vec![zpool(args)]
            }
            Request::Remove { pool, device } => {
                vec![zpool(vec!["remove".into(), pool.clone(), device.clone()])]
            }
            Request::Attach {
                pool,
                device,
                new_device,
            } => vec![zpool(vec![
                "attach".into(),
                pool.clone(),
                device.clone(),
                new_device.clone(),
            ])],
            Request::Detach { pool, device } => {
                vec![zpool(vec!["detach".into(), pool.clone(), device.clone()])]
            }
            Request::Replace {
                pool,
                device,
                new_device,
            } => {
                let mut args = vec!["replace".into(), pool.clone(), device.clone()];
                args.extend(new_device.clone());
                vec![zpool(args)]
            }
            Request::Online {
                pool,
                device,
                expand,
            } => {
                let mut args = words(&["online"]);
                flag(&mut args, *expand, "-e");
                args.push(pool.clone());
                args.push(device.clone());
                vec![zpool(args)]
            }
            Request::Offline {
                pool,
                device,
                temporary,
            } => {
                let mut args = words(&["offline"]);
                flag(&mut args, *temporary, "-t");
                args.push(pool.clone());
                args.push(device.clone());
                vec![zpool(args)]
            }
            Request::Checkpoint { pool, discard } => {
                let mut args = words(&["checkpoint"]);
                flag(&mut args, *discard, "-d");
                args.push(pool.clone());
                vec![zpool(args)]
            }
            Request::Initialize {
                pool,
                device,
                action,
            } => {
                let mut args = words(&["initialize"]);
                match action {
                    InitializeAction::Start => {}
                    InitializeAction::Suspend => args.push("-s".into()),
                    InitializeAction::Cancel => args.push("-c".into()),
                }
                args.push(pool.clone());
                args.extend(device.clone());
                vec![zpool(args)]
            }
            Request::PoolUpgrade { pool } => vec![zpool(vec!["upgrade".into(), pool.clone()])],
            Request::Reguid { pool } => vec![zpool(vec!["reguid".into(), pool.clone()])],
            Request::Split { pool, new_pool } => {
                vec![zpool(vec!["split".into(), pool.clone(), new_pool.clone()])]
            }
            Request::LabelClear { device, force } => {
                let mut args = words(&["labelclear"]);
                flag(&mut args, *force, "-f");
                args.push(device.clone());
                vec![zpool(args)]
            }
            Request::PoolHistory { pool } => {
                vec![zpool(vec!["history".into(), "-l".into(), pool.clone()])]
            }
            Request::PoolIostat { pool } => {
                vec![zpool(vec!["iostat".into(), "-v".into(), pool.clone()])]
            }
            Request::PoolEvents {} => vec![zpool(words(&["events"]))],
            Request::Bookmark { snapshot, bookmark } => {
                vec![zfs(vec![
                    "bookmark".into(),
                    snapshot.clone(),
                    bookmark.clone(),
                ])]
            }
            Request::BookmarkDestroy { bookmark } => {
                vec![zfs(vec!["destroy".into(), bookmark.clone()])]
            }
            Request::Diff { snapshot, other } => {
                let mut args = vec!["diff".into(), "-FH".into(), snapshot.clone()];
                args.extend(other.clone());
                vec![zfs(args)]
            }
            Request::Userspace { dataset, kind } => {
                let verb = match kind {
                    SpaceKind::User => "userspace",
                    SpaceKind::Group => "groupspace",
                    SpaceKind::Project => "projectspace",
                };
                vec![zfs(vec![verb.into(), dataset.clone()])]
            }
            Request::AllowList { dataset } => vec![zfs(vec!["allow".into(), dataset.clone()])],
            Request::BookmarkList { dataset } => vec![zfs(words(&[
                "list",
                "-t",
                "bookmark",
                "-d",
                "1",
                "-o",
                "name,creation",
                dataset,
            ]))],
            Request::Allow {
                dataset,
                who,
                permissions,
                local_only,
                descendants_only,
                remove,
            } => {
                let mut args = vec![if *remove { "unallow" } else { "allow" }.to_owned()];
                flag(&mut args, *local_only, "-l");
                flag(&mut args, *descendants_only, "-d");
                match who.split_once(':') {
                    Some(("user", name)) => args.extend(["-u".to_owned(), name.to_owned()]),
                    Some(("group", name)) => args.extend(["-g".to_owned(), name.to_owned()]),
                    _ => args.push("-e".into()),
                }
                args.push(permissions.join(","));
                args.push(dataset.clone());
                vec![zfs(args)]
            }
            Request::Send { send, to } => vec![Step::Transfer {
                source: Source::Zfs(send.command(false)),
                sink: to.sink(),
                estimate: Some(send.command(true)),
            }],
            Request::Receive { receive, from } => vec![Step::Transfer {
                source: from.source(),
                sink: Sink::Zfs(receive.command()),
                estimate: None,
            }],
            Request::SendEstimate { send } => vec![zfs_step(send.command(true))],
            Request::ReceiveAbort { dataset } => {
                vec![zfs(vec!["receive".into(), "-A".into(), dataset.clone()])]
            }
            Request::TunableSet {
                name,
                value,
                persist,
            } => {
                let mut steps = vec![Step::WriteTunable {
                    name: name.clone(),
                    value: value.clone(),
                }];
                if *persist {
                    steps.push(Step::PersistTunable {
                        name: name.clone(),
                        value: value.clone(),
                    });
                }
                steps
            }
            Request::AutomationEdit { edit } => vec![Step::EditAutomation(edit.clone())],
            Request::WebhookSet { url } => vec![Step::WriteWebhook(
                url.as_ref().map(|u| u.expose().to_owned()),
            )],
            Request::AutomationRun {} => vec![Step::StartAgent],
            Request::MonitoringInstall { add_repository } => vec![Step::InstallMonitoring {
                add_repository: *add_repository,
            }],
            Request::ContainerToolInstall { add_repository } => {
                vec![Step::InstallContainerTool {
                    add_repository: *add_repository,
                }]
            }
            Request::NotifyTest {} => vec![Step::TestNotify],
            Request::ExporterSet { listen } => vec![Step::ConfigureExporter(listen.clone())],
        }
    }

    /// The `zfs allow` permissions needed to run the request as an
    /// ordinary user, as (dataset, permission) pairs; `None` when the
    /// operation cannot be delegated (pool changes, mounting on Linux,
    /// module parameters...).
    pub fn delegation(&self) -> Option<Vec<(String, String)>> {
        let need = |pairs: &[(&str, &str)]| {
            Some(
                pairs
                    .iter()
                    .map(|(d, p)| ((*d).to_owned(), (*p).to_owned()))
                    .collect(),
            )
        };
        let property_permission = |name: &str| {
            if name.contains(':') {
                "userprop".to_owned()
            } else {
                name.to_owned()
            }
        };
        match self {
            Request::SnapshotCreate { dataset, .. } => need(&[(dataset, "snapshot")]),
            Request::SnapshotDestroy { snapshot, .. } => {
                let ds = dataset_of(snapshot);
                need(&[(ds, "destroy"), (ds, "mount")])
            }
            Request::Rollback { snapshot, .. } => {
                let ds = dataset_of(snapshot);
                need(&[(ds, "rollback"), (ds, "mount")])
            }
            Request::Hold { snapshot, .. } => need(&[(dataset_of(snapshot), "hold")]),
            Request::Release { snapshot, .. } => need(&[(dataset_of(snapshot), "release")]),
            Request::Clone {
                snapshot, target, ..
            } => need(&[
                (dataset_of(snapshot), "clone"),
                (parent_of(target), "create"),
                (parent_of(target), "mount"),
            ]),
            Request::DatasetCreate {
                name,
                passphrase,
                properties,
                ..
            } => {
                let parent = parent_of(name);
                let mut list = vec![
                    (parent.to_owned(), "create".to_owned()),
                    (parent.to_owned(), "mount".to_owned()),
                ];
                // Each property given at creation needs its own permission.
                for property in properties.keys() {
                    let permission = match property.as_str() {
                        "keyformat" | "keylocation" | "pbkdf2iters" => "encryption".to_owned(),
                        other => property_permission(other),
                    };
                    list.push((parent.to_owned(), permission));
                }
                if passphrase.is_some() {
                    list.push((parent.to_owned(), "encryption".to_owned()));
                }
                list.sort();
                list.dedup();
                Some(list)
            }
            Request::DatasetDestroy { dataset, .. } => {
                need(&[(dataset, "destroy"), (dataset, "mount")])
            }
            Request::Rename { name, new_name } => {
                if name.contains('@') {
                    need(&[(dataset_of(name), "rename")])
                } else {
                    need(&[
                        (name, "rename"),
                        (name, "mount"),
                        (parent_of(new_name), "create"),
                        (parent_of(new_name), "mount"),
                    ])
                }
            }
            Request::Promote { dataset } => need(&[(dataset, "promote"), (dataset, "mount")]),
            Request::Set { target, properties } => Some(
                properties
                    .keys()
                    .map(|p| (dataset_of(target).to_owned(), property_permission(p)))
                    .collect(),
            ),
            Request::Inherit {
                target, property, ..
            } => Some(vec![(
                dataset_of(target).to_owned(),
                property_permission(property),
            )]),
            Request::LoadKey { dataset, mount, .. } if !mount => need(&[(dataset, "load-key")]),
            Request::UnloadKey { dataset, unmount } if !unmount => need(&[(dataset, "load-key")]),
            Request::ChangeKey { dataset, .. } => need(&[(dataset, "change-key")]),
            Request::Bookmark { snapshot, .. } => need(&[(dataset_of(snapshot), "bookmark")]),
            Request::BookmarkDestroy { bookmark } => {
                need(&[(bookmark.split('#').next().unwrap_or_default(), "destroy")])
            }
            Request::Diff { snapshot, .. } => need(&[(dataset_of(snapshot), "diff")]),
            Request::Userspace { dataset, kind } => need(&[(
                dataset_of(dataset),
                match kind {
                    SpaceKind::User => "userused",
                    SpaceKind::Group => "groupused",
                    SpaceKind::Project => "projectused",
                },
            )]),
            // Through delegation, the data always passes through the
            // application (standard input and output): `zfs` alone cannot
            // write a file or start `ssh`.
            Request::Send {
                send,
                to: SendTo::Stream {},
            }
            | Request::SendEstimate { send } => {
                if send.resume_token.is_some() {
                    // The dataset is only known from the token: zfs checks.
                    Some(Vec::new())
                } else {
                    need(&[(send.dataset(), "send")])
                }
            }
            Request::Receive {
                receive,
                from: ReceiveFrom::Stream {},
            } => {
                let ds = receive.delegation_dataset();
                let mut list = vec![
                    (ds.to_owned(), "receive".to_owned()),
                    (ds.to_owned(), "create".to_owned()),
                    (ds.to_owned(), "mount".to_owned()),
                ];
                if receive.force {
                    list.push((ds.to_owned(), "rollback".to_owned()));
                    list.push((ds.to_owned(), "destroy".to_owned()));
                }
                Some(list)
            }
            Request::ReceiveAbort { dataset } => need(&[(dataset, "receive")]),
            // Anyone may read the delegations and list the bookmarks.
            Request::AllowList { .. } | Request::BookmarkList { .. } => Some(Vec::new()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(request: &Request) -> Vec<Vec<String>> {
        request
            .plan()
            .into_iter()
            .map(|step| match step {
                Step::Run { command, .. } => {
                    let mut line = vec![command.tool.program().to_owned()];
                    line.extend(command.args);
                    line
                }
                Step::WriteTunable { name, value } => vec![name, value],
                other => vec![format!("{other:?}")],
            })
            .collect()
    }

    #[test]
    fn classes_and_plans_automation_changes() {
        use crate::automation::{Keep, SnapshotPolicy};
        let policy = SnapshotPolicy {
            dataset: "tank/home".into(),
            recursive: false,
            interval: 60,
            keep: Keep::default(),
            enabled: true,
        };
        let set = Request::AutomationEdit {
            edit: Edit::SetSnapshot(policy),
        };
        assert_eq!(set.class(), OperationClass::Standard);
        assert_eq!(set.operation(), "automation-snapshot-set");
        assert!(set.validate().is_ok());
        assert!(matches!(set.plan()[0], Step::EditAutomation(_)));
        assert!(set.delegation().is_none());
        let remove = Request::AutomationEdit {
            edit: Edit::RemoveSnapshot("tank/home".into()),
        };
        assert_eq!(remove.class(), OperationClass::Sensitive);
        let webhook = Request::WebhookSet {
            url: Some(Secret::new("https://hooks.example.org/T0/secret")),
        };
        assert!(webhook.validate().is_ok());
        assert!(webhook.targets().is_empty());
        assert!(!format!("{webhook:?}").contains("secret"));
        // Over the wire, the edit is a tagged value.
        let json = serde_json::to_string(&remove).unwrap();
        assert_eq!(
            json,
            r#"{"op":"automation-edit","edit":{"remove-snapshot":"tank/home"}}"#
        );
    }

    #[test]
    fn classes_exporter_requests() {
        let local = Request::ExporterSet {
            listen: Some("127.0.0.1:9811".into()),
        };
        assert_eq!(local.class(), OperationClass::Standard);
        assert_eq!(local.operation(), "exporter-enable");
        assert!(local.validate().is_ok());
        assert_eq!(
            local.plan(),
            vec![Step::ConfigureExporter(Some("127.0.0.1:9811".into()))]
        );
        assert!(local.delegation().is_none());
        let network = Request::ExporterSet {
            listen: Some("0.0.0.0:9811".into()),
        };
        assert_eq!(network.class(), OperationClass::Sensitive);
        let off = Request::ExporterSet { listen: None };
        assert_eq!(off.class(), OperationClass::Sensitive);
        assert_eq!(off.operation(), "exporter-disable");
        assert_eq!(
            serde_json::to_string(&off).unwrap(),
            r#"{"op":"exporter-set"}"#
        );
        let bad = Request::ExporterSet {
            listen: Some("nas.example.org:9811".into()),
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn builds_snapshot_commands() {
        let request = Request::SnapshotCreate {
            dataset: "tank/home".into(),
            name: "before-upgrade".into(),
            recursive: true,
            properties: Properties::new(),
        };
        request.validate().unwrap();
        assert_eq!(
            args(&request),
            [["zfs", "snapshot", "-r", "tank/home@before-upgrade"]]
        );
        let request = Request::Hold {
            snapshot: "tank@a".into(),
            tag: "legal".into(),
            recursive: false,
        };
        assert_eq!(args(&request), [["zfs", "hold", "legal", "tank@a"]]);
    }

    #[test]
    fn rejects_options_disguised_as_values() {
        let hold = Request::Hold {
            snapshot: "tank@a".into(),
            tag: "-r".into(),
            recursive: false,
        };
        assert!(hold.validate().is_err());
        let add = Request::Add {
            pool: "tank".into(),
            vdevs: vec!["mirror".into(), "-f".into()],
            force: false,
        };
        assert!(add.validate().is_err());
        let only_keywords = Request::Add {
            pool: "tank".into(),
            vdevs: vec!["log".into()],
            force: false,
        };
        assert!(only_keywords.validate().is_err());
        let set = Request::Set {
            target: "tank/a".into(),
            properties: [("mountpoint".to_owned(), "/srv\nx".to_owned())].into(),
        };
        assert!(set.validate().is_err());
        let tunable = Request::TunableSet {
            name: "../../etc/passwd".into(),
            value: "1".into(),
            persist: false,
        };
        assert!(tunable.validate().is_err());
        let device = Request::Online {
            pool: "tank".into(),
            device: "/dev/../etc/shadow".into(),
            expand: false,
        };
        assert!(device.validate().is_err());
    }

    #[test]
    fn plans_the_other_pool_and_dataset_commands() {
        let cases: Vec<(Request, &str, OperationClass)> = vec![
            (
                Request::Checkpoint {
                    pool: "tank".into(),
                    discard: false,
                },
                "zpool checkpoint tank",
                OperationClass::Standard,
            ),
            (
                Request::Checkpoint {
                    pool: "tank".into(),
                    discard: true,
                },
                "zpool checkpoint -d tank",
                OperationClass::Sensitive,
            ),
            (
                Request::Initialize {
                    pool: "tank".into(),
                    device: Some("sda".into()),
                    action: InitializeAction::Suspend,
                },
                "zpool initialize -s tank sda",
                OperationClass::Standard,
            ),
            (
                Request::PoolUpgrade {
                    pool: "tank".into(),
                },
                "zpool upgrade tank",
                OperationClass::Sensitive,
            ),
            (
                Request::Reguid {
                    pool: "tank".into(),
                },
                "zpool reguid tank",
                OperationClass::Sensitive,
            ),
            (
                Request::Split {
                    pool: "tank".into(),
                    new_pool: "tank2".into(),
                },
                "zpool split tank tank2",
                OperationClass::Sensitive,
            ),
            (
                Request::LabelClear {
                    device: "/dev/sdz".into(),
                    force: true,
                },
                "zpool labelclear -f /dev/sdz",
                OperationClass::Sensitive,
            ),
            (
                Request::PoolHistory {
                    pool: "tank".into(),
                },
                "zpool history -l tank",
                OperationClass::Read,
            ),
            (
                Request::PoolIostat {
                    pool: "tank".into(),
                },
                "zpool iostat -v tank",
                OperationClass::Read,
            ),
            (Request::PoolEvents {}, "zpool events", OperationClass::Read),
            (
                Request::Bookmark {
                    snapshot: "tank/a@s1".into(),
                    bookmark: "tank/a#s1".into(),
                },
                "zfs bookmark tank/a@s1 tank/a#s1",
                OperationClass::Standard,
            ),
            (
                Request::BookmarkDestroy {
                    bookmark: "tank/a#s1".into(),
                },
                "zfs destroy tank/a#s1",
                OperationClass::Sensitive,
            ),
            (
                Request::Diff {
                    snapshot: "tank/a@s1".into(),
                    other: Some("tank/a@s2".into()),
                },
                "zfs diff -FH tank/a@s1 tank/a@s2",
                OperationClass::Sensitive,
            ),
            (
                Request::Userspace {
                    dataset: "tank/a".into(),
                    kind: SpaceKind::Group,
                },
                "zfs groupspace tank/a",
                OperationClass::Read,
            ),
            (
                Request::AllowList {
                    dataset: "tank/a".into(),
                },
                "zfs allow tank/a",
                OperationClass::Read,
            ),
            (
                Request::Allow {
                    dataset: "tank/a".into(),
                    who: "user:alice".into(),
                    permissions: vec!["snapshot".into(), "mount".into()],
                    local_only: false,
                    descendants_only: true,
                    remove: false,
                },
                "zfs allow -d -u alice snapshot,mount tank/a",
                OperationClass::Sensitive,
            ),
            (
                Request::Allow {
                    dataset: "tank/a".into(),
                    who: "everyone".into(),
                    permissions: vec!["@set".into()],
                    local_only: false,
                    descendants_only: false,
                    remove: true,
                },
                "zfs unallow -e @set tank/a",
                OperationClass::Sensitive,
            ),
        ];
        for (request, line, class) in cases {
            assert!(request.validate().is_ok(), "{line}");
            assert_eq!(
                args(&request),
                vec![line.split(' ').map(str::to_owned).collect::<Vec<_>>()]
            );
            assert_eq!(request.class(), class, "{line}");
        }
        let persist = Request::TunableSet {
            name: "zfs_arc_max".into(),
            value: "1073741824".into(),
            persist: true,
        };
        assert!(matches!(persist.plan()[1], Step::PersistTunable { .. }));
        let bad = [
            Request::Bookmark {
                snapshot: "tank/a@s1".into(),
                bookmark: "tank/b#s1".into(),
            },
            Request::Diff {
                snapshot: "tank/a@s1".into(),
                other: Some("tank/b@s2".into()),
            },
            Request::Allow {
                dataset: "tank/a".into(),
                who: "user:-rf".into(),
                permissions: vec!["mount".into()],
                local_only: false,
                descendants_only: false,
                remove: false,
            },
            Request::Allow {
                dataset: "tank/a".into(),
                who: "root".into(),
                permissions: vec!["mount".into()],
                local_only: false,
                descendants_only: false,
                remove: false,
            },
            Request::Allow {
                dataset: "tank/a".into(),
                who: "everyone".into(),
                permissions: vec!["mount;rm".into()],
                local_only: false,
                descendants_only: false,
                remove: false,
            },
            Request::LabelClear {
                device: "-f".into(),
                force: false,
            },
        ];
        for request in bad {
            assert!(request.validate().is_err(), "{request:?}");
        }
    }

    #[test]
    fn creates_encrypted_volume_with_passphrase_on_stdin() {
        let request = Request::DatasetCreate {
            name: "tank/vm".into(),
            volume_size: Some(10 << 30),
            sparse: true,
            parents: false,
            properties: [("volblocksize".to_owned(), "16k".to_owned())].into(),
            passphrase: Some(Secret::new("correct horse")),
        };
        request.validate().unwrap();
        let steps = request.plan();
        let Step::Run { command, input } = &steps[0] else {
            panic!()
        };
        assert_eq!(input.as_deref(), Some("correct horse\n"));
        assert!(command.args.contains(&"keylocation=prompt".to_owned()));
        assert!(command.args.contains(&"-s".to_owned()));
        assert_eq!(command.args.last().unwrap(), "tank/vm");
        // The passphrase never appears in logs.
        assert!(!format!("{request:?}").contains("horse"));
        assert!(!request.targets().join(" ").contains("horse"));
    }

    #[test]
    fn builds_pool_commands() {
        let request = Request::PoolCreate {
            pool: "tank".into(),
            vdevs: parse_vdevs("mirror sda sdb  log nvme0n1"),
            properties: [("ashift".to_owned(), "12".to_owned())].into(),
            fs_properties: [("compression".to_owned(), "zstd".to_owned())].into(),
            mountpoint: None,
            force: false,
        };
        request.validate().unwrap();
        assert_eq!(
            args(&request),
            [[
                "zpool",
                "create",
                "-o",
                "ashift=12",
                "-O",
                "compression=zstd",
                "tank",
                "mirror",
                "sda",
                "sdb",
                "log",
                "nvme0n1"
            ]]
        );
        let scrub = Request::Scrub {
            pool: "tank".into(),
            action: ScrubAction::Pause,
        };
        assert_eq!(args(&scrub), [["zpool", "scrub", "-p", "tank"]]);
        assert_eq!(scrub.class(), OperationClass::Standard);
        assert_eq!(request.class(), OperationClass::Sensitive);
    }

    #[test]
    fn renames_stay_in_place() {
        let ok = Request::Rename {
            name: "tank@a".into(),
            new_name: "tank@b".into(),
        };
        assert!(ok.validate().is_ok());
        let moved = Request::Rename {
            name: "tank@a".into(),
            new_name: "tank/x@a".into(),
        };
        assert!(moved.validate().is_err());
        let other_pool = Request::Rename {
            name: "tank/a".into(),
            new_name: "backup/a".into(),
        };
        assert!(other_pool.validate().is_err());
    }

    #[test]
    fn delegation_needs() {
        let destroy = Request::SnapshotDestroy {
            snapshot: "tank/home@a".into(),
            recursive: false,
            defer: false,
        };
        assert_eq!(
            destroy.delegation().unwrap(),
            [
                ("tank/home".to_owned(), "destroy".to_owned()),
                ("tank/home".to_owned(), "mount".to_owned())
            ]
        );
        let set = Request::Set {
            target: "tank/home".into(),
            properties: [("com.example:backup".to_owned(), "yes".to_owned())].into(),
        };
        assert_eq!(set.delegation().unwrap()[0].1, "userprop");
        let mount = Request::Mount {
            dataset: "tank/home".into(),
        };
        assert!(mount.delegation().is_none());
        let export = Request::Export {
            pool: "tank".into(),
            force: false,
        };
        assert!(export.delegation().is_none());
    }

    #[test]
    fn wire_format() {
        let json = serde_json::to_string(&Request::LoadKey {
            dataset: "tank/secret".into(),
            passphrase: Some(Secret::new("x")),
            mount: true,
        })
        .unwrap();
        assert_eq!(
            json,
            r#"{"op":"load-key","dataset":"tank/secret","passphrase":"x","mount":true}"#
        );
        let parsed: Request =
            serde_json::from_str(r#"{"op":"scrub","pool":"tank","action":"start"}"#).unwrap();
        assert_eq!(
            parsed,
            Request::Scrub {
                pool: "tank".into(),
                action: ScrubAction::Start
            }
        );
    }
}
