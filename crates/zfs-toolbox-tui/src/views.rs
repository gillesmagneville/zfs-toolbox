// SPDX-License-Identifier: GPL-3.0-only
//! Contents of each section, as list lines with their details. The
//! sections and wording follow the GTK application.

use std::collections::BTreeMap;

use gettextrs::{gettext, ngettext};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use zfs_core::access::Capabilities;
use zfs_core::automation::JobKind;
use zfs_core::dataset::KeyStatus;
use zfs_core::inventory::Inventory;
use zfs_core::properties::{Property, Source};
use zfs_core::propinfo::Scope;
use zfs_core::server::Server;
use zfs_core::status::ScanKind;
use zfs_core::version::ZfsVersion;
use zfs_toolbox_common::actions::Subject;
use zfs_toolbox_common::i18n::{fill, gettext_f};
use zfs_toolbox_common::labels;
use zfs_toolbox_common::propinfo;
use zfs_toolbox_common::sendrecv;
use zfs_toolbox_common::tone::{self, Tone};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Pools,
    Datasets,
    Snapshots,
    Health,
    Tuning,
    Automation,
    Configuration,
    Servers,
}

/// What Enter does on a line of the Configuration section.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Command {
    ExportYaml,
    ExportAnsible,
    Compare,
}

impl Tab {
    pub const ALL: [Tab; 9] = [
        Tab::Overview,
        Tab::Pools,
        Tab::Datasets,
        Tab::Snapshots,
        Tab::Health,
        Tab::Tuning,
        Tab::Automation,
        Tab::Configuration,
        Tab::Servers,
    ];

    pub fn title(self) -> String {
        match self {
            Tab::Overview => gettext("Overview"),
            Tab::Pools => gettext("Pools"),
            Tab::Datasets => gettext("Datasets"),
            Tab::Snapshots => gettext("Snapshots"),
            Tab::Health => gettext("Health"),
            Tab::Tuning => gettext("Tuning"),
            Tab::Automation => gettext("Automation"),
            Tab::Configuration => gettext("Configuration"),
            Tab::Servers => gettext("Servers"),
        }
    }
}

#[derive(Clone)]
pub enum PropertyTarget {
    Pool(String),
    Dataset(String),
}

/// One line of a section, with what the details panel shows for it.
pub struct Item {
    pub line: Line<'static>,
    pub details: Vec<(String, String)>,
    pub properties: Option<PropertyTarget>,
    /// What the actions of this line apply to.
    pub subject: Option<Subject>,
    /// What Enter does, in the Configuration section.
    pub command: Option<Command>,
    pub selectable: bool,
}

impl Item {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            line: Line::from(text.into()),
            details: Vec::new(),
            properties: None,
            subject: None,
            command: None,
            selectable: true,
        }
    }

    pub fn heading(text: impl Into<String>) -> Self {
        Self {
            line: Line::from(text.into()).bold(),
            details: Vec::new(),
            properties: None,
            subject: None,
            command: None,
            selectable: false,
        }
    }

    fn blank() -> Self {
        Self {
            selectable: false,
            ..Self::text("")
        }
    }

    fn row(name: String, value: String, ok: Option<bool>) -> Self {
        Self::toned(name, value, ok.map_or(Tone::Neutral, Tone::of))
    }

    /// A line with a value in the colour of its state, after its symbol.
    fn toned(name: String, value: String, tone: Tone) -> Self {
        let spans = vec![Span::raw(name), Span::raw("  "), tone_span(value, tone)];
        Self {
            line: Line::from(spans),
            details: Vec::new(),
            properties: None,
            subject: None,
            command: None,
            selectable: true,
        }
    }

    /// Adds a value after the main one, in the colour of its state.
    fn with_extra(mut self, value: String, tone: Tone) -> Self {
        self.line.spans.push(Span::raw("  "));
        self.line.spans.push(tone_span(value, tone));
        self
    }

    fn with_details(mut self, details: Vec<(String, String)>) -> Self {
        self.details = details;
        self
    }

    fn with_properties(mut self, target: PropertyTarget) -> Self {
        self.properties = Some(target);
        self
    }

    fn with_subject(mut self, subject: Subject) -> Self {
        self.subject = Some(subject);
        self
    }
}

/// Orange where the terminal has 256 colours, yellow otherwise.
fn orange() -> Color {
    let term = std::env::var("TERM").unwrap_or_default();
    if term.contains("256") || std::env::var_os("COLORTERM").is_some() {
        Color::Indexed(208)
    } else {
        Color::Yellow
    }
}

/// The style of a state: green, orange or red (bold), dim when there is
/// nothing to judge.
pub fn tone_style(tone: Tone) -> Style {
    match tone {
        Tone::Neutral => Style::new().dim(),
        Tone::Good => Style::new().fg(Color::Green),
        Tone::Warning => Style::new().fg(orange()).bold(),
        Tone::Danger => Style::new().fg(Color::Red).bold(),
    }
}

