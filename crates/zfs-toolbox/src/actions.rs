// SPDX-License-Identifier: GPL-3.0-only
//! Actions in the GTK application: the "⋮" menus, the dialogs that ask
//! for the fields of an action, and running it.
//!
//! The list of actions, their fields and whether the server allows them
//! come from `zfs_toolbox_common::actions`, shared with the terminal
//! interface. Unavailable actions stay visible, greyed out, with the
//! reason underneath.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_core::access::Capabilities;
use zfs_core::helper::{validate_ticket, Envelope};
use zfs_core::ops::{OperationClass, Request};
use zfs_core::propinfo::Level;
use zfs_core::server::Server;
use zfs_toolbox_common::actions::{self, confirm_key, Action, FieldKind, Subject, Values};
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;
use zfs_toolbox_common::propinfo;

use crate::widgets::escape;

/// What the actions need from the main window.
pub struct Ui {
    pub window: glib::WeakRef<adw::ApplicationWindow>,
    pub toasts: adw::ToastOverlay,
    /// Reloads every page after a change.
    pub reload: Box<dyn Fn()>,
}

/// The server, its capabilities and the window, for the actions of a page.
#[derive(Clone)]
pub struct ActionContext {
    pub server: Server,
    pub caps: Rc<Capabilities>,
    /// Every server of the list (transfers to another server).
    pub servers: Rc<Vec<Server>>,
    pub ui: Rc<Ui>,
}

/// A "⋮" button opening the actions of a subject.
///
/// The button keeps one popover for its whole life, made with it, so
/// that GTK lays it out with the page. Its content is made again at each
/// opening (GTK's `create_popup_func`, called just before the popover is
/// shown), from what is already known: the capabilities of the server
/// were read in the background with the inventory, so opening a menu
/// never waits for the server; snapshot names offered get the time of the
/// opening.
///
/// A new popover given to the button at each opening, dropped once
/// closed, as before, was mapped at once but at times only appeared on
/// screen much later (up to a minute), when something else made GTK lay
/// the window out again.
pub fn menu_button(context: &ActionContext, subject: Subject) -> gtk::MenuButton {
    let popover = gtk::Popover::builder().has_arrow(true).build();
    let button = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .valign(gtk::Align::Center)
        .tooltip_text(gettext("Actions"))
        .css_classes(["flat"])
        .popover(&popover)
        .build();
    let label = crate::timing::enabled().then(|| format!("actions menu of {}", describe(&subject)));
    let clicked = Rc::new(std::cell::Cell::new(std::time::Instant::now()));
    if let Some(label) = &label {
        crate::timing::watch_popover(&popover, label.clone(), Rc::clone(&clicked));
    }
    let context = context.clone();
    button.set_create_popup_func(move |button| {
        clicked.set(std::time::Instant::now());
        let Some(popover) = button.popover() else {
            return;
        };
        let _span = label
            .as_ref()
            .map(|l| crate::timing::span(format!("{l}: build")));
        let menu = menu_content(&context, &subject, &popover);
        // A menu taller than the room above and below its button cannot
        // be placed: the display server held it back (at times for a
        // minute) for datasets in the middle of the screen, whose menu
        // is long. It scrolls instead, within the window's height.
        let room = button
            .root()
            .map(|root| root.height())
            .filter(|h| *h > 0)
            .unwrap_or(600);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height((room / 2 - 24).max(200))
            .child(&menu)
            .build();
        popover.set_child(Some(&scrolled));
    });
    button
}

/// What a menu is about, for the timing log.
fn describe(subject: &Subject) -> String {
    match subject {
        Subject::Server => "the server".to_owned(),
        Subject::Pool { name, .. } => format!("pool {name}"),
        Subject::Device { pool, device, .. } => format!("device {device} of {pool}"),
        Subject::Dataset(d) => format!("dataset {} ({:?})", d.name, d.kind),
        Subject::Snapshot { name, earlier, .. } => {
            format!("snapshot {name} ({} earlier)", earlier.len())
        }
        Subject::Property {
            target, property, ..
        } => format!("property {} of {target}", property.name),
        Subject::Tunable(t) => format!("module parameter {}", t.name),
        _ => "automation".to_owned(),
    }
}

