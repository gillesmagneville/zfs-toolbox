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

use zfs_core::alerts::Alerts;
use zfs_core::propinfo::Scope;
use zfs_toolbox_common::actions::{self as actions, ActionId};
use zfs_toolbox_common::propinfo;
use zfs_toolbox_common::tone::{self, Tone};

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

/// A large row stating the overall state of a server, in its colour.
pub fn summary_row(tone: Tone, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(escape(&labels::tone_summary(tone)))
        .title_lines(0)
        .subtitle_lines(0)
        .css_classes(["summary"])
        .build();
    if !subtitle.is_empty() {
        row.set_subtitle(&escape(subtitle));
    }
    row.add_css_class(match tone {
        Tone::Danger => "summary-danger",
        Tone::Warning => "summary-warning",
        _ => "summary-good",
    });
    let icon = gtk::Image::builder()
        .icon_name(tone.icon().unwrap_or("emblem-ok-symbolic"))
        .pixel_size(32)
        .build();
    if let Some(class) = tone.css_class() {
        icon.add_css_class(class);
    }
    row.add_prefix(&icon);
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

/// A coloured status badge: icon and text on a tinted background, green
/// when fine, orange when close to a limit, red when in danger. The icon
/// keeps the state readable without the colour.
pub fn status_label(text: &str, tone: Tone) -> gtk::Box {
    let badge = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["status-pill"])
        .build();
    if let Some(class) = tone.css_class() {
        badge.add_css_class(class);
    }
    if let Some(icon) = tone.icon() {
        badge.append(&gtk::Image::from_icon_name(icon));
    }
    badge.append(&gtk::Label::new(Some(text)));
    badge
}

/// A value in the colour of its state, with the icon of that state; the
/// usual dimmed value when there is nothing to judge.
pub fn toned_value(value: &str, tone: Tone) -> gtk::Widget {
    let label = value_label(value);
    let Some(class) = tone.css_class() else {
        return label.upcast();
    };
    label.remove_css_class("dim-label");
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes([class, "toned-value"])
        .build();
    if let Some(icon) = tone.icon() {
        body.append(&gtk::Image::from_icon_name(icon));
    }
    body.append(&label);
    body.upcast()
}

/// Marks a row with the colour of its state (a stripe on its left edge),
/// for orange and red only: green rows stay plain.
pub fn tone_row(row: &impl IsA<gtk::Widget>, tone: Tone) {
    match tone {
        Tone::Warning => row.add_css_class("tone-warning"),
        Tone::Danger => row.add_css_class("tone-danger"),
        _ => {}
    }
}

/// [`info_row`] with a value in the colour of its state.
pub fn toned_row(title: &str, value: &str, tone: Tone) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(title))
        .build();
    row.add_suffix(&toned_value(value, tone));
    tone_row(&row, tone);
    row
}

/// [`property_row`] with a value in the colour of its state.
pub fn toned_property_row(
    title: &str,
    value: &str,
    tone: Tone,
    scope: Scope,
    property: &str,
) -> adw::ActionRow {
    let row = toned_row(title, value, tone);
    if let Some(tooltip) = propinfo::tooltip(scope, property) {
        row.set_tooltip_text(Some(&tooltip));
    }
    row.add_suffix(&help_button(scope, property));
    row
}

/// A gauge of the space in use, green below the warning limit of the
/// alerts, orange up to the critical one, red beyond.
pub fn usage_bar(ratio: f64, limits: &Alerts) -> gtk::LevelBar {
    let bar = gtk::LevelBar::builder()
        .min_value(0.0)
        .max_value(1.0)
        .value(ratio.clamp(0.0, 1.0))
        .width_request(110)
        .valign(gtk::Align::Center)
        .css_classes(["usage"])
        .build();
    // The theme's offsets (low, high, full) mean "fuller is better".
    for name in ["low", "high", "full"] {
        bar.remove_offset_value(Some(name));
    }
    let limit = |percent: u8| (percent > 0).then(|| f64::from(percent) / 100.0);
    let warning = limit(limits.space_warning);
    let critical = limit(limits.space_critical);
    // A block takes the name of the first offset at or above its value.
    let good_until = warning.or(critical).unwrap_or(1.0);
    bar.add_offset_value("tone-good", good_until);
    if let (Some(w), Some(c)) = (warning, critical) {
        bar.add_offset_value("tone-warning", c.max(w));
    } else if warning.is_some() {
        bar.add_offset_value("tone-warning", 1.0);
    }
    if good_until < 1.0 && critical.is_some() {
        bar.add_offset_value("tone-danger", 1.0);
    }
    bar.set_tooltip_text(Some(&labels::percent((ratio * 100.0) as f32)));
    bar
}