/// A value after the symbol of its state (✔ ▲ ✖), so that the state can
/// be read without colours.
pub fn toned_text(value: String, tone: Tone) -> String {
    match tone {
        Tone::Neutral => value,
        _ => format!("{} {value}", tone.symbol()),
    }
}

fn tone_span(value: String, tone: Tone) -> Span<'static> {
    Span::styled(toned_text(value, tone), tone_style(tone))
}

/// The state of a value of the details panel, from its symbol.
pub fn detail_tone(value: &str) -> Tone {
    [Tone::Good, Tone::Warning, Tone::Danger]
        .into_iter()
        .find(|t| value.starts_with(t.symbol()))
        .unwrap_or(Tone::Neutral)
}

/// The line stating the overall state of the pools.
fn summary_item(inventory: &Inventory) -> Item {
    let tone = tone::server(inventory, tone::now());
    let mut item = Item::text("");
    item.line = Line::from(tone_span(labels::tone_summary(tone), tone));
    item.selectable = false;
    item
}

fn indent(depth: usize) -> String {
    "  ".repeat(depth)
}

pub fn property_items(target: &PropertyTarget, properties: &[Property]) -> Vec<Item> {
    let (name, is_pool) = match target {
        PropertyTarget::Pool(name) => (name, true),
        PropertyTarget::Dataset(name) => (name, false),
    };
    let width = properties.iter().map(|p| p.name.len()).max().unwrap_or(0);
    let scope = if is_pool { Scope::Pool } else { Scope::Dataset };
    let used = properties
        .iter()
        .find(|p| p.name == "used")
        .and_then(|p| p.value.parse().ok());
    // What can be changed first, under a heading, then the rest.
    let (editable, fixed) = propinfo::split_editable(scope, properties);
    let mut items = Vec::new();
    for (heading, list) in [
        (gettext("Changeable"), editable),
        (gettext("Read-only"), fixed),
    ] {
        if list.is_empty() {
            continue;
        }
        items.push(Item::heading(format!("{heading} ({})", list.len())));
        for p in list {
            let mut item = Item::text("");
            let shown = propinfo::display_value(scope, &p.name, &p.value);
            // Risky values (sync=disabled...) in orange or red.
            let value = match tone::property(scope, &p.name, &p.value, &Default::default()) {
                Tone::Neutral | Tone::Good => Span::raw(shown).bold(),
                risky => tone_span(shown, risky),
            };
            item.line = Line::from(vec![
                Span::raw(format!("{:width$}  ", p.name)),
                value,
                Span::raw(format!("  ({})", labels::property_source(&p.source))).dim(),
            ]);
            // The help panel under the list shows these lines.
            item.details = propinfo::help(scope, &p.name)
                .into_iter()
                .map(|line| (String::new(), line))
                .collect();
            // Statistics and read-only values (source `-`) cannot change.
            if p.source != Source::None {
                item.subject = Some(Subject::Property {
                    target: name.clone(),
                    is_pool,
                    property: p.clone(),
                    used,
                });
            }
            items.push(item);
        }
    }
    items
}

pub fn items(
    tab: Tab,
    server: &Server,
    servers: &[Server],
    problems: &[String],
    inventory: &Result<Inventory, String>,
    caps: &Capabilities,
) -> Vec<Item> {
    if tab == Tab::Servers {
        return servers_items(server, servers, problems);
    }
    let inventory = match inventory {
        Ok(inventory) => inventory,
        Err(detail) => {
            return vec![
                Item::heading(gettext("Could not read the OpenZFS status")),
                Item::text(detail.clone()),
            ]
        }
    };
    let mut items = match tab {
        Tab::Overview => overview_items(server, inventory, caps),
        Tab::Pools => pools_items(inventory),
        Tab::Tuning => tuning_items(inventory),
        Tab::Datasets => datasets_items(inventory),
        Tab::Snapshots => snapshots_items(inventory, sendrecv::peers(servers, server)),
        Tab::Health => health_items(server, inventory),
        Tab::Automation => automation_items(server, inventory),
        Tab::Configuration => configuration_items(),
        Tab::Servers => unreachable!(),
    };
    if !matches!(tab, Tab::Overview | Tab::Health) {
        items.push(Item::blank());
        let mut note = Item::text(labels::changes_summary(caps));
        note.line = note.line.dim();
        note.selectable = false;
        items.push(note);
    }
    items
}

fn section_error(detail: &str) -> Vec<Item> {
    vec![
        Item::heading(gettext("Could not read this information")),
        Item::text(detail.to_owned()),
    ]
}

