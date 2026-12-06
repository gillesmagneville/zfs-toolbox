// SPDX-License-Identifier: GPL-3.0-only
//! Whether Prometheus and Grafana can show the metrics, and how to
//! install them.
//!
//! The history of the metrics needs Prometheus (which collects the
//! exporter) and Grafana (which shows the ZFS Toolbox dashboard). Both
//! are looked for at the addresses of the Grafana settings
//! ([`crate::grafana`]), from this computer: an address answers, or the
//! program is installed here but stopped, or nothing is found.
//!
//! Installing them is offered two ways, never without the user's
//! confirmation:
//! - from the packages of the system, by the helper as administrator
//!   (`zfs_core::monitoring`): what it does is said here, in the user's
//!   language, from the same plan as the helper's;
//! - as the example stack (`data/examples/monitoring`): two containers
//!   run by Docker Compose or Podman Compose, as the user, in
//!   `~/zfs-monitoring`.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use gettextrs::gettext;

use zfs_core::monitoring::{
    Facts, Family, Plan, Report, Repository, Stage, Unreachable, GRAFANA_DASHBOARD_FILE,
    GRAFANA_DATASOURCE, GRAFANA_DROP_IN, GRAFANA_KEY_FILE, GRAFANA_KEY_FINGERPRINT,
    GRAFANA_KEY_URL, GRAFANA_PROVIDER, GRAFANA_SOURCE, GRAFANA_SOURCE_FILE, PROMETHEUS_CONFIG,
    PROMETHEUS_RULES, SCRAPE_JOB,
};

use zfs_core::ops::Request;

use crate::grafana::GrafanaConfig;
use crate::i18n::gettext_f;

/// Where the example stack is installed, under the home folder.
pub const STACK_DIR: &str = "zfs-monitoring";

/// The files of the example stack, embedded so that the AppImage has
/// them too: (path in the stack, content).
const STACK_FILES: &[(&str, &str)] = &[
    (
        "docker-compose.yml",
        include_str!("../../../data/examples/monitoring/docker-compose.yml"),
    ),
    (
        "prometheus.yml",
        include_str!("../../../data/examples/monitoring/prometheus.yml"),
    ),
    (
        "prometheus-alerts.yml",
        include_str!("../../../data/examples/prometheus-alerts.yml"),
    ),
    (
        "grafana/datasources/prometheus.yml",
        include_str!("../../../data/examples/monitoring/grafana/datasources/prometheus.yml"),
    ),
    (
        "grafana/dashboards/zfs-toolbox.yml",
        include_str!("../../../data/examples/monitoring/grafana/dashboards/zfs-toolbox.yml"),
    ),
    (
        "grafana/dashboards/zfs-toolbox-dashboard.json",
        crate::actions::GRAFANA_DASHBOARD,
    ),
];

/// What was found for one program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Its address answers.
    Answers,
    /// Installed on this computer, but its address does not answer.
    Stopped,
    /// Its address is on this computer, and nothing was found.
    Missing,
    /// Its address is on another computer and does not answer.
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub name: &'static str,
    pub url: String,
    pub state: State,
}

impl Service {
    /// One translated line.
    pub fn line(&self) -> String {
        match self.state {
            State::Answers => gettext_f("{}: answers at {}.", &[self.name, &self.url]),
            State::Stopped => gettext_f(
                "{}: installed on this computer, but does not answer at {}: start it.",
                &[self.name, &self.url],
            ),
            State::Missing => gettext_f(
                "{}: not found on this computer (nothing answers at {}).",
                &[self.name, &self.url],
            ),
            State::Unreachable => gettext_f(
                "{}: does not answer at {} (check the address, or that it runs).",
                &[self.name, &self.url],
            ),
        }
    }
}

/// Prometheus and Grafana, as seen from this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub prometheus: Service,
    pub grafana: Service,
}

impl Check {
    /// Both answer: the metrics can be viewed.
    pub fn ok(&self) -> bool {
        self.prometheus.state == State::Answers && self.grafana.state == State::Answers
    }

    /// Whether installing the example stack would help: something is
    /// missing on this computer.
    pub fn install_helps(&self) -> bool {
        [&self.prometheus, &self.grafana]
            .iter()
            .any(|s| s.state == State::Missing)
    }

    /// The whole report, translated.
    pub fn report(&self) -> String {
        let head = if self.ok() {
            gettext("Prometheus and Grafana answer: the history of the metrics can be viewed.")
        } else {
            gettext(
                "The metrics cannot be viewed in Grafana until Prometheus and Grafana both answer.",
            )
        };
        format!(
            "{head}\n\n• {}\n• {}",
            self.prometheus.line(),
            self.grafana.line()
        )
    }
}

/// Looks for Prometheus and Grafana; takes up to a few seconds.
pub fn check(config: &GrafanaConfig) -> Check {
    let grafana_url = config.grafana_address();
    let prometheus_url = config.prometheus_address();
    // The address of a dashboard: Grafana is what comes before it.
    let grafana_base = grafana_url
        .split("/d/")
        .next()
        .unwrap_or(&grafana_url)
        .to_owned();
    let prometheus = Service {
        name: "Prometheus",
        state: state(
            &prometheus_url,
            "/-/ready",
            &[
                "/usr/bin/prometheus",
                "/usr/sbin/prometheus",
                "/usr/local/bin/prometheus",
            ],
        ),
        url: prometheus_url,
    };
    let grafana = Service {
        name: "Grafana",
        state: state(
            &grafana_base,
            "/api/health",
            &[
                "/usr/sbin/grafana-server",
                "/usr/sbin/grafana",
                "/usr/share/grafana/bin/grafana",
                "/usr/bin/grafana",
                "/usr/local/bin/grafana",
            ],
        ),
        url: grafana_base,
    };
    Check {
        prometheus,
        grafana,
    }
}

