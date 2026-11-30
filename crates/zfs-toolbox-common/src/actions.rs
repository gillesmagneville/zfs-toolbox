// SPDX-License-Identifier: GPL-3.0-only
//! The actions offered on each object, shared by every interface.
//!
//! The GTK application and the terminal interface both ask this module
//! which actions exist for a pool, a device, a dataset, a snapshot, a
//! property or a module parameter, with their fields, and whether the
//! server allows them (with a translated reason when it does not). They
//! render the same list, so every action is available in both.
//!
//! Rust strings are extracted for translation with xgettext's C parser:
//! keep each translatable string on one line, as a plain literal.

use std::collections::BTreeMap;

use gettextrs::gettext;
use zfs_core::access::{Capabilities, Unavailable};
use zfs_core::dataset::{Dataset, DatasetKind, KeyStatus};
use zfs_core::ops::{self, OperationClass, Properties, Request, ScrubAction, Secret};
use zfs_core::properties::{Property, Source};
use zfs_core::status::ScanKind;
use zfs_core::tunables::Tunable;
use zfs_core::units::parse_size;

use crate::i18n::gettext_f;
use crate::labels;

/// What an action applies to.
#[derive(Debug, Clone)]
pub enum Subject {
    /// The server itself: create or import a pool.
    Server,
    Pool {
        name: String,
        /// State of the last scrub or resilver.
        scan: Option<ScanKind>,
    },
    Device {
        pool: String,
        device: String,
        /// Top-level device of a pool (`mirror-0`, or a single disk).
        top_level: bool,
        /// Member of a mirror (can be detached).
        in_mirror: bool,
    },
    Dataset(Box<Dataset>),
    Snapshot {
        name: String,
        /// Tags of its holds.
        holds: Vec<String>,
    },
    Property {
        /// Pool, dataset or snapshot name.
        target: String,
        is_pool: bool,
        property: Property,
    },
    Tunable(Tunable),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionId {
    PoolCreate,
    ImportList,
    Import,
    ScrubStart,
    ScrubPause,
    ScrubStop,
    TrimStart,
    TrimStop,
    Clear,
    PoolSet,
    Add,
    Export,
    PoolDestroy,
    DeviceOnline,
    DeviceOffline,
    DeviceClear,
    DeviceReplace,
    DeviceAttach,
    DeviceDetach,
    DeviceRemove,
    DatasetCreate,
    SnapshotCreate,
    DatasetRename,
    DatasetDestroy,
    Mount,
    Unmount,
    LoadKey,
    UnloadKey,
    ChangeKey,
    Promote,
    Set,
    Inherit,
    Rollback,
    SnapshotDestroy,
    Hold,
    Release,
    Clone,
    SnapshotRename,
    PropertyEdit,
    PropertyInherit,
    TunableEdit,
}

/// How a field is entered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// Hidden input; `confirm` asks for it twice.
    Secret {
        confirm: bool,
    },
    /// `true` or `false`.
    Toggle,
    /// One of (value, label).
    Choice(Vec<(String, String)>),
}

#[derive(Debug, Clone)]
pub struct Field {
    pub key: &'static str,
    pub label: String,
    pub kind: FieldKind,
    pub default: String,
    /// Shown under the field.
    pub help: Option<String>,
    /// Only relevant when another field has this value (`("kind",
    /// "volume")`); hidden or disabled otherwise.
    pub visible_when: Option<(&'static str, &'static str)>,
}

impl Field {
    /// Whether the field applies, given the current values.
    pub fn applies(&self, values: &Values) -> bool {
        self.visible_when
            .is_none_or(|(key, expected)| values.get(key).map(String::as_str) == Some(expected))
    }
}

/// Values typed by the user, by field key.
pub type Values = BTreeMap<&'static str, String>;

/// One action, ready to be shown.
#[derive(Debug, Clone)]
pub struct Action {
    pub id: ActionId,
    pub subject: Subject,
    pub label: String,
    /// What the action does, shown in the confirmation.
    pub description: String,
    pub fields: Vec<Field>,
    pub class: OperationClass,
    /// For destructive actions: the name the user types to confirm.
    pub confirm_name: Option<String>,
    /// `Err` holds the translated reason why it is not possible.
    pub availability: Result<(), String>,
}

impl Action {
    pub fn is_available(&self) -> bool {
        self.availability.is_ok()
    }

    /// The default value of every field.
    pub fn defaults(&self) -> Values {
        self.fields
            .iter()
            .map(|f| (f.key, f.default.clone()))
            .collect()
    }