fn overview_items(server: &Server, inventory: &Inventory, caps: &Capabilities) -> Vec<Item> {
    let mut items = vec![
        Item::heading(labels::server_name(server)),
        Item::row(gettext("Connection"), labels::transport(server), None),
        Item::row(
            gettext("Elevation"),
            labels::elevation(server.elevation),
            None,
        ),
        Item::blank(),
        Item::heading("OpenZFS"),
    ];
    let unknown = gettext("Unknown");
    let version = inventory.version.as_ref();
    let module = match version {
        Some(ZfsVersion {
            kernel: Some(k), ..
        }) => k.clone(),
        Some(_) => gettext("Not loaded"),
        None => unknown.clone(),
    };
    items.push(Item::row(
        gettext("Tools version"),
        version.map_or(unknown, |v| v.userland.clone()),
        None,
    ));
    items.push(Item::row(gettext("Kernel module"), module, None));
    items.push(Item::blank());
    items.push(Item::heading(gettext("Changes")));
    items.push(Item::text(labels::changes_summary(caps)));
    items.push(Item::row(
        gettext("Ticket number"),
        labels::ticket_policy(caps.policy.require_ticket),
        None,
    ));
    items.push(Item::blank());
    items.push(Item::heading(gettext("Pools")));
    if inventory.pools.as_ref().is_ok_and(|p| !p.is_empty()) {
        items.push(summary_item(inventory));
    }
    match &inventory.pools {
        Err(detail) => items.push(Item::row(
            gettext("Could not list the pools"),
            detail.clone(),
            Some(false),
        )),
        Ok(pools) if pools.is_empty() => items.push(Item::text(gettext("No imported pool"))),
        Ok(pools) => {
            for pool in pools {
                let scan = labels::scan(
                    inventory
                        .status_of(&pool.name)
                        .and_then(|s| s.scan.as_ref()),
                );
                let limits = tone::limits(inventory);
                let mut row = Item::toned(
                    pool.name.clone(),
                    labels::health(&pool.health),
                    tone::pool_state(pool, inventory),
                );
                if let Some(space) = inventory
                    .datasets
                    .as_ref()
                    .ok()
                    .and_then(|d| zfs_core::space::pool_space(pool, d))
                {
                    row = row.with_extra(
                        gettext_f("{} used", &[&labels::percent(f32::from(space.percent()))]),
                        tone::pool_space(&space, &limits),
                    );
                }
                items.push(row.with_details(vec![
                    (
                        gettext("Space"),
                        labels::pool_summary(pool, inventory.datasets.as_deref().ok()),
                    ),
                    (gettext("Scrub"), scan),
                ]));
            }
        }
    }
    items
}

