// SPDX-License-Identifier: GPL-3.0-only
//! Protocol between the application and its privileged helper.
//!
//! The application runs as the logged-in user. Operations that change the
//! system (creating a pool, loading a key, ...) are sent to
//! `zfs-toolbox-helper`, started through `pkexec` so that polkit asks for
//! administrator authentication.
//!
//! The application writes one JSON [`Envelope`] on one line of the
//! helper's standard input and reads one JSON [`Response`] from its
//! standard output. Only the operations listed in [`Request`] exist: the
//! helper never runs an arbitrary command line.
//!
//! Transfers ([`Request::is_transfer`]: `zfs send`, `zfs receive`) stream
//! data, so they answer differently. The standard output carries the
//! stream of `zfs send` when it goes to the application, and the rest of
//! the standard input the stream given to `zfs receive`. The helper
//! reports on its standard error instead, one [`Report`] per line: the
//! estimated size, the bytes copied so far, then the response. While the
//! standard input does not carry the data, closing it cancels the
//! transfer.
//!
//! Every operation belongs to a class ([`OperationClass`]): reading,
//! standard changes, and sensitive changes (destroying, rolling back,
//! changing keys...). The helper's policy can require a change ticket
//! number for sensitive operations, and every request is written to an
//! audit log (see [`AuditRecord`]).

use serde::{Deserialize, Serialize};

pub use crate::ops::{OperationClass, Request, Secret};

/// Bumped whenever [`Request`] or [`Response`] change incompatibly.
pub const PROTOCOL_VERSION: u32 = 4;

/// Requests larger than this are rejected without being parsed.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;

/// Polkit action that authorizes running the helper.
pub const POLKIT_ACTION: &str = "io.github.gillesmagneville.ZfsToolbox.manage";

/// What the helper reads on its standard input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub version: u32,
    pub request: Request,
    /// Change ticket number, e.g. `CHG-1234`, recorded in the audit log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
}

impl Envelope {
    pub fn new(request: Request) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            request,
            ticket: None,
        }
    }

    pub fn with_ticket(mut self, ticket: impl Into<String>) -> Self {
        self.ticket = Some(ticket.into());
        self
    }
}

/// Which operations need a ticket number (helper policy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TicketPolicy {
    /// Tickets are optional and recorded when given.
    None,
    /// Required for sensitive operations.
    #[default]
    Sensitive,
    /// Required for every change (standard and sensitive).
    Changes,
}

impl TicketPolicy {
    pub fn requires_ticket(self, class: OperationClass) -> bool {
        match self {
            TicketPolicy::None => false,
            TicketPolicy::Sensitive => class == OperationClass::Sensitive,
            TicketPolicy::Changes => class != OperationClass::Read,
        }
    }
}

/// Site policy of the helper, read from `/etc/zfs-toolbox/helper.toml`.
/// The file is readable by everyone, so that the application knows in
/// advance when to ask for a ticket number.
///
/// ```toml
/// # none | sensitive | changes
/// require_ticket = "sensitive"
/// audit_log = "/var/log/zfs-toolbox/audit.log"
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HelperPolicy {
    pub require_ticket: TicketPolicy,
    pub audit_log: String,
    /// Allows administrator sessions: one authentication for every change
    /// of a window, until it closes or after 30 minutes without changes
    /// (see [`crate::session`]). `false` asks polkit for every change.
    pub admin_session: bool,
}

/// Where the helper's policy is.
pub const POLICY_FILE: &str = "/etc/zfs-toolbox/helper.toml";

/// Default audit log of the helper.
pub const DEFAULT_AUDIT_LOG: &str = "/var/log/zfs-toolbox/audit.log";

/// Installed path of the helper, on every managed server.
pub const HELPER_PATH: &str = "/usr/libexec/zfs-toolbox/zfs-toolbox-helper";

impl Default for HelperPolicy {
    fn default() -> Self {
        Self {
            require_ticket: TicketPolicy::default(),
            audit_log: DEFAULT_AUDIT_LOG.to_owned(),
            admin_session: true,
        }
    }
}

