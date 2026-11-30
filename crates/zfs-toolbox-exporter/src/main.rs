// SPDX-License-Identifier: GPL-3.0-only
//! `zfs-toolbox-exporter`: serves the ZFS metrics of a server in the
//! Prometheus text format.
//!
//! Started by `zfs-toolbox-exporter.service` (enabled from the
//! application, through the helper), it listens on the address of
//! `/etc/zfs-toolbox/exporter.toml` (127.0.0.1:9811 by default) and answers
//! `GET /metrics`. It runs without administrator rights: reading ZFS needs
//! none. Readings are kept 10 seconds, so that several scrapers do not run
//! `zfs` and `zpool` more often.
//!
//! `--once` prints the metrics; `--textfile FILE` writes them for the
//! textfile collector of node_exporter, for sites that do not want another
//! open port.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gettextrs::gettext;
use zfs_core::metrics::{self, ExporterConfig, Registry, EXPORTER_FILE};
use zfs_core::runner::LocalRunner;
use zfs_toolbox_common::i18n::{self, gettext_f};
use zfs_toolbox_common::VERSION;

/// How long a reading is served again.
const CACHE: Duration = Duration::from_secs(10);
/// Longest request line and headers read from a client.
const MAX_REQUEST: u64 = 16 * 1024;

/// Reads ZFS and renders the metrics.
fn scrape() -> String {
    let start = Instant::now();
    let runner = LocalRunner;
    let mut registry = Registry::default();
    let inventory = zfs_core::inventory::load(&runner);
    registry.gauge(
        "zfs_toolbox_up",
        "Whether OpenZFS could be read (1) or not (0).",
        &[],
        if inventory.is_ok() { 1.0 } else { 0.0 },
    );
    registry.gauge(
        "zfs_toolbox_exporter_info",
        "Version of the ZFS Toolbox exporter.",
        &[("version", VERSION)],
        1.0,
    );
    match &inventory {
        Ok(inventory) => metrics::collect(&mut registry, inventory, metrics::utc_offset(&runner)),
        Err(e) => eprintln!("{e}"),
    }
    registry.gauge(
        "zfs_toolbox_scrape_duration_seconds",
        "Time taken to read ZFS.",
        &[],
        (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
    );
    registry.render()
}

struct Server {
    cache: Option<(Instant, String)>,
}

impl Server {
    fn metrics(&mut self) -> &str {
        let fresh = self
            .cache
            .as_ref()
            .is_some_and(|(when, _)| when.elapsed() < CACHE);
        if !fresh {
            self.cache = Some((Instant::now(), scrape()));
        }
        self.cache.as_ref().map_or("", |(_, text)| text)
    }

    /// Answers one HTTP/1.x request, then closes the connection.
    fn handle(&mut self, mut stream: TcpStream) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        let mut reader = BufReader::new(stream.try_clone()?.take(MAX_REQUEST));
        let mut request = String::new();
        reader.read_line(&mut request)?;
        // Skip the headers.
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
                break;
            }
        }
        let mut words = request.split_whitespace();
        let method = words.next().unwrap_or("");
        let path = words.next().unwrap_or("").split('?').next().unwrap_or("");
        let (status, content_type, body): (&str, &str, String) = match (method, path) {
            ("GET" | "HEAD", "/metrics") => (
                "200 OK",
                "text/plain; version=0.0.4; charset=utf-8",
                self.metrics().to_owned(),
            ),
            ("GET" | "HEAD", "/") => (
                "200 OK",
                "text/html; charset=utf-8",
                format!(
                    "<!doctype html><html><head><title>ZFS Toolbox exporter</title></head>\
                     <body><h1>ZFS Toolbox exporter</h1><p>Version {VERSION}. \
                     <a href=\"/metrics\">Metrics</a></p></body></html>\n"
                ),
            ),
            ("GET" | "HEAD", _) => ("404 Not Found", "text/plain", "Not found\n".to_owned()),
            _ => (
                "405 Method Not Allowed",
                "text/plain",
                "Method not allowed\n".to_owned(),
            ),
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        if method != "HEAD" {
            stream.write_all(body.as_bytes())?;
        }
        stream.flush()
    }
}

/// Writes the metrics next to `path`, then renames: the textfile
/// collector never reads a half-written file.
fn write_textfile(path: &str) -> Result<(), String> {
    let temporary = format!("{path}.{}.tmp", std::process::id());
    std::fs::write(&temporary, scrape())
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            format!("{path}: {e}")
        })
}

fn usage() -> String {
    gettext("Usage: zfs-toolbox-exporter [--listen ADDRESS:PORT] [--config FILE]\n       zfs-toolbox-exporter --once\n       zfs-toolbox-exporter --textfile FILE\n\nServes the ZFS metrics of this server in the Prometheus format at http://ADDRESS:PORT/metrics.\nThe address is read from /etc/zfs-toolbox/exporter.toml (127.0.0.1:9811 by default).\n--once prints the metrics; --textfile writes them to FILE for the textfile collector of node_exporter.")
}

fn main() -> ExitCode {
    i18n::init();
    let mut args = std::env::args().skip(1);
    let mut listen: Option<String> = None;
    let mut config_file = EXPORTER_FILE.to_owned();
    let mut once = false;
    let mut textfile: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{}", usage());
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("zfs-toolbox-exporter {VERSION}");
                return ExitCode::SUCCESS;
            }
            "--listen" => listen = args.next(),
            "--config" => config_file = args.next().unwrap_or_default(),
            "--once" => once = true,
            "--textfile" => textfile = args.next(),
            other => {
                eprintln!("{}", gettext_f("Unknown option: {}", &[other]));
                eprintln!("{}", usage());
                return ExitCode::from(2);
            }
        }
    }

    if once {
        print!("{}", scrape());
        return ExitCode::SUCCESS;
    }
    if let Some(path) = textfile {
        return match write_textfile(&path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }

    let listen = match listen {
        Some(listen) => match metrics::validate_listen(&listen) {
            Ok(()) => listen,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        },
        None => match std::fs::read_to_string(&config_file) {
            Ok(text) => match ExporterConfig::parse(&text) {
                Ok(config) => config.listen,
                Err(e) => {
                    eprintln!("{config_file}: {e}");
                    return ExitCode::FAILURE;
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => ExporterConfig::default().listen,
            Err(e) => {
                eprintln!("{config_file}: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let listener = match TcpListener::bind(&listen) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("{listen}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "{}",
        gettext_f("Serving the metrics at http://{}/metrics", &[&listen])
    );
    let mut server = Server { cache: None };
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if let Err(e) = server.handle(stream) {
                    eprintln!("{e}");
                }
            }
            Err(e) => eprintln!("{e}"),
        }
    }
    ExitCode::SUCCESS
}