    /// Builds the request from the typed values, or a translated error.
    pub fn request(&self, values: &Values) -> Result<Request, String> {
        for field in &self.fields {
            if let FieldKind::Secret { confirm: true } = field.kind {
                let again = format!("{}#again", field.key);
                let first = values.get(field.key).map(String::as_str).unwrap_or("");
                let second = values
                    .iter()
                    .find(|(k, _)| **k == again)
                    .map(|(_, v)| v.as_str())
                    .unwrap_or("");
                if first != second {
                    return Err(gettext("The two passphrases are different."));
                }
            }
        }
        let request = build(self.id, &self.subject, values)?;
        request
            .validate()
            .map_err(|e| gettext_f("Invalid value: {}", &[&e.to_string()]))?;
        Ok(request)
    }

    /// Whether the site wants a ticket number for this action.
    pub fn ticket_required(&self, caps: &Capabilities) -> bool {
        caps.ticket_required(self.class)
    }
}

/// Key of the second entry of a confirmed secret field.
pub fn confirm_key(key: &'static str) -> &'static str {
    match key {
        "passphrase" => "passphrase#again",
        _ => "secret#again",
    }
}

// ----- Field helpers -----------------------------------------------------

fn text(key: &'static str, label: String, default: impl Into<String>) -> Field {
    Field {
        key,
        label,
        kind: FieldKind::Text,
        default: default.into(),
        help: None,
        visible_when: None,
    }
}

fn toggle(key: &'static str, label: String, default: bool) -> Field {
    Field {
        key,
        label,
        kind: FieldKind::Toggle,
        default: default.to_string(),
        help: None,
        visible_when: None,
    }
}

fn secret(key: &'static str, label: String, confirm: bool) -> Field {
    Field {
        key,
        label,
        kind: FieldKind::Secret { confirm },
        default: String::new(),
        help: None,
        visible_when: None,
    }
}

fn choice(key: &'static str, label: String, options: Vec<(&str, String)>, default: &str) -> Field {
    Field {
        key,
        label,
        kind: FieldKind::Choice(
            options
                .into_iter()
                .map(|(v, l)| (v.to_owned(), l))
                .collect(),
        ),
        default: default.to_owned(),
        help: None,
        visible_when: None,
    }
}

fn with_help(mut field: Field, help: String) -> Field {
    field.help = Some(help);
    field
}

fn when(mut field: Field, key: &'static str, expected: &'static str) -> Field {
    field.visible_when = Some((key, expected));
    field
}

fn value<'a>(values: &'a Values, key: &str) -> &'a str {
    values.get(key).map(|v| v.trim()).unwrap_or("")
}

fn flag(values: &Values, key: &str) -> bool {
    value(values, key) == "true"
}

fn optional(values: &Values, key: &str) -> Option<String> {
    Some(value(values, key).to_owned()).filter(|v| !v.is_empty())
}

fn required(values: &Values, key: &str, label: &str) -> Result<String, String> {
    optional(values, key).ok_or_else(|| gettext_f("“{}” is required.", &[label]))
}

/// `name=value` pairs separated by spaces.
fn parse_assignments(text: &str) -> Result<Properties, String> {
    let mut properties = Properties::new();
    for word in text.split_whitespace() {
        let (name, value) = word
            .split_once('=')
            .ok_or_else(|| gettext_f("“{}” is not of the form name=value.", &[word]))?;
        properties.insert(name.to_owned(), value.to_owned());
    }
    Ok(properties)
}

