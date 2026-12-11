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
use zfs_core::alerts::Alerts;
use zfs_core::automation::{Edit, Keep, Notify, NotifyOn, Replication, SnapshotPolicy};
use zfs_core::dataset::{Dataset, DatasetKind, KeyStatus};
use zfs_core::metrics::ExporterStatus;
use zfs_core::ops::{
    self, InitializeAction, OperationClass, Properties, Request, ScrubAction, Secret, SpaceKind,
};
use zfs_core::properties::{Property, Source};
use zfs_core::propinfo::{Change, Level, Scope};
use zfs_core::status::ScanKind;
use zfs_core::tunables::Tunable;
use zfs_core::units::parse_size;

use crate::i18n::gettext_f;
use crate::labels;
use crate::propinfo::{self, Assessment};

/// What an action applies to.
/// The earlier snapshots of a snapshot's dataset (short names, most
/// recent first).
///
/// Every snapshot of a dataset shares one list, and each one keeps where
/// its own earlier snapshots start: building the subjects of a dataset
/// with thousands of snapshots stays linear, where one list per snapshot
/// was quadratic (seconds to minutes of a frozen window).
#[derive(Debug, Clone, Default)]
pub struct Earlier {
    names: std::sync::Arc<[String]>,
    start: usize,
}

impl Earlier {
    /// The names from `start` on, in a list shared with other snapshots.
    pub fn shared(names: std::sync::Arc<[String]>, start: usize) -> Self {
        let start = start.min(names.len());
        Self { names, start }
    }
}

impl From<Vec<String>> for Earlier {
    fn from(names: Vec<String>) -> Self {
        Self::shared(names.into(), 0)
    }
}

impl std::ops::Deref for Earlier {
    type Target = [String];

    fn deref(&self) -> &[String] {
        &self.names[self.start..]
    }
}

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
        /// Earlier snapshots of the same dataset (short names, most
        /// recent first): bases of an incremental send.
        earlier: Earlier,
        /// Whether the dataset is encrypted.
        encrypted: bool,
        /// The other servers of the list, to send to.
        peers: Vec<String>,
    },
    Property {
        /// Pool, dataset or snapshot name.
        target: String,
        is_pool: bool,
        property: Property,
        /// Space used by the dataset, to compare a new quota with.
        used: Option<u64>,
    },
    Tunable(Tunable),
    /// The automation of the server: new schedules, notifications.
    Automation {
        notify: Notify,
        /// Whether a webhook is set.
        webhook: bool,
    },
    SnapshotPolicy(Box<SnapshotPolicy>),
    Replication(Box<Replication>),
    /// The Prometheus metrics exporter.
    Exporter(Box<ExporterStatus>),
    /// The health checks of the agent.
    Alerts(Alerts),
    /// Desktop notifications of this computer for a server.
    Desktop {
        /// Name of the server in the list.
        server: String,
        followed: bool,
        /// Whether the user timer runs.
        active: bool,
        /// The application starts in the notification area only.
        start_hidden: bool,
    },
    /// The language of the interface, for this user on this computer.
    Language {
        /// The chosen language ([`crate::i18n::AUTOMATIC`] or a code).
        chosen: String,
    },
    /// The link to the Grafana dashboard, from this computer.
    Grafana {
        /// Name of the server in the list.
        server: String,
        /// Address of Grafana (empty: not set).
        url: String,
        /// Value of the dashboard's `instance` variable for this server.
        instance: String,
        /// The address opened, when Grafana's is known.
        link: Option<String>,
        /// Address of Prometheus (empty: the example stack's).
        prometheus_url: String,
        /// Prometheus and Grafana are checked at start-up.
        check_at_start: bool,
        /// The server is this computer: Prometheus and Grafana can be
        /// installed from its packages.
        local: bool,
        /// What this computer has, for that installation.
        facts: Box<zfs_core::monitoring::Facts>,
    },
}

impl Subject {
    /// The Grafana link of a server, as set on this computer.
    pub fn grafana(server: &zfs_core::server::Server) -> Self {
        let config = crate::grafana::GrafanaConfig::load();
        let local = server.is_local();
        let server = server.name.as_str();
        Subject::Grafana {
            local,
            facts: Box::new(if local {
                zfs_core::monitoring::Facts::gather()
            } else {
                zfs_core::monitoring::Facts::default()
            }),
            server: server.to_owned(),
            url: config.url.clone().unwrap_or_default(),
            instance: config.instance(server).unwrap_or_default().to_owned(),
            link: config.link(server),
            prometheus_url: config.prometheus_address(),
            check_at_start: config.checks_at_start(),
        }
    }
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
    AutoSnapshotSet,
    AutoSnapshotToggle,
    AutoSnapshotRemove,
    ReplicationSet,
    ReplicationToggle,
    ReplicationRemove,
    NotifySet,
    WebhookSet,
    WebhookRemove,
    AutomationRun,
    ExporterStart,
    ExporterStop,
    AlertsSet,
    NotifyTest,
    GrafanaSave,
    GrafanaOpen,
    GrafanaSet,
    MonitoringCheck,
    /// Prometheus and Grafana from the packages of the system, by the
    /// helper of this computer, after adding the repository of the
    /// package that the configured ones lack (Grafana Labs' or EPEL).
    MonitoringPackages,
    /// The example stack in containers, as the user.
    MonitoringInstall,
    /// The same, when no Compose tool is installed: Podman first, by the
    /// helper of this computer, then the stack as the user.
    ContainerTool,
    DesktopStartHidden,
    Language,
    DesktopFollow,
    DesktopUnfollow,
    DesktopTest,
    Checkpoint,
    CheckpointDiscard,
    PoolInitialize,
    DeviceInitialize,
    PoolUpgrade,
    Reguid,
    Split,
    PoolHistory,
    PoolIostat,
    LabelClear,
    Events,
    Bookmark,
    BookmarkList,
    BookmarkDestroy,
    Diff,
    Userspace,
    AllowList,
    Allow,
    Unallow,
    Send,
    Receive,
    ReceiveAbort,
}

impl ActionId {
    /// Whether the action is a transfer (`zfs send`, `zfs receive`), run
    /// with its progress by [`transfer_job`] and `zfs_core::transfer`.
    pub fn is_transfer(self) -> bool {
        matches!(self, ActionId::Send | ActionId::Receive)
    }

    /// Whether the action runs on this computer, as the user, instead of
    /// going to the server's helper.
    pub fn is_local(self) -> bool {
        matches!(
            self,
            ActionId::GrafanaSave
                | ActionId::GrafanaOpen
                | ActionId::GrafanaSet
                | ActionId::MonitoringCheck
                | ActionId::MonitoringInstall
                | ActionId::DesktopStartHidden
                | ActionId::Language
                | ActionId::DesktopFollow
                | ActionId::DesktopUnfollow
                | ActionId::DesktopTest
        )
    }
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
    /// Only relevant when other fields have one of these values (`("kind",
    /// ["volume"])`), all of them; disabled or hidden otherwise.
    pub visible_when: Vec<(&'static str, Vec<&'static str>)>,
    /// Starts a new group of fields with this title.
    pub section: Option<String>,
    /// The field gives its value to the dataset property named by its key
    /// (empty: inherited): what that value risks is shown next to it.
    pub property: bool,
    /// Longer explanation, shown on demand (tooltip, help line).
    pub info: Option<String>,
}

impl Field {
    fn new(key: &'static str, label: String, kind: FieldKind, default: String) -> Self {
        Field {
            key,
            label,
            kind,
            default,
            help: None,
            visible_when: Vec::new(),
            section: None,
            property: false,
            info: None,
        }
    }

    /// Whether the field applies, given the current values.
    pub fn applies(&self, values: &Values) -> bool {
        self.visible_when.iter().all(|(key, expected)| {
            values
                .get(key)
                .is_some_and(|value| expected.contains(&value.as_str()))
        })
    }

    /// What the chosen value of a property field risks for a new dataset.
    pub fn assessment(&self, values: &Values) -> Option<Assessment> {
        if !self.property || !self.applies(values) {
            return None;
        }
        let value = values.get(self.key).map(|v| v.trim()).unwrap_or("");
        if value.is_empty() {
            return None;
        }
        // utf8only=on without normalization: formD is recommended.
        if self.key == "utf8only"
            && value == "on"
            && matches!(
                values.get("normalization").map(|v| v.trim()),
                None | Some("" | "none")
            )
        {
            return Some(Assessment {
                level: Level::Info,
                lines: vec![gettext("With utf8only=on, choose formD as normalization: é typed composed or decomposed is then the same file.")],
            });
        }
        propinfo::assess_creation(self.key, value)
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
    /// Always shown for confirmation first, even without a field: the
    /// installations of Prometheus and Grafana, which change the system
    /// or download images.
    pub fn asks_first(&self) -> bool {
        matches!(
            self.id,
            ActionId::MonitoringPackages | ActionId::MonitoringInstall | ActionId::ContainerTool
        )
    }

    /// The warning that opens the confirmation of an installation of
    /// Prometheus and Grafana: what changes in the system, in one sentence.
    pub fn warning(&self) -> Option<String> {
        let Subject::Grafana { facts, .. } = &self.subject else {
            return None;
        };
        match self.id {
            ActionId::MonitoringPackages => Some(crate::monitoring::native_warning(facts)),
            ActionId::MonitoringInstall | ActionId::ContainerTool => Some(
                crate::monitoring::container_warning(&container_facts(self.id, facts)),
            ),
            _ => None,
        }
    }

    /// The commands that do the same installation by hand, to copy.
    pub fn commands(&self) -> Option<String> {
        let Subject::Grafana { facts, .. } = &self.subject else {
            return None;
        };
        match self.id {
            ActionId::MonitoringPackages => {
                Some(crate::monitoring::native_commands(facts)).filter(|c| !c.is_empty())
            }
            ActionId::MonitoringInstall | ActionId::ContainerTool => {
                Some(crate::monitoring::container_commands())
            }
            _ => None,
        }
    }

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
        let request = build(self.id, &self.subject, &self.fields, values)?;
        request
            .validate()
            .map_err(|e| gettext_f("Invalid value: {}", &[&e.to_string()]))?;
        Ok(request)
    }

    /// Whether the site wants a ticket number for this action.
    pub fn ticket_required(&self, caps: &Capabilities) -> bool {
        caps.ticket_required(self.class)
    }