fn pools_items(inventory: &Inventory) -> Vec<Item> {
    let pools = match &inventory.pools {
        Ok(pools) => pools,
        Err(detail) => return section_error(detail),
    };
    let mut items = vec![
        Item::row(
            gettext("This server"),
            gettext("Create or import a pool: press a"),
            None,
        )
        .with_subject(Subject::Server),
        Item::blank(),
    ];
    if pools.is_empty() {
        items.push(Item::text(gettext("No imported pool")));
        return items;
    }
    let limits = tone::limits(inventory);
    let now = tone::now();
    for pool in pools {
        let status = inventory.status_of(&pool.name);
        let space = inventory
            .datasets
            .as_ref()
            .ok()
            .and_then(|d| zfs_core::space::pool_space(pool, d));
        let mut details = Vec::new();
        match &space {
            Some(space) => {
                details.push((
                    gettext("Available to the datasets"),
                    toned_text(
                        labels::pool_available(space),
                        tone::pool_space(space, &limits),
                    ),
                ));
                details.push((
                    gettext("Free in the pool (raw)"),
                    labels::pool_raw_free(space),
                ));
                if space.set_aside > 0 {
                    details.push((gettext("Difference"), labels::pool_set_aside_help()));
                }
            }
            None => details.push((gettext("Free"), labels::size(pool.free))),
        }
        details.extend([
            (
                gettext("Allocated (raw)"),
                gettext_f(
                    "{} of {}",
                    &[&labels::size(pool.allocated), &labels::size(pool.size)],
                ),
            ),
            (
                gettext("Raw fill (zpool CAP)"),
                toned_text(
                    labels::percent(f32::from(pool.capacity)),
                    tone::capacity(pool.capacity, &limits),
                ),
            ),
            (
                gettext("Fragmentation"),
                toned_text(
                    pool.fragmentation
                        .map(|f| labels::percent(f32::from(f)))
                        .unwrap_or_else(|| "-".into()),
                    tone::fragmentation(pool.fragmentation),
                ),
            ),
        ]);
        if let Some(status) = status {
            details.push((
                gettext("Scrub"),
                toned_text(
                    labels::scan_with_age(status.scan.as_ref(), &limits, now),
                    tone::scan(status.scan.as_ref(), &limits, now),
                ),
            ));
            for (label, value) in [
                (gettext("Problem"), &status.status),
                (gettext("Recommended action"), &status.action),
                (gettext("Documentation"), &status.see),
            ] {
                if let Some(value) = value {
                    details.push((label, value.clone()));
                }
            }
            if status.errors.is_some() {
                details.push((
                    gettext("Data errors"),
                    toned_text(
                        labels::data_errors(status.errors.as_deref()),
                        tone::data_errors(status),
                    ),
                ));
            }
        }
        let mut row = Item::toned(
            pool.name.clone(),
            labels::health(&pool.health),
            tone::pool_state(pool, inventory),
        );
        if let Some(space) = &space {
            row = row.with_extra(
                gettext_f("{} used", &[&labels::percent(f32::from(space.percent()))]),
                tone::pool_space(space, &limits),
            );
        }
        items.push(
            row.with_details(details)
                .with_properties(PropertyTarget::Pool(pool.name.clone()))
                .with_subject(Subject::Pool {
                    name: pool.name.clone(),
                    scan: status.and_then(|s| s.scan.as_ref()).map(|s| s.kind),
                }),
        );
        // Layout and devices.
        if let Some(status) = status {
            let mut parents: Vec<&str> = Vec::new();
            for device in &status.devices {
                parents.truncate(device.depth);
                let parent = parents.last().copied().unwrap_or("");
                parents.push(device.name.as_str());
                if device.depth == 0 && !device.is_heading {
                    continue;
                }
                if device.is_heading {
                    let mut item = Item::text(format!(
                        "{}{}",
                        indent(1),
                        labels::device_heading(&device.name, device.class)
                    ));
                    item.line = item.line.italic();
                    item.selectable = false;
                    items.push(item);
                    continue;
                }
                let state = device
                    .state
                    .as_deref()
                    .map(labels::device_state)
                    .unwrap_or_default();
                let device_tone = tone::device(device);
                let mut details = vec![(gettext("Role"), labels::device_class(device.class))];
                if device.read_errors.is_some() {
                    details.push((
                        gettext("Device errors"),
                        gettext_f(
                            "Errors: {} read, {} write, {} checksum",
                            &[
                                &device.read_errors.unwrap_or(0).to_string(),
                                &device.write_errors.unwrap_or(0).to_string(),
                                &device.checksum_errors.unwrap_or(0).to_string(),
                            ],
                        ),
                    ));
                }
                if let Some(note) = &device.note {
                    details.push((gettext("Details"), note.clone()));
                }
                items.push(
                    Item::toned(
                        format!("{}{}", indent(device.depth + 1), device.name),
                        state,
                        device_tone,
                    )
                    .with_details(details)
                    .with_subject(Subject::Device {
                        pool: status.name.clone(),
                        device: device.name.clone(),
                        top_level: device.depth == 1,
                        in_mirror: parent.starts_with("mirror")
                            || parent.starts_with("replacing")
                            || parent.starts_with("spare-"),
                    }),
                );
            }
        }
        items.push(Item::blank());
    }
    items
}

fn datasets_items(inventory: &Inventory) -> Vec<Item> {
    let datasets = match &inventory.datasets {
        Ok(datasets) => datasets,
        Err(detail) => return section_error(detail),
    };
    if datasets.is_empty() {
        return vec![Item::text(gettext("No dataset"))];
    }
    datasets
        .iter()
        .map(|dataset| {
            let short = dataset.name.rsplit('/').next().unwrap_or(&dataset.name);
            let mut summary = gettext_f(
                "{} used, {} available",
                &[
                    &labels::size(dataset.used),
                    &labels::size(dataset.available),
                ],
            );
            // A key not loaded is shown in orange after the summary.
            if dataset.encryption.is_some() && dataset.key_status != KeyStatus::Unavailable {
                summary = format!("{summary} · {}", labels::key_status(dataset.key_status));
            }
            if dataset.resume_token.is_some() {
                summary = format!(
                    "{summary} · {}",
                    gettext("Interrupted transfer, can be resumed")
                );
            }
            let mut details = vec![
                (gettext("Full name"), dataset.name.clone()),
                (gettext("Type"), labels::dataset_kind(dataset.kind)),
                (gettext("Referenced"), labels::size(dataset.referenced)),
            ];
            if let Some(mountpoint) = &dataset.mountpoint {
                details.push((
                    gettext("Mount point"),
                    format!("{mountpoint} ({})", labels::yes_no(dataset.mounted)),
                ));
            }
            details.push((gettext("Encryption"), labels::encryption(dataset)));
            if dataset.encryption.is_some() {
                if let Some(root) = &dataset.encryption_root {
                    details.push((gettext("Encryption root"), root.clone()));
                }
                if let Some(format) = &dataset.key_format {
                    details.push((gettext("Key format"), format.clone()));
                }
                if let Some(location) = &dataset.key_location {
                    details.push((gettext("Key location"), labels::key_location(location)));
                }
            }
            let space_tone = tone::dataset_space(&dataset.name, inventory);
            let key_tone = tone::key_status(dataset.key_status);
            let mut row = Item::row(format!("{}{short}", indent(dataset.depth())), summary, None);
            if space_tone > Tone::Good {
                row = row.with_extra(gettext("Quota nearly reached"), space_tone);
            }
            if key_tone == Tone::Warning {
                row = row.with_extra(labels::key_status(dataset.key_status), key_tone);
            }
            row.with_details(details)
                .with_properties(PropertyTarget::Dataset(dataset.name.clone()))
                .with_subject(Subject::Dataset(Box::new(dataset.clone())))
        })
        .collect()
}