/// The CSS of the colours of states (badges, coloured values, rows and
/// gauges): the success and error colours of libadwaita, and a true
/// orange (the theme's warning colour is yellow in dark mode), each
/// following the light and dark themes (see [`tone_css`]).
const TONE_CSS: &str = "
.status-pill.warning, .toned-value.warning, image.warning { color: @zt_orange; }
.status-pill {
    padding: 3px 10px;
    border-radius: 999px;
    font-weight: bold;
}
.status-pill.success { background-color: alpha(@success_color, 0.16); }
.status-pill.warning { background-color: alpha(@zt_orange, 0.20); }
.status-pill.error { background-color: alpha(@error_color, 0.16); }
.toned-value { font-weight: bold; }
row.tone-warning { box-shadow: inset 4px 0 alpha(@zt_orange, 0.85); }
row.tone-danger { box-shadow: inset 4px 0 alpha(@error_color, 0.85); }
row.expander.tone-warning, row.expander.tone-danger { box-shadow: none; }
row.expander.tone-warning > box > list > row.header { box-shadow: inset 4px 0 alpha(@zt_orange, 0.85); }
row.expander.tone-danger > box > list > row.header { box-shadow: inset 4px 0 alpha(@error_color, 0.85); }
levelbar.usage block.tone-good { background-color: @success_color; border-color: transparent; }
levelbar.usage block.tone-warning { background-color: @zt_orange; border-color: transparent; }
levelbar.usage block.tone-danger { background-color: @error_color; border-color: transparent; }
levelbar.usage trough { min-height: 8px; }
row.summary .title { font-size: 1.15em; font-weight: bold; }
row.summary.summary-good { background-color: alpha(@success_color, 0.10); }
row.summary.summary-warning { background-color: alpha(@zt_orange, 0.14); }
row.summary.summary-danger { background-color: alpha(@error_color, 0.12); }
stacksidebar row.needs-attention label { font-weight: bold; }
label.about-credits link { color: @zt_orange; }
";

/// [`TONE_CSS`] with the orange of the light or dark theme (GNOME
/// palette: orange 5 on light, orange 2 on dark, both readable on their
/// background).
pub fn tone_css(dark: bool) -> String {
    let orange = if dark { "#ffa348" } else { "#c64600" };
    format!("@define-color zt_orange {orange};\n{TONE_CSS}")
}

/// Indents a title to show its depth in a tree.
pub fn indented(name: &str, depth: usize) -> String {
    format!("{}{}", "\u{2003}".repeat(depth), name)
}

/// Escapes text for row titles and subtitles, which use Pango markup.
pub fn escape(text: &str) -> String {
    glib::markup_escape_text(text).to_string()
}

/// Makes a row read its title and subtitle as Pango markup, like every
/// row of the application, whose texts go through [`escape`].
///
/// Since libadwaita 1.2 combo rows read them as plain text by default
/// (libadwaita 1.1 has no choice: always markup), so an escaped
/// “Date d'accès” showed as “Date d&apos;accès”.
pub fn markup_row(row: &impl IsA<adw::PreferencesRow>) {
    if row.find_property("use-markup").is_some() {
        row.set_property("use-markup", true);
    }
}

/// A combo row whose title is given as plain text.
pub fn combo_row(title: &str, model: &impl IsA<gio::ListModel>) -> adw::ComboRow {
    let row = adw::ComboRow::builder()
        .title(escape(title))
        .model(model)
        .build();
    markup_row(&row);
    row
}

/// A toast showing plain text (toast titles are Pango markup: a “&” or
/// “<” in a message, a path or an error would hide it).
pub fn toast(text: &str) -> adw::Toast {
    adw::Toast::new(&escape(text))
}