    /// The property change this action makes with these values, if it
    /// changes one: scope, target, property, new value (`None` to
    /// inherit), current value and space used when known.
    fn property_change<'a>(&'a self, values: &'a Values) -> Option<(Change<'a>, &'a str)> {
        let typed = |key| values.get(key).map(|v| v.trim()).filter(|v| !v.is_empty());
        let (scope, target, name, new, current, used) = match (&self.subject, self.id) {
            (
                Subject::Property {
                    target,
                    is_pool,
                    property,
                    used,
                },
                ActionId::PropertyEdit | ActionId::PropertyInherit,
            ) => (
                if *is_pool {
                    Scope::Pool
                } else {
                    Scope::Dataset
                },
                target.as_str(),
                property.name.as_str(),
                if self.id == ActionId::PropertyEdit {
                    Some(values.get("value").map(String::as_str).unwrap_or_default())
                } else {
                    None
                },
                Some(property.value.as_str()),
                *used,
            ),
            (Subject::Dataset(d), ActionId::Set | ActionId::Inherit) => (
                Scope::Dataset,
                d.name.as_str(),
                typed("property")?,
                if self.id == ActionId::Set {
                    Some(values.get("value").map(String::as_str).unwrap_or_default())
                } else {
                    None
                },
                None,
                Some(d.used),
            ),
            (Subject::Pool { name, .. }, ActionId::PoolSet) => (
                Scope::Pool,
                name.as_str(),
                typed("property")?,
                Some(values.get("value").map(String::as_str).unwrap_or_default()),
                None,
                None,
            ),
            _ => return None,
        };
        Some((
            Change {
                scope,
                name,
                current,
                new,
                used,
            },
            target,
        ))
    }

    /// Whether this action changes a property (its risks depend on the
    /// value typed).
    pub fn changes_property(&self) -> bool {
        matches!(
            (&self.subject, self.id),
            (
                Subject::Property { .. },
                ActionId::PropertyEdit | ActionId::PropertyInherit
            ) | (Subject::Dataset(_), ActionId::Set | ActionId::Inherit)
                | (Subject::Pool { .. }, ActionId::PoolSet)
        )
    }

    /// What changing a property with these values risks, if anything;
    /// for a new dataset, what its chosen properties risk.
    pub fn assessment(&self, values: &Values) -> Option<Assessment> {
        if self.id == ActionId::DatasetCreate {
            return self.creation_assessment(values);
        }
        if self.id.is_transfer() {
            return crate::sendrecv::assessment(&self.subject, self.id, values);
        }
        let (change, _) = self.property_change(values)?;
        propinfo::assess(&change)
    }

    /// Every risk of the properties chosen for a new dataset, each line
    /// starting with `property=value`.
    fn creation_assessment(&self, values: &Values) -> Option<Assessment> {
        let mut level = None;
        let mut lines = Vec::new();
        for field in &self.fields {
            if let Some(assessment) = field.assessment(values) {
                level = level.max(Some(assessment.level));
                let chosen = value(values, field.key);
                lines.extend(
                    assessment
                        .lines
                        .into_iter()
                        .map(|l| format!("{}={chosen} · {l}", field.key)),
                );
            }
        }
        if value(values, "kind") == "volume" && flag(values, "sparse") {
            let risk = zfs_core::propinfo::Risk::Overcommit;
            level = level.max(Some(risk.level()));
            lines.push(propinfo::risk_text(risk));
        }
        Some(Assessment {
            level: level?,
            lines,
        })
    }

    /// The class of the request these values give (a property change can
    /// be sensitive or not depending on the value).
    pub fn class_for(&self, values: &Values) -> OperationClass {
        if self.property_change(values).is_some()
            || self.id == ActionId::DatasetCreate
            || self.id.is_transfer()
        {
            return self
                .request(values)
                .map(|r| r.class())
                .unwrap_or(self.class);
        }
        self.class
    }

    pub fn ticket_required_for(&self, caps: &Capabilities, values: &Values) -> bool {
        caps.ticket_required(self.class_for(values))
    }

    /// The name to type to confirm: destructive actions always, property
    /// changes that risk data or its availability too.
    pub fn confirm_for(&self, values: &Values) -> Option<String> {
        if self.confirm_name.is_some() {
            return self.confirm_name.clone();
        }
        if let (ActionId::DatasetCreate, Subject::Dataset(parent)) = (self.id, &self.subject) {
            let level = self.creation_assessment(values)?.level;
            let parent = optional(values, "parent").unwrap_or_else(|| parent.name.clone());
            return (level == Level::Danger).then(|| format!("{parent}/{}", value(values, "name")));
        }
        if self.id.is_transfer() {
            return crate::sendrecv::confirm_name(&self.subject, self.id, values);
        }
        let (change, target) = self.property_change(values)?;
        let level = propinfo::assess(&change)?.level;
        (level == Level::Danger).then(|| target.to_owned())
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

pub(crate) fn text(key: &'static str, label: String, default: impl Into<String>) -> Field {
    Field::new(key, label, FieldKind::Text, default.into())
}

pub(crate) fn toggle(key: &'static str, label: String, default: bool) -> Field {
    Field::new(key, label, FieldKind::Toggle, default.to_string())
}

pub(crate) fn secret(key: &'static str, label: String, confirm: bool) -> Field {
    Field::new(key, label, FieldKind::Secret { confirm }, String::new())
}

pub(crate) fn choice(
    key: &'static str,
    label: String,
    options: Vec<(&str, String)>,
    default: &str,
) -> Field {
    Field::new(
        key,
        label,
        FieldKind::Choice(
            options
                .into_iter()
                .map(|(v, l)| (v.to_owned(), l))
                .collect(),
        ),
        default.to_owned(),
    )
}

pub(crate) fn with_help(mut field: Field, help: String) -> Field {
    field.help = Some(help);
    field
}

/// Only relevant when the field `key` has this value; `expected` may list
/// several values separated by `|`.
pub(crate) fn when(field: Field, key: &'static str, expected: &'static str) -> Field {
    let values: Vec<&'static str> = expected.split('|').collect();
    when_any(field, key, &values)
}

/// Only relevant when the field `key` has one of these values (on top of
/// the conditions already set).
fn when_any(mut field: Field, key: &'static str, expected: &[&'static str]) -> Field {
    field.visible_when.push((key, expected.to_vec()));
    field
}

pub(crate) fn value<'a>(values: &'a Values, key: &str) -> &'a str {
    values.get(key).map(|v| v.trim()).unwrap_or("")
}

pub(crate) fn flag(values: &Values, key: &str) -> bool {
    value(values, key) == "true"
}

pub(crate) fn optional(values: &Values, key: &str) -> Option<String> {
    Some(value(values, key).to_owned()).filter(|v| !v.is_empty())
}

pub(crate) fn required(values: &Values, key: &str, label: &str) -> Result<String, String> {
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

fn build(
    id: ActionId,
    subject: &Subject,
    fields: &[Field],
    values: &Values,
) -> Result<Request, String> {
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
            check_unicode(values)?;
            for key in ["utf8only", "normalization"] {
                if let Some(chosen) = optional(values, key) {
                    fs_properties.insert(key.into(), chosen);
                }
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
            // Chosen in the form when opened from the page button.
            let parent = optional(values, "parent").unwrap_or_else(dataset);
            if value(values, "kind") != "volume" {
                check_unicode(values)?;
            }
            let mut properties = parse_assignments(value(values, "properties"))?;
            // Every property chosen in a list or typed in its own field.
            for field in fields.iter().filter(|f| f.property && f.applies(values)) {
                if let Some(chosen) = optional(values, field.key) {
                    properties.insert(field.key.to_owned(), chosen);
                }
            }
            let volume = value(values, "kind") == "volume";
            let volume_size = if volume {
                let text = required(values, "size", &gettext("Size"))?;
                Some(parse_size(&text).ok_or_else(|| gettext_f("“{}” is not a size.", &[&text]))?)
            } else {
                None
            };
            let encrypt = flag(values, "encrypt");
            let key_format = optional(values, "keyformat").unwrap_or_else(|| "passphrase".into());
            let passphrase = (encrypt && key_format == "passphrase")
                .then(|| Secret::new(value(values, "passphrase")));
            if encrypt && key_format != "passphrase" {
                let location = required(values, "keylocation", &gettext("Key file"))?;
                // A plain path is a file on the server.
                let location = if location.starts_with('/') {
                    format!("file://{location}")
                } else {
                    location
                };
                if !location.starts_with("file:///") && !location.starts_with("https://") {
                    return Err(gettext(
                        "The key file is a path on the server (/root/key) or an address https://….",
                    ));
                }
                properties.insert("keylocation".into(), location);
                properties
                    .entry("encryption".into())
                    .or_insert_with(|| "on".into());
            }
            Request::DatasetCreate {
                name: format!("{parent}/{child}"),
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
                ..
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
                persist: flag(values, "persist"),
            }
        }
        AutoSnapshotSet => {
            let (dataset, enabled) = match subject {
                Subject::Dataset(d) => (d.name.clone(), true),
                Subject::SnapshotPolicy(p) => (p.dataset.clone(), p.enabled),
                _ => (required(values, "dataset", &gettext("Dataset"))?, true),
            };
            Request::AutomationEdit {
                edit: Edit::SetSnapshot(SnapshotPolicy {
                    dataset,
                    recursive: flag(values, "recursive"),
                    interval: parse_number(values, "interval", &gettext("Frequency"))?,
                    keep: parse_keep(values)?,
                    enabled,
                }),
            }
        }
        AutoSnapshotToggle | AutoSnapshotRemove => {
            let Subject::SnapshotPolicy(policy) = subject else {
                return Err(String::new());
            };
            let edit = if id == AutoSnapshotRemove {
                Edit::RemoveSnapshot(policy.dataset.clone())
            } else {
                let mut policy = (**policy).clone();
                policy.enabled = !policy.enabled;
                Edit::SetSnapshot(policy)
            };
            Request::AutomationEdit { edit }
        }
        ReplicationSet => {
            let (name, source, enabled) = match subject {
                Subject::Replication(r) => (r.name.clone(), r.source.clone(), r.enabled),
                Subject::Dataset(d) => (
                    required(values, "name", &gettext("Name"))?,
                    d.name.clone(),
                    true,
                ),
                _ => (
                    required(values, "name", &gettext("Name"))?,
                    required(values, "source", &gettext("Source dataset"))?,
                    true,
                ),
            };
            let host = optional(values, "host");
            let remote = |key: &str| {
                if host.is_some() {
                    optional(values, key)
                } else {
                    None
                }
            };
            let port = match remote("port") {
                Some(port) => Some(port.parse::<u16>().map_err(|_| {
                    gettext_f("“{}” must be a whole number.", &[&gettext("SSH port")])
                })?),
                None => None,
            };
            Request::AutomationEdit {
                edit: Edit::SetReplication(Replication {
                    name,
                    source,
                    target: required(values, "target", &gettext("Target dataset"))?,
                    user: remote("user"),
                    port,
                    identity: remote("identity"),
                    host,
                    recursive: flag(values, "recursive"),
                    raw: flag(values, "raw"),
                    interval: parse_number(values, "interval", &gettext("Frequency"))?,
                    keep: parse_keep(values)?,
                    enabled,
                }),
            }
        }
        ReplicationToggle | ReplicationRemove => {
            let Subject::Replication(job) = subject else {
                return Err(String::new());
            };
            let edit = if id == ReplicationRemove {
                Edit::RemoveReplication(job.name.clone())
            } else {
                let mut job = (**job).clone();
                job.enabled = !job.enabled;
                Edit::SetReplication(job)
            };
            Request::AutomationEdit { edit }
        }
        NotifySet => Request::AutomationEdit {
            edit: Edit::SetNotify(Notify {
                on: match value(values, "on") {
                    "never" => NotifyOn::Never,
                    "always" => NotifyOn::Always,
                    _ => NotifyOn::Changes,
                },
                email: optional(values, "email"),
            }),
        },
        WebhookSet => Request::WebhookSet {
            url: Some(Secret::new(required(
                values,
                "url",
                &gettext("Address (URL)"),
            )?)),
        },
        WebhookRemove => Request::WebhookSet { url: None },
        AutomationRun => Request::AutomationRun {},
        ExporterStart => Request::ExporterSet {
            listen: Some(required(values, "listen", &gettext("Address and port"))?),
        },
        ExporterStop => Request::ExporterSet { listen: None },
        MonitoringPackages | ContainerTool => {
            let (local, facts) = match subject {
                Subject::Grafana { local, facts, .. } => (*local, facts.as_ref()),
                _ => return Err(gettext("This action runs on this computer.")),
            };
            if let Some(reason) = crate::monitoring::native_unavailable(local, facts) {
                return Err(reason);
            }
            if id == ContainerTool {
                Request::ContainerToolInstall {
                    add_repository: zfs_core::monitoring::Plan::container_repository_needed(facts)
                        .is_some(),
                }
            } else {
                Request::MonitoringInstall {
                    add_repository: zfs_core::monitoring::Plan::repository_needed(facts).is_some(),
                }
            }
        }
        AlertsSet => {
            let capacity = parse_number(
                values,
                "capacity",
                &gettext("Raw fill of the pool from which it is reported (%)"),
            )?;
            Request::AutomationEdit {
                edit: Edit::SetAlerts(Alerts {
                    pool_health: flag(values, "pool_health"),
                    device_errors: flag(values, "device_errors"),
                    capacity: u8::try_from(capacity).unwrap_or(u8::MAX),
                    space_warning: percent_value(
                        values,
                        "space_warning",
                        &gettext("Usable space used from which a warning is sent (%)"),
                    )?,
                    space_critical: percent_value(
                        values,
                        "space_critical",
                        &gettext("Usable space used from which a critical alert is sent (%)"),
                    )?,
                    scrub_days: parse_number(
                        values,
                        "scrub_days",
                        &gettext("Days without a scrub before a pool is reported"),
                    )?,
                }),
            }
        }
        NotifyTest => Request::NotifyTest {},
        Checkpoint | CheckpointDiscard => Request::Checkpoint {
            pool: pool_name(),
            discard: id == CheckpointDiscard,
        },
        PoolInitialize | DeviceInitialize => Request::Initialize {
            pool: pool_name(),
            device: (id == DeviceInitialize).then(device),
            action: match value(values, "action") {
                "suspend" => InitializeAction::Suspend,
                "cancel" => InitializeAction::Cancel,
                _ => InitializeAction::Start,
            },
        },
        PoolUpgrade => Request::PoolUpgrade { pool: pool_name() },
        Reguid => Request::Reguid { pool: pool_name() },
        Split => Request::Split {
            pool: pool_name(),
            new_pool: required(values, "new_pool", &gettext("New pool"))?,
        },
        PoolHistory => Request::PoolHistory { pool: pool_name() },
        PoolIostat => Request::PoolIostat { pool: pool_name() },
        LabelClear => Request::LabelClear {
            device: required(values, "device", &gettext("Device"))?,
            force: flag(values, "force"),
        },
        Events => Request::PoolEvents {},
        Bookmark => {
            let name = required(values, "name", &gettext("Name"))?;
            let snapshot = snapshot();
            let dataset = snapshot.split('@').next().unwrap_or_default().to_owned();
            Request::Bookmark {
                snapshot,
                bookmark: format!("{dataset}#{name}"),
            }
        }
        BookmarkList => Request::BookmarkList { dataset: dataset() },
        BookmarkDestroy => {
            let name = required(values, "name", &gettext("Bookmark"))?;
            let name = name.rsplit('#').next().unwrap_or_default().to_owned();
            Request::BookmarkDestroy {
                bookmark: format!("{}#{name}", dataset()),
            }
        }
        Diff => {
            let snapshot = snapshot();
            let dataset = snapshot.split('@').next().unwrap_or_default().to_owned();
            Request::Diff {
                snapshot,
                other: optional(values, "other").map(|o| {
                    let o = o.trim_start_matches('@');
                    if o.contains('@') {
                        o.to_owned()
                    } else {
                        format!("{dataset}@{o}")
                    }
                }),
            }
        }
        Userspace => Request::Userspace {
            dataset: dataset(),
            kind: match value(values, "kind") {
                "group" => SpaceKind::Group,
                "project" => SpaceKind::Project,
                _ => SpaceKind::User,
            },
        },
        AllowList => Request::AllowList { dataset: dataset() },
        Allow | Unallow => {
            let kind = value(values, "who");
            let who = if kind == "everyone" {
                "everyone".to_owned()
            } else {
                format!(
                    "{kind}:{}",
                    required(values, "name", &gettext("User or group name"))?
                )
            };
            let permissions: Vec<String> = value(values, "permissions")
                .split([',', ' '])
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect();
            Request::Allow {
                dataset: dataset(),
                who,
                permissions,
                local_only: value(values, "scope") == "local",
                descendants_only: value(values, "scope") == "descendants",
                remove: id == Unallow,
            }
        }
        Send | Receive | ReceiveAbort => return crate::sendrecv::request(subject, id, values),
        GrafanaSave | GrafanaOpen | GrafanaSet | MonitoringCheck | MonitoringInstall
        | DesktopStartHidden | Language | DesktopFollow | DesktopUnfollow | DesktopTest => {
            return Err(gettext("This action runs on this computer."))
        }
    })
}

