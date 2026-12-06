// SPDX-License-Identifier: GPL-3.0-only
//! `zfs-toolbox-tui`: the terminal interface of ZFS Toolbox.
//!
//! It shows the same sections, information and actions as the GTK
//! application, with the same labels and translations, for servers without
//! a desktop or reached through an administration bastion.

mod cli;
mod form;
mod views;

use std::io;

use gettextrs::gettext;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap};
use ratatui::{DefaultTerminal, Frame};
use zfs_core::access::Capabilities;
use zfs_core::declarative::{Actual, Change, Plan};
use zfs_core::helper::validate_ticket;
use zfs_core::helper::{Envelope, Report};
use zfs_core::inventory::Inventory;
use zfs_core::monitoring::Stage;
use zfs_core::ops::{OperationClass, Request};
use zfs_core::propinfo::Level;
use zfs_core::server::{self, Server};
use zfs_toolbox_common::actions::{self, Action, ActionId, Subject, Values};
use zfs_toolbox_common::declarative as decl;
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;
use zfs_toolbox_common::monitoring;
use zfs_toolbox_common::propinfo;
use zfs_toolbox_common::tone::Tone;

use form::{Form, Outcome};
use views::{Command, Item, PropertyTarget, Tab};

/// What a text prompt is for.
enum PromptKind {
    Export { ansible: bool },
    Compare,
    Ticket { plan: Box<Plan>, required: bool },
}

/// A popup over the main view.
enum Popup {
    None,
    /// Complete property list of a pool, dataset or snapshot.
    Properties {
        title: String,
        rows: Vec<Item>,
        state: ListState,
    },
    /// Choice of the server.
    Servers(ListState),
    Help,
    /// Actions of the selected line.
    Actions {
        title: String,
        actions: Vec<Action>,
        state: ListState,
        /// Opened from the property list, to return to it.
        from_properties: bool,
    },
    Form(Box<Form>),
    Message {
        title: String,
        lines: Vec<String>,
    },
    /// The result of a reading request, which can be long or wide.
    Output {
        title: String,
        lines: Vec<String>,
        /// First line and first column shown.
        scroll: (u16, u16),
    },
    /// A line of text to type: a path or a ticket number.
    Prompt {
        title: String,
        label: String,
        value: String,
        error: Option<String>,
        kind: PromptKind,
    },
    /// Differences between a file and the server.
    Plan {
        plan: Box<Plan>,
        state: ListState,
        /// Why the plan cannot be applied, if it cannot.
        blocked: Option<String>,
    },
}

struct App {
    servers: Vec<Server>,
    config_problems: Vec<String>,
    current: usize,
    inventory: Result<Inventory, String>,
    caps: Capabilities,
    tab: usize,
    items: Vec<Item>,
    list: ListState,
    popup: Popup,
    quit: bool,
}

impl App {
    fn new(servers: Vec<Server>, config_problems: Vec<String>, current: usize) -> Self {
        let caps = Capabilities::read_only(&servers[current]);
        Self {
            servers,
            config_problems,
            current,
            inventory: Err(String::new()),
            caps,
            tab: 0,
            items: Vec::new(),
            list: ListState::default(),
            popup: Popup::None,
            quit: false,
        }
    }

    fn server(&self) -> &Server {
        &self.servers[self.current]
    }

    fn load(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        terminal.draw(|frame| {
            let message = gettext_f("Reading {}…", &[&labels::server_name(self.server())]);
            frame.render_widget(
                Paragraph::new(message).block(Block::bordered()),
                frame.area(),
            );
        })?;
        let runner = self.server().runner();
        self.inventory =
            zfs_core::inventory::load(runner.as_ref()).map_err(|e| labels::core_error(&e));
        self.caps = match &self.inventory {
            Ok(inventory) => {
                Capabilities::probe(self.server(), runner.as_ref(), &inventory.dataset_names())
            }
            Err(_) => Capabilities::read_only(self.server()),
        };
        let selected = self.list.selected();
        self.rebuild();
        // Stay near the same line after a change.
        if let Some(index) = selected.filter(|&i| i < self.items.len()) {
            if self.items[index].selectable {
                self.list.select(Some(index));
            }
        }
        Ok(())
    }

    /// Opens the actions of the selected line (or property).
    fn open_actions(&mut self) {
        let (subject, from_properties) = match &self.popup {
            Popup::Properties { rows, state, .. } => (
                state
                    .selected()
                    .and_then(|i| rows.get(i))
                    .and_then(|i| i.subject.clone()),
                true,
            ),
            _ => (
                self.list
                    .selected()
                    .and_then(|i| self.items.get(i))
                    .and_then(|i| i.subject.clone()),
                false,
            ),
        };
        let Some(subject) = subject else {
            return;
        };
        let title = subject_title(&subject);
        let list = actions::actions(&subject, &self.caps);
        if list.is_empty() {
            return;
        }
        let mut state = ListState::default();
        state.select(Some(0));
        self.popup = Popup::Actions {
            title,
            actions: list,
            state,
            from_properties,
        };
    }

    /// Whether the section shows the key creating a dataset.
    fn creates_datasets(&self) -> bool {
        matches!(Tab::ALL[self.tab], Tab::Pools | Tab::Datasets)
    }

    /// Opens “Create a dataset or zvol”, inside the selected pool or
    /// dataset when there is one (the parent can be changed in the form).
    fn open_create(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        let Some(datasets) = self
            .inventory
            .as_ref()
            .ok()
            .and_then(|i| i.datasets.as_ref().ok())
        else {
            return Ok(());
        };
        let current = self
            .list
            .selected()
            .and_then(|i| self.items.get(i))
            .and_then(|i| match &i.subject {
                Some(Subject::Dataset(d)) => Some(d.name.clone()),
                Some(Subject::Pool { name, .. }) => Some(name.clone()),
                _ => None,
            });
        match actions::create_dataset(datasets, current.as_deref(), &self.caps) {
            Some(action) => self.start_action(action, terminal),
            None => Ok(()),
        }
    }

