// SPDX-License-Identifier: GPL-3.0-only
//! Installs Prometheus and Grafana from the packages of the system and
//! sets them up for the exporter (see `zfs_core::monitoring`).
//!
//! Every command runs without a shell, from a fixed path, with a cleared
//! environment; their output is collected (the standard output of the
//! helper carries its response) and its end is given when they fail.

use std::path::Path;

use zfs_core::helper::Response;
use zfs_core::metrics::EXPORTER_SERVICE;
use zfs_core::monitoring::{
    apt_update_failures, armored_key_fingerprint, configure_prometheus, find_source_file,
    scrape_target, Facts, Family, Plan, Report, Repository, DATASOURCE_YAML, GRAFANA_DASHBOARD_DIR,
    GRAFANA_DASHBOARD_FILE, GRAFANA_DATASOURCE, GRAFANA_DROP_IN, GRAFANA_DROP_IN_TEXT,
    GRAFANA_KEY_FILE, GRAFANA_KEY_FINGERPRINT, GRAFANA_KEY_URL, GRAFANA_PROVIDER, GRAFANA_SERVICE,
    GRAFANA_SOURCE, GRAFANA_SOURCE_FILE, PROMETHEUS_CONFIG, PROMETHEUS_RULES, PROMETHEUS_SERVICE,
    PROVIDER_YAML,
};

use zfs_core::helper::Report as Line;
use zfs_core::monitoring::Stage;

use super::{configure_exporter, failed, report as tell, systemctl, write_atomically};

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

/// Updates the package lists. A repository that cannot be read (a
/// third-party PPA without a release for this system, a server that is
/// down) does not stop the installation: APT has updated the others, the
/// packages are looked for in them, and the repositories it could not
/// read are named in the report, with the file that declares them, which
/// is left as it is. Any other failure (APT locked, no network at all…)
/// stops it as before.
fn update_apt(apt: &str, report: &mut Report) -> Result<(), Response> {
    let (success, text) = run_logged(apt, &["update"])?;
    let mut failures = apt_update_failures(&text);
    if !success && failures.is_empty() {
        return Err(failed(format!(
            "{apt} update failed:\n{}",
            last_lines(&text)
        )));
    }
    for failure in &mut failures {
        failure.file = find_source_file(&failure.uri, &failure.suite);
    }
    report.unreachable = failures;
    Ok(())
}

/// The repositories that could not be read, for an error message.
fn unreachable_note(report: &Report) -> String {
    if report.unreachable.is_empty() {
        return String::new();
    }
    let names: Vec<String> = report
        .unreachable
        .iter()
        .map(|u| {
            format!(
                "{} {} ({})",
                u.uri,
                u.suite,
                u.file.as_deref().unwrap_or("?")
            )
        })
        .collect();
    format!("\napt-get update could not read: {}", names.join(", "))
}

/// Runs a program like [`run`], but each line it writes is also reported
/// as it comes, for the application to show; returns whether it succeeded
/// and everything it wrote.
fn run_logged(program: &str, args: &[&str]) -> Result<(bool, String), Response> {
    use std::io::BufRead;
    let mut child = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", PATH)
        .env("LC_ALL", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| failed(format!("{program}: {e}")))?;
    let text = std::sync::Mutex::new(String::new());
    let read = |stream: Box<dyn std::io::Read + Send>| {
        for line in std::io::BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            tell(&Line::Log(line.clone()));
            let mut text = text.lock().expect("output");
            text.push_str(&line);
            text.push('\n');
        }
    };
    let stdout = child
        .stdout
        .take()
        .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>);
    let stderr = child
        .stderr
        .take()
        .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>);
    std::thread::scope(|scope| {
        for stream in [stdout, stderr].into_iter().flatten() {
            scope.spawn(|| read(stream));
        }
    });
    let status = child
        .wait()
        .map_err(|e| failed(format!("{program}: {e}")))?;
    Ok((status.success(), text.into_inner().unwrap_or_default()))
}