fn state(url: &str, health: &str, programs: &[&str]) -> State {
    let Some(target) = Target::parse(url) else {
        return State::Unreachable;
    };
    if target.answers(health) {
        return State::Answers;
    }
    if !target.is_local() {
        return State::Unreachable;
    }
    let stack = home().is_some_and(|h| h.join(STACK_DIR).join("docker-compose.yml").is_file());
    if stack || programs.iter().any(|p| Path::new(p).is_file()) {
        State::Stopped
    } else {
        State::Missing
    }
}

/// The parts of an `http(s)://host[:port]/path` address that matter.
#[derive(Debug, PartialEq, Eq)]
struct Target {
    tls: bool,
    host: String,
    port: u16,
    path: String,
}

impl Target {
    fn parse(url: &str) -> Option<Self> {
        let url = url.trim();
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else {
            (false, url.strip_prefix("http://")?)
        };
        let (authority, path) = match rest.find(['/', '?', '#']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let path = path.split(['?', '#']).next().unwrap_or("");
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (host, after) = v6.split_once(']')?;
            (host, after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            }
        };
        if host.is_empty() {
            return None;
        }
        let port = match port {
            Some(p) => p.parse().ok()?,
            None if tls => 443,
            None => 80,
        };
        Some(Target {
            tls,
            host: host.to_owned(),
            port,
            path: path.trim_end_matches('/').to_owned(),
        })
    }