    /// Opens the form of an action, or runs it at once when there is
    /// nothing to ask.
    fn start_action(&mut self, action: Action, terminal: &mut DefaultTerminal) -> io::Result<()> {
        if let Err(reason) = &action.availability {
            self.popup = Popup::Message {
                title: action.label.clone(),
                lines: vec![reason.clone()],
            };
            return Ok(());
        }
        let needs_form = !action.fields.is_empty()
            || action.asks_first()
            || action.confirm_name.is_some()
            || action.class == OperationClass::Sensitive
            || action.ticket_required(&self.caps);
        if needs_form {
            self.popup = Popup::Form(Box::new(Form::new(action, &self.caps)));
            return Ok(());
        }
        if action.id.is_local() {
            self.run_local(&action, &action.defaults(), terminal);
            return Ok(());
        }
        match action.request(&action.defaults()) {
            Ok(request) => self.run(&action.label, Envelope::new(request), terminal),
            Err(message) => {
                self.popup = Popup::Message {
                    title: action.label.clone(),
                    lines: vec![message],
                };
                Ok(())
            }
        }
    }

    /// Runs an action that stays on this computer.
    fn run_local(&mut self, action: &Action, values: &Values, terminal: &mut DefaultTerminal) {
        let result = if action.id == ActionId::MonitoringInstall {
            // Downloading the images takes a while: its progress is shown
            // on the terminal, given back meanwhile.
            let label = action.label.trim_end_matches('…').to_owned();
            ratatui::restore();
            println!("{}", gettext_f("{}: in progress…", &[&label]));
            let result = match zfs_toolbox_common::monitoring::compose_tool() {
                Some(tool) => zfs_toolbox_common::monitoring::install(
                    &tool,
                    zfs_toolbox_common::monitoring::Shown::Terminal,
                ),
                None => actions::run_local(action, values),
            };
            *terminal = ratatui::init();
            result
        } else {
            actions::run_local(action, values)
        };
        // Opening the browser changes nothing to reload.
        if result.is_ok()
            && !matches!(
                action.id,
                ActionId::GrafanaOpen | ActionId::MonitoringCheck | ActionId::MonitoringInstall
            )
        {
            let _ = self.load(terminal);
        }
        self.popup = Popup::Message {
            title: action.label.trim_end_matches('…').to_owned(),
            lines: match result {
                Ok(m) | Err(m) => m.lines().map(str::to_owned).collect(),
            },
        };
    }

    /// Runs a request. The terminal is given back meanwhile, so that
    /// `pkexec` or the site's command can ask for a password.
    fn run(
        &mut self,
        label: &str,
        envelope: Envelope,
        terminal: &mut DefaultTerminal,
    ) -> io::Result<()> {
        let label = label.trim_end_matches('…').to_owned();
        ratatui::restore();
        println!("{}", gettext_f("{}: in progress…", &[&label]));
        let shows_output = actions::shows_output(&envelope.request);
        // An installation shows its steps and the lines of apt-get or dnf
        // as they come.
        let progress =
            monitoring::Progress::for_request(&envelope.request).map(std::sync::Mutex::new);
        let result = match &progress {
            Some(progress) => {
                let show = |report: Report| match report {
                    Report::Stage(stage) => {
                        progress.lock().expect("progress").start(stage);
                        println!(
                            "\n{}",
                            monitoring::stage_line(stage, monitoring::StageState::Running)
                        );
                    }
                    Report::Log(line) => println!("    {line}"),
                    _ => {}
                };
                zfs_core::access::execute_with_progress(
                    self.server(),
                    &self.caps,
                    &envelope,
                    Some(&show),
                )
            }
            None => zfs_core::access::execute(self.server(), &self.caps, &envelope),
        };
        if let Ok(output) = &result {
            actions::after_success(&envelope.request, output);
        }
        let mut progress = progress.map(|p| p.into_inner().unwrap_or_default());
        // Podman is installed: the containers follow, as the user, with
        // the progress of the download on the terminal.
        let mut lines_after = Vec::new();
        let mut ok = result.is_ok();
        if let (Ok(_), Request::ContainerToolInstall { .. }) = (&result, &envelope.request) {
            if let Some(progress) = &mut progress {
                progress.start(Stage::Containers);
            }
            println!(
                "\n{}",
                monitoring::stage_line(Stage::Containers, monitoring::StageState::Running)
            );
            println!(
                "{}",
                gettext("Downloading and starting the containers… This can take a few minutes.")
            );
            let done = match monitoring::compose_tool() {
                Some(tool) => monitoring::install(&tool, monitoring::Shown::Terminal),
                None => Err(gettext("Podman Compose was not found after its installation: run the commands of the installation in containers by hand.")),
            };
            ok = done.is_ok();
            lines_after.push(match done {
                Ok(done) | Err(done) => done,
            });
        }
        // The steps, marked, head the result.
        let steps: Vec<String> = match &mut progress {
            Some(progress) => {
                progress.finish(ok);
                let mut lines: Vec<String> = progress
                    .stages
                    .iter()
                    .map(|(stage, state)| monitoring::stage_line(*stage, *state))
                    .collect();
                lines.push(String::new());
                lines
            }
            None => Vec::new(),
        };
        *terminal = ratatui::init();
        self.popup = match &result {
            Ok(output) if shows_output => Popup::Output {
                title: label,
                lines: {
                    let mut lines = steps;
                    lines.extend(actions::output_lines(&envelope.request, output));
                    lines.extend(lines_after);
                    lines
                },
                scroll: (0, 0),
            },
            Ok(_) => Popup::Message {
                lines: vec![gettext_f("{}: done.", &[&label])],
                title: label,
            },
            Err(error) => Popup::Message {
                title: label,
                lines: steps
                    .into_iter()
                    .chain(labels::action_error(error).lines().map(str::to_owned))
                    .collect(),
            },
        };
        if result.is_ok() && !shows_output {
            self.load(terminal)?;
        }
        Ok(())
    }

