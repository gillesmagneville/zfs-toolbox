// SPDX-License-Identifier: GPL-3.0-only
//! Contents of each section, as list lines with their details. The
//! sections and wording follow the GTK application.

use std::collections::BTreeMap;

use gettextrs::{gettext, ngettext};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use zfs_core::inventory::Inventory;
use zfs_core::properties::Property;
use zfs_core::server::Server;
use zfs_core::status::ScanKind;
use zfs_core::version::ZfsVersion;
use zfs_toolbox_common::i18n::{fill, gettext_f};
use zfs_toolbox_common::labels;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Pools,
    Datasets,
    Snapshots,
    Health,
    Replication,
    Servers,
}

impl Tab {
    pub const ALL: [Tab; 7] = [
        Tab::Overview,
        Tab::Pools,
        Tab::Datasets,
        Tab::Snapshots,
        Tab::Health,
        Tab::Replication,
        Tab::Servers,
    ];

    pub fn title(self) -> String {
        match self {
            Tab::Overview => gettext("Overview"),
            Tab::Pools => gettext("Pools"),
            Tab::Datasets => gettext("Datasets"),
            Tab::Snapshots => gettext("Snapshots"),
            Tab::Health => gettext("Health"),
            Tab::Replication => gettext("Replication"),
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
    pub selectable: bool,
}

impl Item {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            line: Line::from(text.into()),
            details: Vec::new(),
            properties: None,
            selectable: true,
        }
    }

    fn heading(text: impl Into<String>) -> Self {
        Self {
            line: Line::from(text.into()).bold(),
            details: Vec::new(),
            properties: None,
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
        let mut spans = vec![Span::raw(name), Span::raw("  ")];
        let style = match ok {
            Some(true) => Style::new().fg(Color::Green),
            Some(false) => Style::new().fg(Color::Red),
            None => Style::new().dim(),
        };
        spans.push(Span::styled(value, style));
        Self {
            line: Line::from(spans),
            details: Vec::new(),
            properties: None,
            selectable: true,
        }
    }

    fn with_details(mut self, details: Vec<(String, String)>) -> Self {
        self.details = details;
        self
    }

    fn with_properties(mut self, target: PropertyTarget) -> Self {
        self.properties = Some(target);
        self
    }
}

fn indent(depth: usize) -> String {
    "  ".repeat(depth)
}

pub fn property_items(properties: &[Property]) -> Vec<Item> {
    let width = properties.iter().map(|p| p.name.len()).max().unwrap_or(0);
    properties
        .iter()
        .map(|p| {
            let mut item = Item::text("");
            item.line = Line::from(vec![
                Span::raw(format!("{:width$}  ", p.name)),
                Span::raw(p.value.clone()).bold(),
                Span::raw(format!("  ({})", labels::property_source(&p.source))).dim(),
            ]);
            item
        })
        .collect()
}

pub fn items(
    tab: Tab,
    server: &Server,
    servers: &[Server],
    problems: &[String],
    inventory: &Result<Inventory, String>,
) -> Vec<Item> {
    if tab == Tab::Servers {
        return servers_items(server, servers, problems);
    }
    if tab == Tab::Replication {
        return vec![
            Item::text(gettext("Copy datasets to another pool or another server.")),
            Item::text(gettext(
                "This section will be available in a future version.",
            )),
        ];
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
        Tab::Overview => overview_items(server, inventory),
        Tab::Pools => pools_items(inventory),
        Tab::Datasets => datasets_items(inventory),
        Tab::Snapshots => snapshots_items(inventory),
        Tab::Health => health_items(inventory),
        Tab::Replication | Tab::Servers => unreachable!(),
    };
    if !matches!(tab, Tab::Overview | Tab::Health) {
        items.push(Item::blank());
        let mut note = Item::text(labels::read_only_reason(server));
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

fn overview_items(server: &Server, inventory: &Inventory) -> Vec<Item> {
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
    items.push(Item::heading(gettext("Pools")));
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
                items.push(
                    Item::row(
                        pool.name.clone(),
                        labels::health(&pool.health),
                        Some(!pool.health.is_problem()),
                    )
                    .with_details(vec![
                        (
                            gettext("Used"),
                            gettext_f(
                                "{} used of {}",
                                &[&labels::size(pool.allocated), &labels::size(pool.size)],
                            ),
                        ),
                        (gettext("Scrub"), scan),
                    ]),
                );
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
    if pools.is_empty() {
        return vec![Item::text(gettext("No imported pool"))];
    }
    let mut items = Vec::new();
    for pool in pools {
        let status = inventory.status_of(&pool.name);
        let mut details = vec![
            (
                gettext("Used"),
                gettext_f(
                    "{} used of {}",
                    &[&labels::size(pool.allocated), &labels::size(pool.size)],
                ),
            ),
            (
                gettext("Capacity"),
                labels::percent(f32::from(pool.capacity)),
            ),
            (gettext("Free"), labels::size(pool.free)),
            (
                gettext("Fragmentation"),
                pool.fragmentation
                    .map(|f| labels::percent(f32::from(f)))
                    .unwrap_or_else(|| "-".into()),
            ),
        ];
        if let Some(status) = status {
            details.push((gettext("Scrub"), labels::scan(status.scan.as_ref())));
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
                    labels::data_errors(status.errors.as_deref()),
                ));
            }
        }
        items.push(
            Item::row(
                pool.name.clone(),
                labels::health(&pool.health),
                Some(!pool.health.is_problem()),
            )
            .with_details(details)
            .with_properties(PropertyTarget::Pool(pool.name.clone())),
        );
        // Layout and devices.
        if let Some(status) = status {
            for device in status
                .devices
                .iter()
                .filter(|d| d.depth > 0 || d.is_heading)
            {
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
                let ok = device
                    .state
                    .as_deref()
                    .is_none_or(|s| matches!(s, "ONLINE" | "AVAIL" | "INUSE"))
                    && device.error_count() == 0;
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
                    Item::row(
                        format!("{}{}", indent(device.depth + 1), device.name),
                        state,
                        Some(ok),
                    )
                    .with_details(details),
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
            if dataset.encryption.is_some() {
                summary = format!("{summary} · {}", labels::key_status(dataset.key_status));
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
            Item::row(format!("{}{short}", indent(dataset.depth())), summary, None)
                .with_details(details)
                .with_properties(PropertyTarget::Dataset(dataset.name.clone()))
        })
        .collect()
}

fn snapshots_items(inventory: &Inventory) -> Vec<Item> {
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
            let tags: Vec<String> = inventory
                .holds_of(&snapshot.name)
                .map(|h| h.tag.clone())
                .collect();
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
                    .with_properties(PropertyTarget::Dataset(snapshot.name.clone())),
            );
        }
    }
    items
}

