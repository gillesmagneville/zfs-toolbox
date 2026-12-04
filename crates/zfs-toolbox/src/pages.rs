// SPDX-License-Identifier: GPL-3.0-only
//! The pages: pools, datasets, snapshots, health, tuning, automation and
//! servers.
//!
//! Each page is rebuilt from the [`Inventory`] of the selected server.
//! Every object has a "⋮" menu with its actions (see [`crate::actions`]).
//! The terminal interface shows the same sections with the same labels
//! and actions.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use zfs_core::automation::{JobKind, JobState};
use zfs_core::inventory::Inventory;
use zfs_core::server::Server;
use zfs_core::status::PoolStatus;
use zfs_toolbox_common::i18n::{fill, gettext_f};
use zfs_toolbox_common::labels;

use zfs_toolbox_common::actions::{self, Subject};

use crate::actions::{button_row, menu_button, open, ActionContext};
use crate::widgets::{
    escape, help_button, indented, info_row, properties_expander, property_row, spinner,
    status_label, status_page, summary_row, tone_row, toned_property_row, toned_row, toned_value,
    usage_bar, PropertyTarget,
};
use zfs_core::dataset::KeyStatus;
use zfs_core::propinfo::Scope;
use zfs_toolbox_common::tone::{self, Tone};

/// What every page is built from.
pub struct Context {
    pub server: Server,
    /// The servers known to the application, and problems in their files.
    pub servers: Vec<Server>,
    pub config_problems: Vec<String>,
    pub inventory: Result<Inventory, String>,
    /// The server's capabilities and the window, for the actions.
    pub actions: ActionContext,
    /// This desktop's notifications, read in the background with the
    /// inventory (`systemctl` and `gdbus` must not run in the window's
    /// thread: a slow answer froze the window).
    pub desktop: DesktopState,
}

/// The state of this desktop's notifications.
#[derive(Debug, Clone, Copy, Default)]
pub struct DesktopState {
    /// The user timer runs.
    pub timer_active: bool,
    /// A notification area can show the icon (`None` without a desktop
    /// session).
    pub tray_host: Option<bool>,
}

impl DesktopState {
    /// Reads it; slow, to run in the background.
    pub fn read() -> Self {
        let session = zfs_toolbox_common::desktop::has_session_bus();
        Self {
            timer_active: zfs_toolbox_common::desktop::timer_active(),
            tray_host: session.then(zfs_toolbox_common::desktop::tray_host_available),
        }
    }
}

/// A page of the main window.
pub struct Page {
    /// For the timing log.
    name: &'static str,
    bin: adw::Bin,
    build: fn(&Context, &Inventory) -> gtk::Widget,
    /// Pages that work without an inventory (the server list).
    needs_inventory: bool,
}

