// SPDX-License-Identifier: GPL-3.0-only
//! Declarative state: export a server as a YAML file (or an Ansible
//! playbook), compare a file with a server, and plan the changes.
//!
//! The file describes what is managed: pools (their local properties),
//! datasets (type, size of volumes, local properties) and, optionally, the
//! automation. For every dataset listed, the local properties are exactly
//! those of the file: a property set on the server but not in the file is
//! inherited again. Datasets that are not listed are left alone, and
//! nothing is ever destroyed: the plan only creates, sets and inherits.
//! What cannot be changed after creation is reported as a manual step.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::automation::{Automation, Edit};
use crate::dataset::DatasetKind;
use crate::ops::{Properties, Request};
use crate::runner::Runner;
use crate::units::parse_size;
use crate::{names, Error, Result};

/// Version of the file format.
pub const FORMAT_VERSION: u32 = 1;

/// Properties fixed when a dataset is created.
pub const CREATE_ONLY: &[&str] = &[
    "encryption",
    "keyformat",
    "pbkdf2iters",
    "casesensitivity",
    "normalization",
    "utf8only",
    "volblocksize",
];

/// The state a file asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Desired {
    pub version: u32,
    /// Informative: the server the file was exported from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pools: BTreeMap<String, PoolState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub datasets: BTreeMap<String, DatasetState>,
    /// When present, the whole automation of the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<Automation>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: Properties,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    Filesystem,
    Volume,
}

fn is_filesystem(kind: &Kind) -> bool {
    *kind == Kind::Filesystem
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetState {
    #[serde(default, rename = "type", skip_serializing_if = "is_filesystem")]
    pub kind: Kind,
    /// Size of a volume: bytes, or `20G`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: Properties,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidConfig {
        reason: reason.into(),
    }
}

impl Desired {
    pub fn parse(text: &str) -> Result<Self> {
        let desired: Self = serde_norway::from_str(text).map_err(|e| invalid(e.to_string()))?;
        desired.validate()?;
        Ok(desired)
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != FORMAT_VERSION {
            return Err(invalid(format!(
                "version {} is not supported (expected {FORMAT_VERSION})",
                self.version
            )));
        }
        for (pool, state) in &self.pools {
            names::validate_pool_name(pool)?;
            validate_properties(&state.properties)?;
        }
        for (name, state) in &self.datasets {
            names::validate_dataset_name(name)?;
            validate_properties(&state.properties)?;
            match (state.kind, &state.size) {
                (Kind::Volume, Some(size)) if parse_size(size).is_none() => {
                    return Err(invalid(format!("{name}: `{size}` is not a size")))
                }
                (Kind::Filesystem, Some(_)) => {
                    return Err(invalid(format!("{name}: only a volume has a size")))
                }
                _ => {}
            }
            if state.properties.contains_key("volsize") {
                return Err(invalid(format!(
                    "{name}: give the size of a volume as `size`"
                )));
            }
        }
        if let Some(automation) = &self.automation {
            automation.validate()?;
        }
        Ok(())
    }

    pub fn to_yaml(&self) -> String {
        serde_norway::to_string(self).unwrap_or_default()
    }
}

fn validate_properties(properties: &Properties) -> Result<()> {
    for (name, value) in properties {
        crate::ops::validate_property_name(name)?;
        crate::ops::validate_property_value(value)?;
    }
    Ok(())
}

// ----- The server as it is ------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActualDataset {
    pub kind: DatasetKind,
    /// Local properties (`volsize` included for volumes).
    pub properties: Properties,
}

/// What the declarative view reads from a server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Actual {
    /// Local properties of each pool.
    pub pools: BTreeMap<String, Properties>,
    pub datasets: BTreeMap<String, ActualDataset>,
    pub automation: Automation,
}

/// `zfs get -H -p -o name,property,value,source all` (or `zpool get`):
/// the local properties of each object.
pub fn parse_local(output: &str) -> BTreeMap<String, Properties> {
    let mut map: BTreeMap<String, Properties> = BTreeMap::new();
    for line in output.lines() {
        let fields: Vec<&str> = line.splitn(4, '\t').collect();
        if let [name, property, value, "local"] = fields[..] {
            map.entry(name.to_owned())
                .or_default()
                .insert(property.to_owned(), value.to_owned());
        }
    }
    map
}