/// A full-page message (loading error, nothing to show...).
pub fn status_page(icon: &str, title: &str, description: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name(icon)
        // The title is plain text (only the description is markup):
        // escaping it showed “n&apos;est” in French.
        .title(title)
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
                .map_err(|e| zfs_toolbox_common::labels::core_error(&e))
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
    // Risky values (sync=disabled...) in orange or red.
    let tone = tone::property(scope, &property.name, &property.value, &Alerts::default());
    let value = toned_value(&shown, tone);
    if shown != property.value {
        value.set_tooltip_text(Some(&property.value));
    }
    row.add_suffix(&value);
    tone_row(&row, tone);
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

/// The keyboard of a window that applies or changes something, the same
/// in every one of them: the first of `inputs` that can be used has the
/// focus when it opens, and Enter presses `validate`, as a click would.
///
/// Enter goes through the button, so it never gets around what the
/// button checks (a typed confirmation, a ticket number): a missing one
/// shows its error, as on a click. Nothing happens while the button is
/// disabled or hidden. Enter keeps its own meaning on the other buttons
/// (Cancel, Copy, ⓘ), in an open list of choices and in text on
/// several lines.
///
/// Call it before `present()`: the input is chosen once the window is
/// shown, among those then shown and enabled (the button without any).
/// Every window built with `adw::Window::builder()` calls it, or says
/// why not with a `keys: none` comment (checked by a test below).
pub fn dialog_keys(window: &impl IsA<gtk::Window>, validate: &gtk::Button, inputs: &[gtk::Widget]) {
    let window = window.upcast_ref::<gtk::Window>();
    window.set_default_widget(Some(validate));
    let keys = gtk::EventControllerKey::new();
    // Before the input that has the focus: a text field would otherwise
    // keep Enter to itself, and a choice row would open its list.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = window.downgrade();
    let button = validate.downgrade();
    keys.connect_key_pressed(move |_, key, _, state| {
        use gtk::gdk::{Key, ModifierType};
        if !matches!(key, Key::Return | Key::KP_Enter | Key::ISO_Enter)
            || state.intersects(
                ModifierType::CONTROL_MASK
                    | ModifierType::ALT_MASK
                    | ModifierType::SHIFT_MASK
                    | ModifierType::SUPER_MASK,
            )
        {
            return glib::Propagation::Proceed;
        }
        let (Some(window), Some(button)) = (weak.upgrade(), button.upgrade()) else {
            return glib::Propagation::Proceed;
        };
        if let Some(focus) = gtk::prelude::GtkWindowExt::focus(&window) {
            if enter_is_its_own(&focus, &button) {
                return glib::Propagation::Proceed;
            }
        }
        if button.is_sensitive() && button.is_visible() {
            button.emit_clicked();
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    // Once shown, and after GTK, which gives the focus to the default
    // button as the window appears.
    let inputs = inputs.to_vec();
    let validate = validate.clone();
    let done = Cell::new(false);
    window.connect_map(move |_| {
        if done.replace(true) {
            return;
        }
        let inputs = inputs.clone();
        let validate = validate.clone();
        glib::idle_add_local_once(move || match first_usable(&inputs) {
            Some(input) => {
                input.grab_focus();
            }
            None => {
                validate.grab_focus();
            }
        });
    });
}

/// The first input that is in the window, shown and enabled.
fn first_usable(inputs: &[gtk::Widget]) -> Option<&gtk::Widget> {
    inputs
        .iter()
        .find(|input| input.root().is_some() && input.is_visible() && input.is_sensitive())
}

/// Whether Enter does something else than validate on the focused
/// widget: another button, an open list, text on several lines.
fn enter_is_its_own(focus: &gtk::Widget, validate: &gtk::Button) -> bool {
    if focus.is::<gtk::TextView>() || focus.ancestor(gtk::Popover::static_type()).is_some() {
        return true;
    }
    match focus.ancestor(gtk::Button::static_type()) {
        Some(button) => button != *validate.upcast_ref::<gtk::Widget>(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    /// Every window of the application set up with `dialog_keys`, or
    /// with a `keys: none` comment telling why it has nothing to
    /// validate, in the function that builds it: so that no form is
    /// forgotten.
    #[test]
    fn every_window_has_its_keys() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let mut missing = Vec::new();
        let mut windows = 0;
        for entry in std::fs::read_dir(dir).expect("src") {
            let path = entry.expect("entry").path();
            // This file only names windows, in comments and here.
            if path.extension().and_then(|e| e.to_str()) != Some("rs")
                || path.ends_with("widgets.rs")
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read");
            // One piece per function (at the start of a line).
            let mut pieces: Vec<&str> = Vec::new();
            let mut start = 0;
            for (index, _) in text.match_indices('\n') {
                let rest = &text[index + 1..];
                let item = rest.trim_start_matches("pub ").trim_start_matches("async ");
                if rest.starts_with(|c: char| !c.is_whitespace()) && item.starts_with("fn ") {
                    pieces.push(&text[start..index]);
                    start = index;
                }
            }
            pieces.push(&text[start..]);
            for piece in pieces {
                let built = piece.matches("adw::Window::builder()").count()
                    + piece.matches("gtk::Window::builder()").count();
                if built == 0 {
                    continue;
                }
                windows += built;
                if !piece.contains("dialog_keys(") && !piece.contains("keys: none") {
                    let name = piece
                        .lines()
                        .find(|l| l.contains("fn "))
                        .unwrap_or("?")
                        .trim()
                        .to_owned();
                    missing.push(format!("{}: {name}", path.display()));
                }
            }
        }
        assert!(windows >= 8, "only {windows} windows found");
        assert!(
            missing.is_empty(),
            "windows without dialog_keys (or a `keys: none` comment): {missing:#?}"
        );
    }
}