impl Page {
    fn new(name: &'static str, build: fn(&Context, &Inventory) -> gtk::Widget) -> Self {
        Self {
            name,
            bin: adw::Bin::new(),
            build,
            needs_inventory: true,
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn widget(&self) -> &adw::Bin {
        &self.bin
    }

    pub fn loading(&self) {
        self.bin.set_child(Some(&spinner()));
    }

    pub fn show(&self, context: &Context) {
        let child = match (&context.inventory, self.needs_inventory) {
            (Ok(inventory), _) => (self.build)(context, inventory),
            (Err(_), false) => servers_page(context),
            (Err(detail), true) => status_page(
                "dialog-error-symbolic",
                &gettext("Could not read the OpenZFS status"),
                detail,
            )
            .upcast(),
        };
        self.bin.set_child(Some(&child));
    }

    pub fn pools() -> Self {
        Self::new("pools", pools_page)
    }
    pub fn datasets() -> Self {
        Self::new("datasets", datasets_page)
    }
    pub fn snapshots() -> Self {
        Self::new("snapshots", snapshots_page)
    }
    pub fn health() -> Self {
        Self::new("health", health_page)
    }
    pub fn tuning() -> Self {
        Self::new("tuning", tuning_page)
    }
    pub fn automation() -> Self {
        Self::new("automation", automation_page)
    }
    pub fn declarative() -> Self {
        Self::new("declarative", crate::declarative::page)
    }
    pub fn servers() -> Self {
        Self {
            needs_inventory: false,
            ..Self::new("servers", |context, _| servers_page(context))
        }
    }
}

/// How changes are made on this server, or why they are not possible.
fn changes_note(context: &Context) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder()
        .description(escape(&labels::changes_summary(&context.actions.caps)))
        .build()
}

/// A header suffix with a status and the actions menu.
fn suffix(status: Option<gtk::Box>, menu: gtk::MenuButton) -> gtk::Box {
    let suffix = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    if let Some(status) = status {
        suffix.append(&status);
    }
    suffix.append(&menu);
    suffix
}

fn section_error(detail: &str) -> gtk::Widget {
    status_page(
        "dialog-error-symbolic",
        &gettext("Could not read this information"),
        detail,
    )
    .upcast()
}

// ----- Pools -------------------------------------------------------------

fn device_rows(context: &Context, group: &adw::ExpanderRow, status: &PoolStatus) {
    // Parent of each device, to know which ones are in a mirror.
    let mut parents: Vec<&str> = Vec::new();
    for device in &status.devices {
        parents.truncate(device.depth);
        let parent = parents.last().copied().unwrap_or("");
        parents.push(device.name.as_str());
        let title = if device.is_heading {
            labels::device_heading(&device.name, device.class)
        } else {
            device.name.clone()
        };
        let row = adw::ActionRow::builder()
            .title(escape(&indented(&title, device.depth)))
            .build();
        if device.is_heading {
            row.add_css_class("heading");
            group.add_row(&row);
            continue;
        }
        let mut details = Vec::new();
        if device.read_errors.is_some() {
            details.push(gettext_f(
                "Errors: {} read, {} write, {} checksum",
                &[
                    &device.read_errors.unwrap_or(0).to_string(),
                    &device.write_errors.unwrap_or(0).to_string(),
                    &device.checksum_errors.unwrap_or(0).to_string(),
                ],
            ));
        }
        if let Some(note) = &device.note {
            details.push(note.clone());
        }
        if !details.is_empty() {
            row.set_subtitle(&escape(&details.join(" · ")));
        }
        if let Some(state) = &device.state {
            let tone = tone::device(device);
            row.add_suffix(&status_label(&labels::device_state(state), tone));
            tone_row(&row, tone);
        }
        if device.depth > 0 {
            row.add_suffix(&menu_button(
                &context.actions,
                Subject::Device {
                    pool: status.name.clone(),
                    device: device.name.clone(),
                    top_level: device.depth == 1,
                    in_mirror: parent.starts_with("mirror")
                        || parent.starts_with("replacing")
                        || parent.starts_with("spare-"),
                },
            ));
        }
        group.add_row(&row);
    }
}

fn pools_page(context: &Context, inventory: &Inventory) -> gtk::Widget {
    let pools = match &inventory.pools {
        Ok(pools) => pools,
        Err(detail) => return section_error(detail),
    };
    let page = adw::PreferencesPage::new();
    let server_group = changes_note(context);
    server_group.set_title(&escape(&gettext("This server")));
    server_group.add(&button_row(&context.actions, Subject::Server));
    page.add(&server_group);
    if pools.is_empty() {
        page.add(
            &adw::PreferencesGroup::builder()
                .title(escape(&gettext("No imported pool")))
                .build(),
        );
    }
    let limits = tone::limits(inventory);
    let now = tone::now();
    for pool in pools {
        let space = inventory
            .datasets
            .as_ref()
            .ok()
            .and_then(|d| zfs_core::space::pool_space(pool, d));
        let description = labels::pool_summary(pool, inventory.datasets.as_deref().ok());
        let group = adw::PreferencesGroup::builder()
            .title(escape(&pool.name))
            .description(escape(&description))
            .build();
        let scan = inventory
            .status_of(&pool.name)
            .and_then(|s| s.scan.as_ref())
            .map(|s| s.kind);
        group.set_header_suffix(Some(&suffix(
            Some(status_label(
                &labels::health(&pool.health),
                tone::pool_state(pool, inventory),
            )),
            menu_button(
                &context.actions,
                Subject::Pool {
                    name: pool.name.clone(),
                    scan,
                },
            ),
        )));

        match &space {
            Some(space) => {
                // The gauge, then the value and its ⓘ button.
                let tone = tone::pool_space(space, &limits);
                let available = adw::ActionRow::builder()
                    .title(escape(&gettext("Available to the datasets")))
                    .build();
                if let Some(tooltip) =
                    zfs_toolbox_common::propinfo::tooltip(Scope::Dataset, "available")
                {
                    available.set_tooltip_text(Some(&tooltip));
                }
                let total = space.used.saturating_add(space.available);
                if total > 0 {
                    available.add_suffix(&usage_bar(space.used as f64 / total as f64, &limits));
                }
                available.add_suffix(&toned_value(&labels::pool_available(space), tone));
                available.add_suffix(&help_button(Scope::Dataset, "available"));
                tone_row(&available, tone);
                group.add(&available);
                let raw = property_row(
                    &gettext("Free in the pool (raw)"),
                    &labels::pool_raw_free(space),
                    Scope::Pool,
                    "free",
                );
                if space.set_aside > 0 {
                    raw.set_subtitle(&escape(&labels::pool_set_aside_help()));
                }
                group.add(&raw);
            }
            None => group.add(&property_row(
                &gettext("Free"),
                &labels::size(pool.free),
                Scope::Pool,
                "free",
            )),
        }
        group.add(&property_row(
            &gettext("Allocated (raw)"),
            &gettext_f(
                "{} of {}",
                &[&labels::size(pool.allocated), &labels::size(pool.size)],
            ),
            Scope::Pool,
            "allocated",
        ));
        group.add(&toned_property_row(
            &gettext("Raw fill (zpool CAP)"),
            &labels::percent(f32::from(pool.capacity)),
            tone::capacity(pool.capacity, &limits),
            Scope::Pool,
            "capacity",
        ));
        group.add(&toned_property_row(
            &gettext("Fragmentation"),
            &pool
                .fragmentation
                .map(|f| labels::percent(f32::from(f)))
                .unwrap_or_else(|| "-".into()),
            tone::fragmentation(pool.fragmentation),
            Scope::Pool,
            "fragmentation",
        ));

        if let Some(status) = inventory.status_of(&pool.name) {
            group.add(&toned_row(
                &gettext("Scrub"),
                &labels::scan_with_age(status.scan.as_ref(), &limits, now),
                tone::scan(status.scan.as_ref(), &limits, now),
            ));
            if let Some(text) = &status.status {
                let problem = info_row(&gettext("Problem"), text);
                tone_row(&problem, tone::pool_status(status).max(Tone::Warning));
                group.add(&problem);
            }
            if let Some(text) = &status.action {
                group.add(&info_row(&gettext("Recommended action"), text));
            }
            if let Some(text) = &status.see {
                group.add(&info_row(&gettext("Documentation"), text));
            }
            if status.errors.is_some() {
                group.add(&toned_row(
                    &gettext("Data errors"),
                    &labels::data_errors(status.errors.as_deref()),
                    tone::data_errors(status),
                ));
            }
            let layout = adw::ExpanderRow::builder()
                .title(escape(&gettext("Layout and devices")))
                .subtitle(escape(
                    &ngettext(
                        "{} device",
                        "{} devices",
                        status
                            .devices
                            .iter()
                            .filter(|d| !d.is_heading && d.depth > 0)
                            .count() as u32,
                    )
                    .replacen(
                        "{}",
                        &status
                            .devices
                            .iter()
                            .filter(|d| !d.is_heading && d.depth > 0)
                            .count()
                            .to_string(),
                        1,
                    ),
                ))
                .build();
            device_rows(context, &layout, status);
            tone_row(
                &layout,
                status
                    .devices
                    .iter()
                    .filter(|d| !d.is_heading && d.depth > 0)
                    .map(tone::device)
                    .fold(Tone::Neutral, Tone::worst),
            );
            group.add(&layout);
        }
        group.add(&properties_expander(
            &context.actions,
            PropertyTarget::Pool(pool.name.clone()),
        ));
        page.add(&group);
    }
    page.upcast()
}

// ----- Datasets ----------------------------------------------------------

fn datasets_page(context: &Context, inventory: &Inventory) -> gtk::Widget {
    let datasets = match &inventory.datasets {
        Ok(datasets) => datasets,
        Err(detail) => return section_error(detail),
    };
    if datasets.is_empty() {
        return status_page("folder-symbolic", &gettext("No dataset"), "").upcast();
    }
    let page = adw::PreferencesPage::new();
    // The dataset last unfolded: the place where “Create…” starts.
    let current: Rc<RefCell<Option<String>>> = Rc::default();
    let note = changes_note(context);
    note.add(&create_button(&context.actions, datasets, &current, None));
    page.add(&note);
    let mut snapshot_counts: std::collections::HashMap<&str, usize> = Default::default();
    for snapshot in inventory.snapshots.as_deref().unwrap_or_default() {
        *snapshot_counts.entry(snapshot.dataset()).or_default() += 1;
    }
    let mut groups: BTreeMap<&str, adw::PreferencesGroup> = BTreeMap::new();
    for dataset in datasets {
        let group = groups.entry(dataset.pool()).or_insert_with(|| {
            let group = adw::PreferencesGroup::builder()
                .title(escape(dataset.pool()))
                .header_suffix(&create_button(
                    &context.actions,
                    datasets,
                    &current,
                    Some(dataset.pool()),
                ))
                .build();
            page.add(&group);
            group
        });
        let short = dataset.name.rsplit('/').next().unwrap_or(&dataset.name);
        let mut summary = vec![gettext_f(
            "{} used, {} available",
            &[
                &labels::size(dataset.used),
                &labels::size(dataset.available),
            ],
        )];
        // A key not loaded is shown as a badge instead.
        if dataset.encryption.is_some() && dataset.key_status != KeyStatus::Unavailable {
            summary.push(labels::key_status(dataset.key_status));
        }
        if dataset.resume_token.is_some() {
            summary.push(gettext("Interrupted transfer, can be resumed"));
        }
        let row = adw::ExpanderRow::builder()
            .title(escape(&indented(short, dataset.depth())))
            .subtitle(escape(&summary.join(" · ")))
            .build();
        // Orange or red when its own quota is nearly reached, or its key
        // is not loaded.
        let space_tone = tone::dataset_space(&dataset.name, inventory);
        let key_tone = tone::key_status(dataset.key_status);
        // Badges go in one box with the ⋮ button, on its left: an expander
        // row's actions are prepended, so adding them one by one would put
        // the ⋮ before the badges and out of line with the other rows.
        let badges = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        if space_tone > Tone::Good {
            badges.append(&status_label(&gettext("Quota nearly reached"), space_tone));
        }
        if key_tone == Tone::Warning {
            badges.append(&status_label(
                &labels::key_status(dataset.key_status),
                key_tone,
            ));
        }
        tone_row(&row, space_tone.worst(key_tone));
        row.add_row(&info_row(&gettext("Full name"), &dataset.name));
        {
            let current = current.clone();
            let name = dataset.name.clone();
            row.connect_expanded_notify(move |row| {
                if row.is_expanded() {
                    current.replace(Some(name.clone()));
                }
            });
        }
        let ds = Scope::Dataset;
        row.add_row(&property_row(
            &gettext("Type"),
            &labels::dataset_kind(dataset.kind),
            ds,
            "type",
        ));
        row.add_row(&property_row(
            &gettext("Referenced"),
            &labels::size(dataset.referenced),
            ds,
            "referenced",
        ));
        if let Some(mountpoint) = &dataset.mountpoint {
            row.add_row(&property_row(
                &gettext("Mount point"),
                mountpoint,
                ds,
                "mountpoint",
            ));
            row.add_row(&property_row(
                &gettext("Mounted"),
                &labels::yes_no(dataset.mounted),
                ds,
                "mounted",
            ));
        }
        row.add_row(&property_row(
            &gettext("Encryption"),
            &labels::encryption(dataset),
            ds,
            "encryption",
        ));
        if dataset.encryption.is_some() {
            if let Some(root) = &dataset.encryption_root {
                row.add_row(&property_row(
                    &gettext("Encryption root"),
                    root,
                    ds,
                    "encryptionroot",
                ));
            }
            if let Some(format) = &dataset.key_format {
                row.add_row(&property_row(
                    &gettext("Key format"),
                    format,
                    ds,
                    "keyformat",
                ));
            }
            if let Some(location) = &dataset.key_location {
                row.add_row(&property_row(
                    &gettext("Key location"),
                    &labels::key_location(location),
                    ds,
                    "keylocation",
                ));
            }
        }
        let snapshots = snapshot_counts
            .get(dataset.name.as_str())
            .copied()
            .unwrap_or(0);
        row.add_row(&info_row(&gettext("Snapshots"), &snapshots.to_string()));
        row.add_row(&properties_expander(
            &context.actions,
            PropertyTarget::Dataset(dataset.name.clone()),
        ));
        let badges = badges.first_child().is_some().then_some(badges);
        row.add_action(&suffix(
            badges,
            menu_button(
                &context.actions,
                Subject::Dataset(Box::new(dataset.clone())),
            ),
        ));
        group.add(&row);
    }
    page.upcast()
}

/// The button creating a dataset or a zvol: in `pool` for the button of
/// a pool, otherwise in the dataset last unfolded (else the first pool).
/// The parent can be changed in the form.
fn create_button(
    context: &ActionContext,
    datasets: &[zfs_core::dataset::Dataset],
    current: &Rc<RefCell<Option<String>>>,
    pool: Option<&str>,
) -> gtk::Widget {
    let button = match pool {
        None => gtk::Button::builder()
            .label(gettext("Create a dataset or zvol…"))
            .halign(gtk::Align::Start)
            .css_classes(["suggested-action", "pill"])
            .margin_top(6)
            .build(),
        Some(pool) => gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .tooltip_text(gettext_f("Create a dataset or zvol in {}", &[pool]))
            .build(),
    };
    // Whether creating is possible somewhere, and why not.
    match actions::create_dataset(datasets, None, &context.caps).map(|a| a.availability) {
        Some(Ok(())) => {}
        Some(Err(reason)) => {
            button.set_sensitive(false);
            button.set_tooltip_text(Some(&reason));
            return button.upcast();
        }
        None => {
            button.set_sensitive(false);
            return button.upcast();
        }
    }
    let context = context.clone();
    let datasets = datasets.to_vec();
    let current = current.clone();
    let pool = pool.map(str::to_owned);
    button.connect_clicked(move |_| {
        let start = pool.clone().or_else(|| current.borrow().clone());
        if let Some(action) = actions::create_dataset(&datasets, start.as_deref(), &context.caps) {
            open(&context, action);
        }
    });
    button.upcast()
}

// ----- Snapshots ---------------------------------------------------------

fn snapshots_page(context: &Context, inventory: &Inventory) -> gtk::Widget {
    let snapshots = match &inventory.snapshots {
        Ok(snapshots) => snapshots,
        Err(detail) => return section_error(detail),
    };
    if snapshots.is_empty() {
        return status_page("document-open-recent-symbolic", &gettext("No snapshot"), "").upcast();
    }
    let page = adw::PreferencesPage::new();
    page.add(&changes_note(context));
    if let Err(detail) = &inventory.holds {
        page.add(
            &adw::PreferencesGroup::builder()
                .description(escape(&gettext_f(
                    "Could not read the holds: {}",
                    &[detail],
                )))
                .build(),
        );
    }
    let mut by_dataset: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for snapshot in snapshots {
        by_dataset
            .entry(snapshot.dataset())
            .or_default()
            .push(snapshot);
    }
    let group = adw::PreferencesGroup::builder()
        .title(escape(
            &ngettext("{} snapshot", "{} snapshots", snapshots.len() as u32).replacen(
                "{}",
                &snapshots.len().to_string(),
                1,
            ),
        ))
        .build();
    // Read once for every snapshot: looking up the earlier snapshots and
    // the holds again for each one was quadratic, and froze the window
    // for minutes on servers with tens of thousands of snapshots.
    let index = zfs_toolbox_common::sendrecv::SnapshotIndex::new(inventory);
    let peers = zfs_toolbox_common::sendrecv::peers(&context.servers, &context.server);
    for (dataset, list) in by_dataset {
        let total: u64 = list.iter().map(|s| s.used).sum();
        let expander = adw::ExpanderRow::builder()
            .title(escape(dataset))
            .subtitle(escape(&fill(
                ngettext(
                    "{} snapshot, {} used",
                    "{} snapshots, {} used",
                    list.len() as u32,
                ),
                &[&list.len().to_string(), &labels::size(total)],
            )))
            .build();
        let rows: Vec<SnapshotRow> = list
            .into_iter()
            .map(|snapshot| SnapshotRow {
                tags: index.holds(&snapshot.name).to_vec(),
                subject: index.subject(snapshot, peers.clone()),
                snapshot: snapshot.clone(),
            })
            .collect();
        // The rows are made the first time the dataset is unfolded: a
        // window holding a widget per snapshot of the server got slow.
        let pending = RefCell::new(Some(rows));
        let actions = context.actions.clone();
        let name = dataset.to_owned();
        expander.connect_expanded_notify(move |expander| {
            if !expander.is_expanded() {
                return;
            }
            let Some(rows) = pending.borrow_mut().take() else {
                return;
            };
            let _span = crate::timing::span(format!("snapshot rows of {name} ({})", rows.len()));
            for row in rows {
                expander.add_row(&snapshot_row(&actions, row));
            }
        });
        group.add(&expander);
    }
    page.add(&group);
    page.upcast()
}

/// What a snapshot row shows, kept until its dataset is unfolded.
struct SnapshotRow {
    snapshot: zfs_core::snapshot::Snapshot,
    tags: Vec<String>,
    subject: Subject,
}

fn snapshot_row(actions: &ActionContext, row: SnapshotRow) -> adw::ActionRow {
    let SnapshotRow {
        snapshot,
        tags,
        subject,
    } = row;
    let mut details = vec![
        labels::date_time(snapshot.creation),
        gettext_f(
            "{} used, {} referenced",
            &[
                &labels::size(snapshot.used),
                &labels::size(snapshot.referenced),
            ],
        ),
    ];
    if snapshot.holds > 0 {
        details.push(gettext_f("Held by: {}", &[&tags.join(", ")]));
    }
    let row = adw::ActionRow::builder()
        .title(escape(snapshot.short_name()))
        .subtitle(escape(&details.join(" · ")))
        .build();
    if snapshot.holds > 0 {
        let icon = gtk::Image::from_icon_name("changes-prevent-symbolic");
        icon.set_tooltip_text(Some(&gettext("Held: cannot be destroyed")));
        row.add_suffix(&icon);
    }
    row.add_suffix(&menu_button(actions, subject));
    row
}

// ----- Health ------------------------------------------------------------

/// The row that opens the Grafana dashboard of the server, with its
/// settings in the "⋮" menu.
fn grafana_row(context: &Context) -> adw::ActionRow {
    let subject = Subject::grafana(&context.server.name);
    let Subject::Grafana { link, .. } = &subject else {
        unreachable!()
    };
    let row = adw::ActionRow::builder()
        .title("Grafana")
        .subtitle(escape(&zfs_toolbox_common::grafana::status(
            link.as_deref(),
        )))
        .subtitle_lines(0)
        .tooltip_text(zfs_toolbox_common::grafana::setup_help())
        .build();
    row.add_prefix(&gtk::Image::from_icon_name("web-browser-symbolic"));
    // Without an address, the button asks for it.
    let wanted = if link.is_some() {
        actions::ActionId::GrafanaOpen
    } else {
        actions::ActionId::GrafanaSet
    };
    if let Some(action) = actions::actions(&subject, &context.actions.caps)
        .into_iter()
        .find(|a| a.id == wanted)
    {
        let button = gtk::Button::builder()
            .label(if link.is_some() {
                gettext("Open Grafana")
            } else {
                gettext("Set Grafana…")
            })
            .tooltip_text(&action.description)
            .valign(gtk::Align::Center)
            .build();
        if link.is_some() {
            button.add_css_class("suggested-action");
        }
        let actions_context = context.actions.clone();
        button.connect_clicked(move |_| open(&actions_context, action.clone()));
        row.add_suffix(&button);
    }
    row.add_suffix(&menu_button(&context.actions, subject));
    row
}

fn health_page(context: &Context, inventory: &Inventory) -> gtk::Widget {
    let statuses = match &inventory.statuses {
        Ok(statuses) => statuses,
        Err(detail) => return section_error(detail),
    };
    if statuses.is_empty() {
        return status_page(
            "utilities-system-monitor-symbolic",
            &gettext("No imported pool"),
            "",
        )
        .upcast();
    }
    let page = adw::PreferencesPage::new();
    let limits = tone::limits(inventory);
    let now = tone::now();
    let overall = adw::PreferencesGroup::new();
    overall.add(&summary_row(tone::server(inventory, now), ""));
    overall.add(&grafana_row(context));
    page.add(&overall);
    for status in statuses {
        let device_errors = status.device_errors();
        let pool = inventory
            .pools
            .as_ref()
            .ok()
            .and_then(|pools| pools.iter().find(|p| p.name == status.name));
        // Everything that colours the pool, so that the summary above
        // never points at something this page does not show.
        let pool_tone = pool.map_or_else(
            || tone::pool_status(status),
            |p| tone::pool(p, inventory, now),
        );
        let scan_tone = tone::scan(status.scan.as_ref(), &limits, now);
        let group = adw::PreferencesGroup::builder()
            .title(escape(&status.name))
            .description(escape(&match &status.status {
                Some(text) if status.state.is_problem() || pool_tone > Tone::Good => text.clone(),
                _ if pool_tone > Tone::Good => gettext("This pool needs attention."),
                _ => gettext("No problem detected."),
            }))
            .build();
        group.set_header_suffix(Some(&status_label(
            &labels::health(&status.state),
            tone::pool_status(status),
        )));
        group.add(&toned_row(
            &gettext("Scrub"),
            &labels::scan_with_age(status.scan.as_ref(), &limits, now),
            scan_tone,
        ));
        if let Some(scan) = &status.scan {
            if scan.kind != zfs_core::status::ScanKind::Never {
                group.add(&info_row(&gettext("Details"), &scan.text));
            }
        }
        group.add(&toned_row(
            &gettext("Device errors"),
            &device_errors.to_string(),
            tone::device_errors(device_errors),
        ));
        group.add(&toned_row(
            &gettext("Data errors"),
            &labels::data_errors(status.errors.as_deref()),
            tone::data_errors(status),
        ));
        // The space counts in the state of the pool: a pool that is
        // filling up is a point of attention too.
        if let Some(pool) = pool {
            if let Some(space) = inventory
                .datasets
                .as_ref()
                .ok()
                .and_then(|d| zfs_core::space::pool_space(pool, d))
            {
                group.add(&toned_row(
                    &gettext("Available to the datasets"),
                    &labels::pool_available(&space),
                    tone::pool_space(&space, &limits),
                ));
            }
            group.add(&toned_row(
                &gettext("Raw fill (zpool CAP)"),
                &labels::percent(f32::from(pool.capacity)),
                tone::capacity(pool.capacity, &limits),
            ));
        }
        // Devices needing attention.
        for device in &status.devices {
            if device.is_heading || device.depth == 0 {
                continue;
            }
            let state_ok = device
                .state
                .as_deref()
                .is_none_or(|s| matches!(s, "ONLINE" | "AVAIL" | "INUSE"));
            if state_ok && device.error_count() == 0 {
                continue;
            }
            let row = adw::ActionRow::builder()
                .title(escape(&device.name))
                .subtitle(escape(&gettext_f(
                    "Errors: {} read, {} write, {} checksum",
                    &[
                        &device.read_errors.unwrap_or(0).to_string(),
                        &device.write_errors.unwrap_or(0).to_string(),
                        &device.checksum_errors.unwrap_or(0).to_string(),
                    ],
                )))
                .build();
            let tone = tone::device(device);
            if let Some(state) = &device.state {
                row.add_suffix(&status_label(&labels::device_state(state), tone));
            }
            tone_row(&row, tone);
            group.add(&row);
        }
        page.add(&group);
    }
    page.upcast()
}

// ----- Tuning ------------------------------------------------------------

fn tuning_page(context: &Context, inventory: &Inventory) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    page.add(&changes_note(context));

