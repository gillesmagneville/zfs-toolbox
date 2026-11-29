// SPDX-License-Identifier: GPL-3.0-only
//! The "Overview" page: server, OpenZFS version, pools at a glance and a
//! check of the administrator access.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use zfs_core::inventory::Inventory;
use zfs_core::server::Elevation;
use zfs_core::version::ZfsVersion;
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;

use crate::helper_client;
use crate::pages::Context;
use crate::widgets::{escape, info_row, spinner, status_label, status_page};

pub struct Overview {
    bin: adw::Bin,
    toasts: adw::ToastOverlay,
}

impl Overview {
    pub fn new(toasts: &adw::ToastOverlay) -> Self {
        Self {
            bin: adw::Bin::new(),
            toasts: toasts.clone(),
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
                let count = pools.len().to_string();
                pools_group.set_description(Some(&escape(
                    &ngettext("{} imported pool", "{} imported pools", pools.len() as u32)
                        .replacen("{}", &count, 1),
                )));
                for pool in pools {
                    let mut subtitle = vec![gettext_f(
                        "{} used of {}",
                        &[&labels::size(pool.allocated), &labels::size(pool.size)],
                    )];
                    if let Some(status) = inventory.status_of(&pool.name) {
                        subtitle.push(labels::scan(status.scan.as_ref()));
                    }
                    let row = adw::ActionRow::builder()
                        .title(escape(&pool.name))
                        .subtitle(escape(&subtitle.join(" · ")))
                        .build();
                    row.add_suffix(&status_label(
                        &labels::health(&pool.health),
                        !pool.health.is_problem(),
                    ));
                    pools_group.add(&row);
                }
            }
        }
        page.add(&pools_group);

        // Administrator access (polkit on this computer).
        let admin_group = adw::PreferencesGroup::builder()
            .title(escape(&gettext("Administrator access")))
            .description(escape(&gettext(
                "Operations that change your pools ask for an administrator password.",
            )))
            .build();
        let test = gtk::Button::builder()
            .label(gettext("Test"))
            .valign(gtk::Align::Center)
            .build();
        let row = adw::ActionRow::builder()
            .title(escape(&gettext("Check administrator access")))
            .build();
        row.add_suffix(&test);
        if server.is_local() && server.elevation == Elevation::Polkit {
            row.set_activatable_widget(Some(&test));
            let toasts = self.toasts.clone();
            test.connect_clicked(move |button| test_admin_access(&toasts, button));
        } else {
            test.set_sensitive(false);
            row.set_subtitle(&escape(&gettext(
                "Only available on this computer, with polkit elevation.",
            )));
        }
        admin_group.add(&row);
        page.add(&admin_group);

        page
    }
}

fn test_admin_access(toasts: &adw::ToastOverlay, button: &gtk::Button) {
    button.set_sensitive(false);
    let button = button.clone();
    let toasts = toasts.clone();
    glib::spawn_future_local(async move {
        let result =
            gio::spawn_blocking(|| helper_client::call(zfs_core::helper::Request::Ping {})).await;
        let message = match result {
            Ok(Ok(_)) => gettext("Administrator access works."),
            Ok(Err(error)) => error.message(),
            Err(_) => gettext("The administration helper crashed."),
        };
        toasts.add_toast(adw::Toast::new(&message));
        button.set_sensitive(true);
    });
}