impl HelperPolicy {
    pub fn parse(text: &str) -> crate::Result<Self> {
        toml::from_str(text).map_err(|e| crate::Error::InvalidConfig {
            reason: format!("{POLICY_FILE}: {e}"),
        })
    }
}

/// Checks the format of a ticket number: 1 to 64 letters, digits and
/// `-_.:/#`.
pub fn validate_ticket(ticket: &str) -> bool {
    (1..=64).contains(&ticket.len())
        && ticket
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:/#".contains(c))
}

/// One line of the audit log (JSON Lines), written for every request the
/// helper receives, accepted or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    /// UTC time, RFC 3339.
    pub time: String,
    /// User id of the person who asked (from pkexec or sudo).
    pub operator_uid: Option<u32>,
    pub operator: Option<String>,
    /// How the helper was started: `pkexec`, `pkexec-session` (by an
    /// administrator session), `sudo`, `ssh` or `direct`.
    pub via: String,
    pub operation: String,
    pub class: Option<OperationClass>,
    pub targets: Vec<String>,
    pub ticket: Option<String>,
    /// `ok`, or the error code.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// Formats seconds since the Unix epoch as an RFC 3339 UTC timestamp.
pub fn rfc3339(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let secs = seconds.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// Machine-readable error kinds, translated by the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    /// The request could not be read or has an unsupported version.
    InvalidRequest,
    /// A pool, dataset or snapshot name was rejected.
    InvalidName,
    /// The helper is not running with administrator rights.
    NotAuthorized,
    /// `zfs` or `zpool` is not installed.
    ToolNotFound,
    /// `zfs` or `zpool` reported an error.
    CommandFailed,
    /// The operation needs a ticket number and none (or an invalid one)
    /// was given.
    TicketRequired,
}

/// What the helper writes on its standard output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum Response {
    Ok {
        #[serde(default)]
        output: String,
    },
    Error {
        code: ErrorCode,
        detail: String,
    },
}

impl Response {
    pub fn error(code: ErrorCode, detail: impl Into<String>) -> Self {
        Response::Error {
            code,
            detail: detail.into(),
        }
    }
}

/// A line of the standard error of the helper during a transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// Estimated size of the stream, in bytes.
    Size(u64),
    /// Bytes copied so far.
    Progress(u64),
    /// The final answer.
    Response(Response),
    /// An installation starts this step (Prometheus and Grafana, Podman).
    Stage(crate::monitoring::Stage),
    /// A line written by a command that the helper runs (apt-get, dnf),
    /// shown as it comes.
    Log(String),
}

const SIZE_PREFIX: &str = "ZTB-SIZE ";
const STAGE_PREFIX: &str = "ZTB-STAGE ";
const LOG_PREFIX: &str = "ZTB-LOG ";
const PROGRESS_PREFIX: &str = "ZTB-PROGRESS ";
const RESPONSE_PREFIX: &str = "ZTB-RESPONSE ";

impl Report {
    /// The line written by the helper (without the line break).
    pub fn line(&self) -> String {
        match self {
            Report::Size(bytes) => format!("{SIZE_PREFIX}{bytes}"),
            Report::Progress(bytes) => format!("{PROGRESS_PREFIX}{bytes}"),
            Report::Response(response) => format!(
                "{RESPONSE_PREFIX}{}",
                serde_json::to_string(response).unwrap_or_default()
            ),
            Report::Stage(stage) => format!("{STAGE_PREFIX}{}", stage.name()),
            // One line: control characters (carriage returns of progress
            // bars, escape sequences) are dropped.
            Report::Log(text) => format!(
                "{LOG_PREFIX}{}",
                text.chars().filter(|c| !c.is_control()).collect::<String>()
            ),
        }
    }