    let arc = adw::PreferencesGroup::builder()
        .title(escape(&gettext("ARC cache")))
        .build();
    match &inventory.arc {
        Ok(stats) => {
            let ratio = |r: Option<f32>| r.map(labels::percent).unwrap_or_else(|| "-".into());
            arc.add(&info_row(
                &gettext("Current size"),
                &labels::size(stats.size),
            ));
            arc.add(&info_row(
                &gettext("Target size"),
                &labels::size(stats.target),
            ));
            arc.add(&info_row(
                &gettext("Limits"),
                &gettext_f(
                    "{} to {}",
                    &[&labels::size(stats.min), &labels::size(stats.max)],
                ),
            ));
            arc.add(&info_row(&gettext("Hit ratio"), &ratio(stats.hit_ratio())));
            if stats.l2_size > 0 || stats.l2_hits > 0 {
                arc.add(&info_row(
                    &gettext("L2ARC size"),
                    &labels::size(stats.l2_size),
                ));
                arc.add(&info_row(
                    &gettext("L2ARC hit ratio"),
                    &ratio(stats.l2_hit_ratio()),
                ));
            }
        }
        Err(detail) => arc.add(&info_row(
            &gettext("Could not read the ARC statistics"),
            detail,
        )),
    }
    page.add(&arc);