    /// Runs a transfer with its progress on the terminal, given back
    /// meanwhile (`pkexec` or `sudo` may ask for a password). Ctrl+C stops
    /// it.
    fn run_transfer(
        &mut self,
        label: &str,
        job: &zfs_core::transfer::Job,
        ticket: Option<String>,
        terminal: &mut DefaultTerminal,
    ) -> io::Result<()> {
        use std::io::Write;
        use zfs_toolbox_common::sendrecv;
        let label = label.trim_end_matches('…').to_owned();
        ratatui::restore();
        println!("{}", gettext_f("{}: in progress…", &[&label]));
        println!("{}", gettext("Ctrl+C stops the transfer."));
        let cancel = zfs_core::transfer::Cancel::new();
        let interrupt = interrupt::Guard::install();
        let result = zfs_core::transfer::run(
            job,
            self.server(),
            &self.caps,
            ticket,
            &cancel,
            &mut |progress| {
                if interrupt.fired() {
                    cancel.cancel();
                }
                print!("\r{}\x1b[K", sendrecv::progress_line(progress));
                let _ = io::stdout().flush();
            },
        );
        drop(interrupt);
        println!();
        *terminal = ratatui::init();
        let lines = match &result {
            Ok(done) => vec![sendrecv::done_message(done)],
            Err(error) => labels::action_error(error)
                .lines()
                .map(str::to_owned)
                .collect(),
        };
        self.load(terminal)?;
        self.popup = Popup::Message {
            title: label,
            lines,
        };
        Ok(())
    }

    /// Enter on a line of the Configuration section.
    fn start_command(&mut self, command: Command) {
        let prompt = |title: String, value: &str, kind| Popup::Prompt {
            title,
            label: gettext("File"),
            value: value.to_owned(),
            error: None,
            kind,
        };
        self.popup = match command {
            Command::ExportYaml => prompt(
                gettext("YAML file"),
                "zfs-state.yaml",
                PromptKind::Export { ansible: false },
            ),
            Command::ExportAnsible => prompt(
                gettext("Ansible playbook"),
                "zfs-playbook.yml",
                PromptKind::Export { ansible: true },
            ),
            Command::Compare => prompt(
                gettext("Compare with a file"),
                "zfs-state.yaml",
                PromptKind::Compare,
            ),
        };
    }

    /// The prompt was confirmed with `value`.
    fn submit_prompt(
        &mut self,
        kind: PromptKind,
        value: String,
        terminal: &mut DefaultTerminal,
    ) -> io::Result<()> {
        match kind {
            PromptKind::Export { ansible } => {
                let label = gettext("Export");
                let result = Actual::load(self.server().runner().as_ref())
                    .map_err(|e| labels::core_error(&e))
                    .and_then(|actual| {
                        let text = if ansible {
                            decl::export_ansible(self.server(), &actual)
                        } else {
                            decl::export_yaml(self.server(), &actual)
                        };
                        std::fs::write(&value, text).map_err(|e| format!("{value}: {e}"))
                    });
                self.popup = Popup::Message {
                    title: label,
                    lines: vec![match result {
                        Ok(()) => gettext_f("Saved in {}.", &[&value]),
                        Err(e) => e,
                    }],
                };
            }
            PromptKind::Compare => {
                let result = std::fs::read_to_string(&value)
                    .map_err(|e| format!("{value}: {e}"))
                    .and_then(|text| decl::compare(self.server(), &text));
                self.popup = match result {
                    Ok(plan) => {
                        let blocked = if plan.requests().is_empty() {
                            None
                        } else {
                            decl::plan_unavailable(&plan, &self.caps)
                        };
                        let mut state = ListState::default();
                        state.select(Some(0));
                        Popup::Plan {
                            plan: Box::new(plan),
                            state,
                            blocked,
                        }
                    }
                    Err(e) => Popup::Message {
                        title: gettext("Compare with a file"),
                        lines: vec![e],
                    },
                };
            }
            PromptKind::Ticket { plan, required } => {
                let ticket = value.trim().to_owned();
                if ticket.is_empty() && required {
                    self.popup = Popup::Prompt {
                        title: gettext("Apply the file"),
                        label: gettext("Ticket number"),
                        value,
                        error: Some(gettext("A ticket number is required.")),
                        kind: PromptKind::Ticket { plan, required },
                    };
                    return Ok(());
                }
                if !ticket.is_empty() && !validate_ticket(&ticket) {
                    self.popup = Popup::Prompt {
                        title: gettext("Apply the file"),
                        label: gettext("Ticket number"),
                        value,
                        error: Some(gettext(
                            "The ticket number may only contain letters, digits and - _ . : / #.",
                        )),
                        kind: PromptKind::Ticket { plan, required },
                    };
                    return Ok(());
                }
                self.apply_plan(&plan, (!ticket.is_empty()).then_some(ticket), terminal)?;
            }
        }
        Ok(())
    }

    /// Applies a plan. The terminal is given back meanwhile, as for
    /// every change, and shows each step.
    fn apply_plan(
        &mut self,
        plan: &Plan,
        ticket: Option<String>,
        terminal: &mut DefaultTerminal,
    ) -> io::Result<()> {
        let label = gettext("Apply the file");
        ratatui::restore();
        println!("{}", gettext_f("{}: in progress…", &[&label]));
        let result = decl::apply(self.server(), &self.caps, plan, ticket, |_, change| {
            println!("→ {}", decl::change_line(change));
        });
        *terminal = ratatui::init();
        let mut lines = match &result {
            Ok(done) => vec![gettext_f("{} change(s) applied.", &[&done.to_string()])],
            Err(failure) => vec![gettext_f(
                "Stopped at “{}”: {}",
                &[
                    &decl::change_line(&failure.0),
                    &labels::action_error(&failure.1),
                ],
            )],
        };
        if result.is_ok() && plan.manual_steps() > 0 {
            lines.push(gettext(
                "Some differences remain to be fixed by hand (marked with !).",
            ));
        }
        self.load(terminal)?;
        self.popup = Popup::Message {
            title: label,
            lines,
        };
        Ok(())
    }

