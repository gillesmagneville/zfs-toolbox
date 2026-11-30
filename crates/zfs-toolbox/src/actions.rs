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
use zfs_core::ops::OperationClass;
use zfs_core::server::Server;
use zfs_toolbox_common::actions::{self, confirm_key, Action, FieldKind, Subject, Values};
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;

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
    pub ui: Rc<Ui>,
}

/// A "⋮" button opening the actions of a subject. The menu is built when
/// opened, so that long lists stay fast.
pub fn menu_button(context: &ActionContext, subject: Subject) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .valign(gtk::Align::Center)
        .tooltip_text(gettext("Actions"))
        .css_classes(["flat"])
        .build();
    let popover = gtk::Popover::new();
    button.set_popover(Some(&popover));
    let context = context.clone();
    popover.connect_show(move |popover| {
        popover.set_child(Some(&menu_content(&context, &subject, popover)));
    });
    button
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
        let button = gtk::Button::builder().label(&action.label).build();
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
    if action.id.is_local() && action.fields.is_empty() {
        run_local(context, action, Values::new());
        return;
    }
    let needs_dialog = !action.fields.is_empty()
        || action.confirm_name.is_some()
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

/// A field key, its input and the rows that show it.
type InputRow = (&'static str, Input, Vec<gtk::Widget>);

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
    let window = adw::Window::builder()
        .modal(true)
        .default_width(560)
        .title(action.label.trim_end_matches('…'))
        .build();
    if let Some(parent) = context.ui.window.upgrade() {
        window.set_transient_for(Some(&parent));
    }

    let group = adw::PreferencesGroup::builder()
        .description(escape(&action.description))
        .build();
    let inputs: Rc<RefCell<Vec<InputRow>>> = Rc::default();
    for field in &action.fields {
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
                let row = adw::ComboRow::builder()
                    .title(escape(&field.label))
                    .model(&model)
                    .build();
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
        inputs.borrow_mut().push((field.key, input, rows));
    }

    // Ticket number.
    let ticket_required = action.ticket_required(&context.caps);
    let ticket = gtk::Entry::builder()
        .hexpand(true)
        .valign(gtk::Align::Center)
        .placeholder_text("CHG-1234")
        .build();
    if action.class != OperationClass::Read {
        let title = if ticket_required {
            gettext("Ticket number")
        } else {
            gettext("Ticket number (optional)")
        };
        let subtitle =
            ticket_required.then(|| gettext("Required by the site policy for this operation."));
        group.add(&entry_row(&title, subtitle.as_deref(), &ticket));
    }

    // Typed confirmation of destructive actions.
    let confirm_entry = action.confirm_name.as_ref().map(|name| {
        let entry = gtk::Entry::builder()
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        group.add(&entry_row(
            &gettext_f("Type “{}” to confirm", &[name]),
            None,
            &entry,
        ));
        entry
    });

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
        .css_classes([if action.class == OperationClass::Sensitive {
            "destructive-action"
        } else {
            "suggested-action"
        }])
        .build();

    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk::Align::End)
        .build();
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
    if action.class == OperationClass::Sensitive {
        body.append(
            &gtk::Label::builder()
                .label(labels::operation_class(action.class))
                .xalign(0.0)
                .css_classes(["error", "heading"])
                .build(),
        );
    }
    body.append(&group);
    body.append(&error);
    body.append(&buttons);
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&body)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(640)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&adw::HeaderBar::new());
    content.append(&scrolled);
    window.set_content(Some(&content));

    // Fields that only apply to some choices follow them.
    let read_values = {
        let inputs = Rc::clone(&inputs);
        move || {
            let mut values = BTreeMap::new();
            for (key, input, _) in inputs.borrow().iter() {
                input.read(key, &mut values);
            }
            values
        }
    };
    let update_visibility = {
        let inputs = Rc::clone(&inputs);
        let fields = action.fields.clone();
        let read_values = read_values.clone();
        move || {
            let values = read_values();
            for (field, (_, _, rows)) in fields.iter().zip(inputs.borrow().iter()) {
                // Rows are disabled rather than hidden, so that the dialog
                // keeps its size.
                for row in rows {
                    row.set_sensitive(field.applies(&values));
                }
            }
        }
    };
    update_visibility();
    for (_, input, _) in inputs.borrow().iter() {
        let update = update_visibility.clone();
        match input {
            Input::Switch(switch) => {
                switch.connect_active_notify(move |_| update());
            }
            Input::Choice(row, _) => {
                row.connect_selected_notify(move |_| update());
            }
            _ => {}
        }
    }

    {
        let window = window.clone();
        cancel.connect_clicked(move |_| window.close());
    }
    let context = context.clone();
    let window_ref = window.clone();
    confirm.connect_clicked(move |_| {
        let show_error = |message: &str| {
            error.set_label(message);
        };
        if let (Some(entry), Some(name)) = (&confirm_entry, &action.confirm_name) {
            if entry.text().as_str() != name {
                show_error(&gettext_f("Type “{}” exactly to confirm.", &[name]));
                return;
            }
        }
        let ticket_text = ticket.text().trim().to_owned();
        if ticket_text.is_empty() && ticket_required {
            show_error(&gettext("A ticket number is required."));
            return;
        }
        if !ticket_text.is_empty() && !validate_ticket(&ticket_text) {
            show_error(&gettext(
                "The ticket number may only contain letters, digits and - _ . : / #.",
            ));
            return;
        }
        if action.id.is_local() {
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
        let mut envelope = Envelope::new(request);
        if !ticket_text.is_empty() {
            envelope = envelope.with_ticket(ticket_text);
        }
        window_ref.close();
        run(&context, &action.label, envelope);
    });
    window.present();
}

/// Runs an action that stays on this computer, then reloads the pages.
fn run_local(context: &ActionContext, action: Action, values: Values) {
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
                context.ui.toasts.add_toast(adw::Toast::new(&message));
                (context.ui.reload)();
            }
            Err(message) => show_message(&context, &label, &message),
        }
    });
}

/// Runs a request in the background, then reloads the pages.
pub fn run(context: &ActionContext, label: &str, envelope: Envelope) {
    let label = label.trim_end_matches('…').to_owned();
    let progress = adw::Toast::new(&gettext_f("{}: in progress…", &[&label]));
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
                    .add_toast(adw::Toast::new(&gettext_f("{}: done.", &[&label])));
                (context.ui.reload)();
            }
            Err(error) => show_message(&context, &label, &labels::action_error(&error)),
        }
    });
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
    window.present();
    // A selectable label that takes the focus selects all its text.
    close.grab_focus();
    text.select_region(0, 0);
}
