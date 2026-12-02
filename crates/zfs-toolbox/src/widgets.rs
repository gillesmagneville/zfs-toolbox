// SPDX-License-Identifier: GPL-3.0-only
//! Small widget helpers shared by the pages.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_core::properties::{Property, Source};
use zfs_toolbox_common::actions::Subject;
use zfs_toolbox_common::labels;

use zfs_core::propinfo::Scope;
use zfs_toolbox_common::actions::{self as actions, ActionId};
use zfs_toolbox_common::propinfo;

use crate::actions::{menu_button, open, ActionContext};

/// An “ⓘ” button showing the complete help of a property: what it is,
/// its values, whether and how it can be changed, and what a change can
/// do.
pub fn help_button(scope: Scope, property: &str) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .icon_name("help-about-symbolic")
        .valign(gtk::Align::Center)
        .tooltip_text(gettext("About this property"))
        .css_classes(["flat", "circular"])
        .build();
    let property = property.to_owned();
    button.set_create_popup_func(move |button| {
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(8)
            .margin_end(8)
            .build();
        body.append(
            &gtk::Label::builder()
                .label(&property)
                .xalign(0.0)
                .css_classes(["heading", "monospace"])
                .build(),
        );
        for line in propinfo::help(scope, &property) {
            let label = gtk::Label::builder()
                .label(&line)
                .xalign(0.0)
                .wrap(true)
                .max_width_chars(56)
                .build();
            body.append(&label);
        }
        // On the left: the button is at the right edge of the rows.
        let popover = gtk::Popover::builder()
            .child(&body)
            .position(gtk::PositionType::Left)
            .build();
        button.set_popover(Some(&popover));
    });
    button
}

/// A row showing a value, with the help of the property it comes from
/// as a tooltip and behind an “ⓘ” button.
pub fn property_row(title: &str, value: &str, scope: Scope, property: &str) -> adw::ActionRow {
    let row = info_row(title, value);
    if let Some(tooltip) = propinfo::tooltip(scope, property) {
        row.set_tooltip_text(Some(&tooltip));
    }
    row.add_suffix(&help_button(scope, property));
    row
}

/// A row showing a value on the right, selectable so it can be copied.
pub fn info_row(title: &str, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(title))
        .build();
    if !value.is_empty() {
        row.add_suffix(&value_label(value));
    }
    row
}

pub fn value_label(value: &str) -> gtk::Label {
    // Short values stay on one line; long ones (status messages, paths)
    // wrap instead of widening the window.
    let long = value.chars().count() > 40;
    gtk::Label::builder()
        .label(value)
        .selectable(true)
        .wrap(long)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .width_chars(if long { 30 } else { -1 })
        .max_width_chars(60)
        .xalign(1.0)
        .css_classes(["dim-label"])
        .build()
}

/// A coloured status label (green when fine, red otherwise).
pub fn status_label(text: &str, ok: bool) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(if ok { "success" } else { "error" });
    label
}

/// Indents a title to show its depth in a tree.
pub fn indented(name: &str, depth: usize) -> String {
    format!("{}{}", "\u{2003}".repeat(depth), name)
}

/// Escapes text for row titles and subtitles, which use Pango markup.
pub fn escape(text: &str) -> String {
    glib::markup_escape_text(text).to_string()
}

/// A full-page message (loading error, nothing to show...).
pub fn status_page(icon: &str, title: &str, description: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name(icon)
        .title(escape(title))
        .description(escape(description))
        .build()
}

pub fn spinner() -> gtk::Spinner {
    gtk::Spinner::builder()
        .spinning(true)
        .width_request(32)
        .height_request(32)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build()
}

/// What to read the complete property list of.
#[derive(Clone)]
pub enum PropertyTarget {
    Pool(String),
    Dataset(String),
}