/// What opening Grafana says when Prometheus or Grafana does not answer:
/// what was found, then what to do. Opens the browser anyway when
/// Grafana answers.
pub fn monitoring_message(check: &crate::monitoring::Check, link: &str) -> String {
    let mut text = check.report();
    if check.grafana.state == crate::monitoring::State::Answers {
        text.push_str("\n\n");
        text.push_str(&crate::grafana::open(link).unwrap_or_else(|e| e));
    }
    text.push_str("\n\n");
    text.push_str(&if check.install_helps() {
        gettext("“Install Prometheus and Grafana…”, in the menu of the Grafana row of the Health page, installs them on this computer; “Check Prometheus and Grafana” gives the commands to do it by hand.")
    } else {
        crate::grafana::setup_help()
    });
    text
}

/// What “Check Prometheus and Grafana” says: what was found and, when
/// one is missing, how to install them by hand. Also shown again when the
/// confirmation of an installation is refused.
pub fn monitoring_explanation() -> String {
    let check = crate::monitoring::check(&crate::grafana::GrafanaConfig::load());
    let mut text = check.report();
    if !check.ok() {
        text.push_str("\n\n");
        text.push_str(&crate::grafana::setup_help());
        if check.install_helps() {
            text.push_str("\n\n");
            text.push_str(&gettext("Two ways to install them on this computer: the actions of the Grafana row, each after a confirmation that says what changes, or by hand with the commands below."));
            let native = crate::monitoring::repository_commands();
            if !native.is_empty() {
                text.push_str("\n\n");
                text.push_str(&crate::monitoring::repositories_title());
                text.push('\n');
                text.push_str(&native);
            }
            text.push_str("\n\n");
            text.push_str(&crate::monitoring::containers_title());
            text.push('\n');
            text.push_str(&crate::monitoring::container_commands());
        }
    }
    text
}

/// The facts that describe an installation in containers: on a remote
/// server, the facts of this computer are not read, and the Compose tool
/// is looked for when it runs.
fn container_facts(
    id: ActionId,
    facts: &zfs_core::monitoring::Facts,
) -> zfs_core::monitoring::Facts {
    zfs_core::monitoring::Facts {
        compose_installed: facts.compose_installed || id == ActionId::MonitoringInstall,
        ..facts.clone()
    }
}

/// Where the Grafana dashboard is saved by default.
fn default_dashboard_path() -> String {
    let dir = std::env::var("XDG_DOWNLOAD_DIR")
        .ok()
        .or_else(|| std::env::var("HOME").ok())
        .unwrap_or_else(|| ".".to_owned());
    format!("{dir}/zfs-toolbox-dashboard.json")
}

/// The Grafana dashboard (JSON), wired to the metrics of the exporter.
pub const GRAFANA_DASHBOARD: &str =
    include_str!("../../../data/grafana/zfs-toolbox-dashboard.json");

/// Runs an action that stays on this computer ([`ActionId::is_local`]).
/// Returns a translated message.
pub fn run_local(action: &Action, values: &Values) -> Result<String, String> {
    match (&action.subject, action.id) {
        (_, ActionId::GrafanaSave) => {
            let path = required(values, "path", &gettext("File"))?;
            let path = match path.strip_prefix("~/") {
                Some(rest) => format!("{}/{rest}", std::env::var("HOME").unwrap_or_default()),
                None => path,
            };
            std::fs::write(&path, GRAFANA_DASHBOARD).map_err(|e| format!("{path}: {e}"))?;
            Ok(gettext_f("Dashboard saved to {}. In Grafana: Dashboards, New, Import, then choose this file and the Prometheus data source.", &[&path]))
        }
        (Subject::Desktop { server, .. }, ActionId::DesktopFollow) => {
            crate::desktop::follow(server, true)
        }
        (Subject::Desktop { server, .. }, ActionId::DesktopUnfollow) => {
            crate::desktop::follow(server, false)
        }
        (_, ActionId::DesktopTest) => crate::desktop::test(),
        (
            Subject::Grafana {
                link: Some(link), ..
            },
            ActionId::GrafanaOpen,
        ) => {
            let check = crate::monitoring::check(&crate::grafana::GrafanaConfig::load());
            if check.ok() {
                crate::grafana::open(link)
            } else {
                Ok(monitoring_message(&check, link))
            }
        }
        (Subject::Grafana { server, .. }, ActionId::GrafanaSet) => crate::grafana::set(
            server,
            &crate::grafana::Edit {
                url: value(values, "url").to_owned(),
                instance: value(values, "instance").to_owned(),
                prometheus_url: value(values, "prometheus_url").to_owned(),
                check_at_start: value(values, "check_at_start") == "true",
            },
        ),
        (_, ActionId::MonitoringCheck) => Ok(monitoring_explanation()),
        (_, ActionId::MonitoringInstall) => match crate::monitoring::compose_tool() {
            Some(tool) => crate::monitoring::install(&tool, crate::monitoring::Shown::Quiet),
            None => Err(format!(
                "{}\n\n{}",
                gettext("No container tool (Podman or Docker with Compose) was found. Install one, then try again, or run these commands:"),
                crate::monitoring::container_commands()
            )),
        },
        (_, ActionId::DesktopStartHidden) => crate::desktop::set_start_hidden(value(values, "start_hidden") == "true"),
        (_, ActionId::Language) => {
            let code = value(values, "language");
            crate::i18n::set_language(code)?;
            Ok(language_saved(code))
        }
        _ => Err(gettext("This action runs on the server.")),
    }
}

/// The subject of “Language…”, with the choice saved now.
pub fn language_subject() -> Subject {
    Subject::Language {
        chosen: crate::i18n::chosen_language()
            .unwrap_or(crate::i18n::AUTOMATIC)
            .to_owned(),
    }
}

/// The choice of the language of the interface.
fn language_draft(chosen: &str) -> Draft {
    let mut options = vec![(
        crate::i18n::AUTOMATIC,
        gettext("Automatic (language of the system)"),
    )];
    options.extend(
        crate::i18n::LANGUAGES
            .iter()
            .map(|(code, name)| (*code, (*name).to_owned())),
    );
    draft(ActionId::Language, gettext("Language…"), gettext("The language of ZFS Toolbox for your user on this computer (window, terminal interface and desktop notifications). Automatic follows the language of the system, or English when ZFS Toolbox is not translated into it. It applies at the next start.")).fields(vec![
        choice("language", gettext("Language"), options, chosen),
    ])
}

/// What saving the language says, in the language chosen when known (the
/// interface itself changes at the next start).
pub fn language_saved(code: &str) -> String {
    match code {
        "fr" => "Langue enregistrée : français. Elle s'applique au prochain démarrage de ZFS Toolbox : quittez-le, puis rouvrez-le.".to_owned(),
        "en" => "Language saved: English. It applies at the next start of ZFS Toolbox: quit it, then open it again.".to_owned(),
        "de" => "Sprache gespeichert: Deutsch. Sie gilt ab dem nächsten Start von ZFS Toolbox: beenden Sie es und öffnen Sie es erneut.".to_owned(),
        "es" => "Idioma guardado: español. Se aplica en el próximo inicio de ZFS Toolbox: ciérrelo y vuelva a abrirlo.".to_owned(),
        _ => gettext("Language saved: the language of the system. It applies at the next start of ZFS Toolbox: quit it, then open it again."),
    }
}

fn parse_number(values: &Values, key: &str, label: &str) -> Result<u32, String> {
    value(values, key)
        .parse::<u32>()
        .map_err(|_| gettext_f("“{}” must be a whole number.", &[label]))
}

fn percent_value(values: &Values, key: &str, label: &str) -> Result<u8, String> {
    Ok(u8::try_from(parse_number(values, key, label)?).unwrap_or(u8::MAX))
}

fn parse_keep(values: &Values) -> Result<Keep, String> {
    Ok(Keep {
        frequent: parse_number(values, "keep_frequent", &gettext("Latest snapshots kept"))?,
        hourly: parse_number(values, "keep_hourly", &gettext("Hourly snapshots kept"))?,
        daily: parse_number(values, "keep_daily", &gettext("Daily snapshots kept"))?,
        weekly: parse_number(values, "keep_weekly", &gettext("Weekly snapshots kept"))?,
        monthly: parse_number(values, "keep_monthly", &gettext("Monthly snapshots kept"))?,
        yearly: parse_number(values, "keep_yearly", &gettext("Yearly snapshots kept"))?,
    })
}