/// A row of buttons, for the actions shown directly on a page (create a
/// pool, import...).
/// The buttons wrap onto several lines when the window is narrow.
pub fn button_row(context: &ActionContext, subject: Subject) -> gtk::FlowBox {
    let row = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(6)
        .row_spacing(6)
        .max_children_per_line(12)
        .homogeneous(false)
        .hexpand(true)
        .build();
    for action in actions::actions(&subject, &context.caps) {
        let button = gtk::Button::builder()
            .label(&action.label)
            .tooltip_text(&action.description)
            .build();
        match &action.availability {
            Ok(()) => {
                let context = context.clone();
                button.connect_clicked(move |_| open(&context, action.clone()));
            }
            Err(reason) => {
                button.set_sensitive(false);
                button.set_tooltip_text(Some(reason));
            }
        }
        row.insert(&button, -1);
    }
    row
}

fn menu_content(context: &ActionContext, subject: &Subject, popover: &gtk::Popover) -> gtk::Widget {
    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .build();
    for action in actions::actions(subject, &context.caps) {
        let label = gtk::Label::builder()
            .label(&action.label)
            .xalign(0.0)
            .build();
        let button = gtk::Button::builder()
            .child(&label)
            .css_classes(["flat"])
            .tooltip_text(&action.description)
            .build();
        if action.class == OperationClass::Sensitive {
            label.add_css_class("error");
        }
        list.append(&button);
        match &action.availability {
            Ok(()) => {
                let context = context.clone();
                let popover = popover.clone();
                button.connect_clicked(move |_| {
                    popover.popdown();
                    open(&context, action.clone());
                });
            }
            Err(reason) => {
                button.set_sensitive(false);
                // Insensitive widgets keep no tooltip everywhere: the reason
                // is written under the action.
                list.append(
                    &gtk::Label::builder()
                        .label(reason)
                        .wrap(true)
                        .max_width_chars(48)
                        .xalign(0.0)
                        .margin_start(12)
                        .margin_bottom(4)
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            }
        }
    }
    list.upcast()
}

/// Opens an action: at once when there is nothing to ask, otherwise in a
/// dialog.
pub fn open(context: &ActionContext, action: Action) {
    let _span = crate::timing::span(format!("open action {:?}", action.id));
    let window = || {
        context
            .ui
            .window
            .upgrade()
            .map(|w| w.upcast::<gtk::Window>())
    };
    match (&action.subject, action.id) {
        (
            Subject::Grafana {
                link: Some(link), ..
            },
            actions::ActionId::GrafanaOpen,
        ) => {
            if let Some(window) = window() {
                crate::monitoring::open_grafana(&window, link);
            }
            return;
        }
        (_, actions::ActionId::MonitoringCheck) => {
            if let Some(window) = window() {
                crate::monitoring::report(&window);
            }
            return;
        }
        _ => {}
    }
    if action.id.is_local() && action.fields.is_empty() && !action.asks_first() {
        run_local(context, action, Values::new());
        return;
    }
    let needs_dialog = !action.fields.is_empty()
        || action.asks_first()
        || action.confirm_name.is_some()
        || action.assessment(&action.defaults()).is_some()
        || action.class == OperationClass::Sensitive
        || action.ticket_required(&context.caps);
    if needs_dialog {
        dialog(context, action);
    } else {
        match action.request(&action.defaults()) {
            Ok(request) => run(context, &action.label, Envelope::new(request)),
            Err(message) => show_message(context, &action.label, &message),
        }
    }
}

/// One input of the dialog and how to read its value.
enum Input {
    Entry(gtk::Entry),
    Secret(gtk::PasswordEntry, Option<gtk::PasswordEntry>),
    Switch(gtk::Switch),
    Choice(adw::ComboRow, Vec<String>),
}

impl Input {
    fn read(&self, key: &'static str, values: &mut Values) {
        match self {
            Input::Entry(entry) => {
                values.insert(key, entry.text().to_string());
            }
            Input::Secret(first, again) => {
                values.insert(key, first.text().to_string());
                if let Some(again) = again {
                    values.insert(confirm_key(key), again.text().to_string());
                }
            }
            Input::Switch(switch) => {
                values.insert(key, switch.is_active().to_string());
            }
            Input::Choice(row, options) => {
                let index = row.selected() as usize;
                values.insert(key, options.get(index).cloned().unwrap_or_default());
            }
        }
    }
}

/// A field key, its input, the rows that show it and, for a property of
/// a new dataset, the mark telling what its value risks.
type InputRow = (&'static str, Input, Vec<gtk::Widget>, Option<gtk::Image>);

fn entry_row(
    title: &str,
    subtitle: Option<&str>,
    widget: &impl IsA<gtk::Widget>,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(escape(title)).build();
    if let Some(subtitle) = subtitle {
        row.set_subtitle(&escape(subtitle));
    }
    row.add_suffix(widget);
    row
}

fn dialog(context: &ActionContext, action: Action) {
    // The transfer forms have many fields that only apply to some
    // choices: they are hidden rather than disabled, in a wider window.
    let hide_fields = action.id.is_transfer();
    // Long forms (creating a dataset) are split into titled groups, and
    // the fields that do not apply are hidden rather than disabled.
    let sectioned = action.fields.iter().any(|f| f.section.is_some());
    let window = adw::Window::builder()
        .modal(true)
        // The installation of Prometheus and Grafana lists every file.
        .default_width(if hide_fields || action.asks_first() {
            760
        } else if sectioned {
            640
        } else {
            560
        })
        .title(action.label.trim_end_matches('…'))
        .build();
    if let Some(parent) = context.ui.window.upgrade() {
        window.set_transient_for(Some(&parent));
    }

    let first_group = adw::PreferencesGroup::builder()
        .description(escape(&action.description))
        .build();
    let groups: Rc<RefCell<Vec<adw::PreferencesGroup>>> =
        Rc::new(RefCell::new(vec![first_group.clone()]));
    let mut section: Option<String> = None;
    // The group of each field, by index in `groups`.
    let mut group_of: Vec<usize> = Vec::new();
    let inputs: Rc<RefCell<Vec<InputRow>>> = Rc::default();
    for field in &action.fields {
        if field.section.is_some() && field.section != section {
            section = field.section.clone();
            let group = adw::PreferencesGroup::builder()
                .title(escape(section.as_deref().unwrap_or_default()))
                .build();
            groups.borrow_mut().push(group);
        }
        group_of.push(groups.borrow().len() - 1);
        let group = groups
            .borrow()
            .last()
            .cloned()
            .unwrap_or_else(|| first_group.clone());
        let mut rows: Vec<gtk::Widget> = Vec::new();
        let input = match &field.kind {
            FieldKind::Text => {
                let entry = gtk::Entry::builder()
                    .text(&field.default)
                    .hexpand(true)
                    .valign(gtk::Align::Center)
                    .width_chars(24)
                    .build();
                let row = entry_row(&field.label, field.help.as_deref(), &entry);
                group.add(&row);
                rows.push(row.upcast());
                Input::Entry(entry)
            }
            FieldKind::Secret { confirm } => {
                let first = gtk::PasswordEntry::builder()
                    .show_peek_icon(true)
                    .hexpand(true)
                    .valign(gtk::Align::Center)
                    .build();
                let row = entry_row(&field.label, field.help.as_deref(), &first);
                group.add(&row);
                rows.push(row.upcast());
                let again = confirm.then(|| {
                    let again = gtk::PasswordEntry::builder()
                        .show_peek_icon(true)
                        .hexpand(true)
                        .valign(gtk::Align::Center)
                        .build();
                    let row = entry_row(&gettext("Confirm the passphrase"), None, &again);
                    group.add(&row);
                    rows.push(row.upcast());
                    again
                });
                Input::Secret(first, again)
            }
            FieldKind::Toggle => {
                let switch = gtk::Switch::builder()
                    .active(field.default == "true")
                    .valign(gtk::Align::Center)
                    .build();
                let row = entry_row(&field.label, field.help.as_deref(), &switch);
                row.set_activatable_widget(Some(&switch));
                group.add(&row);
                rows.push(row.upcast());
                Input::Switch(switch)
            }
            FieldKind::Choice(options) => {
                let labels: Vec<&str> = options.iter().map(|(_, l)| l.as_str()).collect();
                let model = gtk::StringList::new(&labels);
                let row = crate::widgets::combo_row(&field.label, &model);
                // The whole label of each choice in the list, on several
                // lines if needed (the default list cuts long ones).
                let factory = gtk::SignalListItemFactory::new();
                factory.connect_setup(|_, item| {
                    if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                        item.set_child(Some(
                            &gtk::Label::builder()
                                .xalign(0.0)
                                .wrap(true)
                                .max_width_chars(60)
                                .build(),
                        ));
                    }
                });
                factory.connect_bind(|_, item| {
                    let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                        return;
                    };
                    let text = item
                        .item()
                        .and_downcast::<gtk::StringObject>()
                        .map(|s| s.string().to_string())
                        .unwrap_or_default();
                    if let Some(label) = item.child().and_downcast::<gtk::Label>() {
                        label.set_label(&text);
                    }
                });
                row.set_list_factory(Some(&factory));
                if let Some(help) = &field.help {
                    row.set_subtitle(&escape(help));
                }
                let index = options
                    .iter()
                    .position(|(v, _)| *v == field.default)
                    .unwrap_or(0);
                row.set_selected(index as u32);
                group.add(&row);
                rows.push(row.clone().upcast());
                Input::Choice(row, options.iter().map(|(v, _)| v.clone()).collect())
            }
        };
        // A property of a new dataset: its help, and a mark telling
        // whether the chosen value is safe (green), to watch (orange) or
        // dangerous (red).
        let mark = field.property.then(|| {
            let mark = gtk::Image::builder()
                .valign(gtk::Align::Center)
                .visible(false)
                .build();
            if let Some(row) = rows
                .first()
                .and_then(|r| r.downcast_ref::<adw::ActionRow>())
            {
                row.add_suffix(&mark);
                row.add_suffix(&crate::widgets::help_button(
                    zfs_core::propinfo::Scope::Dataset,
                    field.key,
                ));
                if let Some(info) = &field.info {
                    row.set_tooltip_text(Some(info));
                }
            }
            mark
        });
        inputs.borrow_mut().push((field.key, input, rows, mark));
    }
    let group = groups
        .borrow()
        .last()
        .cloned()
        .unwrap_or_else(|| first_group.clone());

    // What changing a property risks, updated with the value.
    let risk_title = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .css_classes(["heading"])
        .build();
    // Room for three lines, so that the dialog keeps its size.
    let risk_text = gtk::Label::builder()
        .xalign(0.0)
        .yalign(0.0)
        .height_request(54)
        .wrap(true)
        .selectable(true)
        .build();
    let risk_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    risk_box.append(&risk_title);
    risk_box.append(&risk_text);
    // Shown from the start for property changes, so that the dialog
    // keeps its size when the value changes.
    let risk_frame = gtk::Frame::builder()
        .child(&risk_box)
        .visible(action.changes_property())
        .build();

    // Ticket number.
    let ticket = gtk::Entry::builder()
        .hexpand(true)
        .valign(gtk::Align::Center)
        .placeholder_text("CHG-1234")
        .build();
    let ticket_row = entry_row(&gettext("Ticket number (optional)"), None, &ticket);
    if action.class != OperationClass::Read {
        group.add(&ticket_row);
    }

    // Typed confirmation of destructive actions, and of property changes
    // that risk the data or its availability.
    let confirm_entry = gtk::Entry::builder()
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    let confirm_row = entry_row("", None, &confirm_entry);
    confirm_row.set_visible(action.changes_property());
    group.add(&confirm_row);

    // Always shown (empty), so that an error does not push the buttons
    // out of the dialog.
    let error = gtk::Label::builder()
        .label(" ")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["error"])
        .build();

    let cancel = gtk::Button::with_label(&gettext("Cancel"));
    let confirm = gtk::Button::builder()
        .label(action.label.trim_end_matches('…'))
        .build();

    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk::Align::End)
        .build();
    // The installations of Prometheus and Grafana: the same, by hand.
    if let Some(commands) = action.asks_first().then(|| action.commands()).flatten() {
        buttons.append(&copy_button(&commands));
    }
    buttons.append(&cancel);
    buttons.append(&confirm);

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    let sensitive = gtk::Label::builder()
        .label(labels::operation_class(OperationClass::Sensitive))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["error", "heading"])
        .visible(false)
        .build();
    // What an installation of Prometheus and Grafana changes in the
    // system, before its details.
    if let Some(warning) = action.warning() {
        let row = gtk::Box::builder().spacing(12).build();
        // Only the containers of the user change nothing in the system.
        let changes_system = action.id != actions::ActionId::MonitoringInstall;
        row.append(
            &gtk::Image::builder()
                .icon_name(if changes_system {
                    "dialog-warning-symbolic"
                } else {
                    "dialog-information-symbolic"
                })
                .pixel_size(24)
                .valign(gtk::Align::Start)
                .css_classes(if changes_system {
                    vec!["warning"]
                } else {
                    vec![]
                })
                .build(),
        );
        row.append(
            &gtk::Label::builder()
                .label(&warning)
                .wrap(true)
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["heading"])
                .build(),
        );
        body.append(&row);
    }
    body.append(&sensitive);
    for group in groups.borrow().iter() {
        body.append(group);
    }
    body.append(&risk_frame);
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&body)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(640)
        .build();
    // The error and the buttons stay visible below a long form or
    // confirmation (the installation of Prometheus and Grafana).
    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(6)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    footer.append(&error);
    footer.append(&buttons);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&adw::HeaderBar::new());
    content.append(&scrolled);
    content.append(&footer);
    window.set_content(Some(&content));

    // Fields that only apply to some choices follow them.
    let read_values = {
        let inputs = Rc::clone(&inputs);
        move || {
            let mut values = BTreeMap::new();
            for (key, input, _, _) in inputs.borrow().iter() {
                input.read(key, &mut values);
            }
            values
        }
    };
    let update_visibility = {
        let inputs = Rc::clone(&inputs);
        let action = action.clone();
        let read_values = read_values.clone();
        let caps = Rc::clone(&context.caps);
        let ticket_row = ticket_row.clone();
        let confirm_row = confirm_row.clone();
        let confirm = confirm.clone();
        move || {
            let values = read_values();
            for (field, (_, _, rows, mark)) in action.fields.iter().zip(inputs.borrow().iter()) {
                // Rows are disabled rather than hidden, so that the dialog
                // keeps its size (long forms hide them).
                for row in rows {
                    if hide_fields || sectioned {
                        row.set_visible(field.applies(&values));
                    } else {
                        row.set_sensitive(field.applies(&values));
                    }
                }
                if let Some(mark) = mark {
                    show_mark(mark, field, &values);
                }
            }
            if sectioned {
                // A group whose fields are all hidden is hidden too (the
                // last one holds the ticket number).
                let count = groups.borrow().len();
                for (index, group) in groups.borrow().iter().enumerate().skip(1) {
                    let any = index + 1 == count
                        || action
                            .fields
                            .iter()
                            .zip(&group_of)
                            .any(|(f, g)| *g == index && f.applies(&values));
                    group.set_visible(any);
                }
            }
            // The class, the ticket, the typed confirmation and the
            // warning can depend on the value (readonly=on...).
            let class = action.class_for(&values);
            // For a property, the class is told in the risk box below.
            sensitive.set_visible(class == OperationClass::Sensitive && !action.changes_property());
            if class == OperationClass::Sensitive {
                confirm.remove_css_class("suggested-action");
                confirm.add_css_class("destructive-action");
            } else {
                confirm.remove_css_class("destructive-action");
                confirm.add_css_class("suggested-action");
            }
            if action.ticket_required_for(&caps, &values) {
                ticket_row.set_title(&escape(&gettext("Ticket number")));
                ticket_row.set_subtitle(&escape(&gettext(
                    "Required by the site policy for this operation.",
                )));
            } else {
                ticket_row.set_title(&escape(&gettext("Ticket number (optional)")));
                ticket_row.set_subtitle("");
            }
            // Disabled rather than hidden for property changes, so that
            // the dialog keeps its size.
            match action.confirm_for(&values) {
                Some(name) => {
                    confirm_row.set_title(&escape(&gettext_f("Type “{}” to confirm", &[&name])));
                    confirm_row.set_subtitle("");
                    confirm_row.set_visible(true);
                    confirm_row.set_sensitive(true);
                }
                None if action.changes_property() => {
                    confirm_row.set_title(&escape(&gettext("Typed confirmation")));
                    confirm_row.set_subtitle(&escape(&gettext(
                        "Asked only for changes that put the data or its availability at risk.",
                    )));
                    confirm_row.set_sensitive(false);
                }
                None => confirm_row.set_visible(false),
            }
            match action.assessment(&values) {
                Some(assessment) => {
                    let mut title = propinfo::level_title(assessment.level);
                    if class == OperationClass::Sensitive {
                        title = format!("{title} · {}", labels::operation_class(class));
                    }
                    risk_title.set_label(&title);
                    for class in ["error", "warning", "dim-label"] {
                        risk_title.remove_css_class(class);
                    }
                    risk_title.add_css_class(match assessment.level {
                        Level::Danger => "error",
                        Level::Caution => "warning",
                        Level::Info => "dim-label",
                    });
                    risk_text.set_label(
                        &assessment
                            .lines
                            .iter()
                            .map(|l| format!("• {l}"))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                    risk_frame.set_visible(true);
                }
                None if action.changes_property() => {
                    risk_title.set_label(&gettext("No particular risk"));
                    for class in ["error", "warning"] {
                        risk_title.remove_css_class(class);
                    }
                    risk_title.add_css_class("dim-label");
                    risk_text.set_label(&gettext(
                        "With this value, the change has no known side effect. ⓘ next to the property explains it.",
                    ));
                }
                None => risk_frame.set_visible(false),
            }
        }
    };
    update_visibility();
    for (_, input, _, _) in inputs.borrow().iter() {
        let update = update_visibility.clone();
        match input {
            Input::Switch(switch) => {
                switch.connect_active_notify(move |_| update());
            }
            Input::Choice(row, _) => {
                row.connect_selected_notify(move |_| update());
            }
            Input::Entry(entry) => {
                entry.connect_changed(move |_| update());
            }
            Input::Secret(..) => {}
        }
    }

    // The first input has the focus, Enter validates (through the
    // button, with its checks). What has to be typed comes first: the
    // first text field, else the typed confirmation (a choice or a
    // switch already has a value), then the first choice or switch,
    // then the ticket number.
    {
        let fields: Vec<(bool, gtk::Widget)> = inputs
            .borrow()
            .iter()
            .map(|(_, input, _, _)| match input {
                Input::Entry(entry) => (true, entry.clone().upcast()),
                Input::Secret(first, _) => (true, first.clone().upcast()),
                Input::Switch(switch) => (false, switch.clone().upcast()),
                Input::Choice(row, _) => (false, row.clone().upcast()),
            })
            .collect();
        let order: Vec<gtk::Widget> = fields
            .iter()
            .filter(|(typed, _)| *typed)
            .map(|(_, widget)| widget.clone())
            .chain([confirm_entry.clone().upcast()])
            .chain(
                fields
                    .iter()
                    .filter(|(typed, _)| !*typed)
                    .map(|(_, widget)| widget.clone()),
            )
            .chain([ticket.clone().upcast()])
            .collect();
        crate::widgets::dialog_keys(&window, &confirm, &order);
    }
    {
        let window = window.clone();
        cancel.connect_clicked(move |_| window.close());
    }
    // Refusing the installation of Prometheus and Grafana goes back to
    // the explanation it was chosen from, if any.
    let confirmed = Rc::new(std::cell::Cell::new(false));
    if action.asks_first() {
        let confirmed = confirmed.clone();
        let parent = context.ui.window.clone();
        window.connect_close_request(move |_| {
            if let Some(parent) = parent.upgrade() {
                crate::monitoring::confirmation_closed(parent.upcast_ref(), confirmed.get());
            }
            glib::Propagation::Proceed
        });
    }
    let context = context.clone();
    let window_ref = window.clone();
    confirm.connect_clicked(move |_| {
        let show_error = |message: &str| {
            error.set_label(message);
        };
        let values = read_values();
        if let Some(name) = action.confirm_for(&values) {
            if confirm_entry.text().as_str() != name {
                show_error(&gettext_f("Type “{}” exactly to confirm.", &[&name]));
                confirm_entry.grab_focus();
                return;
            }
        }
        let ticket_text = ticket.text().trim().to_owned();
        if ticket_text.is_empty() && action.ticket_required_for(&context.caps, &values) {
            show_error(&gettext("A ticket number is required."));
            ticket.grab_focus();
            return;
        }
        if !ticket_text.is_empty() && !validate_ticket(&ticket_text) {
            show_error(&gettext(
                "The ticket number may only contain letters, digits and - _ . : / #.",
            ));
            ticket.grab_focus();
            return;
        }
        if action.id.is_local() {
            confirmed.set(true);
            window_ref.close();
            run_local(&context, action.clone(), read_values());
            return;
        }
        let request = match action.request(&read_values()) {
            Ok(request) => request,
            Err(message) => {
                show_error(&message);
                return;
            }
        };
        // `zfs send` and `zfs receive` run with their progress.
        match actions::transfer_job(&action, &values, &context.servers) {
            Ok(Some(job)) => {
                confirmed.set(true);
                window_ref.close();
                let ticket = (!ticket_text.is_empty()).then_some(ticket_text);
                crate::transfer::run(&context, &action.label, job, ticket);
                return;
            }
            Ok(None) => {}
            Err(message) => {
                show_error(&message);
                return;
            }
        }
        let mut envelope = Envelope::new(request);
        if !ticket_text.is_empty() {
            envelope = envelope.with_ticket(ticket_text);
        }
        confirmed.set(true);
        window_ref.close();
        run(&context, &action.label, envelope);
    });
    window.present();
}