fn snapshots_items(inventory: &Inventory, peers: Vec<String>) -> Vec<Item> {
    let snapshots = match &inventory.snapshots {
        Ok(snapshots) => snapshots,
        Err(detail) => return section_error(detail),
    };
    if snapshots.is_empty() {
        return vec![Item::text(gettext("No snapshot"))];
    }
    let mut items = Vec::new();
    if let Err(detail) = &inventory.holds {
        items.push(Item::text(gettext_f(
            "Could not read the holds: {}",
            &[detail],
        )));
    }
    let mut by_dataset: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for snapshot in snapshots {
        by_dataset
            .entry(snapshot.dataset())
            .or_default()
            .push(snapshot);
    }
    // Read once: looking up the earlier snapshots and holds again for each
    // snapshot was quadratic (minutes with tens of thousands).
    let index = sendrecv::SnapshotIndex::new(inventory);
    for (dataset, list) in by_dataset {
        let total: u64 = list.iter().map(|s| s.used).sum();
        items.push(Item::heading(format!(
            "{dataset} — {}",
            fill(
                ngettext(
                    "{} snapshot, {} used",
                    "{} snapshots, {} used",
                    list.len() as u32
                ),
                &[&list.len().to_string(), &labels::size(total)]
            )
        )));
        for snapshot in list {
            let tags = index.holds(&snapshot.name);
            let mut details = vec![
                (gettext("Full name"), snapshot.name.clone()),
                (gettext("Created"), labels::date_time(snapshot.creation)),
                (
                    gettext("Used"),
                    gettext_f(
                        "{} used, {} referenced",
                        &[
                            &labels::size(snapshot.used),
                            &labels::size(snapshot.referenced),
                        ],
                    ),
                ),
            ];
            let mut value = labels::date_time(snapshot.creation);
            if snapshot.holds > 0 {
                details.push((gettext("Holds"), tags.join(", ")));
                value = format!(
                    "{value} · {}",
                    gettext_f("Held by: {}", &[&tags.join(", ")])
                );
            }
            items.push(
                Item::row(format!("  {}", snapshot.short_name()), value, None)
                    .with_details(details)
                    .with_properties(PropertyTarget::Dataset(snapshot.name.clone()))
                    .with_subject(index.subject(snapshot, peers.clone())),
            );
        }
    }
    items
}

/// The link to the Grafana dashboard of the server, at the top of Health.
fn grafana_item(server: &Server) -> Item {
    let subject = Subject::grafana(&server.name);
    let Subject::Grafana { link, .. } = &subject else {
        unreachable!()
    };
    let status = zfs_toolbox_common::grafana::status(link.as_deref());
    Item::row("Grafana".to_owned(), status.clone(), None)
        .with_details(vec![
            ("Grafana".to_owned(), status),
            (
                gettext("Setting up"),
                zfs_toolbox_common::grafana::setup_help(),
            ),
        ])
        .with_subject(subject)
}

