// SPDX-License-Identifier: GPL-3.0-only
//! Protocol between the application and its privileged helper.
//!
//! The application runs as the logged-in user. Operations that change the
//! system (creating a pool, loading a key, ...) are sent to
//! `zfs-toolbox-helper`, started through `pkexec` so that polkit asks for
//! administrator authentication.
//!
//! The application writes one JSON [`Envelope`] on the helper's standard
//! input and reads one JSON [`Response`] from its standard output. Only the
//! operations listed in [`Request`] exist: the helper never runs an
//! arbitrary command line.
//!
//! Every operation belongs to a class ([`OperationClass`]): reading,
//! standard changes, and sensitive changes (destroying, rolling back,
//! changing keys...). The helper's policy can require a change ticket
//! number for sensitive operations, and every request is written to an
//! audit log (see [`AuditRecord`]).

use serde::{Deserialize, Serialize};

/// Bumped whenever [`Request`] or [`Response`] change incompatibly.
pub const PROTOCOL_VERSION: u32 = 2;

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

/// How much an operation can affect a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OperationClass {
    /// Reads information only.
    Read,
    /// Changes that can be undone (create, mount, set a property...).
    Standard,
    /// Changes that can lose data or access to it (destroy, rollback,
    /// export, key changes...). May require a ticket number.
    Sensitive,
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

/// Checks the format of a ticket number: 1 to 64 letters, digits and
/// `-_.:/#`.
pub fn validate_ticket(ticket: &str) -> bool {
    (1..=64).contains(&ticket.len())
        && ticket
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:/#".contains(c))
}

/// An operation the helper may perform as root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Request {
    /// Checks that the helper runs and has administrator rights.
    Ping {},
}

impl Request {
    /// Name of the operation, as written in the audit log.
    pub fn operation(&self) -> &'static str {
        match self {
            Request::Ping {} => "ping",
        }
    }

    pub fn class(&self) -> OperationClass {
        match self {
            Request::Ping {} => OperationClass::Read,
        }
    }

    /// Pools, datasets or snapshots the request acts on.
    pub fn targets(&self) -> Vec<String> {
        match self {
            Request::Ping {} => Vec::new(),
        }
    }

    /// Validates every name carried by the request.
    pub fn validate(&self) -> crate::Result<()> {
        match self {
            Request::Ping {} => Ok(()),
        }
    }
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
    /// How the helper was started: `pkexec`, `sudo`, `ssh` or `direct`.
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
        assert_eq!(json, r#"{"version":2,"request":{"op":"ping"}}"#);
        let json =
            serde_json::to_string(&Envelope::new(Request::Ping {}).with_ticket("CHG-1")).unwrap();
        assert_eq!(
            json,
            r#"{"version":2,"request":{"op":"ping"},"ticket":"CHG-1"}"#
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
            serde_json::from_str::<Envelope>(r#"{"version":2,"request":{"op":"rm"}}"#).is_err()
        );
        assert!(
            serde_json::from_str::<Envelope>(r#"{"version":2,"request":{"op":"ping","x":1}}"#)
                .is_err()
        );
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