    fn is_local(&self) -> bool {
        matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "::1")
            || self.host.starts_with("127.")
    }

    /// Whether an HTTP server answers (any status: a login page counts).
    /// Over HTTPS, a connection is enough.
    fn answers(&self, health: &str) -> bool {
        let timeout = Duration::from_millis(1500);
        let Ok(addresses) = (self.host.as_str(), self.port).to_socket_addrs() else {
            return false;
        };
        for address in addresses {
            let Ok(mut stream) = TcpStream::connect_timeout(&address, timeout) else {
                continue;
            };
            if self.tls {
                return true;
            }
            let _ = stream.set_read_timeout(Some(timeout));
            let _ = stream.set_write_timeout(Some(timeout));
            let host = if self.host.contains(':') {
                format!("[{}]", self.host)
            } else {
                self.host.clone()
            };
            let request = format!(
                "GET {}{health} HTTP/1.0\r\nHost: {host}:{}\r\nUser-Agent: zfs-toolbox\r\n\r\n",
                self.path, self.port
            );
            if stream.write_all(request.as_bytes()).is_err() {
                continue;
            }
            let mut start = [0u8; 5];
            if stream.read_exact(&mut start).is_ok() && &start == b"HTTP/" {
                return true;
            }
        }
        false
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// The folder of the example stack.
pub fn stack_dir() -> Option<PathBuf> {
    home().map(|h| h.join(STACK_DIR))
}

/// The command that runs a Compose file here, if any: `docker compose`,
/// `podman compose`, `podman-compose` or `docker-compose`.
pub fn compose_tool() -> Option<Vec<String>> {
    let candidates: [&[&str]; 4] = [
        &["podman", "compose"],
        &["docker", "compose"],
        &["podman-compose"],
        &["docker-compose"],
    ];
    candidates.into_iter().find_map(|words| {
        let ok = Command::new(words[0])
            .args(&words[1..])
            .arg("version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        ok.then(|| words.iter().map(|w| (*w).to_owned()).collect())
    })
}

/// The commands that install the example stack by hand, to copy: the
/// container tool first when `tool` is `None` (Podman, from the packages
/// of `family`), then the stack, as the user.
pub fn install_commands(family: Option<Family>, tool: Option<&[String]>) -> String {
    let mut lines = Vec::new();
    if tool.is_none() {
        lines.push(gettext("# 1. Podman, as administrator:"));
        match family {
            Some(Family::RedHat) => {
                lines.push("sudo dnf install epel-release   # podman-compose".to_owned());
                lines.push("sudo dnf install podman podman-compose".to_owned());
            }
            Some(Family::Debian) => lines.push(
                "sudo apt-get install --no-install-recommends podman uidmap podman-compose"
                    .to_owned(),
            ),
            None => {
                lines.push(
                    "sudo apt-get install --no-install-recommends podman uidmap podman-compose   # Debian, Ubuntu"
                        .to_owned(),
                );
                lines.push(
                    "sudo dnf install epel-release && sudo dnf install podman podman-compose   # RHEL 9"
                        .to_owned(),
                );
            }
        }
        lines.push(gettext("# 2. Prometheus and Grafana, as your own user:"));
    }
    let up = tool.map_or_else(|| "podman-compose".to_owned(), |t| t.join(" "));
    lines.push("mkdir -p ~/zfs-monitoring/grafana/dashboards".to_owned());
    lines.push(
        "cp -r /usr/share/doc/zfs-toolbox/examples/monitoring/. ~/zfs-monitoring/".to_owned(),
    );
    lines.push(
        "cp /usr/share/doc/zfs-toolbox/examples/prometheus-alerts.yml ~/zfs-monitoring/".to_owned(),
    );
    lines.push(
        "cp /usr/share/zfs-toolbox/grafana/zfs-toolbox-dashboard.json ~/zfs-monitoring/grafana/dashboards/"
            .to_owned(),
    );
    lines.push(format!("cd ~/zfs-monitoring && {up} up -d"));
    if tool.is_none_or(|t| t.first().is_some_and(|p| p.starts_with("podman"))) {
        lines.push(gettext(
            "# With Podman: start the containers again at each login",
        ));
        lines.push("systemctl --user enable podman-restart.service".to_owned());
    }
    lines.join("\n")
}

/// The commands of the installation in containers, for this computer.
pub fn container_commands() -> String {
    install_commands(Facts::gather().family, compose_tool().as_deref())
}

/// The title of the installation from the repositories.
pub fn repositories_title() -> String {
    gettext("Installation from the repositories (recommended): the packages of the system, run as services.")
}

/// The title of the installation in containers.
pub fn containers_title() -> String {
    gettext("Installation in containers: Podman runs Prometheus and Grafana as your user.")
}

/// The name of a repository, in confirmations.
fn repository_name(repository: Repository) -> String {
    match repository {
        Repository::GrafanaLabs => "Grafana Labs (apt.grafana.com)".to_owned(),
        Repository::Epel => "EPEL".to_owned(),
    }
}

/// The warning that opens the confirmation of the installation from the
/// repositories: what it changes in the system, in one sentence.
pub fn native_warning(facts: &Facts) -> String {
    match Plan::repository_needed(facts) {
        Some(repository) => gettext_f("Warning: ZFS Toolbox is going to change this system, as administrator: add the repository {} and its key, install packages, change configuration files (a copy is kept) and enable services. Your administrator password is asked.", &[&repository_name(repository)]),
        None => gettext("Warning: ZFS Toolbox is going to change this system, as administrator: install packages, change configuration files (a copy is kept) and enable services. Your administrator password is asked."),
    }
}

/// The warning that opens the confirmation of the installation in
/// containers.
pub fn container_warning(facts: &Facts) -> String {
    if facts.compose_installed {
        return gettext_f(
            "Nothing changes in the system: everything runs as your user, in ~/{}.",
            &[STACK_DIR],
        );
    }
    match Plan::container_repository_needed(facts) {
        Some(repository) => gettext_f("Warning: ZFS Toolbox is going to change this system, as administrator: add the repository {} and install Podman. Then, as your user, it downloads two images and starts two containers. Your administrator password is asked.", &[&repository_name(repository)]),
        None => gettext("Warning: ZFS Toolbox is going to change this system, as administrator: install Podman. Then, as your user, it downloads two images and starts two containers. Your administrator password is asked."),
    }
}

/// Everything the installation in containers does, for its confirmation:
/// Podman first when no Compose tool is installed, then the stack.
pub fn container_description(facts: &Facts) -> String {
    let mut lines = Vec::new();
    if !facts.compose_installed {
        if let Some(plan) = Plan::containers(facts, true) {
            let tool = match plan.family {
                Family::Debian => "apt-get",
                Family::RedHat => "dnf",
            };
            lines.push(gettext_f(
                "On {}, as administrator (through the elevation of this computer), with {}:",
                &[
                    if facts.system.is_empty() {
                        "?"
                    } else {
                        &facts.system
                    },
                    tool,
                ],
            ));
            if plan.repositories.contains(&Repository::Epel) {
                lines.push(gettext("• adds EPEL (Extra Packages for Enterprise Linux), which provides podman-compose: installs the package epel-release from the repositories of the system (on RHEL itself, EPEL also needs the CodeReady Builder repository); the updates of the system then also come from EPEL for the packages it provides;"));
            }
            if !plan.packages.is_empty() {
                lines.push(gettext_f(
                    "• installs the packages {} (without their recommended packages);",
                    &[&plan.packages.join(", ")],
                ));
            }
            lines.push(gettext("Then, as your user:"));
        }
    }
    lines.push(gettext_f(
        "• writes the example stack to ~/{} (files already there are kept);",
        &[STACK_DIR],
    ));
    lines.push(gettext("• downloads the images of Prometheus and Grafana from Docker Hub (about 500 MB) and starts two containers: Prometheus on 127.0.0.1:9090 and Grafana on 127.0.0.1:3000 (user admin, password admin, to change at the first login), with the ZFS Toolbox dashboard;"));
    lines.push(gettext("• the containers start again by themselves (with Podman: at each login of your session, through podman-restart.service of your user)."));
    lines.push(gettext(
        "The exporter must run on the servers to collect (Automation page, Metrics group).",
    ));
    lines.join("\n")
}

/// What the helper did when it installed Podman, in the user's language.
pub fn container_tool_report_lines(output: &str) -> Vec<String> {
    let Ok(report) = serde_json::from_str::<Report>(output.trim()) else {
        return output.lines().map(str::to_owned).collect();
    };
    let mut lines = Vec::new();
    if report.repositories.contains(&Repository::Epel) {
        lines.push(gettext("Repository added: EPEL."));
    }
    if !report.packages.is_empty() {
        lines.push(gettext_f("Installed: {}.", &[&report.packages.join(", ")]));
    }
    for package in &report.left_out {
        lines.push(gettext_f(
            "Not installed: {} (no configured repository provides it).",
            &[package],
        ));
    }
    lines.extend(unreachable_lines(&report));
    lines
}

/// The repositories that `apt-get update` could not read, with the
/// command that disables each one: ZFS Toolbox left them as they are.
fn unreachable_lines(report: &Report) -> Vec<String> {
    if report.unreachable.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![gettext("Repositories that apt-get update could not read (ZFS Toolbox went on with the others and left these as they are):")];
    for repository in &report.unreachable {
        let mut line = format!("• {} {}", repository.uri, repository.suite);
        if !repository.reason.is_empty() {
            line.push_str(&format!(": {}", repository.reason));
        }
        lines.push(line);
        if let Some(file) = &repository.file {
            lines.push(gettext_f("  declared in {}", &[file]));
        }
        if repository.is_grafana_labs() {
            continue;
        }
        if let Some(command) = repository.disable_command() {
            lines.push(gettext(
                "  If you no longer use it, disable it (the file is kept, renamed) with:",
            ));
            lines.push(format!("  {command}"));
        } else {
            lines.push(gettext("  If you no longer use it, put a # in front of its line, or remove it, in the file that declares it."));
        }
    }
    lines.push(gettext(
        "Until then, every apt-get update of the system reports these repositories as errors.",
    ));
    lines
}

// ----- Progress of an installation -----------------------------------------

/// Where a step of an installation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageState {
    Waiting,
    Running,
    Done,
    /// Not needed here (Prometheus already set up, no package to add…).
    Skipped,
    Failed,
}

/// The steps of an installation and where each one is, from what the
/// helper reports (see [`zfs_core::monitoring::Stage`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub stages: Vec<(Stage, StageState)>,
}

