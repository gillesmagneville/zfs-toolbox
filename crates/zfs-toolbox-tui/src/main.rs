// SPDX-License-Identifier: GPL-3.0-only
//! `zfs-toolbox-tui`: the terminal interface of ZFS Toolbox.
//!
//! It shows the same sections, information and actions as the GTK
//! application, with the same labels and translations, for servers without
//! a desktop or reached through an administration bastion.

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
use zfs_core::helper::Envelope;
use zfs_core::inventory::Inventory;
use zfs_core::ops::{OperationClass, Request};
use zfs_core::server::{self, Server};
use zfs_toolbox_common::actions::{self, Action, Subject};
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;

use form::{Form, Outcome};
use views::{Item, PropertyTarget, Tab};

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
        self.inventory = zfs_core::inventory::load(runner.as_ref()).map_err(|e| e.to_string());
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
            || action.confirm_name.is_some()
            || action.class == OperationClass::Sensitive
            || action.ticket_required(&self.caps);
        if needs_form {
            self.popup = Popup::Form(Box::new(Form::new(action, &self.caps)));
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
        let is_import_list = matches!(envelope.request, Request::ImportList {});
        let result = zfs_core::access::execute(self.server(), &self.caps, &envelope);
        *terminal = ratatui::init();
        let lines = match &result {
            Ok(output) if is_import_list => actions::import_list_lines(output),
            Ok(_) => vec![gettext_f("{}: done.", &[&label])],
            Err(error) => labels::action_error(error)
                .lines()
                .map(str::to_owned)
                .collect(),
        };
        if result.is_ok() && !is_import_list {
            self.load(terminal)?;
        }
        self.popup = Popup::Message {
            title: label,
            lines,
        };
        Ok(())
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
                Item::text(e.to_string()),
            ],
        };
        let mut state = ListState::default();
        state.select(Some(0));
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
        match &mut self.popup {
            Popup::Form(form) => match form.key(code) {
                Outcome::Continue => {}
                Outcome::Cancel => self.popup = Popup::None,
                Outcome::Submit(envelope) => {
                    let label = form.action.label.clone();
                    self.popup = Popup::None;
                    self.run(&label, *envelope, terminal)?;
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
            Popup::Properties { rows, state, .. } => match code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.popup = Popup::None,
                KeyCode::Char('a') => self.open_actions(),
                KeyCode::Down | KeyCode::Char('j') => state.select(Some(
                    (state.selected().unwrap_or(0) + 1).min(rows.len().saturating_sub(1)),
                )),
                KeyCode::Up | KeyCode::Char('k') => {
                    state.select(Some(state.selected().unwrap_or(0).saturating_sub(1)))
                }
                KeyCode::PageDown => state.select(Some(
                    (state.selected().unwrap_or(0) + 10).min(rows.len().saturating_sub(1)),
                )),
                KeyCode::PageUp => {
                    state.select(Some(state.selected().unwrap_or(0).saturating_sub(10)))
                }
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
                KeyCode::Enter | KeyCode::Char('p') => self.open_properties(),
                KeyCode::Char('a') => self.open_actions(),
                KeyCode::Char('r') => self.load(terminal)?,
                KeyCode::Char('s') => {
                    let mut state = ListState::default();
                    state.select(Some(self.current));
                    self.popup = Popup::Servers(state);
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
                        Line::from(vec![
                            Span::raw(format!("{} ", gettext_f("{}:", &[k]))).bold(),
                            Span::raw(v.clone()),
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

        frame.render_widget(
            Paragraph::new(gettext("←/→ sections · ↑/↓ select · a actions · Enter properties · s server · r refresh · ? help · q quit")).dim(),
            footer,
        );

        match &mut self.popup {
            Popup::None => {}
            Popup::Properties { title, rows, state } => {
                let area = centered(frame.area(), 90, 85);
                frame.render_widget(Clear, area);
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
                    area,
                    state,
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
                    gettext("←/→, Tab, 1-8: change section"),
                    gettext("↑/↓, Page Up/Down: select"),
                    gettext("Enter or p: all properties of the selection"),
                    gettext("a: actions on the selection (also on a property)"),
                    gettext("s: choose the server"),
                    gettext("r: refresh"),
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
                frame.render_widget(
                    Paragraph::new(form.lines())
                        .wrap(Wrap { trim: false })
                        .block(Block::bordered().title(format!(" {} ", form.action.label))),
                    area,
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
        }
    }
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

fn usage() -> String {
    gettext("Usage: zfs-toolbox-tui [--server NAME] [--list-servers]\n\nShows and manages the pools, datasets, snapshots, health, tuning and automation of a ZFS server.\nServers are listed in /etc/zfs-toolbox/servers.toml and ~/.config/zfs-toolbox/servers.toml;\nwithout --server, this computer is shown.")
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
            other => {
                eprintln!("{}", gettext_f("Unknown option: {}", &[other]));
                eprintln!("{}", usage());
                std::process::exit(2);
            }
        }
    }

    let mut terminal = ratatui::init();
    let mut app = App::new(servers, problems, current);
    let result = (|| {
        app.load(&mut terminal)?;
        while !app.quit {
            terminal.draw(|frame| app.draw(frame))?;
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    app.handle_key(key.code, key.modifiers, &mut terminal)?;
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}
