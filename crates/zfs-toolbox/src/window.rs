// SPDX-License-Identifier: GPL-3.0-only
//! Main window: a server selector, a sidebar of sections and the page of
//! the selected section.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use zfs_core::server::{self, Server};
use zfs_core::Error;
use zfs_toolbox_common::labels;

use zfs_core::access::Capabilities;

use crate::actions::{ActionContext, Ui};
use crate::overview::Overview;
use crate::pages::{Context, DesktopState, Page};
use crate::timing;

/// Pages of the window, refreshed together.
struct Pages {
    /// To mark the Health section when a pool needs attention.
    stack: gtk::Stack,
    overview: Overview,
    pools: Page,
    datasets: Page,
    snapshots: Page,
    health: Page,
    tuning: Page,
    automation: Page,
    declarative: Page,
    servers: Page,
}

impl Pages {
    fn all(&self) -> [&Page; 8] {
        [
            &self.pools,
            &self.datasets,
            &self.snapshots,
            &self.health,
            &self.tuning,
            &self.automation,
            &self.declarative,
            &self.servers,
        ]
    }
}

struct State {
    servers: Vec<Server>,
    problems: Vec<String>,
    current: usize,
    /// Increased at each refresh, so that a slow answer from a previous
    /// server is ignored.
    generation: u64,
    /// Set once the window exists.
    ui: Option<Rc<Ui>>,
}

fn reload(pages: &Rc<Pages>, state: &Rc<RefCell<State>>) {
    let (server, generation) = {
        let mut state = state.borrow_mut();
        state.generation += 1;
        (state.servers[state.current].clone(), state.generation)
    };
    pages.overview.loading();
    for page in pages.all() {
        page.loading();
    }
    let pages = Rc::clone(pages);
    let state = Rc::clone(state);
    glib::spawn_future_local(async move {
        let target = server.clone();
        let result = gio::spawn_blocking(move || {
            let runner = target.runner();
            let inventory = {
                let _span = timing::span(format!("reload {}: inventory (background)", target.name));
                zfs_core::inventory::load(runner.as_ref())
            };
            // What can be changed, and how: checked once per refresh.
            let caps = {
                let _span =
                    timing::span(format!("reload {}: capabilities (background)", target.name));
                match &inventory {
                    Ok(inventory) => {
                        Capabilities::probe(&target, runner.as_ref(), &inventory.dataset_names())
                    }
                    Err(_) => Capabilities::read_only(&target),
                }
            };
            let desktop = {
                let _span = timing::span("reload: desktop notifications state (background)");
                DesktopState::read()
            };
            (inventory, caps, desktop)
        })
        .await;
        let (inventory, missing_zfs, caps, desktop) = match result {
            Ok((Ok(inventory), caps, desktop)) => (Ok(inventory), false, caps, desktop),
            Ok((Err(e @ Error::ToolNotFound(_)), caps, desktop)) => {
                (Err(labels::core_error(&e)), true, caps, desktop)
            }
            Ok((Err(e), caps, desktop)) => (Err(labels::core_error(&e)), false, caps, desktop),
            Err(_) => (
                Err(gettext("The status check crashed.")),
                false,
                Capabilities::read_only(&server),
                DesktopState::default(),
            ),
        };
        let state = state.borrow();
        if state.generation != generation {
            return;
        }
        let Some(ui) = state.ui.clone() else {
            return;
        };
        let context = Context {
            server: server.clone(),
            servers: state.servers.clone(),
            config_problems: state.problems.clone(),
            inventory,
            actions: ActionContext {
                server,
                caps: Rc::new(caps),
                servers: Rc::new(state.servers.clone()),
                ui,
            },
            desktop,
        };
        if let Ok(inventory) = &context.inventory {
            timing::log(&format!(
                "reload {}: {} datasets, {} snapshots",
                context.server.name,
                inventory.datasets.as_ref().map_or(0, Vec::len),
                inventory.snapshots.as_ref().map_or(0, Vec::len),
            ));
        }
        // The dialog of Prometheus and Grafana installs them through the
        // helper of this computer.
        if context.server.is_local() {
            crate::monitoring::set_local(&context.actions);
        }
        {
            let _span = timing::span("reload: overview page");
            pages.overview.show(&context, missing_zfs);
        }
        for page in pages.all() {
            let _span = timing::span(format!("reload: page {}", page.name()));
            page.show(&context);
        }
        // A dot on the Health section when something is orange or red.
        let attention = context.inventory.as_ref().is_ok_and(|inventory| {
            zfs_toolbox_common::tone::server(inventory, zfs_toolbox_common::tone::now())
                >= zfs_toolbox_common::tone::Tone::Warning
        });
        pages
            .stack
            .page(pages.health.widget())
            .set_needs_attention(attention);
    });
}

