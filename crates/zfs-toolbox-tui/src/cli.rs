// SPDX-License-Identifier: GPL-3.0-only
//! Commands for scripts and GitOps pipelines, without the full-screen
//! interface:
//!
//! - `export [--ansible] [-o FILE]` writes the declarative state;
//! - `plan FILE` compares a file with the server: exit code 0 when they
//!   match, 2 when they differ, 1 on error;
//! - `apply FILE [--ticket NUMBER] [--yes]` applies the plan;
//! - `metrics` prints the metrics of the server in the Prometheus format.

use std::io::{BufRead, Write};

use gettextrs::gettext;
use zfs_core::access::Capabilities;
use zfs_core::declarative::{Actual, Change};
use zfs_core::server::Server;
use zfs_toolbox_common::declarative as decl;
use zfs_toolbox_common::i18n::gettext_f;
use zfs_toolbox_common::labels;

/// Exit code of `plan` when the server differs from the file.
const DRIFT: i32 = 2;

fn fail(message: &str) -> i32 {
    eprintln!("{message}");
    1
}

fn read_file(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
            .map_err(|e| e.to_string())?;
        return Ok(text);
    }
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

fn print_plan(plan: &zfs_core::declarative::Plan) {
    for change in &plan.changes {
        let mark = match change {
            Change::Manual { .. } => "!",
            Change::Inherit { .. } => "~",
            Change::CreateDataset { .. } => "+",
            _ => "*",
        };
        println!("{mark} {}", decl::change_line(change));
    }
    for name in &plan.unmanaged {
        println!(
            "  {}",
            gettext_f("{} (not in the file, left alone)", &[name])
        );
    }
    println!("{}", decl::summary(plan));
}

/// Runs a command; returns the exit code.
pub fn run(server: &Server, args: &[String]) -> i32 {
    let mut rest = args.iter();
    let command = rest.next().map(String::as_str).unwrap_or_default();
    let mut ansible = false;
    let mut output: Option<String> = None;
    let mut ticket: Option<String> = None;
    let mut yes = false;
    let mut file: Option<String> = None;
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--ansible" => ansible = true,
            "-o" | "--output" => output = rest.next().cloned(),
            "--ticket" => ticket = rest.next().cloned(),
            "-y" | "--yes" => yes = true,
            other if file.is_none() && !other.starts_with("--") => file = Some(other.to_owned()),
            other => return fail(&gettext_f("Unknown option: {}", &[other])),
        }
    }

    match command {
        "metrics" => {
            let runner = server.runner();
            match zfs_core::inventory::load(runner.as_ref()) {
                Ok(inventory) => {
                    print!(
                        "{}",
                        zfs_core::metrics::render(
                            &inventory,
                            zfs_core::metrics::utc_offset(runner.as_ref())
                        )
                    );
                    0
                }
                Err(e) => fail(&labels::core_error(&e)),
            }
        }
        "export" => {
            let actual = match Actual::load(server.runner().as_ref()) {
                Ok(actual) => actual,
                Err(e) => return fail(&labels::core_error(&e)),
            };
            let text = if ansible {
                decl::export_ansible(server, &actual)
            } else {
                decl::export_yaml(server, &actual)
            };
            match output {
                None => {
                    print!("{text}");
                    0
                }
                Some(path) => match std::fs::write(&path, text) {
                    Ok(()) => 0,
                    Err(e) => fail(&format!("{path}: {e}")),
                },
            }
        }
        "plan" | "apply" => {
            let Some(path) = file else {
                return fail(&gettext(
                    "Give the file to compare (or - for standard input).",
                ));
            };
            let text = match read_file(&path) {
                Ok(text) => text,
                Err(e) => return fail(&e),
            };
            let plan = match decl::compare(server, &text) {
                Ok(plan) => plan,
                Err(e) => return fail(&e),
            };
            print_plan(&plan);
            if command == "plan" {
                return if plan.has_drift() { DRIFT } else { 0 };
            }
            if plan.requests().is_empty() {
                return 0;
            }
            let runner = server.runner();
            // The targets and their parents: delegation to create a
            // dataset is read on its parent.
            let mut names: Vec<String> = plan
                .requests()
                .iter()
                .flat_map(|r| r.targets())
                .flat_map(|t| {
                    let parts: Vec<&str> = t.split('/').collect();
                    (1..=parts.len())
                        .map(|n| parts[..n].join("/"))
                        .collect::<Vec<_>>()
                })
                .collect();
            names.sort();
            names.dedup();
            let caps = Capabilities::probe(server, runner.as_ref(), &names);
            if let Some(reason) = decl::plan_unavailable(&plan, &caps) {
                return fail(&reason);
            }
            if ticket.is_none() && caps.ticket_required(decl::plan_class(&plan)) {
                return fail(&gettext(
                    "This plan requires a ticket number: add --ticket NUMBER.",
                ));
            }
            if !yes {
                print!(
                    "{} ",
                    gettext("Apply these changes? Type “yes” to confirm:")
                );
                let _ = std::io::stdout().flush();
                let mut answer = String::new();
                let _ = std::io::stdin().lock().read_line(&mut answer);
                if answer.trim() != gettext("yes") && answer.trim() != "yes" {
                    return fail(&gettext("Nothing was changed."));
                }
            }
            match decl::apply(server, &caps, &plan, ticket, |_, change| {
                println!("→ {}", decl::change_line(change));
            }) {
                Ok(done) => {
                    println!(
                        "{}",
                        gettext_f("{} change(s) applied.", &[&done.to_string()])
                    );
                    if plan.manual_steps() > 0 {
                        println!(
                            "{}",
                            gettext("Some differences remain to be fixed by hand (marked with !).")
                        );
                    }
                    0
                }
                Err(failure) => fail(&gettext_f(
                    "Stopped at “{}”: {}",
                    &[
                        &decl::change_line(&failure.0),
                        &labels::action_error(&failure.1),
                    ],
                )),
            }
        }
        _ => fail(&gettext_f("Unknown command: {}", &[command])),
    }
}