/// Runs a program with its lines reported (see [`run_logged`]); fails
/// with the end of its output.
fn run_shown(program: &str, args: &[&str]) -> Result<String, Response> {
    let (success, text) = run_logged(program, args)?;
    if success {
        Ok(text)
    } else {
        Err(failed(format!(
            "{program} {} failed:\n{}",
            args.join(" "),
            last_lines(&text)
        )))
    }
}

/// The last lines of an output, for an error message.
fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(12)..].join("\n")
}

/// Writes a file unless it exists. Returns whether it was written.
fn write_new(path: &str, content: &str) -> Result<bool, Response> {
    if Path::new(path).exists() {
        return Ok(false);
    }
    write_atomically(path, content.as_bytes(), 0o644)?;
    Ok(true)
}

/// Whether a configured repository provides this package.
fn available(plan: &Plan, package: &str) -> Result<bool, Response> {
    match plan.family {
        Family::Debian => {
            let apt_cache =
                program(&["apt-cache"]).ok_or_else(|| failed("apt-cache was not found"))?;
            let policy = run(&apt_cache, &["policy", package])?;
            Ok(policy.lines().any(|l| {
                l.trim()
                    .strip_prefix("Candidate:")
                    .is_some_and(|c| c.trim() != "(none)")
            }))
        }
        Family::RedHat => {
            let dnf = program(&["dnf"]).ok_or_else(|| failed("dnf was not found"))?;
            Ok(run(&dnf, &["-q", "list", "--available", package]).is_ok())
        }
    }
}

/// Adds Grafana Labs' repository: its key, downloaded over HTTPS and
/// refused unless its fingerprint is the published one, and a deb822
/// source that trusts only this key.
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
    match armored_key_fingerprint(&key) {
        Some(fingerprint) if fingerprint == GRAFANA_KEY_FINGERPRINT => {}
        Some(fingerprint) => {
            return Err(failed(format!(
                "{GRAFANA_KEY_URL} gave a key with the fingerprint {fingerprint}, not the expected {GRAFANA_KEY_FINGERPRINT}: nothing was added. Check https://apt.grafana.com before adding the repository by hand."
            )))
        }
        None => {
            return Err(failed(format!(
                "{GRAFANA_KEY_URL} did not give one OpenPGP public key: nothing was added"
            )))
        }
    }
    let keyrings = Path::new(GRAFANA_KEY_FILE)
        .parent()
        .unwrap_or(Path::new("/etc/apt/keyrings"));
    std::fs::create_dir_all(keyrings)
        .map_err(|e| failed(format!("{}: {e}", keyrings.display())))?;
    write_atomically(GRAFANA_KEY_FILE, key.as_bytes(), 0o644)?;
    write_atomically(GRAFANA_SOURCE_FILE, GRAFANA_SOURCE.as_bytes(), 0o644)?;
    report.files.push(GRAFANA_KEY_FILE.to_owned());
    report.files.push(GRAFANA_SOURCE_FILE.to_owned());
    Ok(())
}

/// Adds EPEL, from the package `epel-release` of the distribution's own
/// repositories (Rocky, Alma, CentOS Stream: extras).
fn add_epel() -> Result<(), Response> {
    let dnf = program(&["dnf"]).ok_or_else(|| failed("dnf was not found"))?;
    run_shown(&dnf, &["install", "-y", "epel-release"]).map(|_| ()).map_err(|e| {
        let detail = match e {
            Response::Error { detail, .. } => detail,
            Response::Ok { output } => output,
        };
        failed(format!(
            "{detail}\nOn RHEL itself, EPEL needs the CodeReady Builder repository and the epel-release package of https://docs.fedoraproject.org/en-US/epel/"
        ))
    })
}