/// Size of a new window: 1180 × 900 (most of a 1080p screen at 100 %,
/// leaving room for the panels), smaller on a smaller screen.
fn default_size() -> (i32, i32) {
    let (mut width, mut height) = (1180, 900);
    let monitor = gtk::gdk::Display::default()
        .and_then(|d| d.monitors().item(0))
        .and_downcast::<gtk::gdk::Monitor>();
    if let Some(monitor) = monitor {
        let area = monitor.geometry();
        // Panels, docks and the title bar of the desktop.
        width = width.min(area.width() - 80).max(640);
        height = height.min(area.height() - 140).max(480);
    }
    (width, height)
}

/// Room above and below the content of every page, so that the lists do
/// not touch the header bar or the bottom of the window.
const CSS: &str = "
preferencespage > scrolledwindow > viewport > clamp > box {
    margin-top: 30px;
    margin-bottom: 36px;
}
";

fn load_css() {
    let provider = gtk::CssProvider::new();
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    // The orange of the states differs between the light and dark themes.
    let load = |provider: &gtk::CssProvider, dark: bool| {
        provider.load_from_data(&format!("{CSS}{}", crate::widgets::tone_css(dark)));
    };
    let styles = adw::StyleManager::default();
    load(&provider, styles.is_dark());
    styles.connect_dark_notify(move |styles| load(&provider, styles.is_dark()));
}

