// SPDX-License-Identifier: GPL-3.0-only
//! Translated labels for everything the interfaces display.
//!
//! Rust strings are extracted for translation with xgettext's C parser:
//! keep each translatable string on one line, as a plain literal.

use gettextrs::{gettext, pgettext};
use zfs_core::dataset::{Dataset, DatasetKind, KeyStatus};
use zfs_core::pool::Health;
use zfs_core::properties::Source;
use zfs_core::server::{Elevation, Server, Transport};
use zfs_core::status::{DeviceClass, Scan, ScanKind};
use zfs_core::units::format_bytes_with;

use crate::i18n::{decimal_separator, gettext_f};

/// A size with the units and decimal separator of the user's language
/// (`2,73 Tio` in French, `2.73 TiB` in English).
pub fn size(bytes: u64) -> String {
    let units = [
        pgettext("unit of size", "B"),
        pgettext("unit of size", "KiB"),
        pgettext("unit of size", "MiB"),
        pgettext("unit of size", "GiB"),
        pgettext("unit of size", "TiB"),
        pgettext("unit of size", "PiB"),
        pgettext("unit of size", "EiB"),
    ];
    let units: [&str; 7] = std::array::from_fn(|i| units[i].as_str());
    format_bytes_with(bytes, decimal_separator(), &units)
}

/// A percentage in the user's language (`45,5 %` in French).
pub fn percent(value: f32) -> String {
    let number = if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}").replace('.', &decimal_separator().to_string())
    };
    gettext_f("{}%", &[&number])
}

/// A date and time (seconds since the Unix epoch) in the local time zone,
/// formatted the way the user's language does.
pub fn date_time(epoch: i64) -> String {
    // SAFETY: localtime_r and strftime write into buffers we own; the
    // format string is a NUL-terminated literal.
    unsafe {
        let time: libc::time_t = epoch as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&time, &mut tm).is_null() {
            return epoch.to_string();
        }
        let mut buffer = [0u8; 64];
        let len = libc::strftime(
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            c"%x %H:%M".as_ptr(),
            &tm,
        );
        String::from_utf8_lossy(&buffer[..len]).into_owned()
    }
}

pub fn yes_no(value: bool) -> String {
    if value {
        gettext("Yes")
    } else {
        gettext("No")
    }
}

pub fn health(health: &Health) -> String {
    match health {
        Health::Online => gettext("Online"),
        Health::Degraded => gettext("Degraded"),
        Health::Faulted => gettext("Faulted"),
        Health::Offline => gettext("Offline"),
        Health::Unavail => gettext("Unavailable"),
        Health::Removed => gettext("Removed"),
        Health::Suspended => gettext("Suspended"),
        Health::Other(raw) => match raw.as_str() {
            "AVAIL" => gettext("Available spare"),
            "INUSE" => gettext("Spare in use"),
            _ => raw.clone(),
        },
    }
}

/// State of a device line of `zpool status` (also spares: AVAIL, INUSE).
pub fn device_state(state: &str) -> String {
    health(&Health::parse(state))
}

pub fn device_class(class: DeviceClass) -> String {
    match class {
        DeviceClass::Data => gettext("Data"),
        DeviceClass::Log => gettext("Intent log (SLOG)"),
        DeviceClass::Cache => gettext("Read cache (L2ARC)"),
        DeviceClass::Spare => gettext("Spares"),
        DeviceClass::Special => gettext("Special (metadata)"),
        DeviceClass::Dedup => gettext("Deduplication table"),
    }
}

/// Translated heading for a class line (`logs`, `cache`...) of the tree.
pub fn device_heading(name: &str, class: DeviceClass) -> String {
    match class {
        DeviceClass::Data => name.to_owned(),
        other => device_class(other),
    }
}

