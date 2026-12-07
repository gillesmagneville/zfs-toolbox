// SPDX-License-Identifier: GPL-3.0-only
//! The "Overview" page: server, OpenZFS version, pools at a glance and a
//! summary of how changes are made on the server.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use zfs_core::access::{Capabilities, Route};
use zfs_core::helper::{Envelope, Request};
use zfs_core::inventory::Inventory;
use zfs_core::version::ZfsVersion;
use zfs_toolbox_common::labels;

use crate::actions::ActionContext;
use crate::pages::Context;
use crate::widgets::{
    escape, info_row, spinner, status_label, status_page, summary_row, tone_row, usage_bar,
};
use zfs_toolbox_common::tone;

pub struct Overview {
    bin: adw::Bin,
}

impl Overview {
    pub fn new() -> Self {
        Self {
            bin: adw::Bin::new(),
        }
    }

    pub fn widget(&self) -> &adw::Bin {
        &self.bin
    }

    pub fn loading(&self) {
        self.bin.set_child(Some(&spinner()));
    }

    pub fn show(&self, context: &Context, missing_zfs: bool) {
        let child: gtk::Widget = match &context.inventory {
            Err(_) if missing_zfs => status_page(
                "dialog-warning-symbolic",
                &gettext("OpenZFS is not installed"),
                &gettext("Install the OpenZFS tools (the zfsutils-linux package on Debian and Ubuntu, the zfs package on Red Hat and derivatives), then refresh."),
            )
            .upcast(),
            Err(detail) => status_page(
                "dialog-error-symbolic",
                &gettext("Could not read the OpenZFS status"),
                detail,
            )
            .upcast(),
            Ok(inventory) => self.ready_page(context, inventory).upcast(),
        };
        self.bin.set_child(Some(&child));
    }

    fn ready_page(&self, context: &Context, inventory: &Inventory) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();
        let server = &context.server;

        // Server.
        let server_group = adw::PreferencesGroup::builder()
            .title(escape(&labels::server_name(server)))
            .build();
        server_group.add(&info_row(
            &gettext("Connection"),
            &labels::transport(server),
        ));
        server_group.add(&info_row(
            &gettext("Elevation"),
            &labels::elevation(server.elevation),
        ));
        page.add(&server_group);

        // OpenZFS versions.
        let zfs_group = adw::PreferencesGroup::builder().title("OpenZFS").build();
        let unknown = gettext("Unknown");
        let version = inventory.version.as_ref();
        let tools = version.map_or(unknown.clone(), |v| v.userland.clone());
        let module = match version {
            Some(ZfsVersion {
                kernel: Some(k), ..
            }) => k.clone(),
            Some(_) => gettext("Not loaded"),
            None => unknown,
        };
        zfs_group.add(&info_row(&gettext("Tools version"), &tools));
        zfs_group.add(&info_row(&gettext("Kernel module"), &module));
        page.add(&zfs_group);

        // Pools at a glance.
        let pools_group = adw::PreferencesGroup::builder()
            .title(escape(&gettext("Pools")))
            .build();
        match &inventory.pools {
            Err(detail) => {
                pools_group.add(&info_row(&gettext("Could not list the pools"), detail));
            }
            Ok(pools) if pools.is_empty() => {
                pools_group.add(&info_row(&gettext("No imported pool"), ""));
            }
            Ok(pools) => {
                let now = tone::now();
                let limits = tone::limits(inventory);
                pools_group.add(&summary_row(tone::server(inventory, now), ""));
                let count = pools.len().to_string();
                pools_group.set_description(Some(&escape(
                    &ngettext("{} imported pool", "{} imported pools", pools.len() as u32)
                        .replacen("{}", &count, 1),
                )));
                for pool in pools {
                    let mut subtitle = vec![labels::pool_summary(
                        pool,
                        inventory.datasets.as_deref().ok(),
                    )];
                    if let Some(status) = inventory.status_of(&pool.name) {
                        subtitle.push(labels::scan(status.scan.as_ref()));
                    }
                    let row = adw::ActionRow::builder()
                        .title(escape(&pool.name))
                        .subtitle(escape(&subtitle.join(" · ")))
                        .build();
                    if let Some(space) = inventory
                        .datasets
                        .as_ref()
                        .ok()
                        .and_then(|d| zfs_core::space::pool_space(pool, d))
                    {
                        let total = space.used.saturating_add(space.available);
                        if total > 0 {
                            row.add_suffix(&usage_bar(space.used as f64 / total as f64, &limits));
                        }
                    }
                    row.add_suffix(&status_label(
                        &labels::health(&pool.health),
                        tone::pool_state(pool, inventory),
                    ));
                    tone_row(&row, tone::pool(pool, inventory, now));
                    pools_group.add(&row);
                }
            }
        }
        page.add(&pools_group);

        // Administrator access, as found on the server.
        let caps = &context.actions.caps;
        let admin_group = adw::PreferencesGroup::builder()
            .title(escape(&gettext("Changes")))
            .description(escape(&labels::changes_summary(caps)))
            .build();
        admin_group.add(&info_row(
            &gettext("Ticket number"),
            &labels::ticket_policy(caps.policy.require_ticket),
        ));
        if let Some(delegation) = &caps.delegation {
            let delegated = delegation
                .permissions
                .values()
                .filter(|p| !p.is_empty())
                .count();
            admin_group.add(&info_row(
                &gettext("Datasets with delegated permissions"),
                &delegated.to_string(),
            ));
        }
        let test = gtk::Button::builder()
            .label(gettext("Test"))
            .valign(gtk::Align::Center)
            .build();
        let row = adw::ActionRow::builder()
            .title(escape(&gettext("Check administrator access")))
            .build();
        row.add_suffix(&test);
        if matches!(caps.route, Route::Helper(_)) && caps.can_change() {
            row.set_activatable_widget(Some(&test));
            let context = context.actions.clone();
            test.connect_clicked(move |button| test_admin_access(&context, button));
        } else {
            test.set_sensitive(false);
            row.set_subtitle(&escape(&gettext(
                "Available when changes go through the administration helper.",
            )));
        }
        admin_group.add(&row);
        page.add(&admin_group);

        page
    }
}

fn test_admin_access(context: &ActionContext, button: &gtk::Button) {
    button.set_sensitive(false);
    let button = button.clone();
    let context = context.clone();
    glib::spawn_future_local(async move {
        let server = context.server.clone();
        let caps = Capabilities::clone(&context.caps);
        let result = gio::spawn_blocking(move || {
            zfs_core::access::execute(&server, &caps, &Envelope::new(Request::Ping {}))
        })
        .await;
        let message = match result {
            Ok(Ok(_)) => gettext("Administrator access works."),
            Ok(Err(error)) => labels::action_error(&error),
            Err(_) => gettext("The administration helper crashed."),
        };
        context.ui.toasts.add_toast(crate::widgets::toast(&message));
        button.set_sensitive(true);
    });
}