pub fn build(app: &adw::Application) -> adw::ApplicationWindow {
    load_css();
    let (servers, problems) = server::load_servers(&server::config_files());
    let state = Rc::new(RefCell::new(State {
        servers,
        problems,
        current: 0,
        generation: 0,
        ui: None,
    }));

    let toasts = adw::ToastOverlay::new();
    let stack = gtk::Stack::builder()
        .hexpand(true)
        .vexpand(true)
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();

    let pages = Rc::new(Pages {
        stack: stack.clone(),
        overview: Overview::new(),
        pools: Page::pools(),
        datasets: Page::datasets(),
        snapshots: Page::snapshots(),
        health: Page::health(),
        tuning: Page::tuning(),
        automation: Page::automation(),
        declarative: Page::declarative(),
        servers: Page::servers(),
    });
    stack.add_titled(
        pages.overview.widget(),
        Some("overview"),
        &gettext("Overview"),
    );
    stack.add_titled(pages.pools.widget(), Some("pools"), &gettext("Pools"));
    stack.add_titled(
        pages.datasets.widget(),
        Some("datasets"),
        &gettext("Datasets"),
    );
    stack.add_titled(
        pages.snapshots.widget(),
        Some("snapshots"),
        &gettext("Snapshots"),
    );
    stack.add_titled(pages.health.widget(), Some("health"), &gettext("Health"));
    stack.add_titled(pages.tuning.widget(), Some("tuning"), &gettext("Tuning"));
    stack.add_titled(
        pages.automation.widget(),
        Some("automation"),
        &gettext("Automation"),
    );
    stack.add_titled(
        pages.declarative.widget(),
        Some("declarative"),
        &gettext("Configuration"),
    );
    stack.add_titled(pages.servers.widget(), Some("servers"), &gettext("Servers"));

    toasts.set_child(Some(&stack));

    let sidebar = gtk::StackSidebar::builder()
        .stack(&stack)
        .width_request(200)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&sidebar);
    body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    body.append(&toasts);

    let names: Vec<String> = state
        .borrow()
        .servers
        .iter()
        .map(labels::server_name)
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let server_choice = gtk::DropDown::from_strings(&names);
    server_choice.set_tooltip_text(Some(&gettext("Server")));

    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(gettext("Refresh"))
        .build();
    let menu = gio::Menu::new();
    menu.append(Some(&gettext("Language…")), Some("win.language"));
    menu.append(Some(&gettext("About ZFS Toolbox")), Some("app.about"));
    menu.append(Some(&gettext("Quit")), Some("app.quit"));
    // Quitting keeps the desktop notifications; this one pauses them.
    if zfs_toolbox_common::desktop::DesktopConfig::load().monitoring() {
        menu.append(
            Some(&gettext("Quit and stop the desktop notifications")),
            Some("app.quit-stop-notifications"),
        );
    }
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text(gettext("Main menu"))
        .build();

    // Shown while the administrator rights are kept (one password per
    // window): a click gives them back.
    let admin = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("changes-allow-symbolic")
                .label(gettext("Administrator"))
                .build(),
        )
        .tooltip_text(gettext(
            "Administrator rights are active: changes do not ask for the password again. Click to give them back (also done when the window is closed, when the screen is locked, or after 30 minutes without changes).",
        ))
        .visible(false)
        .build();
    admin.add_css_class("warning");

    let header = adw::HeaderBar::new();
    header.pack_start(&refresh);
    header.pack_start(&server_choice);
    header.pack_end(&menu_button);
    header.pack_end(&admin);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&header);
    content.append(&body);

    let (width, height) = default_size();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("ZFS Toolbox")
        .default_width(width)
        .default_height(height)
        .content(&content)
        .build();

    {
        let reload_pages = Rc::clone(&pages);
        let reload_state = Rc::clone(&state);
        let ui = Rc::new(Ui {
            window: window.downgrade(),
            toasts: toasts.clone(),
            reload: Box::new(move || reload(&reload_pages, &reload_state)),
        });
        // The installations of Prometheus and Grafana can be offered
        // before this computer's pages are loaded.
        crate::monitoring::set_ui(&ui, &state.borrow().servers);
        state.borrow_mut().ui = Some(ui);
    }
    {
        let pages = Rc::clone(&pages);
        let state = Rc::clone(&state);
        refresh.connect_clicked(move |_| reload(&pages, &state));
    }
    {
        // The language of the interface: an action of this computer,
        // whatever the server shown.
        let state = Rc::clone(&state);
        let language = gio::SimpleAction::new("language", None);
        language.connect_activate(move |_, _| {
            let state = state.borrow();
            let Some(ui) = state.ui.clone() else {
                return;
            };
            let server = state.servers[state.current].clone();
            let context = ActionContext {
                caps: Rc::new(Capabilities::read_only(&server)),
                server,
                servers: Rc::new(state.servers.clone()),
                ui,
            };
            let subject = zfs_toolbox_common::actions::language_subject();
            let caps = Rc::clone(&context.caps);
            if let Some(action) = zfs_toolbox_common::actions::actions(&subject, &caps)
                .into_iter()
                .next()
            {
                crate::actions::open(&context, action);
            }
        });
        window.add_action(&language);
    }
    {
        let toasts = toasts.clone();
        admin.connect_clicked(move |button| {
            zfs_core::session::end();
            button.set_visible(false);
            toasts.add_toast(crate::widgets::toast(&gettext(
                "Administrator rights given back: the next change will ask for the password.",
            )));
        });
        let admin = admin.downgrade();
        glib::timeout_add_seconds_local(1, move || match admin.upgrade() {
            Some(admin) => {
                admin.set_visible(zfs_core::session::is_active());
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        // One password per window: closing it (or hiding it in the
        // notification area) gives the rights back.
        window.connect_hide(|_| zfs_core::session::end());
    }
    {
        // Without a followed server, closing quits: offer to stay in the
        // notification area instead.
        let state = Rc::clone(&state);
        window.connect_close_request(move |window| {
            let server = {
                let state = state.borrow();
                state.servers[state.current].name.clone()
            };
            if crate::tray::offer_on_close(window, &server) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    {
        let pages = Rc::clone(&pages);
        let state = Rc::clone(&state);
        server_choice.connect_selected_notify(move |choice| {
            let selected = choice.selected() as usize;
            let changed = {
                let mut state = state.borrow_mut();
                let valid = selected < state.servers.len() && selected != state.current;
                if valid {
                    state.current = selected;
                }
                valid
            };
            if changed {
                reload(&pages, &state);
            }
        });
    }
    reload(&pages, &state);
    window
}