    fn selected_command(&self) -> Option<Command> {
        self.list
            .selected()
            .and_then(|i| self.items.get(i))
            .and_then(|i| i.command)
    }

    fn rebuild(&mut self) {
        self.items = views::items(
            Tab::ALL[self.tab],
            self.server(),
            &self.servers,
            &self.config_problems,
            &self.inventory,
            &self.caps,
        );
        let first = self.items.iter().position(|i| i.selectable);
        self.list.select(first);
    }

    fn move_selection(&mut self, down: bool, steps: usize) {
        let Some(mut index) = self.list.selected() else {
            return;
        };
        for _ in 0..steps {
            let next = if down {
                (index + 1..self.items.len()).find(|&i| self.items[i].selectable)
            } else {
                (0..index).rev().find(|&i| self.items[i].selectable)
            };
            match next {
                Some(i) => index = i,
                None => break,
            }
        }
        self.list.select(Some(index));
    }

    fn open_properties(&mut self) {
        let Some(item) = self.list.selected().and_then(|i| self.items.get(i)) else {
            return;
        };
        let Some(target) = item.properties.clone() else {
            return;
        };
        let runner = self.server().runner();
        let (title, result) = match &target {
            PropertyTarget::Pool(name) => (
                name.clone(),
                zfs_core::properties::pool_properties(runner.as_ref(), name),
            ),
            PropertyTarget::Dataset(name) => (
                name.clone(),
                zfs_core::properties::dataset_properties(runner.as_ref(), name),
            ),
        };
        let rows = match result {
            Ok(properties) => views::property_items(&target, &properties),
            Err(e) => vec![
                Item::text(gettext("Could not read the properties")),
                Item::text(labels::core_error(&e)),
            ],
        };
        let mut state = ListState::default();
        state.select(Some(rows.iter().position(|i| i.selectable).unwrap_or(0)));
        self.popup = Popup::Properties { title, rows, state };
    }

    fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        terminal: &mut DefaultTerminal,
    ) -> io::Result<()> {
        if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
            self.quit = true;
            return Ok(());
        }
        if code == KeyCode::Char('l') && modifiers.contains(KeyModifiers::CONTROL) {
            if zfs_core::session::is_active() {
                zfs_core::session::end();
                self.popup = Popup::Message {
                    title: gettext("Administrator"),
                    lines: vec![gettext(
                        "Administrator rights given back: the next change will ask for the password.",
                    )],
                };
            }
            return Ok(());
        }
        match &mut self.popup {
            Popup::Form(form) => match form.key(code) {
                Outcome::Continue => {}
                // Refusing to install Prometheus and Grafana comes back to
                // how to install them by hand.
                Outcome::Cancel if form.action.asks_first() => {
                    self.popup = Popup::Message {
                        title: gettext("Prometheus and Grafana"),
                        lines: actions::monitoring_explanation()
                            .lines()
                            .map(str::to_owned)
                            .collect(),
                    };
                }
                Outcome::Cancel => self.popup = Popup::None,
                Outcome::Submit(envelope) => {
                    let label = form.action.label.clone();
                    self.popup = Popup::None;
                    self.run(&label, *envelope, terminal)?;
                }
                Outcome::Local(values) => {
                    let action = form.action.clone();
                    self.popup = Popup::None;
                    self.run_local(&action, &values, terminal);
                }
                Outcome::Transfer(values, ticket) => {
                    let action = form.action.clone();
                    match actions::transfer_job(&action, &values, &self.servers) {
                        Ok(Some(job)) => {
                            self.popup = Popup::None;
                            self.run_transfer(&action.label, &job, ticket, terminal)?;
                        }
                        Ok(None) => {}
                        Err(message) => form.error = Some(message),
                    }
                }
            },
            Popup::Actions {
                actions,
                state,
                from_properties,
                ..
            } => match code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    if *from_properties {
                        self.popup = Popup::None;
                        self.open_properties();
                    } else {
                        self.popup = Popup::None;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => state.select(Some(
                    (state.selected().unwrap_or(0) + 1).min(actions.len().saturating_sub(1)),
                )),
                KeyCode::Up | KeyCode::Char('k') => {
                    state.select(Some(state.selected().unwrap_or(0).saturating_sub(1)))
                }
                KeyCode::Enter => {
                    let action = actions[state.selected().unwrap_or(0)].clone();
                    self.popup = Popup::None;
                    self.start_action(action, terminal)?;
                }
                _ => {}
            },
            Popup::Message { .. } => self.popup = Popup::None,
            Popup::Output { lines, scroll, .. } => {
                let last = u16::try_from(lines.len().saturating_sub(1)).unwrap_or(u16::MAX);
                let (row, column) = scroll;
                match code {
                    KeyCode::Down | KeyCode::Char('j') => *row = (*row + 1).min(last),
                    KeyCode::Up | KeyCode::Char('k') => *row = row.saturating_sub(1),
                    KeyCode::PageDown | KeyCode::Char(' ') => {
                        *row = row.saturating_add(20).min(last)
                    }
                    KeyCode::PageUp => *row = row.saturating_sub(20),
                    KeyCode::Home | KeyCode::Char('g') => *row = 0,
                    KeyCode::End | KeyCode::Char('G') => *row = last,
                    KeyCode::Right | KeyCode::Char('l') => *column = column.saturating_add(8),
                    KeyCode::Left | KeyCode::Char('h') => *column = column.saturating_sub(8),
                    _ => self.popup = Popup::None,
                }
            }
            Popup::Properties { rows, state, .. } => match code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.popup = Popup::None,
                KeyCode::Char('a') => self.open_actions(),
                KeyCode::Down | KeyCode::Char('j') => step_selection(rows, state, true, 1),
                KeyCode::Up | KeyCode::Char('k') => step_selection(rows, state, false, 1),
                KeyCode::PageDown => step_selection(rows, state, true, 10),
                KeyCode::PageUp => step_selection(rows, state, false, 10),
                _ => {}
            },
            Popup::Servers(state) => match code {
                KeyCode::Esc | KeyCode::Char('q') => self.popup = Popup::None,
                KeyCode::Down | KeyCode::Char('j') => state.select(Some(
                    (state.selected().unwrap_or(0) + 1).min(self.servers.len() - 1),
                )),
                KeyCode::Up | KeyCode::Char('k') => {
                    state.select(Some(state.selected().unwrap_or(0).saturating_sub(1)))
                }
                KeyCode::Enter => {
                    self.current = state.selected().unwrap_or(0);
                    self.popup = Popup::None;
                    self.load(terminal)?;
                }
                _ => {}
            },
            Popup::Prompt { value, .. } => match code {
                KeyCode::Esc => self.popup = Popup::None,
                KeyCode::Backspace => {
                    value.pop();
                }
                KeyCode::Char(c) => value.push(c),
                KeyCode::Enter => {
                    if let Popup::Prompt { value, kind, .. } =
                        std::mem::replace(&mut self.popup, Popup::None)
                    {
                        self.submit_prompt(kind, value, terminal)?;
                    }
                }
                _ => {}
            },
            Popup::Plan {
                plan,
                state,
                blocked,
            } => match code {
                KeyCode::Esc | KeyCode::Char('q') => self.popup = Popup::None,
                KeyCode::Down | KeyCode::Char('j') => state.select(Some(
                    (state.selected().unwrap_or(0) + 1)
                        .min(plan_rows(plan).len().saturating_sub(1)),
                )),
                KeyCode::Up | KeyCode::Char('k') => {
                    state.select(Some(state.selected().unwrap_or(0).saturating_sub(1)))
                }
                KeyCode::Char('y') if !plan.requests().is_empty() && blocked.is_none() => {
                    if let Popup::Plan { plan, .. } =
                        std::mem::replace(&mut self.popup, Popup::None)
                    {
                        let required = self.caps.ticket_required(decl::plan_class(&plan));
                        self.popup = Popup::Prompt {
                            title: gettext("Apply the file"),
                            label: if required {
                                gettext("Ticket number")
                            } else {
                                gettext("Ticket number (optional)")
                            },
                            value: String::new(),
                            error: None,
                            kind: PromptKind::Ticket { plan, required },
                        };
                    }
                }
                _ => {}
            },
            Popup::Help => self.popup = Popup::None,
            Popup::None => match code {
                KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
                KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => {
                    self.tab = (self.tab + 1) % Tab::ALL.len();
                    self.rebuild();
                }
                KeyCode::Left | KeyCode::BackTab | KeyCode::Char('h') => {
                    self.tab = (self.tab + Tab::ALL.len() - 1) % Tab::ALL.len();
                    self.rebuild();
                }
                KeyCode::Char(c @ '1'..='9') => {
                    let index = c as usize - '1' as usize;
                    if index < Tab::ALL.len() {
                        self.tab = index;
                        self.rebuild();
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => self.move_selection(true, 1),
                KeyCode::Up | KeyCode::Char('k') => self.move_selection(false, 1),
                KeyCode::PageDown => self.move_selection(true, 10),
                KeyCode::PageUp => self.move_selection(false, 10),
                KeyCode::Enter | KeyCode::Char('a') if self.selected_command().is_some() => {
                    if let Some(command) = self.selected_command() {
                        self.start_command(command);
                    }
                }
                KeyCode::Enter | KeyCode::Char('p') => self.open_properties(),
                KeyCode::Char('a') => self.open_actions(),
                KeyCode::Char('r') => self.load(terminal)?,
                KeyCode::Char('n') if self.creates_datasets() => self.open_create(terminal)?,
                KeyCode::Char('s') => {
                    let mut state = ListState::default();
                    state.select(Some(self.current));
                    self.popup = Popup::Servers(state);
                }
                KeyCode::Char('L') => {
                    let subject = actions::language_subject();
                    if let Some(action) = actions::actions(&subject, &self.caps).into_iter().next()
                    {
                        self.start_action(action, terminal)?;
                    }
                }
                KeyCode::Char('?') | KeyCode::F(1) => self.popup = Popup::Help,
                _ => {}
            },
        }
        Ok(())
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [top, main, detail, footer] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(12),
            Constraint::Length(1),
        ])
        .areas(frame.area());

        let titles: Vec<String> = Tab::ALL
            .iter()
            .enumerate()
            .map(|(i, tab)| format!("{} {}", i + 1, tab.title()))
            .collect();
        let server = self.server();
        let server_title = if server.is_local() {
            format!(" ZFS Toolbox · {} ", labels::server_name(server))
        } else {
            format!(
                " ZFS Toolbox · {} · {} ",
                labels::server_name(server),
                labels::transport(server)
            )
        };
        frame.render_widget(
            Tabs::new(titles)
                .select(self.tab)
                .highlight_style(Style::new().reversed())
                .block(Block::bordered().title(server_title)),
            top,
        );

        let items: Vec<ListItem> = self
            .items
            .iter()
            .map(|i| ListItem::new(i.line.clone()))
            .collect();
        frame.render_stateful_widget(
            List::new(items)
                .block(Block::bordered().title(format!(" {} ", Tab::ALL[self.tab].title())))
                .highlight_style(Style::new().add_modifier(Modifier::REVERSED))
                .highlight_symbol("› "),
            main,
            &mut self.list,
        );

        let details: Vec<Line> = self
            .list
            .selected()
            .and_then(|i| self.items.get(i))
            .map(|item| {
                item.details
                    .iter()
                    .map(|(k, v)| {
                        let tone = views::detail_tone(v);
                        let value = match tone {
                            Tone::Neutral => Span::raw(v.clone()),
                            _ => Span::styled(v.clone(), views::tone_style(tone)),
                        };
                        Line::from(vec![
                            Span::raw(format!("{} ", gettext_f("{}:", &[k]))).bold(),
                            value,
                        ])
                    })
                    .collect()
            })
            .unwrap_or_default();
        frame.render_widget(
            Paragraph::new(details)
                .wrap(Wrap { trim: false })
                .block(Block::bordered().title(format!(" {} ", gettext("Details")))),
            detail,
        );

        let keys = if self.creates_datasets() {
            gettext("←/→ sections · ↑/↓ select · a actions · n create dataset/zvol · Enter properties · s server · r refresh · L language · ? help · q quit")
        } else {
            gettext("←/→ sections · ↑/↓ select · a actions · Enter properties · s server · r refresh · L language · ? help · q quit")
        };
        let mut footer_line = Vec::new();
        if zfs_core::session::is_active() {
            // One password per run: the rights are kept until Ctrl+L,
            // the end of the program, a screen lock or 30 minutes idle.
            footer_line.push(Span::styled(
                gettext("Administrator rights active (Ctrl+L gives them back)"),
                views::tone_style(Tone::Warning).add_modifier(Modifier::BOLD),
            ));
            footer_line.push(Span::raw(" · "));
        }
        footer_line.push(Span::raw(keys).dim());
        frame.render_widget(Paragraph::new(Line::from(footer_line)), footer);

        match &mut self.popup {
            Popup::None => {}
            Popup::Properties { title, rows, state } => {
                let area = centered(frame.area(), 90, 90);
                frame.render_widget(Clear, area);
                // The help of the selected property, under the list.
                let [list_area, help_area] =
                    Layout::vertical([Constraint::Min(5), Constraint::Length(9)]).areas(area);
                let items: Vec<ListItem> =
                    rows.iter().map(|i| ListItem::new(i.line.clone())).collect();
                frame.render_stateful_widget(
                    List::new(items)
                        .block(Block::bordered().title(format!(
                            " {} · {} ",
                            title,
                            gettext("All properties")
                        )))
                        .highlight_style(Style::new().reversed()),
                    list_area,
                    state,
                );
                let help: Vec<Line> = state
                    .selected()
                    .and_then(|i| rows.get(i))
                    .map(|item| {
                        item.details
                            .iter()
                            .enumerate()
                            .map(|(n, (_, line))| {
                                let line = Line::from(line.clone());
                                if n == 0 {
                                    line
                                } else if line
                                    .to_string()
                                    .starts_with(&propinfo::level_title(Level::Danger))
                                {
                                    line.red()
                                } else {
                                    line.dim()
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                frame.render_widget(
                    Paragraph::new(help).wrap(Wrap { trim: false }).block(
                        Block::bordered()
                            .title(format!(" {} ", gettext("a: actions · Esc: close"))),
                    ),
                    help_area,
                );
            }
            Popup::Servers(state) => {
                let area = centered(frame.area(), 60, 50);
                frame.render_widget(Clear, area);
                let items: Vec<ListItem> = self
                    .servers
                    .iter()
                    .map(|s| {
                        ListItem::new(format!(
                            "{} — {}",
                            labels::server_name(s),
                            labels::transport(s)
                        ))
                    })
                    .collect();
                frame.render_stateful_widget(
                    List::new(items)
                        .block(Block::bordered().title(format!(" {} ", gettext("Server"))))
                        .highlight_style(Style::new().reversed()),
                    area,
                    state,
                );
            }
            Popup::Help => {
                let area = centered(frame.area(), 70, 60);
                frame.render_widget(Clear, area);
                let lines = [
                    gettext("←/→, Tab, 1-9: change section"),
                    gettext("↑/↓, Page Up/Down: select"),
                    gettext("Enter or p: all properties of the selection"),
                    gettext("a: actions on the selection (also on a property)"),
                    gettext("n: create a dataset or zvol (Pools and Datasets sections), inside the selection"),
                    gettext("s: choose the server"),
                    gettext("r: refresh"),
                    gettext("L: language of the interface"),
                    gettext("Ctrl+L: give the administrator rights back (the password is asked once, then kept until you quit, lock the screen or make no change for 30 minutes)"),
                    gettext("q or Esc: quit"),
                    String::new(),
                    labels::changes_summary(&self.caps),
                ];
                frame.render_widget(
                    Paragraph::new(lines.map(Line::from).to_vec())
                        .wrap(Wrap { trim: false })
                        .block(Block::bordered().title(format!(" {} ", gettext("Help")))),
                    area,
                );
            }
            Popup::Actions {
                title,
                actions,
                state,
                ..
            } => {
                let area = centered(frame.area(), 70, 70);
                frame.render_widget(Clear, area);
                let [list_area, reason_area] =
                    Layout::vertical([Constraint::Min(3), Constraint::Length(5)]).areas(area);
                let items: Vec<ListItem> = actions
                    .iter()
                    .map(|a| {
                        let mut line = Line::from(a.label.clone());
                        if !a.is_available() {
                            line = line.dim();
                        } else if a.class == OperationClass::Sensitive {
                            line = line.red();
                        }
                        ListItem::new(line)
                    })
                    .collect();
                frame.render_stateful_widget(
                    List::new(items)
                        .block(Block::bordered().title(format!(
                            " {} · {} ",
                            title,
                            gettext("Actions")
                        )))
                        .highlight_style(Style::new().reversed())
                        .highlight_symbol("› "),
                    list_area,
                    state,
                );
                let selected = state.selected().and_then(|i| actions.get(i));
                let text = match selected.map(|a| &a.availability) {
                    Some(Err(reason)) => reason.clone(),
                    _ => selected.map(|a| a.description.clone()).unwrap_or_default(),
                };
                frame.render_widget(
                    Paragraph::new(text)
                        .wrap(Wrap { trim: false })
                        .block(Block::bordered()),
                    reason_area,
                );
            }
            Popup::Form(form) => {
                let area = centered(frame.area(), 80, 80);
                frame.render_widget(Clear, area);
                let (lines, focus) = form.lines();
                // Long forms scroll to keep the focused field and its help
                // in view (lines are counted unwrapped: close enough).
                let height = area.height.saturating_sub(2) as usize;
                let scroll = (focus + 6).saturating_sub(height).min(focus);
                frame.render_widget(
                    Paragraph::new(lines)
                        .scroll((scroll as u16, 0))
                        .wrap(Wrap { trim: false })
                        .block(Block::bordered().title(format!(" {} ", form.action.label))),
                    area,
                );
            }
            Popup::Prompt {
                title,
                label,
                value,
                error,
                ..
            } => {
                let area = centered(frame.area(), 70, 20);
                frame.render_widget(Clear, area);
                let mut text = vec![
                    Line::from(vec![
                        Span::raw(format!("{} ", gettext_f("{}:", &[label]))).bold(),
                        Span::raw(value.clone()),
                        Span::raw("█"),
                    ]),
                    Line::from(""),
                ];
                if let Some(error) = error {
                    text.push(Line::from(error.clone()).red());
                }
                text.push(Line::from(gettext("Enter: confirm · Esc: cancel")).dim());
                frame.render_widget(
                    Paragraph::new(text)
                        .wrap(Wrap { trim: false })
                        .block(Block::bordered().title(format!(" {title} "))),
                    area,
                );
            }
            Popup::Plan {
                plan,
                state,
                blocked,
            } => {
                let area = centered(frame.area(), 90, 85);
                frame.render_widget(Clear, area);
                let [list_area, footer_area] =
                    Layout::vertical([Constraint::Min(3), Constraint::Length(4)]).areas(area);
                let items: Vec<ListItem> = plan_rows(plan).into_iter().map(ListItem::new).collect();
                frame.render_stateful_widget(
                    List::new(items)
                        .block(
                            Block::bordered()
                                .title(format!(" {} ", gettext("Differences with the file"))),
                        )
                        .highlight_style(Style::new().reversed()),
                    list_area,
                    state,
                );
                let footer = if plan.requests().is_empty() {
                    gettext("Esc: close")
                } else if let Some(reason) = blocked {
                    format!("{reason}\n{}", gettext("Esc: close"))
                } else {
                    gettext_f(
                        "y: apply {} change(s) · Esc: close",
                        &[&plan.requests().len().to_string()],
                    )
                };
                frame.render_widget(
                    Paragraph::new(footer)
                        .wrap(Wrap { trim: false })
                        .block(Block::bordered()),
                    footer_area,
                );
            }
            Popup::Message { title, lines } => {
                let area = centered(frame.area(), 70, 50);
                frame.render_widget(Clear, area);
                let mut text: Vec<Line> = lines.iter().map(|l| Line::from(l.clone())).collect();
                text.push(Line::from(""));
                text.push(Line::from(gettext("Press any key.")).dim());
                frame.render_widget(
                    Paragraph::new(text)
                        .wrap(Wrap { trim: false })
                        .block(Block::bordered().title(format!(" {title} "))),
                    area,
                );
            }
            Popup::Output {
                title,
                lines,
                scroll,
            } => {
                let area = centered(frame.area(), 90, 85);
                frame.render_widget(Clear, area);
                let [body, footer] =
                    Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
                let text: Vec<Line> = lines.iter().map(|l| Line::from(l.clone())).collect();
                let position = gettext_f(
                    "line {} of {}",
                    &[
                        &(usize::from(scroll.0) + 1).to_string(),
                        &lines.len().to_string(),
                    ],
                );
                frame.render_widget(
                    Paragraph::new(text)
                        .scroll(*scroll)
                        .block(Block::bordered().title(format!(" {title} — {position} "))),
                    body,
                );
                frame.render_widget(
                    Paragraph::new(gettext(
                        "Arrows, Page Up/Down: scroll · any other key: close",
                    ))
                    .dim(),
                    footer,
                );
            }
        }
    }
}

/// The lines of a plan: summary, changes, then the datasets left alone.
fn plan_rows(plan: &Plan) -> Vec<Line<'static>> {
    let mut rows = vec![Line::from(decl::summary(plan)).bold(), Line::from("")];
    for change in &plan.changes {
        let (mark, style) = match change {
            Change::Manual { .. } => ("!", Style::new().yellow()),
            Change::Inherit { .. } => ("~", Style::new()),
            Change::CreateDataset { .. } => ("+", Style::new().green()),
            _ => ("*", Style::new()),
        };
        rows.push(Line::from(vec![
            Span::styled(format!("{mark} "), style),
            Span::raw(decl::change_line(change)),
        ]));
    }
    if !plan.unmanaged.is_empty() {
        rows.push(Line::from(""));
        rows.push(Line::from(gettext("Not in the file (left alone)")).bold());
        for name in &plan.unmanaged {
            rows.push(Line::from(format!("  {name}")).dim());
        }
    }
    rows
}

/// Moves the selection of a list by `steps` selectable lines, skipping
/// headings.
fn step_selection(rows: &[Item], state: &mut ListState, down: bool, steps: usize) {
    let mut index = state.selected().unwrap_or(0);
    for _ in 0..steps {
        let next = if down {
            (index + 1..rows.len()).find(|&i| rows[i].selectable)
        } else {
            (0..index).rev().find(|&i| rows[i].selectable)
        };
        match next {
            Some(i) => index = i,
            None => break,
        }
    }
    state.select(Some(index));
}

/// Title of the actions popup.
fn subject_title(subject: &Subject) -> String {
    match subject {
        Subject::Server => gettext("This server"),
        Subject::Pool { name, .. } => name.clone(),
        Subject::Device { device, .. } => device.clone(),
        Subject::Dataset(dataset) => dataset.name.clone(),
        Subject::Snapshot { name, .. } => name.clone(),
        Subject::Property {
            target, property, ..
        } => format!("{target} · {}", property.name),
        Subject::Tunable(tunable) => tunable.name.clone(),
        Subject::Automation { .. } => gettext("Automation"),
        Subject::SnapshotPolicy(policy) => policy.dataset.clone(),
        Subject::Replication(job) => job.name.clone(),
        Subject::Exporter(_) => gettext("Metrics (Prometheus)"),
        Subject::Alerts(_) => gettext("Health alerts"),
        Subject::Desktop { .. } => gettext("Desktop notifications"),
        Subject::Language { .. } => gettext("Language"),
        Subject::Grafana { .. } => "Grafana".to_owned(),
    }
}

fn centered(area: Rect, width_percent: u16, height_percent: u16) -> Rect {
    let [_, v, _] = Layout::vertical([
        Constraint::Percentage((100 - height_percent) / 2),
        Constraint::Percentage(height_percent),
        Constraint::Percentage((100 - height_percent) / 2),
    ])
    .areas(area);
    let [_, h, _] = Layout::horizontal([
        Constraint::Percentage((100 - width_percent) / 2),
        Constraint::Percentage(width_percent),
        Constraint::Percentage((100 - width_percent) / 2),
    ])
    .areas(v);
    h
}

/// Ctrl+C while a transfer runs (the terminal is in its normal mode).
mod interrupt {
    use std::sync::atomic::{AtomicBool, Ordering};

    static FIRED: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_interrupt(_: libc::c_int) {
        FIRED.store(true, Ordering::SeqCst);
    }

    /// Catches SIGINT until dropped.
    pub struct Guard(libc::sighandler_t);

    impl Guard {
        pub fn install() -> Self {
            FIRED.store(false, Ordering::SeqCst);
            let handler = on_interrupt as extern "C" fn(libc::c_int) as libc::sighandler_t;
            // SAFETY: the handler only stores into an atomic, which is
            // async-signal-safe.
            Guard(unsafe { libc::signal(libc::SIGINT, handler) })
        }

        pub fn fired(&self) -> bool {
            FIRED.load(Ordering::SeqCst)
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: puts back the previous disposition.
            unsafe { libc::signal(libc::SIGINT, self.0) };
        }
    }
}

fn usage() -> String {
    gettext("Usage: zfs-toolbox-tui [--server NAME] [--list-servers]\n       zfs-toolbox-tui [--server NAME] export [--ansible] [-o FILE]\n       zfs-toolbox-tui [--server NAME] plan FILE\n       zfs-toolbox-tui [--server NAME] apply FILE [--ticket NUMBER] [--yes]\n       zfs-toolbox-tui [--server NAME] metrics\n       zfs-toolbox-tui grafana [-o FILE]\n       zfs-toolbox-tui notify [--test]\n\nShows and manages the pools, datasets, snapshots, health, tuning, automation and declarative state of a ZFS server.\nexport writes the state as YAML (or an Ansible playbook); plan compares a file with the server (exit code 2 when they differ); apply applies it.\nmetrics prints the metrics of the server in the Prometheus format; grafana writes the matching Grafana dashboard.\nnotify shows the problems of the servers followed by this desktop (run every 5 minutes by zfs-toolbox-notify.timer).\nServers are listed in /etc/zfs-toolbox/servers.toml and ~/.config/zfs-toolbox/servers.toml;\nwithout --server, this computer is shown.")
}

fn main() -> io::Result<()> {
    zfs_toolbox_common::i18n::init();

    let (servers, problems) = server::load_servers(&server::config_files());
    let mut args = std::env::args().skip(1);
    let mut current = 0;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{}", usage());
                return Ok(());
            }
            "-V" | "--version" => {
                println!("zfs-toolbox-tui {}", zfs_toolbox_common::VERSION);
                return Ok(());
            }
            "--list-servers" => {
                for s in &servers {
                    println!(
                        "{}\t{}\t{}",
                        s.name,
                        labels::transport(s),
                        labels::elevation(s.elevation)
                    );
                }
                for p in &problems {
                    eprintln!("{p}");
                }
                return Ok(());
            }
            "-s" | "--server" => {
                let name = args.next().unwrap_or_default();
                match servers.iter().position(|s| s.name == name) {
                    Some(i) => current = i,
                    None => {
                        eprintln!("{}", gettext_f("Unknown server: {}", &[&name]));
                        std::process::exit(2);
                    }
                }
            }
            "notify" => {
                // One pass of the desktop notifications (run by the user
                // timer zfs-toolbox-notify.timer), or a test.
                let result = if args.any(|a| a == "--test") {
                    zfs_toolbox_common::desktop::test()
                } else {
                    zfs_toolbox_common::desktop::run_once(&servers)
                        .map(|n| gettext_f("{} notification(s) shown.", &[&n.to_string()]))
                };
                match result {
                    Ok(message) => println!("{message}"),
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                }
                return Ok(());
            }
            "grafana" => {
                let rest: Vec<String> = args.by_ref().collect();
                let output = match rest.as_slice() {
                    [] => None,
                    [flag, file] if flag == "-o" || flag == "--output" => Some(file.clone()),
                    _ => {
                        eprintln!("{}", usage());
                        std::process::exit(2);
                    }
                };
                match output {
                    None => print!("{}", actions::GRAFANA_DASHBOARD),
                    Some(file) => {
                        if let Err(e) = std::fs::write(&file, actions::GRAFANA_DASHBOARD) {
                            eprintln!("{file}: {e}");
                            std::process::exit(1);
                        }
                    }
                }
                return Ok(());
            }
            "export" | "plan" | "apply" | "metrics" => {
                let mut rest = vec![arg.clone()];
                rest.extend(args.by_ref());
                std::process::exit(cli::run(&servers[current], &rest));
            }
            other => {
                eprintln!("{}", gettext_f("Unknown option: {}", &[other]));
                eprintln!("{}", usage());
                std::process::exit(2);
            }
        }
    }

    // One password per run of the TUI (see zfs_core::session).
    zfs_core::session::enable();
    let mut terminal = ratatui::init();
    let mut app = App::new(servers, problems, current);
    let result = (|| {
        app.load(&mut terminal)?;
        while !app.quit {
            terminal.draw(|frame| app.draw(frame))?;
            // Redrawn every second without keys, so that the end of the
            // administrator rights shows.
            if !event::poll(std::time::Duration::from_secs(1))? {
                continue;
            }
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    app.handle_key(key.code, key.modifiers, &mut terminal)?;
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    zfs_core::session::end();
    result
}
