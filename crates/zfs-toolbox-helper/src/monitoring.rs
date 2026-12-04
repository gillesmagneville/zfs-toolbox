// SPDX-License-Identifier: GPL-3.0-only
//! Installs Prometheus and Grafana from the packages of the system and
//! sets them up for the exporter (see `zfs_core::monitoring`).
//!
//! Every command runs without a shell, from a fixed path, with a cleared
//! environment; their output is collected (the standard output of the
//! helper carries its response) and its end is given when they fail.

use std::path::Path;

use zfs_core::helper::Response;
use zfs_core::metrics::DEFAULT_LISTEN;
use zfs_core::monitoring::{
    configure_prometheus, is_armored_key, Facts, Family, Plan, Report, Repository, DATASOURCE_YAML,
    GRAFANA_DASHBOARD_DIR, GRAFANA_DASHBOARD_FILE, GRAFANA_DATASOURCE, GRAFANA_DROP_IN,
    GRAFANA_DROP_IN_TEXT, GRAFANA_KEY_FILE, GRAFANA_KEY_URL, GRAFANA_PROVIDER, GRAFANA_SERVICE,
    GRAFANA_SOURCE, GRAFANA_SOURCE_FILE, PROMETHEUS_CONFIG, PROMETHEUS_RULES, PROMETHEUS_SERVICE,
    PROVIDER_YAML,
};

use super::{configure_exporter, failed, systemctl, write_atomically};

/// The dashboard and the rules, as shipped with this version.
const DASHBOARD: &str = include_str!("../../../data/grafana/zfs-toolbox-dashboard.json");
const RULES: &str = include_str!("../../../data/examples/prometheus-alerts.yml");

const PATH: &str = "/usr/local/sbin:/usr/sbin:/sbin:/usr/local/bin:/usr/bin:/bin";

fn program(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
            .iter()
            .map(|dir| format!("{dir}/{name}"))
            .find(|p| Path::new(p).is_file())
    })
}

/// The last lines of a command's output, for an error message.
fn tail(output: &std::process::Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(12)..].join("\n")
}

