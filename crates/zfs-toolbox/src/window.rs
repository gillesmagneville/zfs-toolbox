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

use crate::overview::Overview;
use crate::pages::{Context, Page};
use crate::widgets::status_page;

/// Pages of the window, refreshed together.
struct Pages {
    overview: Overview,
    pools: Page,
    datasets: Page,
    snapshots: Page,
    health: Page,
    servers: Page,
}

struct State {
    servers: Vec<Server>,
    problems: Vec<String>,
    current: usize,
    /// Increased at each refresh, so that a slow answer from a previous
    /// server is ignored.
    generation: u64,
}

fn reload(pages: &Rc<Pages>, state: &Rc<RefCell<State>>) {
    let (server, generation) = {
        let mut state = state.borrow_mut();
        state.generation += 1;
        (state.servers[state.current].clone(), state.generation)
    };
    pages.overview.loading();
    for page in [
        &pages.pools,
        &pages.datasets,
        &pages.snapshots,
        &pages.health,
        &pages.servers,
    ] {
        page.loading();
    }
    let pages = Rc::clone(pages);
    let state = Rc::clone(state);
    glib::spawn_future_local(async move {
        let target = server.clone();
        let result = gio::spawn_blocking(move || {
            let runner = target.runner();
            zfs_core::inventory::load(runner.as_ref())
        })
        .await;
        let (inventory, missing_zfs) = match result {
            Ok(Ok(inventory)) => (Ok(inventory), false),
            Ok(Err(e @ Error::ToolNotFound(_))) => (Err(e.to_string()), true),
            Ok(Err(e)) => (Err(e.to_string()), false),
            Err(_) => (Err(gettext("The status check crashed.")), false),
        };
        let state = state.borrow();
        if state.generation != generation {
            return;
        }
        let context = Context {
            server,
            servers: state.servers.clone(),
            config_problems: state.problems.clone(),
            inventory,
        };
        pages.overview.show(&context, missing_zfs);
        for page in [
            &pages.pools,
            &pages.datasets,
            &pages.snapshots,
            &pages.health,
            &pages.servers,
        ] {
            page.show(&context);
        }
    });
}

pub fn build(app: &adw::Application) -> adw::ApplicationWindow {
    let (servers, problems) = server::load_servers(&server::config_files());
    let state = Rc::new(RefCell::new(State {
        servers,
        problems,
        current: 0,
        generation: 0,
    }));

    let toasts = adw::ToastOverlay::new();
    let stack = gtk::Stack::builder()
        .hexpand(true)
        .vexpand(true)
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();

    let pages = Rc::new(Pages {
        overview: Overview::new(&toasts),
        pools: Page::pools(),
        datasets: Page::datasets(),
        snapshots: Page::snapshots(),
        health: Page::health(),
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
    let replication = status_page(
        "emblem-synchronizing-symbolic",
        &gettext("Replication"),
        &format!(
            "{}\n\n{}",
            gettext("Copy datasets to another pool or another server."),
            gettext("This section will be available in a future version.")
        ),
    );
    stack.add_titled(&replication, Some("replication"), &gettext("Replication"));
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
    menu.append(Some(&gettext("About ZFS Toolbox")), Some("app.about"));
    menu.append(Some(&gettext("Quit")), Some("app.quit"));
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text(gettext("Main menu"))
        .build();

    let header = adw::HeaderBar::new();
    header.pack_start(&refresh);
    header.pack_start(&server_choice);
    header.pack_end(&menu_button);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&header);
    content.append(&body);

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("ZFS Toolbox")
        .default_width(1100)
        .default_height(720)
        .content(&content)
        .build();

    {
        let pages = Rc::clone(&pages);
        let state = Rc::clone(&state);
        refresh.connect_clicked(move |_| reload(&pages, &state));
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