/// The mark next to a property of a new dataset: nothing when inherited,
/// green when the chosen value has no known risk, orange or red with the
/// risks in its tooltip otherwise.
fn show_mark(mark: &gtk::Image, field: &actions::Field, values: &Values) {
    for class in ["success", "warning", "error", "dim-label"] {
        mark.remove_css_class(class);
    }
    let chosen = values.get(field.key).map(|v| v.trim()).unwrap_or("");
    if chosen.is_empty() || !field.applies(values) {
        mark.set_visible(false);
        return;
    }
    match field.assessment(values) {
        None => {
            mark.set_icon_name(Some("emblem-ok-symbolic"));
            mark.add_css_class("success");
            mark.set_tooltip_text(Some(&gettext("No known risk with this value.")));
        }
        Some(assessment) => {
            mark.set_icon_name(Some(match assessment.level {
                Level::Danger => "dialog-error-symbolic",
                _ => "dialog-warning-symbolic",
            }));
            mark.add_css_class(match assessment.level {
                Level::Danger => "error",
                Level::Caution => "warning",
                Level::Info => "dim-label",
            });
            let mut text = propinfo::level_title(assessment.level);
            for line in &assessment.lines {
                text.push_str("\n• ");
                text.push_str(line);
            }
            mark.set_tooltip_text(Some(&text));
        }
    }
    mark.set_visible(true);
}