/// An expander that loads the complete property list the first time it is
/// opened, so that large servers stay fast to display.
pub fn properties_expander(context: &ActionContext, target: PropertyTarget) -> adw::ExpanderRow {
    let expander = adw::ExpanderRow::builder()
        .title(escape(&gettext("All properties")))
        .subtitle(escape(&gettext("Value and origin of every property. ⓘ explains a property, the pencil changes its value.")))
        .build();
    let loaded = Rc::new(Cell::new(false));
    let context = context.clone();
    expander.connect_expanded_notify(move |expander| {
        if !expander.is_expanded() || loaded.replace(true) {
            return;
        }
        let waiting = adw::ActionRow::builder()
            .title(escape(&gettext("Loading…")))
            .build();
        expander.add_row(&waiting);
        let expander = expander.clone();
        let server = context.server.clone();
        let context = context.clone();
        let target = target.clone();
        glib::spawn_future_local(async move {
            let read = target.clone();
            let result = gio::spawn_blocking(move || {
                let runner = server.runner();
                match &read {
                    PropertyTarget::Pool(name) => {
                        zfs_core::properties::pool_properties(runner.as_ref(), name)
                    }
                    PropertyTarget::Dataset(name) => {
                        zfs_core::properties::dataset_properties(runner.as_ref(), name)
                    }
                }
                .map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|_| Err(gettext("The status check crashed.")));
            expander.remove(&waiting);
            match result {
                Ok(properties) => add_property_rows(&context, &target, &expander, &properties),
                Err(detail) => expander.add_row(&info_row(
                    &gettext("Could not read the properties"),
                    &detail,
                )),
            }
        });
    });
    expander
}

fn add_property_rows(
    context: &ActionContext,
    target: &PropertyTarget,
    expander: &adw::ExpanderRow,
    properties: &[Property],
) {
    let (name, is_pool) = match target {
        PropertyTarget::Pool(name) => (name, true),
        PropertyTarget::Dataset(name) => (name, false),
    };
    let scope = if is_pool { Scope::Pool } else { Scope::Dataset };
    let used = properties
        .iter()
        .find(|p| p.name == "used")
        .and_then(|p| p.value.parse().ok());
    // What can be changed first, so that it is not lost among the
    // statistics.
    let (editable, fixed) = propinfo::split_editable(scope, properties);
    for (heading, list) in [
        (gettext("Changeable"), editable),
        (gettext("Read-only"), fixed),
    ] {
        if list.is_empty() {
            continue;
        }
        let title = adw::ActionRow::builder()
            .title(escape(&format!("{heading} ({})", list.len())))
            .css_classes(["heading"])
            .build();
        expander.add_row(&title);
        for property in list {
            add_property_row(context, scope, name, is_pool, used, expander, property);
        }
    }
}

fn add_property_row(
    context: &ActionContext,
    scope: Scope,
    name: &str,
    is_pool: bool,
    used: Option<u64>,
    expander: &adw::ExpanderRow,
    property: &Property,
) {
    let row = adw::ActionRow::builder()
        .title(escape(&property.name))
        .subtitle(escape(&labels::property_source(&property.source)))
        .build();
    if let Some(tooltip) = propinfo::tooltip(scope, &property.name) {
        row.set_tooltip_text(Some(&tooltip));
    }
    // Readable value; the exact one in its tooltip.
    let shown = propinfo::display_value(scope, &property.name, &property.value);
    let value = value_label(&shown);
    if shown != property.value {
        value.set_tooltip_text(Some(&property.value));
    }
    row.add_suffix(&value);
    row.add_suffix(&help_button(scope, &property.name));
    if property.source.is_set_here() {
        row.add_css_class("property-set-here");
    }
    // Statistics and read-only values (source `-`) cannot be changed.
    if property.source != Source::None {
        let subject = Subject::Property {
            target: name.to_owned(),
            is_pool,
            property: property.clone(),
            used,
        };
        // The change itself is one click away; the menu has the rest
        // (inherit...).
        // Greyed out when this server does not allow it (the ⋮ menu says
        // why); absent for values fixed at creation.
        if let Some(edit) = actions::actions(&subject, &context.caps)
            .into_iter()
            .find(|a| a.id == ActionId::PropertyEdit)
            .filter(|_| propinfo::is_editable(scope, &property.name))
        {
            let button = gtk::Button::builder()
                .icon_name("document-edit-symbolic")
                .valign(gtk::Align::Center)
                .tooltip_text(gettext("Change the value…"))
                .css_classes(["flat"])
                .sensitive(edit.is_available())
                .build();
            let context = context.clone();
            button.connect_clicked(move |_| open(&context, edit.clone()));
            row.add_suffix(&button);
        }
        row.add_suffix(&menu_button(context, subject));
    }
    expander.add_row(&row);
}