    let group = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Module parameters")))
        .description(escape(&gettext(
            "Changes apply at once and last until the next reboot. To keep them, add them to /etc/modprobe.d/zfs.conf.",
        )))
        .build();
    match &inventory.tunables {
        Ok(list) if list.is_empty() => {
            group.add(&info_row(&gettext("The ZFS module is not loaded."), ""));
        }
        Ok(list) => {
            let search = gtk::SearchEntry::builder()
                .placeholder_text(gettext("Filter the parameters"))
                .valign(gtk::Align::Center)
                .build();
            group.set_header_suffix(Some(&search));
            let mut rows = Vec::new();
            for tunable in list {
                let row = adw::ActionRow::builder()
                    .title(escape(&tunable.name))
                    .build();
                row.add_suffix(&crate::widgets::value_label(&tunable.value));
                row.add_suffix(&menu_button(
                    &context.actions,
                    Subject::Tunable(tunable.clone()),
                ));
                group.add(&row);
                rows.push((tunable.name.clone(), row));
            }
            search.connect_search_changed(move |search| {
                let filter = search.text().to_lowercase();
                for (name, row) in &rows {
                    row.set_visible(filter.is_empty() || name.contains(filter.as_str()));
                }
            });
        }
        Err(detail) => group.add(&info_row(
            &gettext("Could not read the module parameters"),
            detail,
        )),
    }
    page.add(&group);
    page.upcast()
}