impl Actual {
    /// Reads the server, without administrator rights.
    pub fn load(runner: &dyn Runner) -> Result<Self> {
        use crate::command::{Command, Tool};
        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let kinds = runner.run(&Command {
            tool: Tool::Zfs,
            args: words(&["list", "-H", "-o", "name,type", "-t", "filesystem,volume"]),
        })?;
        let local = parse_local(&runner.run(&Command {
            tool: Tool::Zfs,
            args: words(&[
                "get",
                "-H",
                "-p",
                "-o",
                "name,property,value,source",
                "-t",
                "filesystem,volume",
                "all",
            ]),
        })?);
        let pools = parse_local(&runner.run(&Command {
            tool: Tool::Zpool,
            args: words(&["get", "-H", "-p", "-o", "name,property,value,source", "all"]),
        })?);
        let mut datasets = BTreeMap::new();
        for line in kinds.lines() {
            if let Some((name, kind)) = line.split_once('\t') {
                let kind = match kind {
                    "volume" => DatasetKind::Volume,
                    _ => DatasetKind::Filesystem,
                };
                datasets.insert(
                    name.to_owned(),
                    ActualDataset {
                        kind,
                        properties: local.get(name).cloned().unwrap_or_default(),
                    },
                );
            }
        }
        let mut pool_map = BTreeMap::new();
        for line in runner
            .run(&Command {
                tool: Tool::Zpool,
                args: words(&["list", "-H", "-o", "name"]),
            })?
            .lines()
            .filter(|l| !l.is_empty())
        {
            pool_map.insert(
                line.to_owned(),
                pools.get(line).cloned().unwrap_or_default(),
            );
        }
        Ok(Self {
            pools: pool_map,
            datasets,
            automation: crate::automation::load(runner)?.config,
        })
    }

    /// The file that describes this server as it is.
    pub fn export(&self, server: &str, with_automation: bool) -> Desired {
        let datasets = self
            .datasets
            .iter()
            .map(|(name, d)| {
                let mut properties = d.properties.clone();
                let size = properties.remove("volsize");
                let kind = match d.kind {
                    DatasetKind::Volume => Kind::Volume,
                    _ => Kind::Filesystem,
                };
                (
                    name.clone(),
                    DatasetState {
                        kind,
                        size: if kind == Kind::Volume { size } else { None },
                        properties,
                    },
                )
            })
            .collect();
        Desired {
            version: FORMAT_VERSION,
            server: Some(server.to_owned()),
            pools: self
                .pools
                .iter()
                .map(|(name, properties)| {
                    (
                        name.clone(),
                        PoolState {
                            properties: properties.clone(),
                        },
                    )
                })
                .collect(),
            datasets,
            automation: with_automation.then(|| self.automation.clone()),
        }
    }
}

// ----- Drift and plan ----------------------------------------------------

/// Why a difference cannot be fixed by the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Manual {
    /// Pools are created by hand (their layout is not described).
    PoolMissing,
    /// Fixed at creation: the dataset must be recreated.
    CreateOnly {
        property: String,
        actual: Option<String>,
        wanted: Option<String>,
    },
    /// A filesystem in the file is a volume on the server, or the reverse.
    KindDiffers,
    /// An encrypted dataset whose key is a passphrase: create it from the
    /// dataset's menu, which asks for it.
    NeedsPassphrase,
    /// A volume without `size` that does not exist yet.
    VolumeWithoutSize,
}

/// One difference between the file and the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    CreateDataset {
        name: String,
        request: Request,
    },
    /// `actual` is `None` when the property is not set locally.
    Set {
        target: String,
        is_pool: bool,
        property: String,
        actual: Option<String>,
        wanted: String,
    },
    /// The property is set on the server, not in the file.
    Inherit {
        target: String,
        property: String,
        actual: String,
    },
    Automation(Edit),
    Manual {
        target: String,
        reason: Manual,
    },
}

