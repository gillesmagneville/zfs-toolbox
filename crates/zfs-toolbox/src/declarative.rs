// SPDX-License-Identifier: GPL-3.0-only
//! The "Configuration" page: export the server as a YAML file or an
//! Ansible playbook, compare a file with the server and apply the plan.
//!
//! The terminal interface offers the same (tab and `export`, `plan`,
//! `apply` commands), from `zfs_toolbox_common::declarative`.

use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_core::access::Capabilities;
use zfs_core::declarative::{Actual, Change, Plan};
use zfs_core::helper::validate_ticket;
use zfs_core::inventory::Inventory;
use zfs_toolbox_common::declarative as decl;
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;

use crate::actions::{show_message, ActionContext};
use crate::pages::Context;
use crate::widgets::escape;

pub fn page(context: &Context, _inventory: &Inventory) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    page.add(
        &adw::PreferencesGroup::builder()
            .description(escape(&labels::changes_summary(&context.actions.caps)))
            .build(),
    );

    let export = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Export")))
        .description(escape(&gettext(
            "Describes the pools, the datasets with their local properties, and the automation of this server. Keep it in version control, compare it later, or apply it to another server.",
        )))
        .build();
    for (title, subtitle, ansible, name) in [
        (
            gettext("YAML file"),
            gettext(
                "To compare and apply with ZFS Toolbox (application, terminal or command line).",
            ),
            false,
            "zfs-state.yaml",
        ),
        (
            gettext("Ansible playbook"),
            gettext("Uses the community.general.zfs module; the automation is copied as is."),
            true,
            "zfs-playbook.yml",
        ),
    ] {
        let row = adw::ActionRow::builder()
            .title(escape(&title))
            .subtitle(escape(&subtitle))
            .build();
        let button = gtk::Button::builder()
            .label(gettext("Save…"))
            .valign(gtk::Align::Center)
            .build();
        let context = context.actions.clone();
        button.connect_clicked(move |_| save(&context, ansible, name));
        row.add_suffix(&button);
        export.add(&row);
    }
    page.add(&export);

    let compare = adw::PreferencesGroup::builder()
        .title(escape(&gettext("Compare with a file")))
        .description(escape(&gettext(
            "Shows what differs between a file and this server, then applies the changes after your confirmation. Datasets left out of the file are never touched and nothing is destroyed; what can only be set at creation is listed as a step to do by hand.",
        )))
        .build();
    let row = adw::ActionRow::builder()
        .title(escape(&gettext("Desired state")))
        .subtitle(escape(&gettext(
            "A YAML file exported by ZFS Toolbox, possibly edited.",
        )))
        .build();
    let button = gtk::Button::builder()
        .label(gettext("Compare…"))
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .build();
    {
        let context = context.actions.clone();
        button.connect_clicked(move |_| open(&context));
    }
    row.add_suffix(&button);
    compare.add(&row);
    page.add(&compare);
    page.upcast()
}

fn parent(context: &ActionContext) -> Option<adw::ApplicationWindow> {
    context.ui.window.upgrade()
}

#[allow(deprecated)]
fn save(context: &ActionContext, ansible: bool, name: &str) {
    let dialog = gtk::FileChooserNative::new(
        Some(&gettext("Save the state")),
        parent(context).as_ref(),
        gtk::FileChooserAction::Save,
        Some(&gettext("Save")),
        Some(&gettext("Cancel")),
    );
    dialog.set_current_name(name);
    let context = context.clone();
    // GTK does not keep a native dialog alive: hold it until it answers.
    let holder = Rc::new(std::cell::RefCell::new(Some(dialog.clone())));
    dialog.connect_response(move |dialog, response| {
        holder.borrow_mut().take();
        dialog.destroy();
        if response != gtk::ResponseType::Accept {
            return;
        }
        let Some(path) = dialog.file().and_then(|f| f.path()) else {
            return;
        };
        let context = context.clone();
        glib::spawn_future_local(async move {
            let server = context.server.clone();
            let result = gio::spawn_blocking(move || {
                let actual =
                    Actual::load(server.runner().as_ref()).map_err(|e| labels::core_error(&e))?;
                let text = if ansible {
                    decl::export_ansible(&server, &actual)
                } else {
                    decl::export_yaml(&server, &actual)
                };
                std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
                Ok::<_, String>(path)
            })
            .await
            .unwrap_or_else(|_| Err(gettext("The export crashed.")));
            match result {
                Ok(path) => context
                    .ui
                    .toasts
                    .add_toast(crate::widgets::toast(&gettext_f(
                        "Saved in {}.",
                        &[&path.display().to_string()],
                    ))),
                Err(e) => show_message(&context, &gettext("Export"), &e),
            }
        });
    });
    dialog.show();
}

#[allow(deprecated)]
fn open(context: &ActionContext) {
    let dialog = gtk::FileChooserNative::new(
        Some(&gettext("Compare with a file")),
        parent(context).as_ref(),
        gtk::FileChooserAction::Open,
        Some(&gettext("Compare")),
        Some(&gettext("Cancel")),
    );
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&gettext("YAML files")));
    filter.add_pattern("*.yaml");
    filter.add_pattern("*.yml");
    dialog.add_filter(&filter);
    let context = context.clone();
    // GTK does not keep a native dialog alive: hold it until it answers.
    let holder = Rc::new(std::cell::RefCell::new(Some(dialog.clone())));
    dialog.connect_response(move |dialog, response| {
        holder.borrow_mut().take();
        dialog.destroy();
        if response != gtk::ResponseType::Accept {
            return;
        }
        let Some(path) = dialog.file().and_then(|f| f.path()) else {
            return;
        };
        let context = context.clone();
        glib::spawn_future_local(async move {
            let server = context.server.clone();
            let result = gio::spawn_blocking(move || {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                decl::compare(&server, &text)
            })
            .await
            .unwrap_or_else(|_| Err(gettext("The comparison crashed.")));
            match result {
                Ok(plan) => show_plan(&context, plan),
                Err(e) => show_message(&context, &gettext("Compare with a file"), &e),
            }
        });
    });
    dialog.show();
}