impl Progress {
    /// The steps of the installation that this request starts, when it is
    /// one, with the containers after Podman. Reads the system: not on
    /// the thread of a user interface.
    pub fn for_request(request: &Request) -> Option<Progress> {
        let stages = match request {
            Request::MonitoringInstall { add_repository } => {
                let facts = Facts::gather();
                Plan::new(&facts, *add_repository).map_or_else(Vec::new, |p| p.stages(true))
            }
            Request::ContainerToolInstall { add_repository } => {
                let facts = Facts::gather();
                let mut stages = Plan::containers(&facts, *add_repository)
                    .map_or_else(Vec::new, |p| p.stages(false));
                stages.push(Stage::Containers);
                stages
            }
            _ => return None,
        };
        Some(Progress::new(stages))
    }

    pub fn new(stages: Vec<Stage>) -> Progress {
        Progress {
            stages: stages
                .into_iter()
                .map(|s| (s, StageState::Waiting))
                .collect(),
        }
    }

    /// A step starts: the one running is done, those before it that never
    /// started were not needed.
    pub fn start(&mut self, stage: Stage) {
        if !self.stages.iter().any(|(s, _)| *s == stage) {
            // Not foreseen: shown after the last one that started.
            let at = self
                .stages
                .iter()
                .rposition(|(_, state)| *state != StageState::Waiting)
                .map_or(0, |i| i + 1);
            self.stages.insert(at, (stage, StageState::Waiting));
        }
        let position = self
            .stages
            .iter()
            .position(|(s, _)| *s == stage)
            .unwrap_or(0);
        for (i, (_, state)) in self.stages.iter_mut().enumerate() {
            match (*state, i.cmp(&position)) {
                (StageState::Running, std::cmp::Ordering::Less) => *state = StageState::Done,
                (StageState::Waiting, std::cmp::Ordering::Less) => *state = StageState::Skipped,
                (_, std::cmp::Ordering::Equal) => *state = StageState::Running,
                _ => {}
            }
        }
    }

    /// The end: with success, the running step is done and those that
    /// never started were not needed; otherwise the running step failed
    /// (the first one waiting when none was running).
    pub fn finish(&mut self, ok: bool) {
        if ok {
            for (_, state) in &mut self.stages {
                *state = match *state {
                    StageState::Running => StageState::Done,
                    StageState::Waiting => StageState::Skipped,
                    other => other,
                };
            }
            return;
        }
        let failed = self
            .stages
            .iter()
            .position(|(_, s)| *s == StageState::Running)
            .or_else(|| {
                self.stages
                    .iter()
                    .position(|(_, s)| *s == StageState::Waiting)
            });
        if let Some(i) = failed {
            self.stages[i].1 = StageState::Failed;
        }
    }

    /// The step running now.
    pub fn running(&self) -> Option<Stage> {
        self.stages
            .iter()
            .find(|(_, s)| *s == StageState::Running)
            .map(|(stage, _)| *stage)
    }
}

/// The name of a step, in the user's language.
pub fn stage_label(stage: Stage) -> String {
    match stage {
        Stage::Repositories => gettext("Add the repositories"),
        Stage::Update => gettext("Update the lists of packages"),
        Stage::Packages => gettext("Download and install the packages"),
        Stage::Prometheus => gettext("Set up Prometheus"),
        Stage::Grafana => gettext("Set up Grafana"),
        Stage::Exporter => gettext("Start the exporter of ZFS Toolbox"),
        Stage::Services => gettext("Enable and start the services"),
        Stage::Containers => gettext("Download and start the containers"),
    }
}

/// A step as a line of the terminal: its mark and its name.
pub fn stage_line(stage: Stage, state: StageState) -> String {
    let mark = match state {
        StageState::Waiting => "·",
        StageState::Running => "▶",
        StageState::Done => "✔",
        StageState::Skipped => "–",
        StageState::Failed => "✖",
    };
    let mut line = format!("{mark} {}", stage_label(stage));
    match state {
        StageState::Running => line.push('…'),
        StageState::Skipped => line.push_str(&format!(" ({})", gettext("not needed"))),
        StageState::Failed => line.push_str(&format!(" ({})", gettext("failed"))),
        _ => {}
    }
    line
}

// ----- From the packages of the system -------------------------------------

/// Why the installation from the packages is not offered here, if it is
/// not.
pub fn native_unavailable(local: bool, facts: &Facts) -> Option<String> {
    if !local {
        return Some(gettext(
            "Installs on this computer only: choose “local” in the list of servers.",
        ));
    }
    if facts.family.is_none() {
        return Some(gettext_f("{}: only Debian, Ubuntu, RHEL and their derivatives are handled (apt-get or dnf). Install Prometheus and Grafana with the packages of your system, or in containers.", &[if facts.system.is_empty() { "?" } else { &facts.system }]));
    }
    None
}

/// Where a package is when the distribution does not have it.
fn elsewhere(package: &str) -> String {
    if package == "grafana" {
        gettext("Grafana is not in the repositories of Debian and Ubuntu, only in the repository of Grafana Labs (apt.grafana.com)")
    } else {
        gettext("Prometheus is not in the repositories of RHEL, only in EPEL")
    }
}

