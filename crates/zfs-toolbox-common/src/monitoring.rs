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
//! Installing them is offered as the example stack
//! (`data/examples/monitoring`): two containers run by Docker Compose or
//! Podman Compose, as the user, in `~/zfs-monitoring`. Nothing is
//! installed without the user's confirmation, and the packages of the
//! system are never touched: when no container tool exists, the commands
//! to install one are shown instead.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use gettextrs::gettext;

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

/// The commands that install the example stack by hand, to copy.
pub fn install_commands(tool: Option<&[String]>) -> String {
    let mut lines = Vec::new();
    if tool.is_none() {
        lines.push(gettext(
            "# 1. A container tool (one of these lines, as administrator):",
        ));
        lines.push("sudo apt install podman podman-compose   # Debian, Ubuntu".to_owned());
        lines.push(
            "sudo dnf install podman podman-compose   # RHEL 9 and derivatives (EPEL)".to_owned(),
        );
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
    lines.join("\n")
}

/// What [`install`] will do, for its confirmation.
pub fn install_description(tool: &[String]) -> String {
    gettext_f(
        "Writes the example stack to ~/{} and starts it with “{} up -d”, as your user (no administrator rights): Prometheus on 127.0.0.1:9090 and Grafana on 127.0.0.1:3000 (user admin, password admin, to change at the first login), with the ZFS Toolbox dashboard. Their images are downloaded from Docker Hub (about 500 MB) and the containers start again at every boot. Files already in that folder are kept. The exporter must run on the servers to collect (Automation page, Metrics group).",
        &[STACK_DIR, &tool.join(" ")],
    )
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

/// Installs and starts the example stack, as the user. With `show`, the
/// output of the container tool goes to the terminal (the terminal
/// interface); otherwise it is returned in the message. Sets the address
/// of Grafana when none is set.
pub fn install(tool: &[String], show: bool) -> Result<String, String> {
    let dir = stack_dir().ok_or_else(|| gettext("HOME is not set."))?;
    write_stack(&dir)?;
    let mut command = Command::new(&tool[0]);
    command
        .args(&tool[1..])
        .args(["up", "-d"])
        .current_dir(&dir)
        .stdin(Stdio::null());
    let (success, output) = if show {
        let status = command.status().map_err(|e| format!("{}: {e}", tool[0]))?;
        (status.success(), String::new())
    } else {
        let out = command.output().map_err(|e| format!("{}: {e}", tool[0]))?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        // The download progress is long: keep the end.
        let lines: Vec<&str> = text.lines().collect();
        let tail = lines[lines.len().saturating_sub(15)..].join("\n");
        (out.status.success(), tail)
    };
    if !success {
        return Err(gettext_f(
            "“{} up -d” failed in {}. With Docker, your user must be in the docker group; Podman needs no rights.\n{}",
            &[&tool.join(" "), &dir.display().to_string(), &output],
        ));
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
    Ok(gettext_f(
        "Prometheus and Grafana are starting from {}. Grafana: {} (user admin, password admin at the first login).",
        &[&dir.display().to_string(), crate::grafana::EXAMPLE_URL],
    ))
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
    fn commands_name_the_tool() {
        let tool = vec!["docker".to_owned(), "compose".to_owned()];
        let text = install_commands(Some(&tool));
        assert!(text.ends_with("cd ~/zfs-monitoring && docker compose up -d"));
        assert!(!text.contains("apt install"));
        assert!(install_commands(None).contains("sudo apt install podman podman-compose"));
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
}