// ----- Servers -----------------------------------------------------------

fn servers_page(context: &Context) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Servers")))
        .description(escape(&gettext_f(
            "The list is read from {} and from {}.",
            &[
                "/etc/zfs-toolbox/servers.toml",
                "~/.config/zfs-toolbox/servers.toml",
            ],
        )))
        .build();
    for server in &context.servers {
        let row = adw::ExpanderRow::builder()
            .title(escape(&labels::server_name(server)))
            .subtitle(escape(&labels::transport(server)))
            .build();
        row.add_row(&info_row(
            &gettext("Connection"),
            &labels::transport(server),
        ));
        row.add_row(&info_row(
            &gettext("Elevation"),
            &labels::elevation(server.elevation),
        ));
        if let Some(command) = &server.elevation_command {
            row.add_row(&info_row(&gettext("Elevation command"), command));
        }
        if server.elevation == zfs_core::server::Elevation::None {
            row.add_row(&info_row(
                &gettext("Changes"),
                &labels::unavailable(&zfs_core::access::Unavailable::ReadOnly),
            ));
        }
        if server.name == context.server.name {
            row.add_action(&gtk::Image::from_icon_name("object-select-symbolic"));
        }
        group.add(&row);
    }
    page.add(&group);
    if !context.config_problems.is_empty() {
        let problems = adw::PreferencesGroup::builder()
            .title(escape(&gettext("Problems in the server files")))
            .build();
        for problem in &context.config_problems {
            problems.add(&info_row("", problem));
        }
        page.add(&problems);
    }
    page.upcast()
}