/// The fingerprint, in groups of four as gpg shows it.
fn spaced_fingerprint() -> String {
    GRAFANA_KEY_FINGERPRINT
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What adding the repository does, for the confirmation.
fn repository_lines(repository: Repository) -> Vec<String> {
    match repository {
        Repository::GrafanaLabs => vec![
            gettext_f("• adds the repository of Grafana Labs (https://apt.grafana.com, suite stable, component main), which provides grafana: its key is downloaded from {} over HTTPS and accepted only if its fingerprint is {} (otherwise nothing is added), then written to {};", &[GRAFANA_KEY_URL, &spaced_fingerprint(), GRAFANA_KEY_FILE]),
            gettext_f("• writes the APT source {}, in the deb822 format, which trusts only this key:", &[GRAFANA_SOURCE_FILE]),
            GRAFANA_SOURCE
                .lines()
                .map(|l| format!("    {l}"))
                .collect::<Vec<_>>()
                .join("\n"),
            gettext("• from then on, the updates of the system also come from this repository for the packages it provides (grafana); remove these two files to stop it;"),
        ],
        Repository::Epel => vec![
            gettext("• adds EPEL (Extra Packages for Enterprise Linux), which provides prometheus: installs the package epel-release from the repositories of the system (on Rocky, Alma and CentOS Stream; on RHEL itself, EPEL also needs the CodeReady Builder repository);"),
            gettext("• from then on, the updates of the system also come from EPEL for the packages it provides;"),
        ],
    }
}

/// Everything the installation from the packages does, for its
/// confirmation: repositories (when `add_repository`), packages, files,
/// services.
pub fn native_description(facts: &Facts, add_repository: bool) -> String {
    let Some(plan) = Plan::new(facts, add_repository) else {
        return gettext("Installs Prometheus and Grafana from the packages of the system (Debian, Ubuntu, RHEL and derivatives).");
    };
    let tool = match plan.family {
        Family::Debian => "apt-get",
        Family::RedHat => "dnf",
    };
    let mut lines = vec![gettext_f(
        "On {}, as administrator (through the elevation of this computer), with {}:",
        &[
            if facts.system.is_empty() {
                "?"
            } else {
                &facts.system
            },
            tool,
        ],
    )];
    for repository in &plan.repositories {
        lines.extend(repository_lines(*repository));
    }
    if plan.packages.is_empty() {
        lines.push(gettext(
            "• Prometheus and Grafana are installed already: no package is added.",
        ));
    } else {
        lines.push(gettext_f(
            "• installs the packages {} (without their recommended packages);",
            &[&plan.packages.join(", ")],
        ));
    }
    for package in &plan.likely_missing {
        lines.push(gettext_f("• {}, which is probably not configured here: {} is then left out, and the commands to add that repository yourself are given;", &[&elsewhere(package), package]));
    }
    if plan.repositories.is_empty() {
        lines.push(gettext(
            "• no repository is added: only those already configured are used;",
        ));
    }
    let target = zfs_core::monitoring::scrape_target(&plan.exporter_listen);
    lines.push(gettext_f("• Prometheus: adds the job “{}” (the exporter on {}) and the rules {} to {}, after saving a copy next to it; the change is checked with promtool and undone if rejected;", &[SCRAPE_JOB, &target, PROMETHEUS_RULES, PROMETHEUS_CONFIG]));
    lines.push(gettext_f("• Grafana: writes the data source {} and the ZFS Toolbox dashboard ({} and {}); existing files are kept, except the dashboard;", &[GRAFANA_DATASOURCE, GRAFANA_PROVIDER, GRAFANA_DASHBOARD_FILE]));
    if plan.grafana_local_only {
        lines.push(gettext_f("• Grafana, installed now, listens on 127.0.0.1:3000 only ({}); its first login is admin/admin, with a new password to choose;", &[GRAFANA_DROP_IN]));
    }
    if plan.start_exporter {
        lines.push(gettext_f(
            "• starts the exporter of ZFS Toolbox on {}, now and at boot;",
            &[&plan.exporter_listen],
        ));
    } else {
        lines.push(gettext_f(
            "• restarts the exporter of ZFS Toolbox ({}) if it is not running;",
            &[&plan.exporter_listen],
        ));
    }
    lines.push(gettext("• enables prometheus and grafana-server at boot and restarts them. Prometheus listens on port 9090 as its package sets it (on every interface on Debian and Ubuntu: keep it behind your firewall)."));
    lines.push(gettext(
        "Every step is written to the audit log of the helper.",
    ));
    lines.join("\n")
}

/// What the helper did, in the user's language.
pub fn native_report_lines(output: &str) -> Vec<String> {
    let Ok(report) = serde_json::from_str::<Report>(output.trim()) else {
        return output.lines().map(str::to_owned).collect();
    };
    let mut lines = Vec::new();
    for repository in &report.repositories {
        lines.push(match repository {
            Repository::GrafanaLabs => gettext_f(
                "Repository added: Grafana Labs (key {} checked).",
                &[&spaced_fingerprint()],
            ),
            Repository::Epel => gettext("Repository added: EPEL."),
        });
    }
    if report.packages.is_empty() && report.left_out.is_empty() {
        lines.push(gettext("No package installed: they were there already."));
    } else if !report.packages.is_empty() {
        lines.push(gettext_f("Installed: {}.", &[&report.packages.join(", ")]));
    }
    let family = Facts::gather().family;
    let grafana_unreachable = report.unreachable.iter().any(Unreachable::is_grafana_labs);
    for package in &report.left_out {
        if package == "grafana" && grafana_unreachable {
            lines.push(gettext("Not installed: grafana, because the repository of Grafana Labs could not be read (see below). Run “Install Prometheus and Grafana…” again later."));
            continue;
        }
        lines.push(gettext_f("Not installed: {} (no configured repository provides it; ZFS Toolbox adds none). To install it yourself:", &[package]));
        lines.extend(package_commands(family, package).lines().map(str::to_owned));
        lines.push(gettext(
            "Then run “Install Prometheus and Grafana…” again to set it up.",
        ));
    }
    lines.extend(unreachable_lines(&report));
    for file in &report.files {
        lines.push(gettext_f("Written: {}", &[file]));
    }
    if let Some(backup) = &report.backup {
        lines.push(gettext_f(
            "Previous configuration of Prometheus: {}",
            &[backup],
        ));
    }
    if report.grafana_local_only {
        lines.push(gettext("Grafana listens on 127.0.0.1 only. First login: admin/admin, then choose a new password."));
    }
    if report.exporter_started {
        lines.push(gettext_f(
            "The exporter was started on {}.",
            &[report
                .exporter_listen
                .as_deref()
                .unwrap_or(zfs_core::metrics::DEFAULT_LISTEN)],
        ));
    } else if let Some(listen) = &report.exporter_listen {
        lines.push(gettext_f(
            "The exporter was already running on {}.",
            &[listen],
        ));
    }
    if !report.services.is_empty() {
        lines.push(gettext_f(
            "Enabled at boot and restarted: {}.",
            &[&report.services.join(", ")],
        ));
    }
    if !report.left_out.iter().any(|p| p == "grafana") {
        lines.push(gettext_f("Grafana: {} (dashboard in the folder ZFS). The first data points appear within a minute.", &[crate::grafana::EXAMPLE_URL]));
    }
    lines
}

/// Once installed: Grafana's address is set when none is, if Grafana was
/// installed.
pub fn after_native_install(output: &str) {
    let has_grafana = serde_json::from_str::<Report>(output.trim())
        .is_ok_and(|r| !r.left_out.iter().any(|p| p == "grafana"));
    let config = GrafanaConfig::load();
    if !has_grafana || config.url.is_some() {
        return;
    }
    let edit = crate::grafana::Edit {
        url: crate::grafana::EXAMPLE_URL.to_owned(),
        instance: String::new(),
        prometheus_url: config.prometheus_address(),
        check_at_start: config.checks_at_start(),
    };
    if let Err(e) = crate::grafana::set("local", &edit) {
        eprintln!("grafana.toml: {e}");
    }
}

/// The commands that install one package by hand, with its repository
/// when the distribution does not have it.
fn package_commands(family: Option<Family>, package: &str) -> String {
    let lines: Vec<String> = match (family, package) {
        (Some(Family::Debian), "grafana") => vec![
            gettext("# Grafana, from the repository of Grafana Labs:"),
            "sudo mkdir -p /etc/apt/keyrings".to_owned(),
            format!("wget -q -O - {GRAFANA_KEY_URL} | sudo tee {GRAFANA_KEY_FILE} > /dev/null"),
            format!("sudo tee {GRAFANA_SOURCE_FILE} > /dev/null <<'EOF'"),
            GRAFANA_SOURCE.trim_end().to_owned(),
            "EOF".to_owned(),
            "sudo apt-get update && sudo apt-get install --no-install-recommends grafana"
                .to_owned(),
        ],
        (Some(Family::Debian), _) => vec![
            gettext("# Prometheus, from the repositories of the system:"),
            "sudo apt-get install --no-install-recommends prometheus".to_owned(),
        ],
        (Some(Family::RedHat), "prometheus") => vec![
            gettext("# Prometheus, from EPEL:"),
            "sudo dnf install epel-release".to_owned(),
            "sudo dnf install prometheus".to_owned(),
        ],
        (Some(Family::RedHat), _) => vec![
            gettext("# Grafana, from AppStream:"),
            "sudo dnf install grafana".to_owned(),
        ],
        (None, _) => Vec::new(),
    };
    lines.join("\n")
}

/// The commands that install Prometheus and Grafana from the packages by
/// hand, to copy.
pub fn native_commands(facts: &Facts) -> String {
    if facts.family.is_none() {
        return String::new();
    }
    [
        package_commands(facts.family, "prometheus"),
        package_commands(facts.family, "grafana"),
        "sudo systemctl enable --now prometheus grafana-server".to_owned(),
    ]
    .join("\n")
}

/// The commands of the installation from the repositories, for this
/// computer.
pub fn repository_commands() -> String {
    native_commands(&Facts::gather())
}

/// Writes the files of the stack that are missing in `dir`.
fn write_stack(dir: &Path) -> Result<(), String> {
    for (path, content) in STACK_FILES {
        let path = dir.join(path);
        if path.exists() {
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&path, content).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// Where the output of the container tool goes while it downloads and
/// starts the containers.
#[derive(Clone, Copy)]
pub enum Shown<'a> {
    /// To the terminal (the terminal interface).
    Terminal,
    /// Each line to this function as it comes (the graphical window); the
    /// end is also returned in the message when it fails.
    Lines(&'a (dyn Fn(String) + Sync)),
    /// Only its end, in the message when it fails.
    Quiet,
}

/// Runs a command and gives each line of its output, from another thread,
/// as it comes; returns whether it succeeded and its last lines.
pub fn run_with_lines(
    command: &mut Command,
    line: &(dyn Fn(String) + Sync),
) -> std::io::Result<(bool, String)> {
    use std::io::BufRead;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let tail = std::sync::Mutex::new(std::collections::VecDeque::new());
    let read = |stream: Box<dyn Read + Send>| {
        // Progress bars rewrite their line with carriage returns.
        for text in std::io::BufReader::new(stream).split(b'\n') {
            let Ok(text) = text else { break };
            let text = String::from_utf8_lossy(&text);
            let text = text
                .rsplit('\r')
                .find(|t| !t.trim().is_empty())
                .unwrap_or("");
            let text: String = text.chars().filter(|c| !c.is_control()).collect();
            if text.trim().is_empty() {
                continue;
            }
            line(text.clone());
            let mut tail = tail.lock().expect("tail");
            if tail.len() == 15 {
                tail.pop_front();
            }
            tail.push_back(text);
        }
    };
    let stdout = child
        .stdout
        .take()
        .map(|s| Box::new(s) as Box<dyn Read + Send>);
    let stderr = child
        .stderr
        .take()
        .map(|s| Box::new(s) as Box<dyn Read + Send>);
    std::thread::scope(|scope| {
        for stream in [stdout, stderr].into_iter().flatten() {
            scope.spawn(|| read(stream));
        }
    });
    let status = child.wait()?;
    let tail = tail.into_inner().unwrap_or_default();
    Ok((status.success(), Vec::from(tail).join("\n")))
}

/// Installs and starts the example stack, as the user; the output of the
/// container tool goes where `shown` says. Sets the address of Grafana
/// when none is set.
pub fn install(tool: &[String], shown: Shown<'_>) -> Result<String, String> {
    let dir = stack_dir().ok_or_else(|| gettext("HOME is not set."))?;
    write_stack(&dir)?;
    let up = || -> Result<String, String> {
        let mut command = Command::new(&tool[0]);
        command
            .args(&tool[1..])
            .args(["up", "-d"])
            .current_dir(&dir)
            .stdin(Stdio::null());
        let (success, output) = match shown {
            Shown::Terminal => {
                let status = command.status().map_err(|e| format!("{}: {e}", tool[0]))?;
                (status.success(), String::new())
            }
            Shown::Lines(line) => {
                run_with_lines(&mut command, line).map_err(|e| format!("{}: {e}", tool[0]))?
            }
            Shown::Quiet => {
                let out = command.output().map_err(|e| format!("{}: {e}", tool[0]))?;
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                // The download progress is long: keep the end.
                let lines: Vec<&str> = text.lines().collect();
                let tail = lines[lines.len().saturating_sub(15)..].join("\n");
                (out.status.success(), tail)
            }
        };
        if success {
            Ok(output)
        } else {
            Err(gettext_f(
                "“{} up -d” failed in {}. With Docker, your user must be in the docker group; Podman needs no rights.\n{}",
                &[&tool.join(" "), &dir.display().to_string(), &output],
            ))
        }
    };
    let mut output = up()?;
    // Podman restarts the containers with the policy “always” when the
    // session starts, through this unit of the user: best effort.
    if tool[0].starts_with("podman") {
        let _ = Command::new("systemctl")
            .args(["--user", "enable", "podman-restart.service"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let config = GrafanaConfig::load();
    if config.url.is_none() {
        let edit = crate::grafana::Edit {
            url: crate::grafana::EXAMPLE_URL.to_owned(),
            instance: String::new(),
            prometheus_url: config.prometheus_address(),
            check_at_start: config.checks_at_start(),
        };
        crate::grafana::set("local", &edit)?;
    }
    // podman-compose says it succeeded even when a container could not
    // start (an image whose download failed): both must answer. Once
    // more when one does not.
    let mut check = wait_for_both(Duration::from_secs(60));
    if !check.ok() {
        output = up()?;
        check = wait_for_both(Duration::from_secs(90));
    }
    if !check.ok() {
        return Err(format!(
            "{}\n\n{}\n\n{}",
            gettext_f(
                "“{} up -d” ended, but Prometheus and Grafana do not both answer. Run it again in {}, or look at the containers (podman ps -a, docker ps -a).",
                &[&tool.join(" "), &dir.display().to_string()],
            ),
            check.report(),
            output
        ));
    }
    Ok(gettext_f(
        "Prometheus and Grafana run from {}. Grafana: {} (user admin, password admin at the first login).",
        &[&dir.display().to_string(), crate::grafana::EXAMPLE_URL],
    ))
}

/// Looks for Prometheus and Grafana until both answer, for at most
/// `limit`.
fn wait_for_both(limit: Duration) -> Check {
    let start = std::time::Instant::now();
    loop {
        let check = check(&GrafanaConfig::load());
        if check.ok() || start.elapsed() >= limit {
            return check;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// Turns the start-up check off or on.
pub fn set_check_at_start(on: bool) -> Result<(), String> {
    let config = GrafanaConfig::load();
    let edit = crate::grafana::Edit {
        url: config.url.clone().unwrap_or_default(),
        instance: config.instance("local").unwrap_or_default().to_owned(),
        prometheus_url: config.prometheus_address(),
        check_at_start: on,
    };
    crate::grafana::set("local", &edit).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_addresses() {
        assert_eq!(
            Target::parse("http://127.0.0.1:3000/").unwrap(),
            Target {
                tls: false,
                host: "127.0.0.1".into(),
                port: 3000,
                path: String::new()
            }
        );
        let t = Target::parse("https://g.example.org/grafana?orgId=1").unwrap();
        assert_eq!((t.tls, t.port, t.path.as_str()), (true, 443, "/grafana"));
        let t = Target::parse("http://[::1]:9090").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("::1", 9090));
        assert!(t.is_local());
        assert!(!Target::parse("http://nas:3000").unwrap().is_local());
        for bad in ["", "ftp://x", "http://", "http://h:port"] {
            assert!(Target::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn finds_a_server_that_answers() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 512];
            let n = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            request
        });
        let target = Target::parse(&format!("http://127.0.0.1:{port}/grafana/")).unwrap();
        assert!(target.answers("/api/health"));
        assert!(server
            .join()
            .unwrap()
            .starts_with("GET /grafana/api/health HTTP/1.0\r\n"));
        // Nothing listens there any more.
        assert!(!target.answers("/api/health"));
    }

    #[test]
    fn writes_the_stack_without_replacing_files() {
        let dir = std::env::temp_dir().join(format!("zt-stack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("prometheus.yml"), "mine").unwrap();
        write_stack(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("prometheus.yml")).unwrap(),
            "mine"
        );
        assert!(dir
            .join("grafana/dashboards/zfs-toolbox-dashboard.json")
            .is_file());
        assert!(std::fs::read_to_string(dir.join("docker-compose.yml"))
            .unwrap()
            .contains("grafana"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn grafana_repository_is_a_deb822_source() {
        let text = package_commands(Some(Family::Debian), "grafana");
        assert!(text.contains(
            "sudo tee /etc/apt/sources.list.d/grafana.sources > /dev/null <<'EOF'\n\
             Types: deb\n\
             URIs: https://apt.grafana.com\n\
             Suites: stable\n\
             Components: main\n\
             Signed-By: /etc/apt/keyrings/grafana.asc\n\
             EOF\n"
        ));
        assert!(!text.contains(".list "));
        assert!(!text.contains("deb ["));
    }

    #[test]
    fn commands_name_the_tool() {
        let tool = vec!["docker".to_owned(), "compose".to_owned()];
        let text = install_commands(Some(Family::Debian), Some(&tool));
        assert!(text.ends_with("cd ~/zfs-monitoring && docker compose up -d"));
        assert!(!text.contains("apt-get install"));
        let debian = install_commands(Some(Family::Debian), None);
        assert!(debian.contains("podman uidmap podman-compose"));
        assert!(!debian.contains("dnf"));
        assert!(debian.ends_with("systemctl --user enable podman-restart.service"));
        let red_hat = install_commands(Some(Family::RedHat), None);
        assert!(red_hat.contains("epel-release") && !red_hat.contains("apt-get"));
    }

    #[test]
    fn reports_what_is_missing() {
        let service = |name, state| Service {
            name,
            url: "http://127.0.0.1:1".into(),
            state,
        };
        let check = Check {
            prometheus: service("Prometheus", State::Answers),
            grafana: service("Grafana", State::Missing),
        };
        assert!(!check.ok() && check.install_helps());
        assert!(check.report().contains("Grafana"));
    }

    #[test]
    fn names_the_repositories_apt_could_not_read() {
        let report = Report {
            packages: vec!["prometheus".into(), "grafana".into()],
            unreachable: vec![Unreachable {
                uri: "https://ppa.launchpadcontent.net/dhor/myway/ubuntu".into(),
                suite: "resolute".into(),
                reason: "404 Not Found".into(),
                file: Some("/etc/apt/sources.list.d/dhor-ubuntu-myway-resolute.sources".into()),
            }],
            ..Report::default()
        };
        let text = native_report_lines(&serde_json::to_string(&report).unwrap()).join("\n");
        assert!(text.contains("Installed: prometheus, grafana."));
        assert!(text.contains(
            "https://ppa.launchpadcontent.net/dhor/myway/ubuntu resolute: 404 Not Found"
        ));
        assert!(text.contains("sudo mv /etc/apt/sources.list.d/dhor-ubuntu-myway-resolute.sources /etc/apt/sources.list.d/dhor-ubuntu-myway-resolute.sources.disabled"));

        let grafana = Report {
            packages: vec!["prometheus".into()],
            left_out: vec!["grafana".into()],
            unreachable: vec![Unreachable {
                uri: "https://apt.grafana.com".into(),
                suite: "stable".into(),
                reason: String::new(),
                file: Some(GRAFANA_SOURCE_FILE.into()),
            }],
            ..Report::default()
        };
        let text = native_report_lines(&serde_json::to_string(&grafana).unwrap()).join("\n");
        assert!(text.contains("repository of Grafana Labs could not be read"));
        assert!(!text.contains("sudo mv"));
        // A report without the field, from an older helper, still reads.
        assert!(serde_json::from_str::<Report>(r#"{"packages":[],"left_out":[],"files":[],"exporter_started":false,"grafana_local_only":false,"services":[]}"#).is_ok());
    }

    #[test]
    fn follows_the_steps_of_an_installation() {
        use StageState::*;
        let mut progress = Progress::new(vec![
            Stage::Update,
            Stage::Packages,
            Stage::Prometheus,
            Stage::Grafana,
            Stage::Services,
        ]);
        progress.start(Stage::Update);
        progress.start(Stage::Packages);
        // Prometheus was set up already: the helper goes to Grafana.
        progress.start(Stage::Grafana);
        let states: Vec<StageState> = progress.stages.iter().map(|(_, s)| *s).collect();
        assert_eq!(states, [Done, Done, Skipped, Running, Waiting]);
        assert_eq!(progress.running(), Some(Stage::Grafana));
        let mut failed = progress.clone();
        failed.finish(false);
        assert_eq!(failed.stages[3].1, Failed);
        assert_eq!(failed.stages[4].1, Waiting);
        progress.finish(true);
        assert_eq!(progress.stages[3].1, Done);
        assert_eq!(progress.stages[4].1, Skipped);
        // A step that was not foreseen comes after the last one started.
        let mut progress = Progress::new(vec![Stage::Packages, Stage::Services]);
        progress.start(Stage::Packages);
        progress.start(Stage::Exporter);
        assert_eq!(progress.stages[1], (Stage::Exporter, Running));
        assert!(stage_line(Stage::Exporter, Running).starts_with("▶ "));
    }
}
