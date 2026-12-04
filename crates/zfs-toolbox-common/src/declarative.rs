// SPDX-License-Identifier: GPL-3.0-only
//! Declarative state, shared by the GTK application, the terminal
//! interface and its command line: export, translated plan lines, and
//! application of a plan through the same route as every other action.
//!
//! Rust strings are extracted for translation with xgettext's C parser:
//! keep each translatable string on one line, as a plain literal.

use gettextrs::gettext;
use zfs_core::access::{execute, ActionError, Capabilities};
use zfs_core::automation::Edit;
use zfs_core::declarative::{ansible_playbook, Actual, Change, Desired, Manual, Plan};
use zfs_core::helper::Envelope;
use zfs_core::ops::{OperationClass, Request};
use zfs_core::server::Server;

use crate::i18n::gettext_f;
use crate::labels;

/// The YAML file describing the server, with a header.
pub fn export_yaml(server: &Server, actual: &Actual) -> String {
    let desired = actual.export(&server.name, true);
    format!(
        "# ZFS Toolbox declarative state of {}, exported on {}.\n# Compare or apply it with the application, or with\n#   zfs-toolbox-tui --server {} plan FILE\n# Datasets left out of this file are never touched; nothing is destroyed.\n{}",
        server.name,
        zfs_core::helper::rfc3339(now()),
        server.name,
        desired.to_yaml()
    )
}

/// The Ansible playbook describing the server.
pub fn export_ansible(server: &Server, actual: &Actual) -> String {
    ansible_playbook(&actual.export(&server.name, true), &server.name)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Reads a file and compares it with the server.
pub fn compare(server: &Server, text: &str) -> Result<Plan, String> {
    let desired = Desired::parse(text)
        .map_err(|e| gettext_f("The file is not valid: {}", &[&e.to_string()]))?;
    let actual =
        Actual::load(server.runner().as_ref()).map_err(|e| crate::labels::core_error(&e))?;
    Ok(zfs_core::declarative::plan(&desired, &actual))
}

pub fn manual_reason(reason: &Manual) -> String {
    match reason {
        Manual::PoolMissing => gettext("The pool does not exist: create or import it by hand."),
        Manual::CreateOnly {
            property,
            actual,
            wanted,
        } => gettext_f(
            "{} is fixed when the dataset is created ({} on the server, {} in the file): recreate the dataset to change it.",
            &[
                property,
                actual.as_deref().unwrap_or("-"),
                wanted.as_deref().unwrap_or("-"),
            ],
        ),
        Manual::KindDiffers => gettext("A filesystem in the file is a volume on the server, or the reverse."),
        Manual::NeedsPassphrase => gettext("Encrypted with a passphrase: create it from the menu of its parent, which asks for the passphrase."),
        Manual::VolumeWithoutSize => gettext("A volume needs a size in the file."),
    }
}

fn edit_line(edit: &Edit) -> String {
    match edit {
        Edit::SetSnapshot(p) => gettext_f(
            "Schedule the snapshots of {}: {}",
            &[&p.dataset, &labels::snapshot_policy(p)],
        ),
        Edit::RemoveSnapshot(d) => gettext_f("Remove the snapshot schedule of {}", &[d]),
        Edit::SetReplication(r) => gettext_f(
            "Set the replication {}: {}",
            &[&r.name, &labels::replication(r)],
        ),
        Edit::RemoveReplication(n) => gettext_f("Remove the replication {}", &[n]),
        Edit::SetNotify(n) => gettext_f("Notifications: {}", &[&labels::notify_on(n.on)]),
        Edit::SetAlerts(a) => gettext_f("Health alerts: {}", &[&labels::alerts(a)]),
    }
}

/// One line describing a change.
pub fn change_line(change: &Change) -> String {
    match change {
        Change::CreateDataset { name, request } => match request {
            Request::DatasetCreate {
                volume_size: Some(size),
                ..
            } => gettext_f("Create the volume {} ({})", &[name, &labels::size(*size)]),
            _ => gettext_f("Create the dataset {}", &[name]),
        },
        Change::Set {
            target,
            property,
            actual,
            wanted,
            ..
        } => gettext_f(
            "{}: set {} to {} (now {})",
            &[
                target,
                property,
                wanted,
                &actual.clone().unwrap_or_else(|| gettext("not set")),
            ],
        ),
        Change::Inherit {
            target,
            property,
            actual,
        } => gettext_f("{}: inherit {} (now {})", &[target, property, actual]),
        Change::Automation(edit) => edit_line(edit),
        Change::Manual { target, reason } => {
            gettext_f("By hand · {}: {}", &[target, &manual_reason(reason)])
        }
    }
}

/// A summary: “3 changes, 1 by hand, 2 datasets not managed”.
pub fn summary(plan: &Plan) -> String {
    if !plan.has_drift() {
        return if plan.unmanaged.is_empty() {
            gettext("No drift: the server matches the file.")
        } else {
            gettext_f(
                "No drift: the server matches the file. Datasets not in the file (left alone): {}",
                &[&plan.unmanaged.len().to_string()],
            )
        };
    }
    let manual = plan.manual_steps();
    let mut text = gettext_f(
        "Drift: {} change(s) to apply, {} to do by hand.",
        &[
            &(plan.changes.len() - manual).to_string(),
            &manual.to_string(),
        ],
    );
    if !plan.unmanaged.is_empty() {
        text.push(' ');
        text.push_str(&gettext_f(
            "Datasets not in the file (left alone): {}",
            &[&plan.unmanaged.len().to_string()],
        ));
    }
    text
}

/// The most sensitive class among the changes, for the ticket.
pub fn plan_class(plan: &Plan) -> OperationClass {
    plan.requests()
        .iter()
        .map(Request::class)
        .max()
        .unwrap_or(OperationClass::Read)
}

/// Why the plan cannot be applied on this server, if it cannot.
pub fn plan_unavailable(plan: &Plan, caps: &Capabilities) -> Option<String> {
    plan.requests()
        .iter()
        .find_map(|r| caps.check(r).err())
        .map(|reason| labels::unavailable(&reason))
}

/// Applies the plan, one request after the other, and stops at the first
/// failure. `progress` is told each change before it runs.
pub fn apply(
    server: &Server,
    caps: &Capabilities,
    plan: &Plan,
    ticket: Option<String>,
    mut progress: impl FnMut(usize, &Change),
) -> Result<usize, Box<(Change, ActionError)>> {
    let mut done = 0;
    for (index, change) in plan.changes.iter().enumerate() {
        let Some(request) = change.request() else {
            continue;
        };
        progress(index, change);
        let mut envelope = Envelope::new(request);
        if let Some(ticket) = &ticket {
            envelope = envelope.with_ticket(ticket.clone());
        }
        execute(server, caps, &envelope).map_err(|e| Box::new((change.clone(), e)))?;
        done += 1;
    }
    Ok(done)
}