// ----- Automation --------------------------------------------------------

fn automation_page(context: &Context, inventory: &Inventory) -> gtk::Widget {
    let overview = match &inventory.automation {
        Ok(overview) => overview,
        Err(detail) => return section_error(detail),
    };
    let config = &overview.config;
    let automation = || Subject::Automation {
        notify: config.notify.clone(),
        webhook: overview.webhook,
    };
    let page = adw::PreferencesPage::new();
    page.add(&changes_note(context));

    let agent = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Agent")))
        .description(escape(&gettext(
            "Snapshots, retention and replications run on the server by the ZFS Toolbox agent, even when the application is closed.",
        )))
        .build();
    agent.set_header_suffix(Some(&menu_button(&context.actions, automation())));
    let status = adw::ActionRow::builder()
        .title(escape(&labels::agent_status(overview)))
        .title_lines(0)
        .build();
    status.add_prefix(&tone_icon(Tone::good_or_warning(
        overview.installed && overview.timer_active,
    )));
    agent.add(&status);
    page.add(&agent);

    let job_row = |title: &str, subtitle: String, state: Option<&JobState>, subject: Subject| {
        let row = adw::ActionRow::builder()
            .title(escape(title))
            .subtitle(escape(&format!("{subtitle}\n{}", labels::job_state(state))))
            .subtitle_lines(0)
            .build();
        let status = state.map(|s| {
            status_label(
                &if s.ok {
                    gettext("OK")
                } else {
                    gettext("Failed")
                },
                Tone::of(s.ok),
            )
        });
        row.add_suffix(&suffix(status, menu_button(&context.actions, subject)));
        row
    };

    let snapshots = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Scheduled snapshots")))
        .build();
    if config.snapshots.is_empty() {
        snapshots.add(&info_row(
            &gettext("None. Add one from the menu above, or from a dataset."),
            "",
        ));
    }
    for policy in &config.snapshots {
        snapshots.add(&job_row(
            &policy.dataset,
            labels::snapshot_policy(policy),
            overview.state.job(JobKind::Snapshot, &policy.dataset),
            Subject::SnapshotPolicy(Box::new(policy.clone())),
        ));
    }
    page.add(&snapshots);

    let replications = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Replications")))
        .build();
    if config.replications.is_empty() {
        replications.add(&info_row(
            &gettext("None. Add one from the menu above, or from a dataset."),
            "",
        ));
    }
    for job in &config.replications {
        replications.add(&job_row(
            &job.name,
            labels::replication(job),
            overview.state.job(JobKind::Replication, &job.name),
            Subject::Replication(Box::new(job.clone())),
        ));
    }
    page.add(&replications);

    let alerts = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Health alerts")))
        .description(escape(&gettext(
            "Checked by the agent at every run, even without any job, and sent as below.",
        )))
        .build();
    alerts.set_header_suffix(Some(&menu_button(
        &context.actions,
        Subject::Alerts(config.alerts),
    )));
    alerts.add(&info_row(
        &gettext("Checks"),
        &labels::alerts(&config.alerts),
    ));
    let problems = labels::active_alerts(&overview.state);
    if problems.is_empty() {
        let row = adw::ActionRow::builder()
            .title(escape(&gettext("No problem found at the last run.")))
            .build();
        row.add_prefix(&tone_icon(Tone::Good));
        alerts.add(&row);
    }
    for problem in problems {
        let row = adw::ActionRow::builder()
            .title(escape(&problem))
            .title_lines(0)
            .build();
        row.add_prefix(&tone_icon(Tone::Warning));
        tone_row(&row, Tone::Warning);
        alerts.add(&row);
    }
    page.add(&alerts);

    let desktop = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Desktop notifications")))
        .description(escape(&gettext(
            "On this computer, for the user of this session: failed jobs and health alerts of this server, even when ZFS Toolbox is closed.",
        )))
        .build();
    let desktop_config = zfs_toolbox_common::desktop::DesktopConfig::load();
    let followed = desktop_config.follows(&context.server.name);
    let active = context.desktop.timer_active;
    desktop.set_header_suffix(Some(&menu_button(
        &context.actions,
        Subject::Desktop {
            server: context.server.name.clone(),
            followed,
            active,
            start_hidden: desktop_config.start_hidden,
        },
    )));
    desktop.add(&info_row(
        &gettext("This desktop"),
        &labels::desktop_status(followed, active, desktop_config.paused),
    ));
    if let Some(host) = context.desktop.tray_host {
        desktop.add(&info_row(
            &gettext("Notification area"),
            &labels::tray_status(host),
        ));
    }
    desktop.add(&info_row(
        &gettext("Start-up of the window"),
        &labels::start_mode(desktop_config.start_hidden),
    ));
    page.add(&desktop);

    let notify = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Notifications")))
        .description(escape(&gettext(
            "Reports of the jobs and health alerts, sent by the server.",
        )))
        .build();
    notify.set_header_suffix(Some(&menu_button(&context.actions, automation())));
    notify.add(&info_row(
        &gettext("Send"),
        &labels::notify_on(config.notify.on),
    ));
    notify.add(&info_row(
        &gettext("E-mail address"),
        &config
            .notify
            .email
            .clone()
            .unwrap_or_else(|| gettext("None")),
    ));
    notify.add(&info_row(
        &gettext("Webhook"),
        &if overview.webhook {
            gettext("Set (readable by root only)")
        } else {
            gettext("None")
        },
    ));
    page.add(&notify);

    let metrics = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Metrics (Prometheus)")))
        .description(escape(&gettext(
            "The state of this server for Prometheus, Grafana or any tool that reads its format: pools, disks, scrubs, datasets, snapshots, ARC and the jobs above.",
        )))
        .build();
    match &inventory.exporter {
        Ok(status) => {
            metrics.set_header_suffix(Some(&menu_button(
                &context.actions,
                Subject::Exporter(Box::new(status.clone())),
            )));
            let row = adw::ActionRow::builder()
                .title(escape(&labels::exporter_status(status)))
                .title_lines(0)
                .build();
            row.add_prefix(&if status.active {
                tone_icon(Tone::Good)
            } else {
                gtk::Image::from_icon_name("media-playback-stop-symbolic")
            });
            metrics.add(&row);
        }
        Err(detail) => metrics.add(&info_row(
            &gettext("Could not read the state of the exporter"),
            detail,
        )),
    }
    page.add(&metrics);
    page.upcast()
}

/// The icon of a state, in its colour.
fn tone_icon(tone: Tone) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(tone.icon().unwrap_or("emblem-ok-symbolic"));
    if let Some(class) = tone.css_class() {
        icon.add_css_class(class);
    }
    icon
}