/// Default name of a manual snapshot: `manual-2026-11-29-1930`.
pub fn default_snapshot_name(epoch: i64) -> String {
    let stamp = zfs_core::helper::rfc3339(epoch);
    // 2026-11-29T19:30:00Z → 2026-11-29-1930
    format!(
        "manual-{}-{}{}",
        &stamp[..10],
        &stamp[11..13],
        &stamp[14..16]
    )
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn compression_choices() -> Vec<(&'static str, String)> {
    vec![
        ("", gettext("Inherited")),
        ("lz4", "lz4".into()),
        ("zstd", "zstd".into()),
        ("gzip", "gzip".into()),
        ("off", gettext("Off")),
    ]
}

// ----- Building requests -------------------------------------------------

fn build(id: ActionId, subject: &Subject, values: &Values) -> Result<Request, String> {
    use ActionId::*;
    let pool_name = || match subject {
        Subject::Pool { name, .. } => name.clone(),
        Subject::Device { pool, .. } => pool.clone(),
        _ => String::new(),
    };
    let device = || match subject {
        Subject::Device { device, .. } => device.clone(),
        _ => String::new(),
    };
    let dataset = || match subject {
        Subject::Dataset(d) => d.name.clone(),
        _ => String::new(),
    };
    let snapshot = || match subject {
        Subject::Snapshot { name, .. } => name.clone(),
        _ => String::new(),
    };
    Ok(match id {
        PoolCreate => {
            let mut properties = parse_assignments(value(values, "pool_properties"))?;
            if let Some(ashift) = optional(values, "ashift") {
                properties.insert("ashift".into(), ashift);
            }
            let mut fs_properties = parse_assignments(value(values, "fs_properties"))?;
            if let Some(compression) = optional(values, "compression") {
                fs_properties.insert("compression".into(), compression);
            }
            Request::PoolCreate {
                pool: required(values, "name", &gettext("Name"))?,
                vdevs: ops::parse_vdevs(value(values, "layout")),
                properties,
                fs_properties,
                mountpoint: optional(values, "mountpoint"),
                force: flag(values, "force"),
            }
        }
        ImportList => Request::ImportList {},
        Import => Request::Import {
            pool: required(values, "pool", &gettext("Pool name or identifier"))?,
            new_name: optional(values, "new_name"),
            force: flag(values, "force"),
        },
        ScrubStart | ScrubPause | ScrubStop => Request::Scrub {
            pool: pool_name(),
            action: match id {
                ScrubStart => ScrubAction::Start,
                ScrubPause => ScrubAction::Pause,
                _ => ScrubAction::Stop,
            },
        },
        TrimStart | TrimStop => Request::Trim {
            pool: pool_name(),
            stop: id == TrimStop,
        },
        Clear => Request::Clear {
            pool: pool_name(),
            device: None,
        },
        PoolSet => Request::PoolSet {
            pool: pool_name(),
            property: required(values, "property", &gettext("Property"))?,
            value: value(values, "value").to_owned(),
        },
        Add => Request::Add {
            pool: pool_name(),
            vdevs: ops::parse_vdevs(value(values, "layout")),
            force: flag(values, "force"),
        },
        Export => Request::Export {
            pool: pool_name(),
            force: flag(values, "force"),
        },
        PoolDestroy => Request::PoolDestroy {
            pool: pool_name(),
            force: flag(values, "force"),
        },
        DeviceOnline => Request::Online {
            pool: pool_name(),
            device: device(),
            expand: flag(values, "expand"),
        },
        DeviceOffline => Request::Offline {
            pool: pool_name(),
            device: device(),
            temporary: flag(values, "temporary"),
        },
        DeviceClear => Request::Clear {
            pool: pool_name(),
            device: Some(device()),
        },
        DeviceReplace => Request::Replace {
            pool: pool_name(),
            device: device(),
            new_device: optional(values, "new_device"),
        },
        DeviceAttach => Request::Attach {
            pool: pool_name(),
            device: device(),
            new_device: required(values, "new_device", &gettext("New device"))?,
        },
        DeviceDetach => Request::Detach {
            pool: pool_name(),
            device: device(),
        },
        DeviceRemove => Request::Remove {
            pool: pool_name(),
            device: device(),
        },
        DatasetCreate => {
            let child = required(values, "name", &gettext("Name"))?;
            let mut properties = parse_assignments(value(values, "properties"))?;
            if let Some(compression) = optional(values, "compression") {
                properties.insert("compression".into(), compression);
            }
            let volume = value(values, "kind") == "volume";
            let volume_size = if volume {
                let text = required(values, "size", &gettext("Size"))?;
                Some(parse_size(&text).ok_or_else(|| gettext_f("“{}” is not a size.", &[&text]))?)
            } else {
                if let Some(mountpoint) = optional(values, "mountpoint") {
                    properties.insert("mountpoint".into(), mountpoint);
                }
                None
            };
            let passphrase =
                flag(values, "encrypt").then(|| Secret::new(value(values, "passphrase")));
            Request::DatasetCreate {
                name: format!("{}/{child}", dataset()),
                volume_size,
                sparse: volume && flag(values, "sparse"),
                parents: child.contains('/'),
                properties,
                passphrase,
            }
        }
        SnapshotCreate => Request::SnapshotCreate {
            dataset: dataset(),
            name: required(values, "name", &gettext("Name"))?,
            recursive: flag(values, "recursive"),
            properties: Properties::new(),
        },
        DatasetRename => Request::Rename {
            name: dataset(),
            new_name: required(values, "new_name", &gettext("New name"))?,
        },
        DatasetDestroy => Request::DatasetDestroy {
            dataset: dataset(),
            recursive: flag(values, "recursive"),
        },
        Mount => Request::Mount { dataset: dataset() },
        Unmount => Request::Unmount {
            dataset: dataset(),
            force: flag(values, "force"),
        },
        LoadKey => Request::LoadKey {
            dataset: dataset(),
            passphrase: values
                .contains_key("passphrase")
                .then(|| Secret::new(values.get("passphrase").cloned().unwrap_or_default())),
            mount: flag(values, "mount"),
        },
        UnloadKey => Request::UnloadKey {
            dataset: dataset(),
            unmount: flag(values, "unmount"),
        },
        ChangeKey => Request::ChangeKey {
            dataset: dataset(),
            passphrase: Secret::new(values.get("passphrase").cloned().unwrap_or_default()),
        },
        Promote => Request::Promote { dataset: dataset() },
        Set => {
            let name = required(values, "property", &gettext("Property"))?;
            Request::Set {
                target: dataset(),
                properties: [(name, value(values, "value").to_owned())].into(),
            }
        }
        Inherit => Request::Inherit {
            target: dataset(),
            property: required(values, "property", &gettext("Property"))?,
            recursive: flag(values, "recursive"),
        },
        Rollback => Request::Rollback {
            snapshot: snapshot(),
            destroy_newer: flag(values, "destroy_newer"),
        },
        SnapshotDestroy => Request::SnapshotDestroy {
            snapshot: snapshot(),
            recursive: flag(values, "recursive"),
            defer: flag(values, "defer"),
        },
        Hold => Request::Hold {
            snapshot: snapshot(),
            tag: required(values, "tag", &gettext("Tag"))?,
            recursive: flag(values, "recursive"),
        },
        Release => Request::Release {
            snapshot: snapshot(),
            tag: required(values, "tag", &gettext("Tag"))?,
            recursive: flag(values, "recursive"),
        },
        Clone => Request::Clone {
            snapshot: snapshot(),
            target: required(values, "target", &gettext("New dataset"))?,
            properties: Properties::new(),
        },
        SnapshotRename => {
            let snap = snapshot();
            let dataset = snap.split('@').next().unwrap_or_default().to_owned();
            Request::Rename {
                name: snap,
                new_name: format!(
                    "{dataset}@{}",
                    required(values, "new_name", &gettext("New name"))?
                ),
            }
        }
        PropertyEdit | PropertyInherit => {
            let Subject::Property {
                target,
                is_pool,
                property,
            } = subject
            else {
                return Err(String::new());
            };
            match (id, is_pool) {
                (PropertyEdit, true) => Request::PoolSet {
                    pool: target.clone(),
                    property: property.name.clone(),
                    value: value(values, "value").to_owned(),
                },
                (PropertyEdit, false) => Request::Set {
                    target: target.clone(),
                    properties: [(property.name.clone(), value(values, "value").to_owned())].into(),
                },
                _ => Request::Inherit {
                    target: target.clone(),
                    property: property.name.clone(),
                    recursive: flag(values, "recursive"),
                },
            }
        }
        TunableEdit => {
            let Subject::Tunable(tunable) = subject else {
                return Err(String::new());
            };
            Request::TunableSet {
                name: tunable.name.clone(),
                value: required(values, "value", &gettext("Value"))?,
            }
        }
    })
}

/// Placeholder values used to check whether an action is possible before
/// the user types anything.
fn sample(field: &Field) -> String {
    if !field.default.is_empty() {
        return field.default.clone();
    }
    match (&field.kind, field.key) {
        (FieldKind::Secret { .. }, _) => "sample-passphrase".into(),
        (_, "layout") => "sdz".into(),
        (_, "new_device") => "sdz".into(),
        (_, "size") => "1G".into(),
        (_, "value") => "1".into(),
        (_, "property") => "comment".into(),
        (_, "name" | "pool" | "tag" | "target" | "new_name") => "sample".into(),
        // Optional fields stay empty.
        _ => String::new(),
    }
}

// ----- The catalog -------------------------------------------------------

struct Draft {
    id: ActionId,
    label: String,
    description: String,
    fields: Vec<Field>,
    confirm_name: Option<String>,
}

fn draft(id: ActionId, label: String, description: String) -> Draft {
    Draft {
        id,
        label,
        description,
        fields: Vec::new(),
        confirm_name: None,
    }
}

impl Draft {
    fn fields(mut self, fields: Vec<Field>) -> Self {
        self.fields = fields;
        self
    }

    fn confirm(mut self, name: &str) -> Self {
        self.confirm_name = Some(name.to_owned());
        self
    }
}

/// Every action offered on a subject, in display order, with whether the
/// server allows it.
pub fn actions(subject: &Subject, caps: &Capabilities) -> Vec<Action> {
    let drafts = drafts(subject);
    drafts
        .into_iter()
        .map(|d| {
            let samples: Values = d
                .fields
                .iter()
                .flat_map(|f| {
                    let value = sample(f);
                    let mut pairs = vec![(f.key, value.clone())];
                    if let FieldKind::Secret { confirm: true } = f.kind {
                        pairs.push((confirm_key(f.key), value));
                    }
                    pairs
                })
                .collect();
            let request = build(d.id, subject, &samples);
            let class = request
                .as_ref()
                .map(Request::class)
                .unwrap_or(OperationClass::Standard);
            // A property typed in the form is only known at run time: the
            // exact permission is checked then.
            let free_property = d
                .fields
                .iter()
                .any(|f| f.key == "property" && f.default.is_empty());
            let availability = match &request {
                Ok(request) => match caps.check(request) {
                    Err(Unavailable::MissingPermission { dataset, .. })
                        if free_property
                            && caps.delegation.as_ref().is_some_and(|d| d.any_on(&dataset)) =>
                    {
                        Ok(())
                    }
                    other => other.map_err(|reason| labels::unavailable(&reason)),
                },
                Err(e) => Err(e.clone()),
            };
            Action {
                id: d.id,
                subject: subject.clone(),
                label: d.label,
                description: d.description,
                fields: d.fields,
                class,
                confirm_name: d.confirm_name,
                availability,
            }
        })
        .collect()
}

fn drafts(subject: &Subject) -> Vec<Draft> {
    use ActionId::*;
    match subject {
        Subject::Server => vec![
            draft(PoolCreate, gettext("Create a pool…"), gettext("Creates a pool on the given devices. Everything stored on these devices is lost.")).fields(vec![
                text("name", gettext("Name"), ""),
                with_help(
                    text("layout", gettext("Layout"), ""),
                    gettext("Devices and groups as zpool expects them, e.g. “mirror /dev/disk/by-id/A /dev/disk/by-id/B log nvme0n1”. Keywords: mirror, raidz1, raidz2, raidz3, log, cache, spare, special, dedup."),
                ),
                choice("ashift", gettext("Sector size (ashift)"), vec![
                    ("", gettext("Automatic")),
                    ("9", "9 (512 B)".into()),
                    ("12", "12 (4 KiB)".into()),
                    ("13", "13 (8 KiB)".into()),
                ], "12"),
                choice("compression", gettext("Compression"), compression_choices(), "lz4"),
                text("mountpoint", gettext("Mount point"), ""),
                with_help(
                    text("pool_properties", gettext("Other pool properties"), ""),
                    gettext("name=value pairs separated by spaces (zpool create -o)."),
                ),
                with_help(
                    text("fs_properties", gettext("Other properties of the root dataset"), ""),
                    gettext("name=value pairs separated by spaces (zpool create -O)."),
                ),
                toggle("force", gettext("Force (devices in use or of different sizes)"), false),
            ]),
            draft(ImportList, gettext("Find pools to import"), gettext("Lists the pools found on the disks of the server that are not imported.")),
            draft(Import, gettext("Import a pool…"), gettext("Imports a pool found on the disks of the server.")).fields(vec![
                text("pool", gettext("Pool name or identifier"), ""),
                text("new_name", gettext("New name (optional)"), ""),
                toggle("force", gettext("Force (pool last used by another system)"), false),
            ]),
        ],
        Subject::Pool { name, scan } => {
            let mut list = Vec::new();
            match scan {
                Some(ScanKind::ScrubRunning) => {
                    list.push(draft(ScrubPause, gettext("Pause the scrub"), gettext("Pauses the scrub; starting it again resumes where it stopped.")));
                    list.push(draft(ScrubStop, gettext("Stop the scrub"), gettext("Cancels the running scrub.")));
                }
                Some(ScanKind::ScrubPaused) => {
                    list.push(draft(ScrubStart, gettext("Resume the scrub"), gettext("Resumes the paused scrub where it stopped.")));
                    list.push(draft(ScrubStop, gettext("Stop the scrub"), gettext("Cancels the running scrub.")));
                }
                _ => list.push(draft(ScrubStart, gettext("Start a scrub"), gettext("Reads and checks every block of the pool. The pool stays usable but slower."))),
            }
            list.extend([
                draft(TrimStart, gettext("Start a TRIM"), gettext("Tells SSDs which blocks are free.")),
                draft(TrimStop, gettext("Stop the TRIM"), gettext("Stops a running TRIM.")),
                draft(Clear, gettext("Clear errors"), gettext("Resets the error counters of every device of the pool.")),
                draft(PoolSet, gettext("Set a property…"), gettext("Changes a property of the pool.")).fields(vec![
                    text("property", gettext("Property"), ""),
                    text("value", gettext("Value"), ""),
                ]),
                draft(Add, gettext("Add devices…"), gettext("Adds devices to the pool. Data devices cannot always be removed afterwards.")).fields(vec![
                    with_help(
                        text("layout", gettext("Layout"), ""),
                        gettext("e.g. “mirror sdc sdd”, “log nvme0n1”, “cache nvme1n1”, “spare sde”, “special mirror nvme2n1 nvme3n1”."),
                    ),
                    toggle("force", gettext("Force (devices in use or of different sizes)"), false),
                ]),
                draft(Export, gettext("Export…"), gettext("Unmounts every dataset and exports the pool. It is no longer usable until it is imported again.")).fields(vec![
                    toggle("force", gettext("Force the unmount"), false),
                ]).confirm(name),
                draft(PoolDestroy, gettext("Destroy…"), gettext("Destroys the pool and everything it contains. This cannot be undone.")).fields(vec![
                    toggle("force", gettext("Force the unmount"), false),
                ]).confirm(name),
            ]);
            list
        }
        Subject::Device {
            device,
            top_level,
            in_mirror,
            ..
        } => {
            let mut list = vec![
                draft(DeviceOnline, gettext("Bring online"), gettext("Puts the device back into service.")).fields(vec![
                    toggle("expand", gettext("Use the whole size of a larger device"), false),
                ]),
                draft(DeviceOffline, gettext("Take offline"), gettext("Stops using the device. Redundancy is reduced until it comes back.")).fields(vec![
                    toggle("temporary", gettext("Until the next reboot only"), false),
                ]),
                draft(DeviceClear, gettext("Clear errors"), gettext("Resets the error counters of this device.")),
                draft(DeviceReplace, gettext("Replace…"), gettext("Copies the data to a new device, then removes this one. Leave the new device empty after swapping a disk at the same place.")).fields(vec![
                    text("new_device", gettext("New device"), ""),
                ]),
                draft(DeviceAttach, gettext("Add a mirror…"), gettext("Attaches a new device that mirrors this one. Everything stored on the new device is lost.")).fields(vec![
                    text("new_device", gettext("New device"), ""),
                ]),
            ];
            if *in_mirror {
                list.push(draft(DeviceDetach, gettext("Detach from the mirror"), gettext("Removes this device from its mirror; the other devices keep the data.")).confirm(device));
            }
            if *top_level {
                list.push(draft(DeviceRemove, gettext("Remove from the pool…"), gettext("Moves the data off this device, then removes it (log, cache and spare devices are removed at once).")).confirm(device));
            }
            list
        }
        Subject::Dataset(dataset) => dataset_drafts(dataset),
        Subject::Snapshot { name, holds } => {
            let short = name.split_once('@').map_or("", |(_, s)| s);
            let dataset = name.split('@').next().unwrap_or_default();
            let mut list = vec![
                draft(Rollback, gettext("Roll back…"), gettext("Returns the dataset to the state of this snapshot. Changes made since are lost.")).fields(vec![
                    toggle("destroy_newer", gettext("Also destroy the more recent snapshots"), false),
                ]).confirm(name),
                draft(Clone, gettext("Clone…"), gettext("Creates a writable dataset from this snapshot.")).fields(vec![
                    text("target", gettext("New dataset"), format!("{dataset}-{short}")),
                ]),
                draft(SnapshotRename, gettext("Rename…"), gettext("Renames the snapshot.")).fields(vec![
                    text("new_name", gettext("New name"), short),
                ]),
                draft(Hold, gettext("Hold…"), gettext("Prevents the snapshot from being destroyed until the hold is released.")).fields(vec![
                    text("tag", gettext("Tag"), "keep"),
                    toggle("recursive", gettext("Also the snapshots of the same name below"), false),
                ]),
            ];
            if !holds.is_empty() {
                list.push(draft(Release, gettext("Release a hold…"), gettext("Removes a hold; the snapshot can be destroyed once it has none.")).fields(vec![
                    choice("tag", gettext("Tag"), holds.iter().map(|h| (h.as_str(), h.clone())).collect(), &holds[0]),
                    toggle("recursive", gettext("Also the snapshots of the same name below"), false),
                ]));
            }
            list.push(draft(SnapshotDestroy, gettext("Destroy…"), gettext("Destroys the snapshot. The space it holds is freed. This cannot be undone.")).fields(vec![
                toggle("recursive", gettext("Also the snapshots of the same name below"), false),
                toggle("defer", gettext("Destroy when the last hold is released"), false),
            ]).confirm(name));
            list
        }
        Subject::Property {
            is_pool, property, ..
        } => {
            let mut list = vec![draft(PropertyEdit, gettext("Change the value…"), gettext_f("Changes the property “{}”.", &[&property.name])).fields(vec![
                text("value", gettext("Value"), property.value.clone()),
            ])];
            if !is_pool && property.source == Source::Local {
                list.push(draft(PropertyInherit, gettext("Inherit…"), gettext("Removes the local value: the property takes the value of the parent, or the default.")).fields(vec![
                    toggle("recursive", gettext("Also below"), false),
                ]));
            }
            list
        }
        Subject::Tunable(tunable) => vec![draft(TunableEdit, gettext("Change the value…"), gettext("Changes the module parameter until the next reboot. To keep it, add it to /etc/modprobe.d/zfs.conf.")).fields(vec![
            text("value", gettext("Value"), tunable.value.clone()),
        ])],
    }
}

fn dataset_drafts(dataset: &Dataset) -> Vec<Draft> {
    use ActionId::*;
    let filesystem = dataset.kind == DatasetKind::Filesystem;
    let mut list = Vec::new();
    if filesystem {
        list.push(
            draft(
                DatasetCreate,
                gettext("Create a dataset…"),
                gettext("Creates a filesystem or a volume inside this dataset."),
            )
            .fields(vec![
                text("name", gettext("Name"), ""),
                choice(
                    "kind",
                    gettext("Type"),
                    vec![
                        ("filesystem", gettext("Filesystem")),
                        ("volume", gettext("Volume")),
                    ],
                    "filesystem",
                ),
                when(
                    with_help(text("size", gettext("Size"), ""), gettext("e.g. 20G")),
                    "kind",
                    "volume",
                ),
                when(
                    toggle("sparse", gettext("Thin provisioning"), false),
                    "kind",
                    "volume",
                ),
                when(
                    with_help(
                        text("mountpoint", gettext("Mount point"), ""),
                        gettext("Empty to inherit."),
                    ),
                    "kind",
                    "filesystem",
                ),
                choice(
                    "compression",
                    gettext("Compression"),
                    compression_choices(),
                    "",
                ),
                toggle("encrypt", gettext("Encrypt with a passphrase"), false),
                when(
                    secret("passphrase", gettext("Passphrase"), true),
                    "encrypt",
                    "true",
                ),
                with_help(
                    text("properties", gettext("Other properties"), ""),
                    gettext("name=value pairs separated by spaces, e.g. recordsize=1M atime=off."),
                ),
            ]),
        );
    }
    list.push(
        draft(
            SnapshotCreate,
            gettext("Snapshot now…"),
            gettext("Records the current state of the dataset."),
        )
        .fields(vec![
            text("name", gettext("Name"), default_snapshot_name(now())),
            toggle("recursive", gettext("Also the datasets below"), false),
        ]),
    );
    // A dataset whose key is not loaded is mounted with "Load the key".
    if filesystem && dataset.mountpoint.is_some() && dataset.key_status != KeyStatus::Unavailable {
        if dataset.mounted {
            list.push(
                draft(
                    Unmount,
                    gettext("Unmount"),
                    gettext("Unmounts the dataset."),
                )
                .fields(vec![toggle(
                    "force",
                    gettext("Force (files in use)"),
                    false,
                )]),
            );
        } else {
            list.push(draft(
                Mount,
                gettext("Mount"),
                gettext("Mounts the dataset at its mount point."),
            ));
        }
    }
    if dataset.encryption.is_some() && dataset.is_encryption_root() {
        match dataset.key_status {
            KeyStatus::Unavailable => {
                let prompt = dataset
                    .key_location
                    .as_deref()
                    .is_none_or(|l| l == "prompt");
                let mut fields = Vec::new();
                if prompt {
                    fields.push(secret("passphrase", gettext("Passphrase"), false));
                }
                fields.push(toggle("mount", gettext("Mount once loaded"), filesystem));
                let description = if prompt {
                    gettext("Loads the encryption key, which gives access to the data.")
                } else {
                    gettext_f(
                        "Loads the encryption key from {}.",
                        &[&labels::key_location(
                            dataset.key_location.as_deref().unwrap_or_default(),
                        )],
                    )
                };
                list.push(draft(LoadKey, gettext("Load the key…"), description).fields(fields));
            }
            KeyStatus::Available => {
                list.push(draft(UnloadKey, gettext("Unload the key…"), gettext("Removes the key from memory: the data is no longer accessible until it is loaded again.")).fields(vec![
                    toggle("unmount", gettext("Unmount first"), filesystem && dataset.mounted),
                ]));
                list.push(draft(ChangeKey, gettext("Change the passphrase…"), gettext("Replaces the passphrase. The old one no longer works, including with backups made by replication of this dataset.")).fields(vec![
                    secret("passphrase", gettext("New passphrase"), true),
                ]));
            }
            KeyStatus::None => {}
        }
    }
    list.push(draft(Set, gettext("Set a property…"), gettext("Sets a property of the dataset (native, or user property such as com.example:backup).")).fields(vec![
        text("property", gettext("Property"), ""),
        text("value", gettext("Value"), ""),
    ]));
    list.push(
        draft(
            Inherit,
            gettext("Inherit a property…"),
            gettext("Removes the local value of a property."),
        )
        .fields(vec![
            text("property", gettext("Property"), ""),
            toggle("recursive", gettext("Also below"), false),
        ]),
    );
    if dataset.origin.is_some() {
        list.push(draft(
            Promote,
            gettext("Promote"),
            gettext("Makes this clone independent from its origin snapshot."),
        ));
    }
    if dataset.name.contains('/') {
        list.push(
            draft(
                DatasetRename,
                gettext("Rename…"),
                gettext("Renames or moves the dataset within its pool."),
            )
            .fields(vec![text(
                "new_name",
                gettext("New name"),
                dataset.name.clone(),
            )]),
        );
        list.push(
            draft(
                DatasetDestroy,
                gettext("Destroy…"),
                gettext("Destroys the dataset and its data. This cannot be undone."),
            )
            .fields(vec![toggle(
                "recursive",
                gettext("Also the datasets and snapshots below"),
                false,
            )])
            .confirm(&dataset.name),
        );
    }
    list
}

/// Parses the result of [`ActionId::ImportList`] into display lines.
pub fn import_list_lines(output: &str) -> Vec<String> {
    let pools = zfs_core::pool::parse_importable(output);
    if pools.is_empty() {
        return vec![gettext("No pool to import.")];
    }
    pools
        .iter()
        .map(|p| {
            let mut line = gettext_f(
                "{} (identifier {}): {}",
                &[&p.name, &p.id, &labels::device_state(&p.state)],
            );
            if let Some(status) = &p.status {
                line.push_str(" — ");
                line.push_str(status);
            }
            line
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zfs_core::access::{Readiness, Route};
    use zfs_core::helper::HelperPolicy;
    use zfs_core::server::Elevation;

    fn helper_caps() -> Capabilities {
        Capabilities {
            elevation: Elevation::SudoHelper,
            route: Route::Helper(vec!["sudo".into()]),
            readiness: Readiness::Ready,
            delegation: None,
            policy: HelperPolicy::default(),
        }
    }

    fn dataset() -> Dataset {
        Dataset {
            name: "tank/home".into(),
            kind: DatasetKind::Filesystem,
            used: 0,
            available: 0,
            referenced: 0,
            mountpoint: Some("/home".into()),
            mounted: true,
            encryption: Some("aes-256-gcm".into()),
            key_status: KeyStatus::Available,
            encryption_root: Some("tank/home".into()),
            key_format: Some("passphrase".into()),
            key_location: Some("prompt".into()),
            origin: None,
        }
    }

    #[test]
    fn every_action_builds_with_its_samples() {
        let caps = helper_caps();
        let subjects = [
            Subject::Server,
            Subject::Pool {
                name: "tank".into(),
                scan: None,
            },
            Subject::Device {
                pool: "tank".into(),
                device: "sda".into(),
                top_level: true,
                in_mirror: true,
            },
            Subject::Dataset(Box::new(dataset())),
            Subject::Snapshot {
                name: "tank/home@a".into(),
                holds: vec!["keep".into()],
            },
            Subject::Tunable(Tunable {
                name: "zfs_arc_max".into(),
                value: "0".into(),
            }),
        ];
        for subject in &subjects {
            for action in actions(subject, &caps) {
                assert!(
                    action.is_available(),
                    "{:?}: {:?}",
                    action.id,
                    action.availability
                );
            }
        }
    }

    #[test]
    fn builds_requests_from_values() {
        let caps = helper_caps();
        let list = actions(&Subject::Dataset(Box::new(dataset())), &caps);
        let create = list
            .iter()
            .find(|a| a.id == ActionId::DatasetCreate)
            .unwrap();
        let mut values = create.defaults();
        values.insert("name", "vm".into());
        values.insert("kind", "volume".into());
        values.insert("size", "20G".into());
        let request = create.request(&values).unwrap();
        assert_eq!(
            request,
            Request::DatasetCreate {
                name: "tank/home/vm".into(),
                volume_size: Some(20 << 30),
                sparse: false,
                parents: false,
                properties: Properties::new(),
                passphrase: None,
            }
        );
        values.insert("encrypt", "true".into());
        values.insert("passphrase", "long enough".into());
        values.insert("passphrase#again", "different".into());
        assert!(create.request(&values).is_err());

        let destroy = list
            .iter()
            .find(|a| a.id == ActionId::DatasetDestroy)
            .unwrap();
        assert_eq!(destroy.confirm_name.as_deref(), Some("tank/home"));
        assert_eq!(destroy.class, OperationClass::Sensitive);
    }

    #[test]
    fn read_only_servers_explain_why() {
        let server = zfs_core::server::Server {
            elevation: Elevation::None,
            ..zfs_core::server::Server::local()
        };
        let caps = Capabilities::read_only(&server);
        let list = actions(&Subject::Server, &caps);
        assert!(list.iter().all(|a| a.availability.is_err()));
    }

    #[test]
    fn names_manual_snapshots() {
        assert_eq!(
            default_snapshot_name(1_764_444_600),
            "manual-2025-11-29-1930"
        );
    }
}