/// One-line summary of the last or current scrub or resilver.
pub fn scan(scan: Option<&Scan>) -> String {
    let Some(scan) = scan else {
        return gettext("Never scrubbed");
    };
    let progress = scan.progress.map(percent).unwrap_or_default();
    match scan.kind {
        ScanKind::Never => gettext("Never scrubbed"),
        ScanKind::ScrubRunning => gettext_f("Scrub in progress ({})", &[&progress]),
        ScanKind::ScrubPaused => gettext_f("Scrub paused ({})", &[&progress]),
        ScanKind::ScrubFinished => gettext("Last scrub finished"),
        ScanKind::ScrubCanceled => gettext("Last scrub canceled"),
        ScanKind::ResilverRunning => gettext_f("Resilver in progress ({})", &[&progress]),
        ScanKind::ResilverFinished => gettext("Last resilver finished"),
        ScanKind::Other => scan.text.clone(),
    }
}

/// The `errors:` line of `zpool status`, translated when it is the usual
/// "No known data errors".
pub fn data_errors(text: Option<&str>) -> String {
    match text {
        None => "-".to_owned(),
        Some("No known data errors") => gettext("No known data errors"),
        Some(other) => other.to_owned(),
    }
}

pub fn property_source(source: &Source) -> String {
    match source {
        Source::None => "-".to_owned(),
        Source::Default => gettext("default"),
        Source::Local => gettext("local"),
        Source::Inherited(from) => gettext_f("inherited from {}", &[from]),
        Source::Received => gettext("received"),
        Source::Temporary => gettext("temporary"),
        Source::Other(raw) => raw.clone(),
    }
}

pub fn dataset_kind(kind: DatasetKind) -> String {
    match kind {
        DatasetKind::Filesystem => gettext("Filesystem"),
        DatasetKind::Volume => gettext("Volume (zvol)"),
    }
}

pub fn key_status(status: KeyStatus) -> String {
    match status {
        KeyStatus::None => gettext("Not encrypted"),
        KeyStatus::Available => gettext("Key loaded"),
        KeyStatus::Unavailable => gettext("Key not loaded"),
    }
}

/// Where a key comes from: `prompt`, a file or a URL.
pub fn key_location(location: &str) -> String {
    match location {
        "prompt" => gettext("Asked when loading"),
        other => other.to_owned(),
    }
}

/// Encryption of a dataset in one line, e.g. "aes-256-gcm, key loaded,
/// inherits from tank/secret".
pub fn encryption(dataset: &Dataset) -> String {
    let Some(algorithm) = &dataset.encryption else {
        return gettext("Not encrypted");
    };
    let mut parts = vec![algorithm.clone(), key_status(dataset.key_status)];
    if let Some(root) = &dataset.encryption_root {
        if !dataset.is_encryption_root() {
            parts.push(gettext_f("key of {}", &[root]));
        }
    }
    parts.join(", ")
}

pub fn elevation(elevation: Elevation) -> String {
    match elevation {
        Elevation::None => gettext("None (read-only)"),
        Elevation::ZfsAllow => gettext("Delegation (zfs allow)"),
        Elevation::SudoHelper => gettext("sudo, restricted to the helper"),
        Elevation::ForcedCommand => gettext("SSH account with forced command"),
        Elevation::Polkit => gettext("polkit"),
        Elevation::Custom => gettext("Site command"),
    }
}

pub fn transport(server: &Server) -> String {
    match &server.transport {
        Transport::Local => gettext("This computer"),
        Transport::Ssh(target) => gettext_f("SSH: {}", &[&target.destination()]),
    }
}

/// Name shown for a server: the local machine gets a translated name.
pub fn server_name(server: &Server) -> String {
    if server.is_local() && server.name == "local" {
        gettext("This computer")
    } else {
        server.name.clone()
    }
}

/// Why changes are not offered yet. Shown wherever an action will appear.
pub fn read_only_reason(server: &Server) -> String {
    if server.elevation == Elevation::None {
        gettext("This server is configured as read-only (no elevation).")
    } else {
        gettext("Changes will be available in a future version. This version only reads, without administrator rights.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_fallback_formats() {
        // Without translations loaded, labels stay in English.
        assert_eq!(size(1536), "1.50 KiB");
        assert_eq!(percent(45.0), "45%");
        assert_eq!(percent(23.96), "24.0%");
        assert_eq!(scan(None), "Never scrubbed");
        assert_eq!(
            property_source(&Source::Inherited("tank".into())),
            "inherited from tank"
        );
    }

    #[test]
    fn formats_dates() {
        assert!(!date_time(1_764_365_445).is_empty());
    }
}
