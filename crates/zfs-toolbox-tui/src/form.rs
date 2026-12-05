// SPDX-License-Identifier: GPL-3.0-only
//! The form of an action in the terminal: the same fields, ticket number
//! and typed confirmation as the dialogs of the GTK application.

use gettextrs::gettext;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use zfs_core::access::Capabilities;
use zfs_core::helper::{validate_ticket, Envelope};
use zfs_core::ops::OperationClass;
use zfs_core::propinfo::Level;
use zfs_toolbox_common::actions::{confirm_key, Action, ActionId, FieldKind, Values};
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;
use zfs_toolbox_common::propinfo;

/// One line of the form.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Field(usize),
    /// Second entry of a confirmed passphrase.
    Again(usize),
    Ticket,
    Confirm,
    Submit,
}

pub struct Form {
    pub action: Action,
    values: Values,
    ticket: String,
    confirm: String,
    caps: Capabilities,
    focus: usize,
    pub error: Option<String>,
}

/// What a key press did.
pub enum Outcome {
    Continue,
    Cancel,
    Submit(Box<Envelope>),
    /// An action that stays on this computer, with its values.
    Local(Values),
    /// A transfer (`zfs send`, `zfs receive`), with its values and ticket.
    Transfer(Values, Option<String>),
}

impl Form {
    pub fn new(action: Action, caps: &Capabilities) -> Self {
        let mut values = action.defaults();
        for field in &action.fields {
            if let FieldKind::Secret { confirm: true } = field.kind {
                values.insert(confirm_key(field.key), String::new());
            }
        }
        Self {
            caps: caps.clone(),
            action,
            values,
            ticket: String::new(),
            confirm: String::new(),
            focus: 0,
            error: None,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, field) in self.action.fields.iter().enumerate() {
            if !field.applies(&self.values) {
                continue;
            }
            rows.push(Row::Field(i));
            if let FieldKind::Secret { confirm: true } = field.kind {
                rows.push(Row::Again(i));
            }
        }
        if self.action.class != OperationClass::Read {
            rows.push(Row::Ticket);
        }
        if self.action.confirm_for(&self.values).is_some() {
            rows.push(Row::Confirm);
        }
        rows.push(Row::Submit);
        rows
    }

    fn text_of(&mut self, row: Row) -> Option<&mut String> {
        match row {
            Row::Field(i) => {
                let field = &self.action.fields[i];
                match field.kind {
                    FieldKind::Text | FieldKind::Secret { .. } => self.values.get_mut(field.key),
                    _ => None,
                }
            }
            Row::Again(i) => self.values.get_mut(confirm_key(self.action.fields[i].key)),
            Row::Ticket => Some(&mut self.ticket),
            Row::Confirm => Some(&mut self.confirm),
            Row::Submit => None,
        }
    }

    fn current(&self) -> Row {
        let rows = self.rows();
        rows[self.focus.min(rows.len() - 1)]
    }