/// Runs an action that stays on this computer, then reloads the pages.
fn run_local(context: &ActionContext, action: Action, values: Values) {
    // Installing downloads the images: its window shows how it goes.
    if action.id == actions::ActionId::MonitoringInstall {
        crate::install::run_containers(context, action.label.trim_end_matches('…'));
        return;
    }
    let context = context.clone();
    glib::spawn_future_local(async move {
        let label = action.label.trim_end_matches('…').to_owned();
        let result = gio::spawn_blocking(move || actions::run_local(&action, &values))
            .await
            .unwrap_or_else(|_| Err(gettext("The action crashed.")));
        // Following servers or not shows or hides the icon in the
        // notification area.
        if let Some(app) = context
            .ui
            .window
            .upgrade()
            .and_then(|w| w.application())
            .and_downcast::<adw::Application>()
        {
            crate::tray::sync(&app);
        }
        match result {
            // A toast holds one short line.
            Ok(message) if message.chars().count() > 80 => {
                show_message(&context, &label, &message);
                (context.ui.reload)();
            }
            Ok(message) => {
                context.ui.toasts.add_toast(crate::widgets::toast(&message));
                (context.ui.reload)();
            }
            Err(message) => show_message(&context, &label, &message),
        }
    });
}

/// Runs a request in the background, then reloads the pages.
pub fn run(context: &ActionContext, label: &str, envelope: Envelope) {
    let label = label.trim_end_matches('…').to_owned();
    // An installation shows its steps and the lines of its commands.
    if matches!(
        envelope.request,
        Request::MonitoringInstall { .. } | Request::ContainerToolInstall { .. }
    ) {
        crate::install::run(context, &label, envelope);
        return;
    }
    let progress = crate::widgets::toast(&gettext_f("{}: in progress…", &[&label]));
    context.ui.toasts.add_toast(progress.clone());
    let context = context.clone();
    glib::spawn_future_local(async move {
        let server = context.server.clone();
        let caps = Capabilities::clone(&context.caps);
        let request = envelope.request.clone();
        let result =
            gio::spawn_blocking(move || zfs_core::access::execute(&server, &caps, &envelope))
                .await
                .unwrap_or_else(|_| {
                    Err(zfs_core::access::ActionError::Failed(gettext(
                        "The administration helper crashed.",
                    )))
                });
        progress.dismiss();
        if let Ok(output) = &result {
            actions::after_success(&request, output);
        }
        match result {
            Ok(output) if actions::shows_output(&request) => show_output(
                &context,
                &label,
                &actions::output_lines(&request, &output).join("\n"),
            ),
            Ok(_) => {
                context
                    .ui
                    .toasts
                    .add_toast(crate::widgets::toast(&gettext_f("{}: done.", &[&label])));
                (context.ui.reload)();
            }
            Err(error) => show_message(&context, &label, &labels::action_error(&error)),
        }
    });
}