fn health_items(server: &Server, inventory: &Inventory) -> Vec<Item> {
    let statuses = match &inventory.statuses {
        Ok(statuses) => statuses,
        Err(detail) => return section_error(detail),
    };
    if statuses.is_empty() {
        return vec![Item::text(gettext("No imported pool"))];
    }
    let limits = tone::limits(inventory);
    let now = tone::now();
    let mut items = vec![summary_item(inventory), grafana_item(server), Item::blank()];
    for status in statuses {
        let device_errors = status.device_errors();
        let pool = inventory
            .pools
            .as_ref()
            .ok()
            .and_then(|pools| pools.iter().find(|p| p.name == status.name));
        // Everything that colours the pool, so that the summary above
        // never points at something this view does not show.
        let pool_tone = pool.map_or_else(
            || tone::pool_status(status),
            |p| tone::pool(p, inventory, now),
        );
        let mut details = vec![(
            gettext("State"),
            match &status.status {
                Some(text) if status.state.is_problem() || pool_tone > Tone::Good => text.clone(),
                _ if pool_tone > Tone::Good => gettext("This pool needs attention."),
                _ => gettext("No problem detected."),
            },
        )];
        if let Some(scan) = &status.scan {
            if scan.kind != ScanKind::Never {
                details.push((gettext("Details"), scan.text.clone()));
            }
        }
        details.push((
            gettext("Device errors"),
            toned_text(
                device_errors.to_string(),
                tone::device_errors(device_errors),
            ),
        ));
        details.push((
            gettext("Data errors"),
            toned_text(
                labels::data_errors(status.errors.as_deref()),
                tone::data_errors(status),
            ),
        ));
        items.push(
            Item::toned(
                status.name.clone(),
                labels::health(&status.state),
                tone::pool_status(status),
            )
            .with_details(details)
            .with_properties(PropertyTarget::Pool(status.name.clone())),
        );
        items.push(Item::toned(
            format!("{}{}", indent(1), gettext("Scrub")),
            labels::scan_with_age(status.scan.as_ref(), &limits, now),
            tone::scan(status.scan.as_ref(), &limits, now),
        ));
        // The space counts in the state of the pool too.
        if let Some(pool) = pool {
            if let Some(space) = inventory
                .datasets
                .as_ref()
                .ok()
                .and_then(|d| zfs_core::space::pool_space(pool, d))
            {
                items.push(Item::toned(
                    format!("{}{}", indent(1), gettext("Available to the datasets")),
                    labels::pool_available(&space),
                    tone::pool_space(&space, &limits),
                ));
            }
            items.push(Item::toned(
                format!("{}{}", indent(1), gettext("Raw fill (zpool CAP)")),
                labels::percent(f32::from(pool.capacity)),
                tone::capacity(pool.capacity, &limits),
            ));
        }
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
            let state = device
                .state
                .as_deref()
                .map(labels::device_state)
                .unwrap_or_default();
            items.push(
                Item::toned(
                    format!("{}{}", indent(1), device.name),
                    state,
                    tone::device(device),
                )
                .with_details(vec![(
                    gettext("Device errors"),
                    gettext_f(
                        "Errors: {} read, {} write, {} checksum",
                        &[
                            &device.read_errors.unwrap_or(0).to_string(),
                            &device.write_errors.unwrap_or(0).to_string(),
                            &device.checksum_errors.unwrap_or(0).to_string(),
                        ],
                    ),
                )]),
            );
        }
        items.push(Item::blank());
    }
    items
}

fn tuning_items(inventory: &Inventory) -> Vec<Item> {
    let mut items = vec![Item::heading(gettext("ARC cache"))];
    match &inventory.arc {
        Ok(stats) => {
            let ratio = |r: Option<f32>| r.map(labels::percent).unwrap_or_else(|| "-".into());
            items.push(Item::row(
                gettext("Current size"),
                labels::size(stats.size),
                None,
            ));
            items.push(Item::row(
                gettext("Target size"),
                labels::size(stats.target),
                None,
            ));
            items.push(Item::row(
                gettext("Limits"),
                gettext_f(
                    "{} to {}",
                    &[&labels::size(stats.min), &labels::size(stats.max)],
                ),
                None,
            ));
            items.push(Item::row(
                gettext("Hit ratio"),
                ratio(stats.hit_ratio()),
                None,
            ));
            if stats.l2_size > 0 || stats.l2_hits > 0 {
                items.push(Item::row(
                    gettext("L2ARC size"),
                    labels::size(stats.l2_size),
                    None,
                ));
                items.push(Item::row(
                    gettext("L2ARC hit ratio"),
                    ratio(stats.l2_hit_ratio()),
                    None,
                ));
            }
        }
        Err(detail) => items.push(Item::row(
            gettext("Could not read the ARC statistics"),
            detail.clone(),
            Some(false),
        )),
    }
    items.push(Item::blank());
    items.push(Item::heading(gettext("Module parameters")));
    let mut note = Item::text(gettext(
        "Changes apply at once and last until the next reboot. To keep them, add them to /etc/modprobe.d/zfs.conf.",
    ));
    note.line = note.line.dim();
    note.selectable = false;
    items.push(note);
    match &inventory.tunables {
        Ok(list) if list.is_empty() => {
            items.push(Item::text(gettext("The ZFS module is not loaded.")))
        }
        Ok(list) => {
            let width = list.iter().map(|t| t.name.len()).max().unwrap_or(0);
            for tunable in list {
                let mut item = Item::text("");
                item.line = Line::from(vec![
                    Span::raw(format!("{:width$}  ", tunable.name)),
                    Span::raw(tunable.value.clone()).bold(),
                ]);
                items.push(item.with_subject(Subject::Tunable(tunable.clone())));
            }
        }
        Err(detail) => items.push(Item::row(
            gettext("Could not read the module parameters"),
            detail.clone(),
            Some(false),
        )),
    }
    items
}