    /// Reads a line of the standard error; other lines (messages of
    /// `pkexec`, `sudo` or `ssh`) give `None`.
    pub fn parse(line: &str) -> Option<Report> {
        let line = line.trim_end();
        if let Some(n) = line.strip_prefix(SIZE_PREFIX) {
            return n.trim().parse().ok().map(Report::Size);
        }
        if let Some(n) = line.strip_prefix(PROGRESS_PREFIX) {
            return n.trim().parse().ok().map(Report::Progress);
        }
        if let Some(name) = line.strip_prefix(STAGE_PREFIX) {
            return crate::monitoring::Stage::from_name(name.trim()).map(Report::Stage);
        }
        if let Some(text) = line.strip_prefix(LOG_PREFIX) {
            return Some(Report::Log(text.to_owned()));
        }
        line.strip_prefix(RESPONSE_PREFIX)
            .and_then(|json| serde_json::from_str(json).ok())
            .map(Report::Response)
    }
}

impl From<&crate::Error> for ErrorCode {
    fn from(error: &crate::Error) -> Self {
        use crate::Error as E;
        match error {
            E::InvalidName { .. } => ErrorCode::InvalidName,
            E::ToolNotFound(_) => ErrorCode::ToolNotFound,
            E::InvalidConfig { .. } => ErrorCode::InvalidRequest,
            E::Spawn { .. } | E::CommandFailed { .. } | E::Parse { .. } | E::Connection { .. } => {
                ErrorCode::CommandFailed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_stable() {
        let json = serde_json::to_string(&Envelope::new(Request::Ping {})).unwrap();
        assert_eq!(json, r#"{"version":4,"request":{"op":"ping"}}"#);
        let json =
            serde_json::to_string(&Envelope::new(Request::Ping {}).with_ticket("CHG-1")).unwrap();
        assert_eq!(
            json,
            r#"{"version":4,"request":{"op":"ping"},"ticket":"CHG-1"}"#
        );

        let ok: Response = serde_json::from_str(r#"{"status":"ok","output":"uid=0"}"#).unwrap();
        assert_eq!(
            ok,
            Response::Ok {
                output: "uid=0".into()
            }
        );

        let err = serde_json::to_string(&Response::error(ErrorCode::NotAuthorized, "x")).unwrap();
        assert_eq!(
            err,
            r#"{"status":"error","code":"not-authorized","detail":"x"}"#
        );
    }

    #[test]
    fn rejects_unknown_operations() {
        assert!(
            serde_json::from_str::<Envelope>(r#"{"version":4,"request":{"op":"rm"}}"#).is_err()
        );
        assert!(
            serde_json::from_str::<Envelope>(r#"{"version":4,"request":{"op":"ping","x":1}}"#)
                .is_err()
        );
    }

    #[test]
    fn transfer_reports() {
        for report in [
            Report::Size(12),
            Report::Progress(3),
            Report::Response(Response::Ok { output: "x".into() }),
            Report::Response(Response::error(ErrorCode::CommandFailed, "no")),
            Report::Stage(crate::monitoring::Stage::Update),
            Report::Log("Get:1 http://deb.debian.org/debian stable InRelease".into()),
        ] {
            assert_eq!(Report::parse(&report.line()), Some(report));
        }
        assert_eq!(Report::parse("[sudo] password:"), None);
    }

    #[test]
    fn ticket_policy() {
        use OperationClass::*;
        assert!(!TicketPolicy::None.requires_ticket(Sensitive));
        assert!(TicketPolicy::Sensitive.requires_ticket(Sensitive));
        assert!(!TicketPolicy::Sensitive.requires_ticket(Standard));
        assert!(TicketPolicy::Changes.requires_ticket(Standard));
        assert!(!TicketPolicy::Changes.requires_ticket(Read));
        assert!(validate_ticket("CHG-2026/11#42"));
        assert!(!validate_ticket(""));
        assert!(!validate_ticket("a b"));
        assert!(!validate_ticket(&"x".repeat(65)));
    }

    #[test]
    fn formats_timestamps() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_764_365_445), "2025-11-28T21:30:45Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
    }
}
