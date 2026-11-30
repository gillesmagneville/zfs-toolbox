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

use crate::actions::{menu_button, ActionContext};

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
        .subtitle(escape(&gettext("Value and origin of every property")))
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
    for property in properties {
        let row = adw::ActionRow::builder()
            .title(escape(&property.name))
            .subtitle(escape(&labels::property_source(&property.source)))
            .build();
        row.add_suffix(&value_label(&property.value));
        if property.source.is_set_here() {
            row.add_css_class("property-set-here");
        }
        // Statistics and read-only values (source `-`) cannot be changed.
        if property.source != Source::None {
            row.add_suffix(&menu_button(
                context,
                Subject::Property {
                    target: name.clone(),
                    is_pool,
                    property: property.clone(),
                },
            ));
        }
        expander.add_row(&row);
    }
}