fn health_items(inventory: &Inventory) -> Vec<Item> {
    let statuses = match &inventory.statuses {
        Ok(statuses) => statuses,
        Err(detail) => return section_error(detail),
    };
    if statuses.is_empty() {
        return vec![Item::text(gettext("No imported pool"))];
    }
    let mut items = Vec::new();
    for status in statuses {
        let device_errors = status.device_errors();
        let healthy = !status.state.is_problem() && !status.has_data_errors() && device_errors == 0;
        let mut details = vec![(
            gettext("State"),
            if healthy {
                gettext("No problem detected.")
            } else {
                status
                    .status
                    .clone()
                    .unwrap_or_else(|| gettext("This pool needs attention."))
            },
        )];
        if let Some(scan) = &status.scan {
            if scan.kind != ScanKind::Never {
                details.push((gettext("Details"), scan.text.clone()));
            }
        }
        details.push((gettext("Device errors"), device_errors.to_string()));
        details.push((
            gettext("Data errors"),
            labels::data_errors(status.errors.as_deref()),
        ));
        items.push(
            Item::row(
                status.name.clone(),
                labels::health(&status.state),
                Some(healthy),
            )
            .with_details(details)
            .with_properties(PropertyTarget::Pool(status.name.clone())),
        );
        items.push(Item::row(
            format!("{}{}", indent(1), gettext("Scrub")),
            labels::scan(status.scan.as_ref()),
            None,
        ));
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
                Item::row(format!("{}{}", indent(1), device.name), state, Some(false))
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
        details.push((gettext("Changes"), labels::read_only_reason(server)));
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