fn icon(change: &Change) -> &'static str {
    match change {
        Change::CreateDataset { .. } => "list-add-symbolic",
        Change::Inherit { .. } => "edit-undo-symbolic",
        Change::Manual { .. } => "dialog-warning-symbolic",
        _ => "document-edit-symbolic",
    }
}

/// The plan, in a window with the "Apply" button.
fn show_plan(context: &ActionContext, plan: Plan) {
    let title = gettext("Differences with the file");
    let window = adw::Window::builder()
        .modal(true)
        .default_width(640)
        .default_height(640)
        .title(&title)
        .build();
    if let Some(parent) = parent(context) {
        window.set_transient_for(Some(&parent));
    }
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::builder()
        .description(escape(&decl::summary(&plan)))
        .build();
    for change in &plan.changes {
        let row = adw::ActionRow::builder()
            .title(escape(&decl::change_line(change)))
            .title_lines(0)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(icon(change)));
        group.add(&row);
    }
    page.add(&group);
    let caps: Rc<Capabilities> = Rc::clone(&context.caps);
    let applicable = !plan.requests().is_empty();
    let blocked = decl::plan_unavailable(&plan, &caps);
    let ticket_required = caps.ticket_required(decl::plan_class(&plan));
    let ticket = gtk::Entry::builder()
        .placeholder_text("CHG-1234")
        .valign(gtk::Align::Center)
        .build();
    if applicable {
        let apply_group = adw::PreferencesGroup::new();
        if let Some(reason) = &blocked {
            apply_group.set_description(Some(&escape(reason)));
        } else {
            let row = adw::ActionRow::builder()
                .title(escape(&if ticket_required {
                    gettext("Ticket number")
                } else {
                    gettext("Ticket number (optional)")
                }))
                .build();
            row.add_suffix(&ticket);
            apply_group.add(&row);
        }
        page.add(&apply_group);
    }
    if !plan.unmanaged.is_empty() {
        let unmanaged = adw::PreferencesGroup::builder()
            .title(escape(&gettext("Not in the file (left alone)")))
            .build();
        unmanaged.add(
            &adw::ActionRow::builder()
                .title(escape(&plan.unmanaged.join(", ")))
                .title_lines(0)
                .build(),
        );
        page.add(&unmanaged);
    }

    let error = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .css_classes(["error"])
        .margin_start(18)
        .margin_end(18)
        .build();
    let buttons = gtk::Box::builder()
        .spacing(12)
        .halign(gtk::Align::End)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    let close = gtk::Button::with_label(&gettext("Close"));
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    buttons.append(&close);
    // Enter applies when the plan can be, otherwise closes.
    let mut validate = close.clone();
    if applicable && blocked.is_none() {
        let apply = gtk::Button::builder()
            .label(gettext_f(
                "Apply {} change(s)",
                &[&plan.requests().len().to_string()],
            ))
            .css_classes(["suggested-action"])
            .build();
        validate = apply.clone();
        let context = context.clone();
        let window = window.clone();
        let error = error.clone();
        let ticket = ticket.clone();
        apply.connect_clicked(move |button| {
            let text = ticket.text().trim().to_owned();
            if text.is_empty() && ticket_required {
                error.set_label(&gettext("A ticket number is required."));
                ticket.grab_focus();
                return;
            }
            if !text.is_empty() && !validate_ticket(&text) {
                error.set_label(&gettext(
                    "The ticket number may only contain letters, digits and - _ . : / #.",
                ));
                ticket.grab_focus();
                return;
            }
            button.set_sensitive(false);
            window.close();
            apply_plan(&context, plan.clone(), (!text.is_empty()).then_some(text));
        });
        buttons.append(&apply);
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(
        &adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new(&title, &context.server.name))
            .build(),
    );
    let scrolled = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&page)
        .build();
    content.append(&scrolled);
    content.append(&error);
    content.append(&buttons);
    window.set_content(Some(&content));
    crate::widgets::dialog_keys(&window, &validate, &[ticket.upcast()]);
    window.present();
}

fn apply_plan(context: &ActionContext, plan: Plan, ticket: Option<String>) {
    let label = gettext("Apply the file");
    context
        .ui
        .toasts
        .add_toast(crate::widgets::toast(&gettext_f(
            "{}: in progress…",
            &[&label],
        )));
    let context = context.clone();
    glib::spawn_future_local(async move {
        let server = context.server.clone();
        let caps = Capabilities::clone(&context.caps);
        let result = gio::spawn_blocking(move || {
            decl::apply(&server, &caps, &plan, ticket, |_, _| {}).map_err(|failure| {
                let (change, error) = *failure;
                (decl::change_line(&change), labels::action_error(&error))
            })
        })
        .await
        .unwrap_or_else(|_| Err((String::new(), gettext("The administration helper crashed."))));
        match result {
            Ok(done) => {
                context
                    .ui
                    .toasts
                    .add_toast(crate::widgets::toast(&gettext_f(
                        "{} change(s) applied.",
                        &[&done.to_string()],
                    )));
            }
            Err((change, error)) => show_message(
                &context,
                &label,
                &gettext_f("Stopped at “{}”: {}", &[&change, &error]),
            ),
        }
        (context.ui.reload)();
    });
}