fn servers_items(current: &Server, servers: &[Server], problems: &[String]) -> Vec<Item> {
    let mut items = vec![Item::heading(gettext_f(
        "The list is read from {} and from {}.",
        &[
            "/etc/zfs-toolbox/servers.toml",
            "~/.config/zfs-toolbox/servers.toml",
        ],
    ))];
    for server in servers {
        let marker = if server.name == current.name {
            "● "
        } else {
            "  "
        };
        let mut details = vec![
            (gettext("Connection"), labels::transport(server)),
            (gettext("Elevation"), labels::elevation(server.elevation)),
        ];
        if let Some(command) = &server.elevation_command {
            details.push((gettext("Elevation command"), command.clone()));
        }
        if server.elevation == zfs_core::server::Elevation::None {
            details.push((
                gettext("Changes"),
                labels::unavailable(&zfs_core::access::Unavailable::ReadOnly),
            ));
        }
        items.push(
            Item::row(
                format!("{marker}{}", labels::server_name(server)),
                labels::transport(server),
                None,
            )
            .with_details(details),
        );
    }
    if !problems.is_empty() {
        items.push(Item::blank());
        items.push(Item::heading(gettext("Problems in the server files")));
        for problem in problems {
            items.push(Item::row(String::new(), problem.clone(), Some(false)));
        }
    }
    items
}

fn automation_items(server: &Server, inventory: &Inventory) -> Vec<Item> {
    let overview = match &inventory.automation {
        Ok(overview) => overview,
        Err(detail) => return section_error(detail),
    };
    let config = &overview.config;
    let state_row = |kind: JobKind, id: &str| {
        let state = overview.state.job(kind, id);
        let ok = state.map(|s| s.ok);
        (labels::job_state(state), ok)
    };
    let mut status = Item::toned(
        gettext("Agent"),
        labels::agent_status(overview),
        Tone::good_or_warning(overview.installed && overview.timer_active),
    );
    status.subject = Some(Subject::Automation {
        notify: config.notify.clone(),
        webhook: overview.webhook,
    });
    status.details = vec![(gettext("Agent"), labels::agent_status(overview))];
    let mut items = vec![
        Item::text(gettext(
            "Snapshots, retention and replications run on the server by the ZFS Toolbox agent, even when no interface is open. Press a on a line for its actions; on the first line to add a schedule or a replication.",
        )),
        Item::blank(),
        status,
        Item::blank(),
        Item::heading(gettext("Scheduled snapshots")),
    ];
    if config.snapshots.is_empty() {
        items.push(Item::text(gettext(
            "None. Press a on the agent line, or on a dataset, to add one.",
        )));
    }
    for policy in &config.snapshots {
        let (state, ok) = state_row(JobKind::Snapshot, &policy.dataset);
        items.push(
            Item::row(policy.dataset.clone(), labels::snapshot_policy(policy), ok)
                .with_details(vec![
                    (gettext("Frequency"), labels::interval(policy.interval)),
                    (gettext("Retention"), labels::keep(&policy.keep)),
                    (
                        gettext("Also the datasets below"),
                        labels::yes_no(policy.recursive),
                    ),
                    (gettext("Last run"), state),
                ])
                .with_subject(Subject::SnapshotPolicy(Box::new(policy.clone()))),
        );
    }
    items.push(Item::blank());
    items.push(Item::heading(gettext("Replications")));
    if config.replications.is_empty() {
        items.push(Item::text(gettext(
            "None. Press a on the agent line, or on a dataset, to add one.",
        )));
    }
    for job in &config.replications {
        let (state, ok) = state_row(JobKind::Replication, &job.name);
        items.push(
            Item::row(job.name.clone(), labels::replication(job), ok)
                .with_details(vec![
                    (gettext("Source"), job.source.clone()),
                    (gettext("Target"), job.destination()),
                    (gettext("Frequency"), labels::interval(job.interval)),
                    (gettext("Retention on the target"), labels::keep(&job.keep)),
                    (gettext("Last run"), state),
                ])
                .with_subject(Subject::Replication(Box::new(job.clone()))),
        );
    }
    items.push(Item::blank());
    items.push(Item::heading(gettext("Health alerts")));
    let checks_help =
        gettext("Checked by the agent at every run, even without any job, and sent as below.");
    items.push(
        Item::row(gettext("Checks"), labels::alerts(&config.alerts), None)
            .with_details(vec![
                (gettext("Checks"), labels::alerts(&config.alerts)),
                (gettext("Health alerts"), checks_help),
            ])
            .with_subject(Subject::Alerts(config.alerts)),
    );
    let problems = labels::active_alerts(&overview.state);
    if problems.is_empty() {
        items.push(Item::row(
            gettext("Last run"),
            gettext("No problem found at the last run."),
            Some(true),
        ));
    }
    for problem in problems {
        items.push(Item::toned(gettext("Problem"), problem, Tone::Warning));
    }
    items.push(Item::blank());
    items.push(Item::heading(gettext("Desktop notifications")));
    let desktop_config = zfs_toolbox_common::desktop::DesktopConfig::load();
    let followed = desktop_config.follows(&server.name);
    let active = zfs_toolbox_common::desktop::timer_active();
    let status = labels::desktop_status(followed, active, desktop_config.paused);
    let mut details = vec![
        (gettext("This desktop"), status.clone()),
        (
            gettext("Desktop notifications"),
            gettext("On this computer, for the user of this session: failed jobs and health alerts of this server, even when ZFS Toolbox is closed."),
        ),
    ];
    if zfs_toolbox_common::desktop::has_session_bus() {
        details.push((
            gettext("Notification area"),
            labels::tray_status(zfs_toolbox_common::desktop::tray_host_available()),
        ));
    }
    let start = labels::start_mode(desktop_config.start_hidden);
    details.push((gettext("Start-up of the window"), start.clone()));
    let subject = Subject::Desktop {
        server: server.name.clone(),
        followed,
        active,
        start_hidden: desktop_config.start_hidden,
    };
    items.push(
        Item::row(gettext("This desktop"), status, None)
            .with_details(details.clone())
            .with_subject(subject.clone()),
    );
    items.push(
        Item::row(gettext("Start-up of the window"), start, None)
            .with_details(details)
            .with_subject(subject),
    );
    items.push(Item::blank());
    items.push(Item::heading(gettext("Notifications")));
    let mut notify = Item::row(gettext("Send"), labels::notify_on(config.notify.on), None);
    notify.subject = Some(Subject::Automation {
        notify: config.notify.clone(),
        webhook: overview.webhook,
    });
    items.push(notify);
    let mut email = Item::row(
        gettext("E-mail address"),
        config
            .notify
            .email
            .clone()
            .unwrap_or_else(|| gettext("None")),
        None,
    );
    email.subject = Some(Subject::Automation {
        notify: config.notify.clone(),
        webhook: overview.webhook,
    });
    items.push(email);
    let mut webhook = Item::row(
        gettext("Webhook"),
        if overview.webhook {
            gettext("Set (readable by root only)")
        } else {
            gettext("None")
        },
        None,
    );
    webhook.subject = Some(Subject::Automation {
        notify: config.notify.clone(),
        webhook: overview.webhook,
    });
    items.push(webhook);
    items.push(Item::blank());
    items.push(Item::heading(gettext("Metrics (Prometheus)")));
    match &inventory.exporter {
        Ok(status) => {
            let description = gettext(
                "The state of this server for Prometheus, Grafana or any tool that reads its format: pools, disks, scrubs, datasets, snapshots, ARC and the jobs above.",
            );
            // Off by default: stopped is not a problem.
            let mut exporter = Item::toned(
                gettext("Exporter"),
                labels::exporter_status(status),
                if status.active {
                    Tone::Good
                } else {
                    Tone::Neutral
                },
            )
            .with_details(vec![
                (gettext("Exporter"), labels::exporter_status(status)),
                (gettext("Metrics (Prometheus)"), description),
            ]);
            exporter.subject = Some(Subject::Exporter(Box::new(status.clone())));
            items.push(exporter);
        }
        Err(detail) => items.push(Item::row(
            gettext("Could not read the state of the exporter"),
            detail.clone(),
            Some(false),
        )),
    }
    items
}