impl Change {
    /// What performs the change; `None` for a manual step.
    pub fn request(&self) -> Option<Request> {
        match self {
            Change::CreateDataset { request, .. } => Some(request.clone()),
            Change::Set {
                target,
                is_pool: true,
                property,
                wanted,
                ..
            } => Some(Request::PoolSet {
                pool: target.clone(),
                property: property.clone(),
                value: wanted.clone(),
            }),
            Change::Set {
                target,
                property,
                wanted,
                ..
            } => Some(Request::Set {
                target: target.clone(),
                properties: [(property.clone(), wanted.clone())].into(),
            }),
            Change::Inherit {
                target, property, ..
            } => Some(Request::Inherit {
                target: target.clone(),
                property: property.clone(),
                recursive: false,
            }),
            Change::Automation(edit) => Some(Request::AutomationEdit { edit: edit.clone() }),
            Change::Manual { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub changes: Vec<Change>,
    /// Datasets of the server that the file does not mention (left alone).
    pub unmanaged: Vec<String>,
}

impl Plan {
    /// Whether the server differs from the file.
    pub fn has_drift(&self) -> bool {
        !self.changes.is_empty()
    }

    pub fn requests(&self) -> Vec<Request> {
        self.changes.iter().filter_map(Change::request).collect()
    }

    pub fn manual_steps(&self) -> usize {
        self.changes
            .iter()
            .filter(|c| matches!(c, Change::Manual { .. }))
            .count()
    }
}

/// Two values are the same if they are equal, or the same size written
/// differently (`128K` and `131072`).
pub fn same_value(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let numeric = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_digit());
    numeric(a) && numeric(b) && parse_size(a).is_some() && parse_size(a) == parse_size(b)
}

fn compare_properties(
    target: &str,
    is_pool: bool,
    wanted: &Properties,
    actual: &Properties,
    changes: &mut Vec<Change>,
) {
    for (property, value) in wanted {
        let current = actual.get(property);
        if current.is_some_and(|c| same_value(c, value)) {
            continue;
        }
        if !is_pool && CREATE_ONLY.contains(&property.as_str()) {
            changes.push(Change::Manual {
                target: target.to_owned(),
                reason: Manual::CreateOnly {
                    property: property.clone(),
                    actual: current.cloned(),
                    wanted: Some(value.clone()),
                },
            });
            continue;
        }
        changes.push(Change::Set {
            target: target.to_owned(),
            is_pool,
            property: property.clone(),
            actual: current.cloned(),
            wanted: value.clone(),
        });
    }
    // Pools have no "inherit": their local properties not in the file are
    // left as they are.
    if is_pool {
        return;
    }
    for (property, value) in actual {
        if wanted.contains_key(property) || property == "volsize" {
            continue;
        }
        if CREATE_ONLY.contains(&property.as_str()) {
            changes.push(Change::Manual {
                target: target.to_owned(),
                reason: Manual::CreateOnly {
                    property: property.clone(),
                    actual: Some(value.clone()),
                    wanted: None,
                },
            });
            continue;
        }
        // The key location of an encryption root cannot be inherited.
        if property == "keylocation" {
            continue;
        }
        changes.push(Change::Inherit {
            target: target.to_owned(),
            property: property.clone(),
            actual: value.clone(),
        });
    }
}

/// Compares the file with the server.
pub fn plan(desired: &Desired, actual: &Actual) -> Plan {
    let mut changes = Vec::new();

    for (pool, state) in &desired.pools {
        match actual.pools.get(pool) {
            None => changes.push(Change::Manual {
                target: pool.clone(),
                reason: Manual::PoolMissing,
            }),
            Some(current) => {
                compare_properties(pool, true, &state.properties, current, &mut changes)
            }
        }
    }

    for (name, state) in &desired.datasets {
        let pool = name.split('/').next().unwrap_or(name);
        if !actual.pools.contains_key(pool) && !desired.pools.contains_key(pool) {
            changes.push(Change::Manual {
                target: pool.to_owned(),
                reason: Manual::PoolMissing,
            });
            continue;
        }
        match actual.datasets.get(name) {
            None => changes.push(create(name, state)),
            Some(current) => {
                let is_volume = current.kind == DatasetKind::Volume;
                if is_volume != (state.kind == Kind::Volume) {
                    changes.push(Change::Manual {
                        target: name.clone(),
                        reason: Manual::KindDiffers,
                    });
                    continue;
                }
                let mut wanted = state.properties.clone();
                if let Some(size) = &state.size {
                    wanted.insert("volsize".into(), size.clone());
                }
                compare_properties(name, false, &wanted, &current.properties, &mut changes);
            }
        }
    }

    // Avoid listing the same missing pool several times.
    let mut seen = BTreeSet::new();
    changes.retain(|c| match c {
        Change::Manual {
            target,
            reason: Manual::PoolMissing,
        } => seen.insert(target.clone()),
        _ => true,
    });

    if let Some(wanted) = &desired.automation {
        automation_changes(wanted, &actual.automation, &mut changes);
    }

    let unmanaged = actual
        .datasets
        .keys()
        .filter(|name| !desired.datasets.contains_key(*name))
        .cloned()
        .collect();
    Plan { changes, unmanaged }
}

fn create(name: &str, state: &DatasetState) -> Change {
    let encrypted = state
        .properties
        .get("encryption")
        .is_some_and(|e| e != "off");
    let prompt = state
        .properties
        .get("keylocation")
        .is_none_or(|l| l == "prompt");
    if encrypted && prompt {
        return Change::Manual {
            target: name.to_owned(),
            reason: Manual::NeedsPassphrase,
        };
    }
    let volume_size = match (state.kind, &state.size) {
        (Kind::Volume, None) => {
            return Change::Manual {
                target: name.to_owned(),
                reason: Manual::VolumeWithoutSize,
            }
        }
        (Kind::Volume, Some(size)) => parse_size(size),
        (Kind::Filesystem, _) => None,
    };
    Change::CreateDataset {
        name: name.to_owned(),
        request: Request::DatasetCreate {
            name: name.to_owned(),
            volume_size,
            sparse: false,
            parents: true,
            properties: state.properties.clone(),
            passphrase: None,
        },
    }
}

/// Removals first, so that a schedule moved between jobs never collides.
fn automation_changes(wanted: &Automation, actual: &Automation, changes: &mut Vec<Change>) {
    for job in &actual.replications {
        if wanted.replication(&job.name).is_none() {
            changes.push(Change::Automation(Edit::RemoveReplication(
                job.name.clone(),
            )));
        }
    }
    for policy in &actual.snapshots {
        if wanted.policy(&policy.dataset).is_none() {
            changes.push(Change::Automation(Edit::RemoveSnapshot(
                policy.dataset.clone(),
            )));
        }
    }
    for policy in &wanted.snapshots {
        if actual.policy(&policy.dataset) != Some(policy) {
            changes.push(Change::Automation(Edit::SetSnapshot(policy.clone())));
        }
    }
    for job in &wanted.replications {
        if actual.replication(&job.name) != Some(job) {
            changes.push(Change::Automation(Edit::SetReplication(job.clone())));
        }
    }
    if wanted.notify != actual.notify {
        changes.push(Change::Automation(Edit::SetNotify(wanted.notify.clone())));
    }
    if wanted.alerts != actual.alerts {
        changes.push(Change::Automation(Edit::SetAlerts(wanted.alerts)));
    }
}

// ----- Ansible -----------------------------------------------------------

/// A YAML scalar that every YAML parser reads as a string (Ansible uses
/// YAML 1.1, where `on` and `off` would be booleans).
fn q(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// An Ansible playbook that brings a server to this state. It uses
/// `community.general.zfs` for datasets.
pub fn ansible_playbook(desired: &Desired, hosts: &str) -> String {
    let mut out = String::new();
    out.push_str("# Generated by ZFS Toolbox. Needs the community.general collection.\n");
    out.push_str(&format!(
        "- name: {}\n",
        q(&format!("ZFS state of {hosts}"))
    ));
    out.push_str(&format!(
        "  hosts: {}\n  become: true\n  tasks:\n",
        q(hosts)
    ));

    let pool_settings: Vec<(&String, &String, &String)> = desired
        .pools
        .iter()
        .flat_map(|(pool, state)| state.properties.iter().map(move |(p, v)| (pool, p, v)))
        .collect();
    if !pool_settings.is_empty() {
        out.push_str("    - name: \"Pool properties\"\n");
        out.push_str("      ansible.builtin.shell: >-\n");
        out.push_str("        [ \"$(zpool get -H -o value {{ item.property }} {{ item.pool }})\" = \"{{ item.value }}\" ]\n");
        out.push_str("        || { zpool set {{ item.property }}={{ item.value }} {{ item.pool }} && echo changed; }\n");
        out.push_str("      register: zpool_set\n");
        out.push_str("      changed_when: \"'changed' in zpool_set.stdout\"\n");
        out.push_str("      loop:\n");
        for (pool, property, value) in pool_settings {
            out.push_str(&format!(
                "        - {{ pool: {}, property: {}, value: {} }}\n",
                q(pool),
                q(property),
                q(value)
            ));
        }
    }

    for (name, state) in &desired.datasets {
        out.push_str(&format!("    - name: {}\n", q(&format!("Dataset {name}"))));
        out.push_str("      community.general.zfs:\n");
        out.push_str(&format!(
            "        name: {}\n        state: present\n",
            q(name)
        ));
        let mut properties = state.properties.clone();
        if let Some(size) = &state.size {
            properties.insert("volsize".into(), size.clone());
        }
        if !properties.is_empty() {
            out.push_str("        extra_zfs_properties:\n");
            for (property, value) in &properties {
                out.push_str(&format!("          {}: {}\n", q(property), q(value)));
            }
        }
    }

    if let Some(automation) = &desired.automation {
        out.push_str("    - name: \"ZFS Toolbox automation\"\n");
        out.push_str("      ansible.builtin.copy:\n");
        out.push_str("        dest: /etc/zfs-toolbox/automation.toml\n");
        out.push_str("        owner: root\n        group: root\n        mode: \"0644\"\n");
        out.push_str("        content: |\n");
        for line in automation.to_toml().lines() {
            if line.is_empty() {
                out.push('\n');
            } else {
                out.push_str(&format!("          {line}\n"));
            }
        }
        out.push_str("    - name: \"ZFS Toolbox agent timer\"\n");
        out.push_str("      ansible.builtin.systemd:\n");
        out.push_str("        name: zfs-toolbox-agent.timer\n        enabled: true\n        state: started\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{Keep, SnapshotPolicy};

    fn props(pairs: &[(&str, &str)]) -> Properties {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn actual() -> Actual {
        let mut datasets = BTreeMap::new();
        datasets.insert(
            "tank".to_owned(),
            ActualDataset {
                kind: DatasetKind::Filesystem,
                properties: props(&[("compression", "lz4")]),
            },
        );
        datasets.insert(
            "tank/home".to_owned(),
            ActualDataset {
                kind: DatasetKind::Filesystem,
                properties: props(&[
                    ("recordsize", "131072"),
                    ("atime", "on"),
                    ("com.example:backup", "yes"),
                ]),
            },
        );
        datasets.insert(
            "tank/secret".to_owned(),
            ActualDataset {
                kind: DatasetKind::Filesystem,
                properties: props(&[
                    ("encryption", "aes-256-gcm"),
                    ("keyformat", "passphrase"),
                    ("keylocation", "prompt"),
                ]),
            },
        );
        datasets.insert(
            "tank/vm".to_owned(),
            ActualDataset {
                kind: DatasetKind::Volume,
                properties: props(&[("volsize", "21474836480")]),
            },
        );
        Actual {
            pools: [("tank".to_owned(), props(&[("autotrim", "on")]))].into(),
            datasets,
            automation: Automation::default(),
        }
    }

    #[test]
    fn exports_and_reads_back_without_drift() {
        let actual = actual();
        let desired = actual.export("nas", true);
        assert_eq!(
            desired.datasets["tank/vm"].size.as_deref(),
            Some("21474836480")
        );
        assert!(!desired.datasets["tank/vm"]
            .properties
            .contains_key("volsize"));
        let text = desired.to_yaml();
        let again = Desired::parse(&text).unwrap();
        assert_eq!(again, desired);
        let plan = plan(&again, &actual);
        assert!(!plan.has_drift(), "{plan:?}");
        assert!(plan.unmanaged.is_empty());
    }

    #[test]
    fn plans_sets_inherits_creations_and_manual_steps() {
        let text = r#"
version: 1
pools:
  tank:
    properties: { autotrim: "off" }
  missing: {}
datasets:
  tank/home:
    properties:
      recordsize: 128K
      compression: zstd
  tank/secret:
    properties:
      encryption: "off"
  tank/new/deep:
    properties: { quota: 10G }
  tank/locked:
    properties: { encryption: "on", keyformat: passphrase }
  tank/disk:
    type: volume
    size: 10G
"#;
        let desired = Desired::parse(text).unwrap();
        let plan = plan(&desired, &actual());
        let has = |f: &dyn Fn(&Change) -> bool| plan.changes.iter().any(f);
        assert!(has(
            &|c| matches!(c, Change::Set { target, is_pool: true, property, .. } if target == "tank" && property == "autotrim")
        ));
        assert!(has(
            &|c| matches!(c, Change::Manual { target, reason: Manual::PoolMissing } if target == "missing")
        ));
        // 128K and 131072 are the same.
        assert!(!has(
            &|c| matches!(c, Change::Set { property, .. } if property == "recordsize")
        ));
        assert!(has(
            &|c| matches!(c, Change::Set { target, property, actual: None, .. } if target == "tank/home" && property == "compression")
        ));
        assert!(has(
            &|c| matches!(c, Change::Inherit { target, property, .. } if target == "tank/home" && property == "atime")
        ));
        assert!(has(
            &|c| matches!(c, Change::Inherit { property, .. } if property == "com.example:backup")
        ));
        assert!(has(
            &|c| matches!(c, Change::Manual { target, reason: Manual::CreateOnly { .. } } if target == "tank/secret")
        ));
        assert!(has(
            &|c| matches!(c, Change::Manual { target, reason: Manual::NeedsPassphrase } if target == "tank/locked")
        ));
        assert!(!has(
            &|c| matches!(c, Change::Inherit { property, .. } if property == "keylocation")
        ));
        let created: Vec<Request> = plan
            .changes
            .iter()
            .filter_map(|c| match c {
                Change::CreateDataset { request, .. } => Some(request.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(created.len(), 2);
        assert!(
            matches!(&created[0], Request::DatasetCreate { name, volume_size: Some(s), .. } if name == "tank/disk" && *s == 10 << 30)
        );
        assert!(
            matches!(&created[1], Request::DatasetCreate { name, parents: true, .. } if name == "tank/new/deep")
        );
        for request in plan.requests() {
            request.validate().unwrap();
        }
        // Not in the file: left alone, never destroyed.
        assert_eq!(plan.unmanaged, ["tank", "tank/vm"]);
        assert!(!plan
            .requests()
            .iter()
            .any(|r| r.operation().contains("destroy")));
    }

    #[test]
    fn plans_automation() {
        let mut actual = actual();
        let policy = |dataset: &str| SnapshotPolicy {
            dataset: dataset.into(),
            recursive: false,
            interval: 60,
            keep: Keep::default(),
            enabled: true,
        };
        actual.automation.snapshots = vec![policy("tank/home"), policy("tank/vm")];
        let mut desired = actual.export("nas", true);
        let automation = desired.automation.as_mut().unwrap();
        automation.snapshots = vec![policy("tank/home"), policy("tank/secret")];
        let plan = plan(&desired, &actual);
        assert_eq!(
            plan.changes,
            [
                Change::Automation(Edit::RemoveSnapshot("tank/vm".into())),
                Change::Automation(Edit::SetSnapshot(policy("tank/secret"))),
            ]
        );
        // Without an automation section, the automation is not managed.
        let mut desired = actual.export("nas", false);
        desired.datasets.clear();
        assert!(!super::plan(&desired, &actual).has_drift());
    }

    #[test]
    fn rejects_bad_files() {
        for text in [
            "version: 2\n",
            "version: 1\nunknown: 1\n",
            "version: 1\ndatasets:\n  \"-o\": {}\n",
            "version: 1\ndatasets:\n  tank/a:\n    size: 1G\n",
            "version: 1\ndatasets:\n  tank/a:\n    type: volume\n    size: lots\n",
            "version: 1\ndatasets:\n  tank/a:\n    properties: { volsize: 1G }\n",
            "version: 1\ndatasets:\n  tank/a:\n    properties: { \"-x\": y }\n",
        ] {
            assert!(Desired::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn writes_an_ansible_playbook() {
        let desired = actual().export("nas", true);
        let playbook = ansible_playbook(&desired, "nas");
        // Valid YAML, and "on" stays a string.
        let value: serde_norway::Value = serde_norway::from_str(&playbook).unwrap();
        let tasks = &value[0]["tasks"];
        assert_eq!(
            tasks[0]["loop"][0]["value"],
            serde_norway::Value::from("on")
        );
        assert!(playbook.contains("community.general.zfs"));
        assert!(playbook.contains("\"volsize\": \"21474836480\""));
        assert!(playbook.contains("/etc/zfs-toolbox/automation.toml"));
    }

    #[test]
    fn parses_local_properties() {
        let out = "tank/home\tcompression\tzstd\tlocal\ntank/home\tatime\ton\tdefault\ntank/home\tquota\t0\tinherited from tank\n";
        let map = parse_local(out);
        assert_eq!(map["tank/home"], props(&[("compression", "zstd")]));
    }

    #[test]
    fn example_file_is_valid() {
        let text = include_str!("../../../data/examples/state.yaml");
        let desired = Desired::parse(text).unwrap();
        assert_eq!(desired.server.as_deref(), Some("nas"));
        assert!(desired.datasets.contains_key("tank/vm/db"));
        assert!(desired.automation.is_some());
    }
}