/// “Copy the commands”: puts them in the clipboard and says so for a
/// moment.
pub fn copy_button(commands: &str) -> gtk::Button {
    let label = gettext("Copy the commands");
    let button = gtk::Button::with_label(&label);
    let commands = commands.to_owned();
    button.connect_clicked(move |button| {
        button.clipboard().set_text(&commands);
        button.set_label(&gettext("Copied"));
        let button = button.downgrade();
        let label = label.clone();
        glib::timeout_add_seconds_local_once(2, move || {
            if let Some(button) = button.upgrade() {
                button.set_label(&label);
            }
        });
    });
    button
}

/// A small window with a message (errors can be long, toasts are not).
pub fn show_message(context: &ActionContext, title: &str, message: &str) {
    let window = adw::Window::builder()
        .modal(true)
        .default_width(480)
        .title(title)
        .build();
    if let Some(parent) = context.ui.window.upgrade() {
        window.set_transient_for(Some(&parent));
    }
    let text = gtk::Label::builder()
        .label(message)
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .build();
    let close = gtk::Button::builder()
        .label(gettext("Close"))
        .halign(gtk::Align::End)
        .build();
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    body.append(&text);
    body.append(&close);
    crate::widgets::dialog_keys(&window, &close, &[]);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(
        &adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new(title, ""))
            .build(),
    );
    content.append(&body);
    window.set_content(Some(&content));
    window.present();
}