fn interval_field(current: u32) -> Field {
    let mut options: Vec<(String, String)> = [
        (15, gettext("Every 15 minutes")),
        (30, gettext("Every 30 minutes")),
        (60, gettext("Every hour")),
        (240, gettext("Every 4 hours")),
        (720, gettext("Every 12 hours")),
        (1440, gettext("Every day")),
        (10080, gettext("Every week")),
    ]
    .into_iter()
    .map(|(v, l)| (v.to_string(), l))
    .collect();
    if !options.iter().any(|(v, _)| *v == current.to_string()) {
        options.push((current.to_string(), labels::interval(current)));
    }
    Field::new(
        "interval",
        gettext("Frequency"),
        FieldKind::Choice(options),
        current.to_string(),
    )
}

fn keep_fields(keep: &Keep) -> Vec<Field> {
    vec![
        with_help(
            text("keep_frequent", gettext("Latest snapshots kept"), keep.frequent.to_string()),
            gettext("Then the newest snapshot of each hour, day, week, month and year, as many as set below. Only the snapshots made by ZFS Toolbox (ztb-…) are removed, never held ones."),
        ),
        text("keep_hourly", gettext("Hourly snapshots kept"), keep.hourly.to_string()),
        text("keep_daily", gettext("Daily snapshots kept"), keep.daily.to_string()),
        text("keep_weekly", gettext("Weekly snapshots kept"), keep.weekly.to_string()),
        text("keep_monthly", gettext("Monthly snapshots kept"), keep.monthly.to_string()),
        text("keep_yearly", gettext("Yearly snapshots kept"), keep.yearly.to_string()),
    ]
}

fn snapshot_policy_draft(policy: Option<&SnapshotPolicy>, ask_dataset: bool) -> Draft {
    let default = SnapshotPolicy {
        dataset: String::new(),
        recursive: false,
        interval: 60,
        keep: Keep::default(),
        enabled: true,
    };
    let editing = policy.is_some();
    let policy = policy.unwrap_or(&default);
    let mut fields = Vec::new();
    if ask_dataset {
        fields.push(text("dataset", gettext("Dataset"), ""));
    }
    fields.push(toggle(
        "recursive",
        gettext("Also the datasets below"),
        policy.recursive,
    ));
    fields.push(interval_field(policy.interval));
    fields.extend(keep_fields(&policy.keep));
    let label = if editing {
        gettext("Change the schedule…")
    } else {
        gettext("Schedule snapshots…")
    };
    draft(
        ActionId::AutoSnapshotSet,
        label,
        gettext("Takes snapshots automatically and removes the old ones by the retention rules. The schedule runs on the server, even when the application is closed."),
    )
    .fields(fields)
}

fn replication_draft(job: Option<&Replication>, ask_source: bool) -> Draft {
    let mut fields = Vec::new();
    if job.is_none() {
        fields.push(with_help(
            text("name", gettext("Name"), ""),
            gettext("Letters, digits, - _ and ., e.g. home-to-nas."),
        ));
    }
    if ask_source {
        fields.push(text("source", gettext("Source dataset"), ""));
    }
    let keep = job.map_or_else(Keep::default, |j| j.keep);
    fields.extend([
        with_help(
            text("target", gettext("Target dataset"), job.map_or("", |j| &j.target)),
            gettext("Created by the first transfer; it must not exist yet."),
        ),
        with_help(
            text("host", gettext("Target server"), job.and_then(|j| j.host.clone()).unwrap_or_default()),
            gettext("Empty for this server. Otherwise the agent connects with SSH as root, with the key below; connect once by hand to accept the server's key."),
        ),
        text("user", gettext("SSH user"), job.and_then(|j| j.user.clone()).unwrap_or_default()),
        text("port", gettext("SSH port"), job.and_then(|j| j.port).map(|p| p.to_string()).unwrap_or_default()),
        text("identity", gettext("SSH key"), job.and_then(|j| j.identity.clone()).unwrap_or_default()),
        toggle("recursive", gettext("Also the datasets below"), job.is_some_and(|j| j.recursive)),
        with_help(
            toggle("raw", gettext("Send encrypted data as is (raw)"), job.is_none_or(|j| j.raw)),
            gettext("The target receives the data encrypted and never needs the key."),
        ),
        interval_field(job.map_or(60, |j| j.interval)),
    ]);
    let mut keep_fields = keep_fields(&keep);
    keep_fields[0].help = Some(gettext(
        "Retention of the snapshots on the target, by the same rules as the schedules.",
    ));
    fields.extend(keep_fields);
    let label = if job.is_some() {
        gettext("Change the replication…")
    } else {
        gettext("Replicate…")
    };
    draft(
        ActionId::ReplicationSet,
        label,
        gettext("Sends the snapshots of the dataset to another dataset, on this server or another one, then only the changes. Interrupted transfers resume."),
    )
    .fields(fields)
}

/// Placeholder values used to check whether an action is possible before
/// the user types anything.
/// The description of a property change: what the property is, and
/// that the value is kept.
fn property_edit_description(scope: Scope, name: &str) -> String {
    let mut text = gettext_f("Changes the property “{}”.", &[name]);
    if let Some(description) = propinfo::description(scope, name) {
        text = format!("{text} {description}");
    }
    let editable = zfs_core::propinfo::Editable::Yes;
    format!("{text}\n{}", propinfo::editable_text(scope, editable))
}

/// The value of a property: a list when its values are known, text
/// otherwise, with the accepted values underneath.
fn property_value_field(scope: Scope, property: &Property) -> Field {
    let info = zfs_core::propinfo::info(scope, &property.name);
    match info.and_then(|i| i.values.choices()) {
        Some(choices) => {
            let mut options: Vec<(&str, String)> =
                choices.iter().map(|c| (*c, (*c).to_owned())).collect();
            // A value outside the list (newer OpenZFS) stays selectable.
            if !choices.contains(&property.value.as_str()) {
                options.insert(0, (property.value.as_str(), property.value.clone()));
            }
            choice("value", gettext("Value"), options, &property.value)
        }
        None => {
            let field = text("value", gettext("Value"), property.value.clone());
            match info {
                Some(info) => with_help(field, propinfo::values_text(info.values)),
                None => field,
            }
        }
    }
}

fn sample(field: &Field) -> String {
    if !field.default.is_empty() {
        return field.default.clone();
    }
    match (&field.kind, field.key) {
        (FieldKind::Secret { .. }, _) => "sample-passphrase".into(),
        (_, "layout") => "sdz".into(),
        (_, "new_device" | "device") => "sdz".into(),
        (_, "permissions") => "snapshot".into(),
        (_, "size") => "1G".into(),
        (_, "value") => "1".into(),
        (_, "property") => "comment".into(),
        (_, "name" | "pool" | "tag" | "target" | "new_name" | "dataset") => "sample".into(),
        (_, "source") => "sample-source".into(),
        (_, "url") => "https://example.org/".into(),
        (_, "server_path" | "local_path") => "/var/tmp/sample.zfs".into(),
        // Optional fields stay empty.
        _ => String::new(),
    }
}

// ----- The catalog -------------------------------------------------------

pub(crate) struct Draft {
    id: ActionId,
    label: String,
    description: String,
    fields: Vec<Field>,
    confirm_name: Option<String>,
}

pub(crate) fn draft(id: ActionId, label: String, description: String) -> Draft {
    Draft {
        id,
        label,
        description,
        fields: Vec::new(),
        confirm_name: None,
    }
}

impl Draft {
    pub(crate) fn fields(mut self, fields: Vec<Field>) -> Self {
        self.fields = fields;
        self
    }

    pub(crate) fn confirm(mut self, name: &str) -> Self {
        self.confirm_name = Some(name.to_owned());
        self
    }
}

/// Why the value of this property cannot be changed, if it cannot.
fn not_editable(subject: &Subject, id: ActionId) -> Result<(), String> {
    match subject {
        Subject::Property {
            is_pool, property, ..
        } if id == ActionId::PropertyEdit => {
            let scope = if *is_pool {
                Scope::Pool
            } else {
                Scope::Dataset
            };
            propinfo::not_editable_reason(scope, &property.name).map_or(Ok(()), Err)
        }
        _ => Ok(()),
    }
}

/// Every action offered on a subject, in display order, with whether the
/// server allows it.
pub fn actions(subject: &Subject, caps: &Capabilities) -> Vec<Action> {
    let drafts = drafts(subject);
    drafts
        .into_iter()
        .map(|d| {
            if d.id.is_local() {
                let availability = match d.id {
                    ActionId::GrafanaSave
                    | ActionId::GrafanaSet
                    | ActionId::MonitoringCheck
                    | ActionId::MonitoringInstall
                    | ActionId::DesktopStartHidden
                    | ActionId::Language => Ok(()),
                    ActionId::GrafanaOpen => match subject {
                        Subject::Grafana { link: Some(_), .. } => Ok(()),
                        _ => Err(gettext(
                            "Set the address of Grafana first (Grafana address…).",
                        )),
                    },
                    _ => crate::desktop::unavailable_reason().map_or(Ok(()), Err),
                };
                return Action {
                    id: d.id,
                    subject: subject.clone(),
                    label: d.label,
                    description: d.description,
                    fields: d.fields,
                    class: OperationClass::Read,
                    confirm_name: d.confirm_name,
                    availability,
                };
            }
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
            let request = build(d.id, subject, &d.fields, &samples);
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
                availability: availability.and(not_editable(subject, d.id)),
            }
        })
        .collect()
}