/// Adds the repositories that the user confirmed, then installs the
/// packages that the repositories provide.
fn install_packages(plan: &Plan, report: &mut Report) -> Result<(), Response> {
    if plan.packages.is_empty() {
        return Ok(());
    }
    if !plan.repositories.is_empty() {
        tell(&Line::Stage(Stage::Repositories));
    }
    for repository in &plan.repositories {
        match repository {
            Repository::GrafanaLabs => add_grafana_labs(report)?,
            Repository::Epel => add_epel()?,
        }
        report.repositories.push(*repository);
    }
    let tool = match plan.family {
        Family::Debian => {
            let apt = program(&["apt-get"]).ok_or_else(|| failed("apt-get was not found"))?;
            tell(&Line::Stage(Stage::Update));
            update_apt(&apt, report)?;
            apt
        }
        Family::RedHat => program(&["dnf"]).ok_or_else(|| failed("dnf was not found"))?,
    };
    tell(&Line::Stage(Stage::Packages));
    let mut packages = Vec::new();
    for package in &plan.packages {
        if available(plan, package)? {
            packages.push(*package);
        } else {
            report.left_out.push((*package).to_owned());
        }
    }
    if packages.is_empty() {
        return Ok(());
    }
    let mut args = match plan.family {
        Family::Debian => vec![
            "install",
            "-y",
            "--no-install-recommends",
            "-o",
            "Dpkg::Options::=--force-confdef",
            "-o",
            "Dpkg::Options::=--force-confold",
        ],
        Family::RedHat => vec!["install", "-y"],
    };
    args.extend(packages.iter().copied());
    run_shown(&tool, &args).map_err(|e| {
        let note = unreachable_note(report);
        if note.is_empty() {
            e
        } else {
            failed(format!("{}{note}", zfs_core_detail(&e)))
        }
    })?;
    report.packages = packages.iter().map(|p| (*p).to_owned()).collect();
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
fn set_up_prometheus(plan: &Plan, report: &mut Report) -> Result<(), Response> {
    if write_new(PROMETHEUS_RULES, RULES)? {
        report.files.push(PROMETHEUS_RULES.to_owned());
    }
    let current = std::fs::read_to_string(PROMETHEUS_CONFIG).unwrap_or_default();
    let Some(text) =
        configure_prometheus(&current, &scrape_target(&plan.exporter_listen)).map_err(failed)?
    else {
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
    let installed_now = report.packages.iter().any(|p| p == "grafana");
    if plan.grafana_local_only && installed_now && write_new(GRAFANA_DROP_IN, GRAFANA_DROP_IN_TEXT)?
    {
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
    let mut report = Report::default();
    install_packages(&plan, &mut report)?;
    let after = Facts::gather();
    let mut services = Vec::new();
    if after.prometheus_installed {
        tell(&Line::Stage(Stage::Prometheus));
        set_up_prometheus(&plan, &mut report)?;
        services.push(PROMETHEUS_SERVICE);
    }
    if after.grafana_installed {
        tell(&Line::Stage(Stage::Grafana));
        set_up_grafana(&plan, &mut report)?;
        services.push(GRAFANA_SERVICE);
    }
    // Without the exporter, Prometheus has nothing to read and the
    // dashboard shows "No data": it is started when it is not enabled (a
    // configuration left from an exporter stopped since is kept, with its
    // address), and restarted when it is enabled but not running.
    if plan.start_exporter {
        tell(&Line::Stage(Stage::Exporter));
        configure_exporter(Some(&plan.exporter_listen))?;
        report.exporter_started = true;
    } else if systemctl(&["is-active", "--quiet", EXPORTER_SERVICE]).is_err() {
        tell(&Line::Stage(Stage::Exporter));
        systemctl(&["restart", EXPORTER_SERVICE])?;
        report.exporter_started = true;
    }
    report.exporter_listen = Some(plan.exporter_listen.clone());
    if !services.is_empty() {
        tell(&Line::Stage(Stage::Services));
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

/// Installs Podman and Podman Compose, for Prometheus and Grafana in
/// containers run by the user; returns the [`Report`] as JSON (only its
/// repositories, packages and left-out packages are set).
pub fn install_container_tool(add_repository: bool) -> Result<String, Response> {
    let facts = Facts::gather();
    let plan = Plan::containers(&facts, add_repository).ok_or_else(|| {
        failed(format!(
            "{}: only Debian, Ubuntu, RHEL and their derivatives are handled (apt-get or dnf)",
            if facts.system.is_empty() {
                "this system"
            } else {
                &facts.system
            }
        ))
    })?;
    let mut report = Report::default();
    install_packages(&plan, &mut report)?;
    serde_json::to_string(&report).map_err(|e| failed(e.to_string()))
}