fn configuration_items() -> Vec<Item> {
    let note = |text: String| Item {
        selectable: false,
        ..Item::text(text)
    };
    let export = gettext(
        "Describes the pools, the datasets with their local properties, and the automation of this server. Keep it in version control, compare it later, or apply it to another server.",
    );
    let command = |title: String, subtitle: String, command: Command| {
        let mut details = vec![(title.clone(), subtitle)];
        if command != Command::Compare {
            details.push((gettext("Export"), export.clone()));
        }
        let mut item = Item::text(title).with_details(details);
        item.command = Some(command);
        item
    };
    vec![
        Item::heading(gettext("Export")),
        command(
            gettext("YAML file"),
            gettext("To compare and apply with ZFS Toolbox (application, terminal or command line)."),
            Command::ExportYaml,
        ),
        command(
            gettext("Ansible playbook"),
            gettext("Uses the community.general.zfs module; the automation is copied as is."),
            Command::ExportAnsible,
        ),
        Item::blank(),
        Item::heading(gettext("Compare with a file")),
        command(
            gettext("Desired state"),
            gettext(
                "Shows what differs between a file and this server, then applies the changes after your confirmation. Datasets left out of the file are never touched and nothing is destroyed; what can only be set at creation is listed as a step to do by hand.",
            ),
            Command::Compare,
        ),
        Item::blank(),
        note(gettext("Press Enter on a line. Also from the command line: export, plan and apply (see --help).")),
    ]
}