/// “Create a dataset or zvol” for the button of the Datasets page: the
/// parent is chosen in the form among the filesystems where creating is
/// allowed, starting with `current` (the selected dataset, or the
/// filesystem holding a selected volume), else the first pool.
pub fn create_dataset(
    datasets: &[Dataset],
    current: Option<&str>,
    caps: &Capabilities,
) -> Option<Action> {
    let creation = |dataset: &Dataset| {
        actions(&Subject::Dataset(Box::new(dataset.clone())), caps)
            .into_iter()
            .find(|a| a.id == ActionId::DatasetCreate)
    };
    let filesystems: Vec<(&Dataset, Action)> = datasets
        .iter()
        .filter(|d| d.kind == DatasetKind::Filesystem)
        .filter_map(|d| creation(d).map(|a| (d, a)))
        .collect();
    let allowed: Vec<&(&Dataset, Action)> = filesystems
        .iter()
        .filter(|(_, a)| a.is_available())
        .collect();
    // Nowhere allowed: the action is shown with the reason.
    let Some(first) = allowed.first() else {
        let (_, mut action) = filesystems.into_iter().next()?;
        action.label = gettext("Create a dataset or zvol…");
        return Some(action);
    };
    let current = current.map(|name| match datasets.iter().find(|d| d.name == name) {
        Some(d) if d.kind != DatasetKind::Filesystem => {
            name.rsplit_once('/').map_or(name, |(parent, _)| parent)
        }
        _ => name,
    });
    let (parent, action) = current
        .and_then(|name| allowed.iter().find(|(d, _)| d.name == name))
        .unwrap_or(first);
    let mut action = action.clone();
    action.label = gettext("Create a dataset or zvol…");
    action.description = gettext("Creates a filesystem or a volume (zvol) inside the chosen filesystem, with its properties. Properties left on “Inherited” take the value of the parent, or the default.");
    let options = allowed
        .iter()
        .map(|(d, _)| (d.name.as_str(), d.name.clone()))
        .collect();
    let mut field = with_help(
        choice("parent", gettext("Inside"), options, &parent.name),
        gettext("The filesystem that will hold the new dataset."),
    );
    field.default = parent.name.clone();
    action.fields.insert(0, field);
    Some(action)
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
                unicode_field("utf8only", true),
                unicode_field("normalization", true),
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
            draft(Events, gettext("Recent events"), gettext("Shows the recent events of the ZFS module (zpool events): errors, device changes, scrubs.")),
            draft(LabelClear, gettext("Erase a ZFS label…"), gettext("Removes the ZFS label of a device that no longer belongs to an imported pool, so that it can be reused. Use it only on a device you are sure about.")).fields(vec![
                with_help(text("device", gettext("Device"), ""), gettext("e.g. /dev/disk/by-id/ata-…")),
                toggle("force", gettext("Force (label of an exported or foreign pool)"), false),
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
                draft(PoolHistory, gettext("History"), gettext("Shows every command that changed the pool since its creation (zpool history), with who ran it.")),
                draft(PoolIostat, gettext("I/O statistics"), gettext("Shows the operations and bandwidth of every device since the pool was imported (zpool iostat -v).")),
                draft(Checkpoint, gettext("Create a checkpoint"), gettext("Records the whole state of the pool, to go back to it before a risky change (zpool import --rewind-to-checkpoint). Space held by the checkpoint is not freed, and devices cannot be removed while it exists.")),
                draft(CheckpointDiscard, gettext("Discard the checkpoint"), gettext("Removes the checkpoint and frees the space it holds. The pool can no longer go back to it.")),
                draft(PoolInitialize, gettext("Initialize…"), gettext("Writes to the unallocated space of every device, to avoid the first-write penalty of some virtual or thin-provisioned disks.")).fields(vec![
                    choice("action", gettext("Action"), vec![
                        ("start", gettext("Start or resume")),
                        ("suspend", gettext("Suspend")),
                        ("cancel", gettext("Cancel")),
                    ], "start"),
                ]),
                draft(PoolUpgrade, gettext("Enable all features…"), gettext("Enables every feature supported by this version of OpenZFS (zpool upgrade). Systems with an older OpenZFS can then no longer import the pool, and this cannot be undone.")).confirm(name),
                draft(Split, gettext("Split the mirrors…"), gettext("Detaches one disk of every mirror into a new pool, left exported, holding a copy of the data. The pool keeps the other disks and loses that redundancy.")).fields(vec![
                    text("new_pool", gettext("New pool"), format!("{name}-split")),
                ]).confirm(name),
                draft(Reguid, gettext("New identifier…"), gettext("Gives the pool a new unique identifier (zpool reguid), for instance after cloning its disks. Replication bases are kept.")).confirm(name),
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
                draft(DeviceInitialize, gettext("Initialize…"), gettext("Writes to the unallocated space of this device, to avoid the first-write penalty of some virtual or thin-provisioned disks.")).fields(vec![
                    choice("action", gettext("Action"), vec![
                        ("start", gettext("Start or resume")),
                        ("suspend", gettext("Suspend")),
                        ("cancel", gettext("Cancel")),
                    ], "start"),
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
        Subject::Snapshot {
            name,
            holds,
            earlier,
            encrypted,
            peers,
        } => {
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
                draft(Diff, gettext("Changes since this snapshot…"), gettext("Lists the files created (+), removed (-), modified (M) or renamed (R) since this snapshot (zfs diff).")).fields(vec![
                    with_help(text("other", gettext("Up to the snapshot"), ""), gettext("Empty: up to the current state.")),
                ]),
                draft(Bookmark, gettext("Bookmark…"), gettext("Creates a bookmark of this snapshot: it takes no space, survives the snapshot and can still serve as the base of an incremental send.")).fields(vec![
                    text("name", gettext("Name"), short),
                ]),
                crate::sendrecv::send_draft(name, earlier, *encrypted, peers),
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
            let scope = if *is_pool { Scope::Pool } else { Scope::Dataset };
            let mut list = vec![draft(PropertyEdit, gettext("Change the value…"), property_edit_description(scope, &property.name)).fields(vec![
                property_value_field(scope, property),
            ])];
            if !is_pool && property.source == Source::Local {
                list.push(draft(PropertyInherit, gettext("Inherit…"), gettext("Removes the local value: the property takes the value of the parent, or the default.")).fields(vec![
                    toggle("recursive", gettext("Also below"), false),
                ]));
            }
            list
        }
        Subject::Tunable(tunable) => vec![draft(TunableEdit, gettext("Change the value…"), gettext("Changes the module parameter now. Kept at every boot, it is written to /etc/modprobe.d/zfs-toolbox.conf; with the root on ZFS, also rebuild the initramfs (update-initramfs -u or dracut -f).")).fields(vec![
            text("value", gettext("Value"), tunable.value.clone()),
            toggle("persist", gettext("Also at every boot"), false),
        ])],
        Subject::Automation { notify, webhook } => {
            let on = match notify.on {
                NotifyOn::Never => "never",
                NotifyOn::Changes => "changes",
                NotifyOn::Always => "always",
            };
            let mut list = vec![
                draft(AutomationRun, gettext("Run now"), gettext("Starts the agent at once instead of waiting for its next run (every 15 minutes). The results appear here when it is done.")),
                snapshot_policy_draft(None, true),
                replication_draft(None, true),
                draft(NotifySet, gettext("Notifications…"), gettext("Sends a report by e-mail (with the server's sendmail) and to the webhook, if any.")).fields(vec![
                    choice("on", gettext("Send"), vec![
                        ("changes", gettext("When a job fails or a problem appears, and when it is resolved")),
                        ("always", gettext("After every run")),
                        ("never", gettext("Never")),
                    ], on),
                    text("email", gettext("E-mail address"), notify.email.clone().unwrap_or_default()),
                ]),
                draft(NotifyTest, gettext("Send a test message"), gettext("Sends a test message now, by e-mail and to the webhook, to check that the notifications reach you.")),
                draft(WebhookSet, if *webhook { gettext("Change the webhook…") } else { gettext("Set a webhook…") }, gettext("The report is also posted as JSON to this address (Slack, Mattermost, Teams, Gotify…). It is stored readable by root only.")).fields(vec![
                    secret("url", gettext("Address (URL)"), false),
                ]),
            ];
            if *webhook {
                list.push(draft(WebhookRemove, gettext("Remove the webhook"), gettext("Stops sending the reports to the webhook.")));
            }
            list
        }
        Subject::Exporter(status) => {
            let start = draft(ExporterStart, if status.active { gettext("Change the address…") } else { gettext("Start…") }, gettext("Serves the metrics in the Prometheus format, now and at every boot. Keep 127.0.0.1 to read them from this server only (through a reverse proxy or node_exporter); 0.0.0.0 or [::] makes them reachable from the network, which reveals the layout of the server.")).fields(vec![
                with_help(text("listen", gettext("Address and port"), status.listen.clone()), gettext("For example 127.0.0.1:9811, 0.0.0.0:9811 or [::]:9811.")),
            ]);
            let grafana = draft(GrafanaSave, gettext("Save the Grafana dashboard…"), gettext("Writes the ZFS Toolbox dashboard for Grafana on this computer: import it in Grafana (Dashboards, New, Import) and choose the Prometheus data source that collects this exporter.")).fields(vec![
                text("path", gettext("File"), default_dashboard_path()),
            ]);
            if status.active || status.enabled {
                vec![start, draft(ExporterStop, gettext("Stop"), gettext("Stops serving the metrics, now and at boot. Monitoring that relies on them will report the server as down.")), grafana]
            } else {
                vec![start, grafana]
            }
        }
        Subject::Alerts(alerts) => vec![
            draft(AlertsSet, gettext("Change the checks…"), gettext("At every run (every 15 minutes), the agent checks the pools and reports a problem when it appears and when it is resolved: by e-mail and webhook (Notifications) and on the desktops that follow this server. Turning a check off is a sensitive change.")).fields(vec![
                toggle("pool_health", gettext("A pool is not ONLINE"), alerts.pool_health),
                toggle("device_errors", gettext("Disk errors or data errors"), alerts.device_errors),
                with_help(text("space_warning", gettext("Usable space used from which a warning is sent (%)"), alerts.space_warning.to_string()), gettext("For each pool, the space its datasets can use (AVAIL of the root dataset, reservations of volumes counted as used), and for each dataset limited by its own quota. Recommended: 80% (past it, ZFS gets slower and little room is left to react). 0 turns the warning off.")),
                with_help(text("space_critical", gettext("Usable space used from which a critical alert is sent (%)"), alerts.space_critical.to_string()), gettext("Must be above the warning. Recommended: 90% (writes fail once nothing is left). 0 turns it off.")),
                with_help(text("capacity", gettext("Raw fill of the pool from which it is reported (%)"), alerts.capacity.to_string()), gettext("CAP of zpool list: the blocks really written, without reservations. 0 turns the check off.")),
                with_help(text("scrub_days", gettext("Days without a scrub before a pool is reported"), alerts.scrub_days.to_string()), gettext("0 turns the check off. A pool never scrubbed is reported once the agent has known it for that long.")),
            ]),
        ],
        Subject::Grafana { url, instance, prometheus_url, check_at_start, local, facts, .. } => {
            let list = vec![
            draft(GrafanaOpen, gettext("Open Grafana"), gettext("Opens the ZFS Toolbox dashboard of this server in the browser of this computer: the history of its pools, disks, scrubs, space, snapshots, ARC and jobs.")),
            draft(GrafanaSet, gettext("Grafana address…"), gettext("Where this computer opens Grafana, for every server, and which instance of the dashboard shows this one. Stored for the user of this session.")).fields(vec![
                with_help(text("url", gettext("Address of Grafana"), if url.is_empty() { crate::grafana::EXAMPLE_URL.to_owned() } else { url.clone() }), gettext_f("For example {} (the example stack), or the address of the dashboard itself. Empty: removes the link.", &[crate::grafana::EXAMPLE_URL])),
                with_help(text("instance", gettext("Instance of this server"), instance.clone()), gettext("The Prometheus target of this server's exporter, for example nas.example.org:9811, as listed in the dashboard's Instance menu. Empty: every server.")),
                with_help(text("prometheus_url", gettext("Address of Prometheus"), prometheus_url.clone()), gettext_f("Checked with Grafana before opening it. For example {} (the example stack).", &[crate::grafana::EXAMPLE_PROMETHEUS_URL])),
                with_help(toggle("check_at_start", gettext("Check Prometheus and Grafana at start-up"), *check_at_start), gettext("When ZFS Toolbox opens its window, says if one of them does not answer, and offers to install them.")),
            ]),
            draft(MonitoringCheck, gettext("Check Prometheus and Grafana"), gettext("Says whether Prometheus and Grafana answer at their addresses, and how to install or start them otherwise.")),
            draft(MonitoringPackages, gettext("Install from the repositories…"), crate::monitoring::native_description(facts, zfs_core::monitoring::Plan::repository_needed(facts).is_some())),
            {
                // Podman is installed first, by the helper, when no
                // Compose tool is found on this computer.
                let id = if *local && !facts.compose_installed { ContainerTool } else { MonitoringInstall };
                draft(id, gettext("Install in containers…"), crate::monitoring::container_description(&container_facts(id, facts)))
            },
            draft(GrafanaSave, gettext("Save the Grafana dashboard…"), gettext("Writes the ZFS Toolbox dashboard for Grafana on this computer: import it in Grafana (Dashboards, New, Import) and choose the Prometheus data source that collects this exporter.")).fields(vec![
                text("path", gettext("File"), default_dashboard_path()),
            ]),
            ];
            list
        }
        Subject::Desktop { followed, active, start_hidden, .. } => {
            let mut list = Vec::new();
            if *followed {
                list.push(draft(DesktopUnfollow, gettext("Stop the notifications"), gettext("This computer no longer shows the problems of this server.")));
            }
            if !*followed || !*active {
                list.push(draft(DesktopFollow, gettext("Show on this desktop"), gettext("Shows a notification on this computer when a problem of this server appears or is resolved (failed job, health alert, server unreachable), even when the window of ZFS Toolbox is closed. A user timer checks every 5 minutes; for a remote server, it reads the agent's state over SSH. ZFS Toolbox then stays in the notification area and starts there at login: right-click its icon to open the window or to quit. Quitting keeps the notifications; “Quit and stop the desktop notifications”, in its menu or the menu of its icon, pauses them until ZFS Toolbox is opened again. The agents and the metrics exporters of the servers keep running.")));
            }
            list.push(draft(DesktopTest, gettext("Show a test notification"), gettext("Shows a notification now on this computer.")));
            list.push(draft(DesktopStartHidden, gettext("Start-up…"), gettext("How ZFS Toolbox starts when you open it: with its window, or only in the notification area (click its icon to open the window). In the notification area only, a server must be followed by this desktop and the desktop must have a notification area; otherwise the window opens.")).fields(vec![
                toggle("start_hidden", gettext("Start in the notification area only"), *start_hidden),
            ]));
            list
        }
        Subject::Language { chosen } => vec![language_draft(chosen)],
        Subject::SnapshotPolicy(policy) => vec![
            snapshot_policy_draft(Some(policy), false),
            if policy.enabled {
                draft(AutoSnapshotToggle, gettext("Pause"), gettext("Stops taking and removing snapshots until the schedule is resumed. Existing snapshots stay."))
            } else {
                draft(AutoSnapshotToggle, gettext("Resume"), gettext("Takes and removes snapshots again."))
            },
            draft(AutoSnapshotRemove, gettext("Remove the schedule…"), gettext("Stops the automatic snapshots of this dataset. Existing snapshots stay; destroy them by hand if needed.")).confirm(&policy.dataset),
        ],
        Subject::Replication(job) => vec![
            replication_draft(Some(job), false),
            if job.enabled {
                draft(ReplicationToggle, gettext("Pause"), gettext("Stops the transfers until the replication is resumed."))
            } else {
                draft(ReplicationToggle, gettext("Resume"), gettext("Sends the changes again."))
            },
            draft(ReplicationRemove, gettext("Remove the replication…"), gettext("Stops the transfers. The target and its snapshots stay. The hold ztb-repl-… that protects the last snapshot sent stays too: release it from the snapshot's menu to let retention remove it.")).confirm(&job.name),
        ],
    }
}

/// A field for a dataset property of a new dataset: a list when its
/// values can be listed, text otherwise. Empty means inherited.
fn property_field(name: &'static str, label: String) -> Field {
    let create_only = zfs_core::propinfo::info(Scope::Dataset, name)
        .is_some_and(|i| i.editable == zfs_core::propinfo::Editable::CreateOnly);
    let mut field = match propinfo::creation_choices(name) {
        Some(list) => {
            // volblocksize is not inherited: empty is the default.
            let empty = if name == "volblocksize" {
                gettext("Default")
            } else {
                gettext("Inherited")
            };
            let mut options = vec![(String::new(), empty)];
            let mut default = String::new();
            // Asked for only once “Encrypt” is on: an algorithm is chosen.
            if name == "encryption" {
                options.clear();
                default = "aes-256-gcm".to_owned();
            }
            options.extend(list.into_iter().map(|v| {
                let label = propinfo::creation_choice_label(name, &v);
                (v, label)
            }));
            let mut field = Field::new(name, label, FieldKind::Choice(options), default);
            field.help = Some(name.to_owned());
            field
        }
        None => {
            let values = zfs_core::propinfo::info(Scope::Dataset, name)
                .map(|i| propinfo::values_text(i.values))
                .unwrap_or_default();
            with_help(
                text(name, label, ""),
                gettext_f("{} · {} Empty: inherited.", &[name, &values]),
            )
        }
    };
    field.property = true;
    let mut info = propinfo::tooltip(Scope::Dataset, name).unwrap_or_default();
    if create_only {
        info = format!(
            "{info}\n{}",
            gettext("Chosen at creation, cannot be changed afterwards.")
        );
    }
    field.info = Some(info);
    field
}

/// `normalization` or `utf8only` of a new dataset, or of the root
/// dataset of a new pool (`pool`: empty means the default, not inherited),
/// with the recommendation formD under it.
fn unicode_field(name: &'static str, pool: bool) -> Field {
    let label = match name {
        "normalization" => gettext("Unicode normalization"),
        _ => gettext("UTF-8 names only"),
    };
    let mut field = property_field(name, label);
    if pool {
        if let FieldKind::Choice(options) = &mut field.kind {
            if let Some(first) = options.first_mut() {
                first.1 = gettext("Default");
            }
        }
    }
    field.help = Some(match name {
        "normalization" => gettext("normalization · formD recommended with utf8only=on (é composed or decomposed is the same file). Fixed at creation."),
        _ => gettext("utf8only · on, with formD as normalization, is recommended for shares (Samba, NFS). Fixed at creation."),
    });
    field
}

/// A normalization other than none needs utf8only on: ZFS refuses the
/// creation otherwise.
fn check_unicode(values: &Values) -> Result<(), String> {
    let normalization = value(values, "normalization");
    if !normalization.is_empty() && normalization != "none" && value(values, "utf8only") == "off" {
        return Err(gettext(
            "A normalization other than none needs utf8only=on: choose on for utf8only.",
        ));
    }
    Ok(())
}

fn in_section(mut field: Field, title: String) -> Field {
    field.section = Some(title);
    field
}

fn for_filesystems(field: Field) -> Field {
    when(field, "kind", "filesystem")
}

fn for_volumes(field: Field) -> Field {
    when(field, "kind", "volume")
}

/// The fields of “Create a dataset”: the type and name, then every
/// property that can be given at creation, by theme.
fn create_fields() -> Vec<Field> {
    let p = property_field;
    let fs = for_filesystems;
    let vol = for_volumes;
    vec![
        with_help(
            text("name", gettext("Name"), ""),
            gettext("Below this dataset; a/b also creates the missing a."),
        ),
        choice(
            "kind",
            gettext("Type"),
            vec![
                ("filesystem", gettext("Filesystem")),
                ("volume", gettext("Volume (zvol)")),
            ],
            "filesystem",
        ),
        vol(with_help(text("size", gettext("Size"), ""), gettext("e.g. 20G"))),
        vol(with_help(
            toggle("sparse", gettext("Thin provisioning"), false),
            gettext("Takes space only as data is written (zfs create -s); otherwise the whole size is reserved."),
        )),
        fs(with_help(
            p("mountpoint", gettext("Mount point")),
            gettext("mountpoint · A path, none or legacy. Empty: inherited (below the mount point of the parent)."),
        )),
        fs(p("canmount", gettext("Can be mounted"))),
        // ----- Data.
        in_section(p("compression", gettext("Compression")), gettext("Data")),
        fs(p("recordsize", gettext("Record size"))),
        vol(p("volblocksize", gettext("Volume block size"))),
        p("checksum", gettext("Checksum")),
        p("dedup", gettext("Deduplication")),
        p("copies", gettext("Copies")),
        p("sync", gettext("Synchronous writes")),
        p("logbias", gettext("Log bias")),
        p("redundant_metadata", gettext("Redundant metadata")),
        fs(p("special_small_blocks", gettext("Small blocks on the special device"))),
        p("primarycache", gettext("Memory cache (ARC)")),
        p("secondarycache", gettext("Cache device (L2ARC)")),
        p("readonly", gettext("Read-only")),
        // ----- Files.
        fs(in_section(p("atime", gettext("Access time")), gettext("Files"))),
        fs(p("relatime", gettext("Relative access time"))),
        fs(p("xattr", gettext("Extended attributes"))),
        fs(p("acltype", gettext("Access control lists"))),
        fs(p("aclinherit", gettext("ACL inheritance"))),
        fs(p("aclmode", gettext("ACL mode"))),
        fs(p("dnodesize", gettext("Dnode size"))),
        fs(p("exec", gettext("Programs can run"))),
        fs(p("setuid", gettext("Setuid"))),
        fs(p("devices", gettext("Device files"))),
        fs(p("snapdir", gettext("Snapshot directory (.zfs)"))),
        fs(p("casesensitivity", gettext("Case sensitivity"))),
        fs(unicode_field("utf8only", false)),
        fs(unicode_field("normalization", false)),
        fs(p("sharenfs", gettext("NFS sharing"))),
        fs(p("sharesmb", gettext("SMB sharing"))),
        // ----- Volume.
        vol(in_section(p("volmode", gettext("Volume mode")), gettext("Volume"))),
        vol(p("snapdev", gettext("Snapshot devices"))),
        // ----- Space.
        fs(in_section(p("quota", gettext("Quota")), gettext("Space"))),
        fs(p("refquota", gettext("Quota of the dataset itself"))),
        in_section(p("reservation", gettext("Reservation")), gettext("Space")),
        p("refreservation", gettext("Reservation of the dataset itself")),
        fs(p("filesystem_limit", gettext("Maximum number of datasets"))),
        p("snapshot_limit", gettext("Maximum number of snapshots")),
        // ----- Encryption.
        in_section(
            with_help(
                toggle("encrypt", gettext("Encrypt"), false),
                gettext("Off: the dataset inherits the encryption of the parent, if any."),
            ),
            gettext("Encryption"),
        ),
        when(p("encryption", gettext("Algorithm")), "encrypt", "true"),
        when(
            {
                let mut field = choice(
                    "keyformat",
                    gettext("Key"),
                    vec![
                        ("passphrase", gettext("Passphrase")),
                        ("hex", gettext("Hex key, file on the server")),
                        ("raw", gettext("Raw key, file on the server")),
                    ],
                    "passphrase",
                );
                field.property = true;
                field.help = Some("keyformat".into());
                field.info = propinfo::tooltip(Scope::Dataset, "keyformat");
                field
            },
            "encrypt",
            "true",
        ),
        when_any(
            when(secret("passphrase", gettext("Passphrase"), true), "encrypt", "true"),
            "keyformat",
            &["passphrase"],
        ),
        when_any(
            when(
                with_help(
                    text("keylocation", gettext("Key file"), ""),
                    gettext("keylocation · Path on the server (/root/keys/data.key) or https://…. The key must already be there."),
                ),
                "encrypt",
                "true",
            ),
            "keyformat",
            &["hex", "raw"],
        ),
        // ----- Others.
        in_section(
            with_help(
                text("properties", gettext("Other properties"), ""),
                gettext("name=value pairs separated by spaces, e.g. com.example:backup=daily."),
            ),
            gettext("Others"),
        ),
    ]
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
                gettext("Creates a filesystem or a volume (zvol) inside this dataset, with its properties. Properties left on “Inherited” take the value of the parent, or the default."),
            )
            .fields(create_fields()),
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
    list.push(snapshot_policy_draft(None, false));
    list.push(replication_draft(None, false));
    list.push(draft(
        BookmarkList,
        gettext("Bookmarks"),
        gettext("Lists the bookmarks of this dataset."),
    ));
    list.push(
        draft(
            BookmarkDestroy,
            gettext("Destroy a bookmark…"),
            gettext("Destroys a bookmark. An incremental send that relies on it will need another base."),
        )
        .fields(vec![text("name", gettext("Bookmark"), "")]),
    );
    list.push(
        draft(
            Userspace,
            gettext("Space by user…"),
            gettext("Shows the space used by each user, group or project, and their quotas (zfs userspace)."),
        )
        .fields(vec![choice(
            "kind",
            gettext("By"),
            vec![
                ("user", gettext("User")),
                ("group", gettext("Group")),
                ("project", gettext("Project")),
            ],
            "user",
        )]),
    );
    list.push(draft(
        AllowList,
        gettext("Delegated permissions"),
        gettext("Shows which users and groups may act on this dataset without administrator rights (zfs allow)."),
    ));
    let delegation_fields = || {
        vec![
            choice(
                "who",
                gettext("To"),
                vec![
                    ("user", gettext("User")),
                    ("group", gettext("Group")),
                    ("everyone", gettext("Everyone")),
                ],
                "user",
            ),
            text("name", gettext("User or group name"), ""),
            with_help(
                text("permissions", gettext("Permissions"), ""),
                gettext("Separated by commas, e.g. snapshot,mount,send,hold or compression; @name for a permission set."),
            ),
            choice(
                "scope",
                gettext("Applies to"),
                vec![
                    ("both", gettext("This dataset and those below")),
                    ("local", gettext("This dataset only")),
                    ("descendants", gettext("Only the datasets below")),
                ],
                "both",
            ),
        ]
    };
    list.push(
        draft(
            Allow,
            gettext("Delegate permissions…"),
            gettext("Lets a user or a group run some zfs commands on this dataset without administrator rights (zfs allow). ZFS Toolbox then runs them directly, without the helper."),
        )
        .fields(delegation_fields()),
    );
    list.push(
        draft(
            Unallow,
            gettext("Remove delegated permissions…"),
            gettext("Takes back permissions given with zfs allow."),
        )
        .fields(delegation_fields()),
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
    list.extend(crate::sendrecv::dataset_drafts(dataset));
    list
}

/// The transfer that an action asks for, checked; `None` when the action
/// is an ordinary request (a size estimate, abandoning a transfer...).
/// `servers` are the servers of the list.
pub fn transfer_job(
    action: &Action,
    values: &Values,
    servers: &[zfs_core::server::Server],
) -> Result<Option<zfs_core::transfer::Job>, String> {
    if !action.id.is_transfer() || matches!(action.request(values)?, Request::SendEstimate { .. }) {
        return Ok(None);
    }
    crate::sendrecv::job(&action.subject, action.id, values, Some(servers)).map(Some)
}

/// Longest output shown in a window; the rest is cut.
pub const MAX_OUTPUT_LINES: usize = 2000;

/// Whether the result of a request is shown to the user, rather than
/// only reported as done: reading requests, `zfs diff` and the
/// notification test.
pub fn shows_output(request: &Request) -> bool {
    match request {
        Request::Ping {} => false,
        Request::NotifyTest {}
        | Request::Diff { .. }
        | Request::MonitoringInstall { .. }
        | Request::ContainerToolInstall { .. } => true,
        other => other.class() == OperationClass::Read,
    }
}

/// What follows a request that succeeded, on this computer: once
/// Prometheus and Grafana are installed, Grafana's address is set when
/// none is.
pub fn after_success(request: &Request, output: &str) {
    if matches!(request, Request::MonitoringInstall { .. }) {
        crate::monitoring::after_native_install(output);
    }
}

/// The lines to show for the result of a request (see [`shows_output`]).
pub fn output_lines(request: &Request, output: &str) -> Vec<String> {
    if matches!(request, Request::ImportList {}) {
        return import_list_lines(output);
    }
    if matches!(request, Request::SendEstimate { .. }) {
        return crate::sendrecv::estimate_lines(output);
    }
    if matches!(request, Request::MonitoringInstall { .. }) {
        return crate::monitoring::native_report_lines(output);
    }
    if matches!(request, Request::ContainerToolInstall { .. }) {
        return crate::monitoring::container_tool_report_lines(output);
    }
    let mut lines: Vec<String> = output
        .trim_end()
        .lines()
        .map(|l| l.replace('\t', "    "))
        .collect();
    if lines.iter().all(|l| l.trim().is_empty()) {
        return vec![gettext("Nothing to show.")];
    }
    if lines.len() > MAX_OUTPUT_LINES {
        let hidden = (lines.len() - MAX_OUTPUT_LINES).to_string();
        lines.truncate(MAX_OUTPUT_LINES);
        lines.push(gettext_f("… {} more lines not shown.", &[&hidden]));
    }
    lines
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
            quota: None,
            refquota: None,
            resume_token: None,
        }
    }

    fn property_action(name: &str, value: &str, used: Option<u64>) -> Action {
        let subject = Subject::Property {
            target: "tank/home".into(),
            is_pool: false,
            property: Property {
                name: name.into(),
                value: value.into(),
                source: Source::Local,
            },
            used,
        };
        actions(&subject, &helper_caps())
            .into_iter()
            .find(|a| a.id == ActionId::PropertyEdit)
            .unwrap()
    }

    #[test]
    fn property_changes_are_assessed() {
        // A known list of values is offered as a choice.
        let readonly = property_action("readonly", "off", None);
        assert!(matches!(readonly.fields[0].kind, FieldKind::Choice(_)));
        assert_eq!(readonly.class, OperationClass::Standard);
        let mut values = readonly.defaults();
        assert!(readonly.assessment(&values).is_none());
        assert_eq!(readonly.confirm_for(&values), None);
        // Read-only from now on: sensitive, the name must be typed.
        values.insert("value", "on".into());
        assert_eq!(readonly.class_for(&values), OperationClass::Sensitive);
        assert_eq!(readonly.assessment(&values).unwrap().level, Level::Danger);
        assert_eq!(readonly.confirm_for(&values).as_deref(), Some("tank/home"));
        assert!(readonly.ticket_required_for(&helper_caps(), &values));

        // A harmless change stays a standard one.
        let compression = property_action("compression", "lz4", None);
        let mut values = compression.defaults();
        values.insert("value", "zstd".into());
        assert_eq!(compression.class_for(&values), OperationClass::Standard);
        assert_eq!(compression.assessment(&values).unwrap().level, Level::Info);
        assert_eq!(compression.confirm_for(&values), None);

        // A quota below the space used refuses the writes at once.
        let quota = property_action("quota", "0", Some(20 << 30));
        let mut values = quota.defaults();
        values.insert("value", "10G".into());
        assert_eq!(quota.assessment(&values).unwrap().level, Level::Danger);
        values.insert("value", "100G".into());
        assert_eq!(quota.assessment(&values).unwrap().level, Level::Caution);

        // Fixed at creation: shown, greyed out with the reason.
        assert!(!property_action("casesensitivity", "sensitive", None).is_available());

        // The free-form “Set a property…” of a dataset is assessed too.
        let set = actions(&Subject::Dataset(Box::new(dataset())), &helper_caps())
            .into_iter()
            .find(|a| a.id == ActionId::Set)
            .unwrap();
        let values: Values = [
            ("property", "sync".to_owned()),
            ("value", "disabled".to_owned()),
        ]
        .into();
        assert_eq!(set.class_for(&values), OperationClass::Sensitive);
        assert_eq!(set.confirm_for(&values).as_deref(), Some("tank/home"));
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
                earlier: Earlier::default(),
                encrypted: false,
                peers: Vec::new(),
            },
            Subject::Snapshot {
                name: "tank/home@b".into(),
                holds: Vec::new(),
                earlier: vec!["a".to_owned()].into(),
                encrypted: true,
                peers: vec!["nas".into()],
            },
            Subject::Tunable(Tunable {
                name: "zfs_arc_max".into(),
                value: "0".into(),
            }),
            Subject::Automation {
                notify: Notify::default(),
                webhook: true,
            },
            Subject::Exporter(Box::new(ExporterStatus {
                installed: true,
                enabled: true,
                active: true,
                listen: "127.0.0.1:9811".into(),
            })),
            Subject::Alerts(Alerts::default()),
            Subject::Desktop {
                server: "nas".into(),
                followed: false,
                active: false,
                start_hidden: false,
            },
            Subject::Grafana {
                server: "nas".into(),
                url: String::new(),
                instance: String::new(),
                link: None,
                prometheus_url: crate::grafana::EXAMPLE_PROMETHEUS_URL.into(),
                check_at_start: true,
                local: true,
                facts: Box::new(zfs_core::monitoring::Facts {
                    family: Some(zfs_core::monitoring::Family::Debian),
                    system: "Debian GNU/Linux 12 (bookworm)".into(),
                    ..Default::default()
                }),
            },
            Subject::SnapshotPolicy(Box::new(SnapshotPolicy {
                dataset: "tank/home".into(),
                recursive: true,
                interval: 45,
                keep: Keep::default(),
                enabled: true,
            })),
            Subject::Replication(Box::new(Replication {
                name: "home-to-nas".into(),
                source: "tank/home".into(),
                target: "backup/home".into(),
                host: Some("nas".into()),
                user: None,
                port: Some(2222),
                identity: None,
                recursive: false,
                raw: true,
                interval: 60,
                keep: Keep::default(),
                enabled: false,
            })),
        ];
        for subject in &subjects {
            for action in actions(subject, &caps) {
                if action.id.is_local() {
                    // Depends on the desktop session of the test.
                    assert_eq!(action.class, OperationClass::Read);
                    continue;
                }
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
    fn installs_prometheus_and_grafana_on_this_computer_only() {
        let caps = helper_caps();
        let subject = |local: bool, debian: bool| Subject::Grafana {
            server: "local".into(),
            url: String::new(),
            instance: String::new(),
            link: None,
            prometheus_url: String::new(),
            check_at_start: true,
            local,
            facts: Box::new(zfs_core::monitoring::Facts {
                family: debian.then_some(zfs_core::monitoring::Family::Debian),
                ..Default::default()
            }),
        };
        let find = |subject: &Subject| {
            actions(subject, &caps)
                .into_iter()
                .find(|a| a.id == ActionId::MonitoringPackages)
                .unwrap()
        };
        // One installation from the repositories: on Debian it adds
        // Grafana Labs' repository, so it is sensitive and says what it
        // trusts.
        let action = find(&subject(true, true));
        assert!(action.is_available() && action.asks_first());
        assert!(action.fields.is_empty());
        let request = action.request(&action.defaults()).unwrap();
        assert_eq!(
            request,
            Request::MonitoringInstall {
                add_repository: true
            }
        );
        assert_eq!(request.class(), OperationClass::Sensitive);
        assert!(action.description.contains("prometheus, grafana"));
        for part in [
            "B53A E77B ADB6 30A6 8304  6005 963F A277 1045 8545",
            "/etc/apt/sources.list.d/grafana.sources",
            "Signed-By: /etc/apt/keyrings/grafana.asc",
        ] {
            let part = part.replace("  ", " ");
            assert!(action.description.contains(&part), "{part}");
        }
        assert!(action.warning().unwrap().contains("Grafana Labs"));
        let commands = action.commands().unwrap();
        assert!(commands.contains("apt-get install") && !commands.contains("podman"));
        assert!(!find(&subject(false, true)).is_available());
        assert!(!find(&subject(true, false)).is_available());
        // With Grafana Labs' repository already there: nothing added.
        let with_repository = Subject::Grafana {
            server: "local".into(),
            url: String::new(),
            instance: String::new(),
            link: None,
            prometheus_url: String::new(),
            check_at_start: true,
            local: true,
            facts: Box::new(zfs_core::monitoring::Facts {
                family: Some(zfs_core::monitoring::Family::Debian),
                grafana_repository: true,
                ..Default::default()
            }),
        };
        let action = find(&with_repository);
        assert_eq!(
            action.request(&action.defaults()).unwrap(),
            Request::MonitoringInstall {
                add_repository: false
            }
        );
        assert!(!action.warning().unwrap().contains("Grafana Labs"));
        // In containers: Podman first, by the helper, when no Compose
        // tool is installed here; otherwise only as the user.
        let containers = |subject: &Subject| {
            actions(subject, &caps)
                .into_iter()
                .find(|a| matches!(a.id, ActionId::ContainerTool | ActionId::MonitoringInstall))
                .unwrap()
        };
        let tool = containers(&subject(true, true));
        assert_eq!(tool.id, ActionId::ContainerTool);
        assert!(tool.is_available() && tool.asks_first());
        assert_eq!(
            tool.request(&tool.defaults()).unwrap(),
            Request::ContainerToolInstall {
                add_repository: false
            }
        );
        assert!(tool.description.contains("podman, uidmap, podman-compose"));
        assert!(tool.warning().unwrap().contains("Podman"));
        let mut facts = zfs_core::monitoring::Facts {
            family: Some(zfs_core::monitoring::Family::Debian),
            compose_installed: true,
            ..Default::default()
        };
        let ready = Subject::Grafana {
            server: "local".into(),
            url: String::new(),
            instance: String::new(),
            link: None,
            prometheus_url: String::new(),
            check_at_start: true,
            local: true,
            facts: Box::new(facts.clone()),
        };
        let stack = containers(&ready);
        assert_eq!(stack.id, ActionId::MonitoringInstall);
        assert!(stack.asks_first() && stack.confirm_name.is_none());
        assert!(!stack.description.contains("apt-get"));
        // A remote server: the stack goes on this computer, as the user.
        facts.compose_installed = false;
        assert_eq!(
            containers(&subject(false, true)).id,
            ActionId::MonitoringInstall
        );
    }

    #[test]
    fn turning_an_alert_off_is_sensitive() {
        let caps = helper_caps();
        let list = actions(&Subject::Alerts(Alerts::default()), &caps);
        let set = &list[0];
        assert_eq!(set.class, OperationClass::Standard);
        let mut values = set.defaults();
        values.insert("scrub_days", "0".into());
        let request = set.request(&values).unwrap();
        assert_eq!(request.class(), OperationClass::Sensitive);
        assert_eq!(request.operation(), "automation-alerts-set");
        values.insert("capacity", "120".into());
        assert!(set.request(&values).is_err());
        let mut values = set.defaults();
        values.insert("space_warning", "95".into());
        assert!(set.request(&values).is_err());
        values.insert("space_critical", "98".into());
        assert!(set.request(&values).is_ok());
    }

    #[test]
    fn saves_the_grafana_dashboard() {
        let dashboard: serde_json::Value = serde_json::from_str(GRAFANA_DASHBOARD).unwrap();
        assert_eq!(dashboard["uid"], "zfs-toolbox");
        let caps = helper_caps();
        let status = ExporterStatus {
            installed: true,
            enabled: false,
            active: false,
            listen: "127.0.0.1:9811".into(),
        };
        let list = actions(&Subject::Exporter(Box::new(status)), &caps);
        let save = list.iter().find(|a| a.id == ActionId::GrafanaSave).unwrap();
        assert!(save.is_available());
        let path = std::env::temp_dir().join(format!("ztb-dashboard-{}.json", std::process::id()));
        let mut values = save.defaults();
        values.insert("path", path.display().to_string());
        assert!(run_local(save, &values).is_ok());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), GRAFANA_DASHBOARD);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn creates_datasets_with_listed_properties() {
        let caps = helper_caps();
        let list = actions(&Subject::Dataset(Box::new(dataset())), &caps);
        let create = list
            .iter()
            .find(|a| a.id == ActionId::DatasetCreate)
            .unwrap();
        // Every property field is a known property that can be given at
        // creation, and the closed lists have no free text.
        for field in create.fields.iter().filter(|f| f.property) {
            let info = zfs_core::propinfo::info(Scope::Dataset, field.key)
                .unwrap_or_else(|| panic!("{} unknown", field.key));
            assert!(
                matches!(
                    info.editable,
                    zfs_core::propinfo::Editable::Yes
                        | zfs_core::propinfo::Editable::CreateOnly
                        | zfs_core::propinfo::Editable::ChangeKey
                ),
                "{}",
                field.key
            );
            assert!(field.info.is_some());
        }
        let kind_of = |key| {
            create
                .fields
                .iter()
                .find(|f| f.key == key)
                .map(|f| f.kind.clone())
                .unwrap()
        };
        assert!(matches!(kind_of("compression"), FieldKind::Choice(_)));
        assert!(matches!(kind_of("volblocksize"), FieldKind::Choice(_)));
        assert!(matches!(kind_of("quota"), FieldKind::Text));

        let mut values = create.defaults();
        values.insert("name", "db".into());
        values.insert("compression", "zstd-3".into());
        values.insert("recordsize", "16K".into());
        values.insert("atime", "off".into());
        // Fields of volumes are left out for a filesystem.
        values.insert("volblocksize", "64K".into());
        values.insert("casesensitivity", "insensitive".into());
        let Request::DatasetCreate { properties, .. } = create.request(&values).unwrap() else {
            panic!()
        };
        assert_eq!(
            properties.get("compression").map(String::as_str),
            Some("zstd-3")
        );
        assert_eq!(
            properties.get("recordsize").map(String::as_str),
            Some("16K")
        );
        assert_eq!(
            properties.get("casesensitivity").map(String::as_str),
            Some("insensitive")
        );
        assert!(!properties.contains_key("volblocksize"));
        assert!(!properties.contains_key("sync"));
        assert!(create.assessment(&values).is_none());
        assert_eq!(create.class_for(&values), OperationClass::Standard);
        assert!(create.confirm_for(&values).is_none());

        // A dangerous value: sensitive, typed confirmation, risk shown.
        values.insert("sync", "disabled".into());
        let assessment = create.assessment(&values).unwrap();
        assert_eq!(assessment.level, Level::Danger);
        assert!(assessment.lines[0].starts_with("sync=disabled"));
        assert_eq!(create.class_for(&values), OperationClass::Sensitive);
        assert_eq!(create.confirm_for(&values).as_deref(), Some("tank/home/db"));

        // A thin volume, encrypted with a key file.
        let mut values = create.defaults();
        values.insert("name", "vm".into());
        values.insert("kind", "volume".into());
        values.insert("size", "20G".into());
        values.insert("sparse", "true".into());
        values.insert("volblocksize", "64K".into());
        values.insert("recordsize", "1M".into());
        values.insert("encrypt", "true".into());
        values.insert("encryption", "aes-256-gcm".into());
        values.insert("keyformat", "hex".into());
        assert!(create.request(&values).is_err());
        values.insert("keylocation", "/root/vm.key".into());
        let Request::DatasetCreate {
            properties,
            sparse,
            passphrase,
            ..
        } = create.request(&values).unwrap()
        else {
            panic!()
        };
        assert!(sparse && passphrase.is_none());
        assert_eq!(
            properties.get("volblocksize").map(String::as_str),
            Some("64K")
        );
        assert!(!properties.contains_key("recordsize"));
        assert_eq!(properties.get("keyformat").map(String::as_str), Some("hex"));
        assert_eq!(
            properties.get("keylocation").map(String::as_str),
            Some("file:///root/vm.key")
        );
        assert_eq!(create.assessment(&values).unwrap().level, Level::Caution);
    }

    #[test]
    fn creates_from_the_page_button_with_a_chosen_parent() {
        let caps = helper_caps();
        let mut volume = dataset();
        volume.name = "tank/home/vm".into();
        volume.kind = DatasetKind::Volume;
        let mut pool = dataset();
        pool.name = "tank".into();
        let list = vec![pool, dataset(), volume];
        // Nothing selected: the first pool.
        let create = create_dataset(&list, None, &caps).unwrap();
        assert_eq!(create.fields[0].key, "parent");
        assert_eq!(create.defaults()["parent"], "tank");
        // A volume selected: the filesystem holding it.
        let create = create_dataset(&list, Some("tank/home/vm"), &caps).unwrap();
        assert_eq!(create.defaults()["parent"], "tank/home");
        let FieldKind::Choice(options) = &create.fields[0].kind else {
            panic!("parent is a list");
        };
        assert_eq!(options.len(), 2);
        let mut values = create.defaults();
        values.insert("name", "db".into());
        values.insert("parent", "tank".into());
        let Request::DatasetCreate { name, .. } = create.request(&values).unwrap() else {
            panic!("creates a dataset");
        };
        assert_eq!(name, "tank/db");
        values.insert("sync", "disabled".into());
        assert_eq!(create.confirm_for(&values).as_deref(), Some("tank/db"));
        assert!(create_dataset(&[], None, &caps).is_none());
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
    fn edits_automation_from_forms() {
        let caps = helper_caps();
        let list = actions(&Subject::Dataset(Box::new(dataset())), &caps);
        let replicate = list
            .iter()
            .find(|a| a.id == ActionId::ReplicationSet)
            .unwrap();
        let mut values = replicate.defaults();
        values.insert("name", "home-to-nas".into());
        values.insert("target", "backup/home".into());
        // SSH settings are ignored without a host.
        values.insert("port", "22".into());
        let Request::AutomationEdit {
            edit: Edit::SetReplication(job),
        } = replicate.request(&values).unwrap()
        else {
            panic!("not a replication");
        };
        assert_eq!(job.source, "tank/home");
        assert_eq!(job.port, None);
        assert!(job.raw);
        assert_eq!(job.keep, Keep::default());
        values.insert("keep_daily", "many".into());
        assert!(replicate.request(&values).is_err());

        let policy = SnapshotPolicy {
            dataset: "tank/home".into(),
            recursive: false,
            interval: 45,
            keep: Keep::default(),
            enabled: true,
        };
        let list = actions(&Subject::SnapshotPolicy(Box::new(policy)), &caps);
        let edit = &list[0];
        // An interval that is not in the list stays selectable.
        let FieldKind::Choice(options) = &edit
            .fields
            .iter()
            .find(|f| f.key == "interval")
            .unwrap()
            .kind
        else {
            panic!("not a choice");
        };
        assert!(options.iter().any(|(v, _)| v == "45"));
        let pause = list
            .iter()
            .find(|a| a.id == ActionId::AutoSnapshotToggle)
            .unwrap();
        let Request::AutomationEdit {
            edit: Edit::SetSnapshot(paused),
        } = pause.request(&pause.defaults()).unwrap()
        else {
            panic!("not a schedule");
        };
        assert!(!paused.enabled);
        let remove = list
            .iter()
            .find(|a| a.id == ActionId::AutoSnapshotRemove)
            .unwrap();
        assert_eq!(remove.confirm_name.as_deref(), Some("tank/home"));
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
    fn recommends_formd() {
        let caps = helper_caps();
        let list = actions(&Subject::Dataset(Box::new(dataset())), &caps);
        let create = list
            .iter()
            .find(|a| a.id == ActionId::DatasetCreate)
            .unwrap();
        let field = |key| create.fields.iter().find(|f| f.key == key).unwrap();
        // The list says which value is recommended.
        let FieldKind::Choice(options) = &field("normalization").kind else {
            panic!("normalization is a list");
        };
        let formd = options.iter().find(|(v, _)| v == "formD").unwrap();
        assert!(formd.1.starts_with("formD · "));
        assert!(field("normalization")
            .help
            .as_deref()
            .unwrap()
            .contains("formD"));
        let mut values = create.defaults();
        values.insert("name", "share".into());
        // utf8only=on alone: advice to choose formD.
        values.insert("utf8only", "on".into());
        assert_eq!(
            field("utf8only").assessment(&values).unwrap().level,
            Level::Info
        );
        values.insert("normalization", "formD".into());
        assert!(field("utf8only").assessment(&values).is_none());
        assert!(field("normalization").assessment(&values).is_none());
        values.insert("normalization", "formKD".into());
        assert_eq!(
            field("normalization").assessment(&values).unwrap().level,
            Level::Caution
        );
        values.insert("normalization", "none".into());
        assert_eq!(
            field("normalization").assessment(&values).unwrap().level,
            Level::Info
        );
        // ZFS refuses a normalization with utf8only=off.
        values.insert("normalization", "formD".into());
        values.insert("utf8only", "off".into());
        assert!(create.request(&values).is_err());
        values.insert("utf8only", "on".into());
        assert!(create.request(&values).is_ok());

        // The pool form gives both to the root dataset (-O).
        let list = actions(&Subject::Server, &caps);
        let pool = list.iter().find(|a| a.id == ActionId::PoolCreate).unwrap();
        let mut values = pool.defaults();
        values.insert("name", "tank".into());
        values.insert("layout", "mirror sda sdb".into());
        values.insert("utf8only", "on".into());
        values.insert("normalization", "formD".into());
        let Request::PoolCreate { fs_properties, .. } = pool.request(&values).unwrap() else {
            panic!("pool creation");
        };
        assert_eq!(
            fs_properties.get("utf8only").map(String::as_str),
            Some("on")
        );
        assert_eq!(
            fs_properties.get("normalization").map(String::as_str),
            Some("formD")
        );
    }

    #[test]
    fn names_manual_snapshots() {
        assert_eq!(
            default_snapshot_name(1_764_444_600),
            "manual-2025-11-29-1930"
        );
    }
}