/// A large window with the result of a reading request, in a fixed-width
/// font so that the columns line up, and scrollable both ways.
pub fn show_output(context: &ActionContext, title: &str, output: &str) {
    let window = adw::Window::builder()
        .modal(true)
        .default_width(760)
        .default_height(520)
        .title(title)
        .build();
    if let Some(parent) = context.ui.window.upgrade() {
        window.set_transient_for(Some(&parent));
    }
    let text = gtk::Label::builder()
        .label(output)
        .selectable(true)
        .xalign(0.0)
        .yalign(0.0)
        .css_classes(["monospace"])
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&text)
        .vexpand(true)
        .hexpand(true)
        .build();
    let copy = gtk::Button::builder().label(gettext("Copy")).build();
    {
        let output = output.to_owned();
        copy.connect_clicked(move |button| button.clipboard().set_text(&output));
    }
    let close = gtk::Button::builder()
        .label(gettext("Close"))
        .css_classes(["suggested-action"])
        .build();
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk::Align::End)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    buttons.append(&copy);
    buttons.append(&close);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(
        &adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new(title, ""))
            .build(),
    );
    content.append(&scrolled);
    content.append(&buttons);
    window.set_content(Some(&content));
    crate::widgets::dialog_keys(&window, &close, &[]);
    window.present();
    // A selectable label that takes the focus selects all its text.
    close.grab_focus();
    text.select_region(0, 0);
}