    /// Handles a key; `ch` is the typed character, if any.
    pub fn key(&mut self, code: ratatui::crossterm::event::KeyCode) -> Outcome {
        use ratatui::crossterm::event::KeyCode;
        let count = self.rows().len();
        let row = self.current();
        match code {
            KeyCode::Esc => return Outcome::Cancel,
            KeyCode::Down | KeyCode::Tab => self.focus = (self.focus + 1) % count,
            KeyCode::Up | KeyCode::BackTab => self.focus = (self.focus + count - 1) % count,
            KeyCode::Enter => return self.submit(),
            KeyCode::Backspace => {
                if let Some(text) = self.text_of(row) {
                    text.pop();
                }
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if matches!(row, Row::Field(i) if !matches!(self.action.fields[i].kind, FieldKind::Text | FieldKind::Secret { .. })) =>
            {
                let Row::Field(i) = row else {
                    return Outcome::Continue;
                };
                let field = self.action.fields[i].clone();
                let value = self.values.entry(field.key).or_default();
                match &field.kind {
                    FieldKind::Toggle => {
                        *value = (value != "true").to_string();
                    }
                    FieldKind::Choice(options) => {
                        let index = options.iter().position(|(v, _)| v == value).unwrap_or(0);
                        let next = if code == KeyCode::Left {
                            (index + options.len() - 1) % options.len()
                        } else {
                            (index + 1) % options.len()
                        };
                        *value = options[next].0.clone();
                    }
                    _ => {}
                }
                // Fields may have appeared or disappeared.
                let rows = self.rows();
                self.focus = rows.iter().position(|r| *r == row).unwrap_or(0);
            }
            KeyCode::Char(c) => {
                if let Some(text) = self.text_of(row) {
                    text.push(c);
                } else if let Row::Field(i) = row {
                    // In a long list, a letter jumps to the next value
                    // starting with it (z: zstd, zstd-1...).
                    let field = self.action.fields[i].clone();
                    if let FieldKind::Choice(options) = &field.kind {
                        let value = self.values.entry(field.key).or_default();
                        let index = options.iter().position(|(v, _)| v == value).unwrap_or(0);
                        let wanted = c.to_lowercase().to_string();
                        if let Some((next, _)) = options
                            .iter()
                            .cycle()
                            .skip(index + 1)
                            .take(options.len())
                            .find(|(_, l)| l.to_lowercase().starts_with(&wanted))
                        {
                            *value = next.clone();
                        }
                    }
                }
            }
            _ => {}
        }
        Outcome::Continue
    }

    fn ticket_required(&self) -> bool {
        self.action.ticket_required_for(&self.caps, &self.values)
    }

    fn submit(&mut self) -> Outcome {
        if let Some(name) = self.action.confirm_for(&self.values) {
            if self.confirm != name {
                self.error = Some(gettext_f("Type “{}” exactly to confirm.", &[&name]));
                return Outcome::Continue;
            }
        }
        let ticket = self.ticket.trim().to_owned();
        if ticket.is_empty() && self.ticket_required() {
            self.error = Some(gettext("A ticket number is required."));
            return Outcome::Continue;
        }
        if !ticket.is_empty() && !validate_ticket(&ticket) {
            self.error = Some(gettext(
                "The ticket number may only contain letters, digits and - _ . : / #.",
            ));
            return Outcome::Continue;
        }
        let mut values = self.values.clone();
        // Hidden fields keep their default.
        for field in &self.action.fields {
            if !field.applies(&self.values) {
                values.insert(field.key, field.default.clone());
            }
        }
        if self.action.id.is_local() {
            return Outcome::Local(values);
        }
        match self.action.request(&values) {
            Ok(zfs_core::ops::Request::SendEstimate { .. }) | Err(_) => {}
            Ok(_) if self.action.id.is_transfer() => {
                return Outcome::Transfer(values, (!ticket.is_empty()).then_some(ticket));
            }
            Ok(_) => {}
        }
        match self.action.request(&values) {
            Ok(request) => {
                let mut envelope = Envelope::new(request);
                if !ticket.is_empty() {
                    envelope = envelope.with_ticket(ticket);
                }
                Outcome::Submit(Box::new(envelope))
            }
            Err(message) => {
                self.error = Some(message);
                Outcome::Continue
            }
        }
    }

    /// The lines of the form, and the index of the line of the focused
    /// field (to scroll long forms).
    pub fn lines(&self) -> (Vec<Line<'static>>, usize) {
        let mut focus_line = 0;
        let mut section: Option<String> = None;
        let mut lines: Vec<Line<'static>> = Vec::new();
        // The installations of Prometheus and Grafana: what changes in
        // the system first, then the details.
        if let Some(warning) = self.action.warning() {
            let color = if self.action.id == ActionId::MonitoringInstall {
                Color::Reset
            } else {
                Color::Yellow
            };
            lines.push(Line::from(warning).fg(color).bold());
            lines.push(Line::from(""));
        }
        lines.extend(
            self.action
                .description
                .lines()
                .map(|l| Line::from(l.to_owned())),
        );
        let class = self.action.class_for(&self.values);
        if class == OperationClass::Sensitive {
            lines.push(
                Line::from(labels::operation_class(class))
                    .fg(Color::Red)
                    .bold(),
            );
        }
        // What the chosen value risks.
        if let Some(assessment) = self.action.assessment(&self.values) {
            let color = match assessment.level {
                Level::Danger => Color::Red,
                Level::Caution => Color::Yellow,
                Level::Info => Color::Reset,
            };
            lines.push(Line::from(""));
            lines.push(
                Line::from(propinfo::level_title(assessment.level))
                    .fg(color)
                    .bold(),
            );
            for line in assessment.lines {
                lines.push(Line::from(format!("• {line}")).fg(color));
            }
        }
        lines.push(Line::from(""));
        let focused = self.current();
        for row in self.rows() {
            let mut color = None;
            let (label, value, help) = match row {
                Row::Field(i) => {
                    let field = &self.action.fields[i];
                    if field.section.is_some() && field.section != section {
                        section = field.section.clone();
                        lines.push(Line::from(""));
                        lines.push(
                            Line::from(format!("── {} ──", section.clone().unwrap_or_default()))
                                .bold(),
                        );
                    }
                    // A property of a new dataset: green, orange or red
                    // depending on what the chosen value risks.
                    if field.property
                        && !self
                            .values
                            .get(field.key)
                            .is_none_or(|v| v.trim().is_empty())
                    {
                        color = Some(match field.assessment(&self.values).map(|a| a.level) {
                            None => Color::Green,
                            Some(Level::Danger) => Color::Red,
                            Some(_) => Color::Yellow,
                        });
                    }
                    let value = self.values.get(field.key).cloned().unwrap_or_default();
                    let shown = match &field.kind {
                        FieldKind::Text => value,
                        FieldKind::Secret { .. } => "•".repeat(value.chars().count()),
                        FieldKind::Toggle => if value == "true" { "[x]" } else { "[ ]" }.to_owned(),
                        FieldKind::Choice(options) => {
                            let label = options
                                .iter()
                                .find(|(v, _)| *v == value)
                                .map(|(_, l)| l.clone())
                                .unwrap_or(value);
                            format!("‹ {label} ›")
                        }
                    };
                    let mut help = field.help.clone();
                    if let Some(info) = &field.info {
                        help = Some(match help {
                            Some(h) => format!("{h}\n{info}"),
                            None => info.clone(),
                        });
                    }
                    if let Some(assessment) = field.assessment(&self.values) {
                        let risks = assessment.lines.join(" ");
                        help = Some(format!(
                            "{}\n{} {risks}",
                            help.unwrap_or_default(),
                            gettext_f("{}:", &[&propinfo::level_title(assessment.level)])
                        ));
                    }
                    (field.label.clone(), shown, help)
                }
                Row::Again(i) => {
                    let key = confirm_key(self.action.fields[i].key);
                    let value = self.values.get(key).cloned().unwrap_or_default();
                    (
                        gettext("Confirm the passphrase"),
                        "•".repeat(value.chars().count()),
                        None,
                    )
                }
                Row::Ticket => (
                    if self.ticket_required() {
                        gettext("Ticket number")
                    } else {
                        gettext("Ticket number (optional)")
                    },
                    self.ticket.clone(),
                    None,
                ),
                Row::Confirm => (
                    gettext_f(
                        "Type “{}” to confirm",
                        &[&self.action.confirm_for(&self.values).unwrap_or_default()],
                    ),
                    self.confirm.clone(),
                    None,
                ),
                Row::Submit => {
                    let style = if class == OperationClass::Sensitive {
                        Style::new().fg(Color::Red).bold()
                    } else {
                        Style::new().bold()
                    };
                    let mut span = Span::styled(
                        format!("[ {} ]", self.action.label.trim_end_matches('…')),
                        style,
                    );
                    if row == focused {
                        span = span.reversed();
                        focus_line = lines.len() + 1;
                    }
                    lines.push(Line::from(""));
                    lines.push(Line::from(span));
                    continue;
                }
            };
            let mut value = Span::raw(format!(" {value}"));
            if let Some(color) = color {
                value = value.fg(color);
            }
            if row == focused {
                value = value.reversed();
                focus_line = lines.len();
            }
            lines.push(Line::from(vec![
                Span::raw(format!("{} ", gettext_f("{}:", &[&label]))).bold(),
                value,
            ]));
            if row == focused {
                if let Some(help) = help {
                    for line in help.lines().filter(|l| !l.is_empty()) {
                        lines.push(Line::from(format!("  {line}")).dim());
                    }
                }
            }
        }
        if let Some(error) = &self.error {
            lines.push(Line::from(""));
            lines.push(Line::from(error.clone()).fg(Color::Red));
        }
        // … and the same by hand, after the buttons.
        if let Some(commands) = self.action.commands() {
            lines.push(Line::from(""));
            lines.push(Line::from(gettext("The same by hand, with these commands:")).bold());
            lines.extend(commands.lines().map(|l| Line::from(l.to_owned()).dim()));
        }
        lines.push(Line::from(""));
        lines.push(
            Line::from(gettext(
                "↑/↓ field · Space or ←/→ change a choice, a letter jumps to it · Enter run · Esc cancel",
            ))
            .dim(),
        );
        (lines, focus_line)
    }
}