/// Runs a program with these arguments and returns its standard output.
fn run(program: &str, args: &[&str]) -> Result<String, Response> {
    let output = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", PATH)
        .env("LC_ALL", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| failed(format!("{program}: {e}")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(failed(format!(
            "{program} {} failed:\n{}",
            args.join(" "),
            tail(&output)
        )))
    }
}

/// Writes a file unless it exists. Returns whether it was written.
fn write_new(path: &str, content: &str) -> Result<bool, Response> {
    if Path::new(path).exists() {
        return Ok(false);
    }
    write_atomically(path, content.as_bytes(), 0o644)?;
    Ok(true)
}

/// Adds Grafana Labs' repository: its key, downloaded over HTTPS as its
/// documentation says, and the source that uses only this key.
fn add_grafana_labs(report: &mut Report) -> Result<(), Response> {
    let key = if let Some(curl) = program(&["curl"]) {
        run(
            &curl,
            &[
                "-fsSL",
                "--proto",
                "=https",
                "--max-time",
                "60",
                GRAFANA_KEY_URL,
            ],
        )?
    } else if let Some(wget) = program(&["wget"]) {
        run(
            &wget,
            &[
                "-q",
                "-O",
                "-",
                "--https-only",
                "--timeout=60",
                GRAFANA_KEY_URL,
            ],
        )?
    } else {
        return Err(failed(
            "neither curl nor wget is installed: the key of Grafana Labs cannot be downloaded",
        ));
    };
    if !is_armored_key(&key) {
        return Err(failed(format!(
            "{GRAFANA_KEY_URL} did not give an OpenPGP public key"
        )));
    }
    write_atomically(GRAFANA_KEY_FILE, key.as_bytes(), 0o644)?;
    write_atomically(GRAFANA_SOURCE_FILE, GRAFANA_SOURCE.as_bytes(), 0o644)?;
    report.files.push(GRAFANA_KEY_FILE.to_owned());
    report.files.push(GRAFANA_SOURCE_FILE.to_owned());
    Ok(())
}

fn install_packages(plan: &Plan, report: &mut Report) -> Result<(), Response> {
    match plan.family {
        Family::Debian => {
            let apt = program(&["apt-get"]).ok_or_else(|| failed("apt-get was not found"))?;
            if plan.repositories.contains(&Repository::GrafanaLabs) {
                add_grafana_labs(report)?;
            }
            if plan.packages.is_empty() {
                return Ok(());
            }
            run(&apt, &["update"])?;
            let mut args = vec![
                "install",
                "-y",
                "--no-install-recommends",
                "-o",
                "Dpkg::Options::=--force-confdef",
                "-o",
                "Dpkg::Options::=--force-confold",
            ];
            args.extend(plan.packages.iter().copied());
            run(&apt, &args)?;
        }
        Family::RedHat => {
            let dnf = program(&["dnf"]).ok_or_else(|| failed("dnf was not found"))?;
            if plan.repositories.contains(&Repository::Epel) {
                run(&dnf, &["install", "-y", "epel-release"]).map_err(|e| {
                    failed(format!(
                        "{}\nOn RHEL itself, EPEL needs the CodeReady Builder repository and the epel-release package of https://docs.fedoraproject.org/en-US/epel/",
                        zfs_core_detail(&e)
                    ))
                })?;
            }
            if plan.packages.is_empty() {
                return Ok(());
            }
            let mut args = vec!["install", "-y"];
            args.extend(plan.packages.iter().copied());
            run(&dnf, &args)?;
        }
    }
    report.repositories = plan.repositories.clone();
    report.packages = plan.packages.iter().map(|p| (*p).to_owned()).collect();
    Ok(())
}

fn zfs_core_detail(response: &Response) -> String {
    match response {
        Response::Error { detail, .. } => detail.clone(),
        Response::Ok { output } => output.clone(),
    }
}

/// Adds the job and the rules; the file is saved first, and put back when
/// `promtool` rejects the result.
fn set_up_prometheus(report: &mut Report) -> Result<(), Response> {
    if write_new(PROMETHEUS_RULES, RULES)? {
        report.files.push(PROMETHEUS_RULES.to_owned());
    }
    let current = std::fs::read_to_string(PROMETHEUS_CONFIG).unwrap_or_default();
    let Some(text) = configure_prometheus(&current).map_err(failed)? else {
        return Ok(());
    };
    let backup = if current.is_empty() {
        None
    } else {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let backup = format!("{PROMETHEUS_CONFIG}.{secs}.zfs-toolbox");
        std::fs::copy(PROMETHEUS_CONFIG, &backup).map_err(|e| failed(format!("{backup}: {e}")))?;
        Some(backup)
    };
    write_atomically(PROMETHEUS_CONFIG, text.as_bytes(), 0o644)?;
    if let Some(promtool) = program(&["promtool"]) {
        if let Err(error) = run(&promtool, &["check", "config", PROMETHEUS_CONFIG]) {
            if let Some(backup) = &backup {
                let _ = std::fs::copy(backup, PROMETHEUS_CONFIG);
            }
            return Err(failed(format!(
                "the configuration of Prometheus was put back as it was, because promtool rejected the change:\n{}",
                zfs_core_detail(&error)
            )));
        }
    }
    report.files.push(PROMETHEUS_CONFIG.to_owned());
    report.backup = backup;
    Ok(())
}

fn set_up_grafana(plan: &Plan, report: &mut Report) -> Result<(), Response> {
    for (path, content) in [
        (GRAFANA_DATASOURCE, DATASOURCE_YAML),
        (GRAFANA_PROVIDER, PROVIDER_YAML),
    ] {
        if write_new(path, content)? {
            report.files.push(path.to_owned());
        }
    }
    std::fs::create_dir_all(GRAFANA_DASHBOARD_DIR)
        .map_err(|e| failed(format!("{GRAFANA_DASHBOARD_DIR}: {e}")))?;
    write_atomically(GRAFANA_DASHBOARD_FILE, DASHBOARD.as_bytes(), 0o644)?;
    report.files.push(GRAFANA_DASHBOARD_FILE.to_owned());
    if plan.grafana_local_only && write_new(GRAFANA_DROP_IN, GRAFANA_DROP_IN_TEXT)? {
        report.files.push(GRAFANA_DROP_IN.to_owned());
        report.grafana_local_only = true;
    }
    Ok(())
}

/// Installs and sets up Prometheus and Grafana; returns the [`Report`] as
/// JSON.
pub fn install(add_repository: bool) -> Result<String, Response> {
    let facts = Facts::gather();
    let plan = Plan::new(&facts, add_repository).ok_or_else(|| {
        failed(format!(
            "{}: only Debian, Ubuntu, RHEL and their derivatives are handled (apt-get or dnf)",
            if facts.system.is_empty() {
                "this system"
            } else {
                &facts.system
            }
        ))
    })?;
    let mut report = Report {
        left_out: plan.left_out.iter().map(|p| (*p).to_owned()).collect(),
        ..Report::default()
    };
    install_packages(&plan, &mut report)?;
    let after = Facts::gather();
    let mut services = Vec::new();
    if after.prometheus_installed {
        set_up_prometheus(&mut report)?;
        services.push(PROMETHEUS_SERVICE);
    }
    if after.grafana_installed {
        set_up_grafana(&plan, &mut report)?;
        services.push(GRAFANA_SERVICE);
    }
    if plan.start_exporter {
        configure_exporter(Some(DEFAULT_LISTEN))?;
        report.exporter_started = true;
    }
    if !services.is_empty() {
        systemctl(&["daemon-reload"])?;
        let mut enable = vec!["enable"];
        enable.extend(services.iter().copied());
        systemctl(&enable)?;
        let mut restart = vec!["restart"];
        restart.extend(services.iter().copied());
        systemctl(&restart)?;
        report.services = services.iter().map(|s| (*s).to_owned()).collect();
    }
    serde_json::to_string(&report).map_err(|e| failed(e.to_string()))
}
