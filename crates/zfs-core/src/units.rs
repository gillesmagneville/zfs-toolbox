// SPDX-License-Identifier: GPL-3.0-only
//! Human-readable sizes.

/// English binary units.
pub const IEC_UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];

/// Formats a byte count with binary units, like `zfs list` does
/// (`1.5 GiB`, `512 B`).
pub fn format_bytes(bytes: u64) -> String {
    format_bytes_with(bytes, '.', &IEC_UNITS)
}

/// Formats a byte count with the given decimal separator and unit names,
/// e.g. `','` and `["o", "Kio", "Mio", ...]` for French (`1,50 Kio`).
pub fn format_bytes_with(bytes: u64, decimal_separator: char, units: &[&str; 7]) -> String {
    if bytes < 1024 {
        return format!("{bytes} {}", units[0]);
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let decimals = if value < 10.0 {
        2
    } else if value < 100.0 {
        1
    } else {
        0
    };
    let number = format!("{value:.decimals$}").replace('.', &decimal_separator.to_string());
    format!("{number} {}", units[unit])
}

#[cfg(test)]
mod tests {
    use super::{format_bytes, format_bytes_with};

    #[test]
    fn formats() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1536), "1.50 KiB");
        assert_eq!(format_bytes(50 * 1024 * 1024), "50.0 MiB");
        assert_eq!(format_bytes(3_000_000_000_000), "2.73 TiB");
        let fr = ["o", "Kio", "Mio", "Gio", "Tio", "Pio", "Eio"];
        assert_eq!(format_bytes_with(3_000_000_000_000, ',', &fr), "2,73 Tio");
        assert_eq!(format_bytes_with(12, ',', &fr), "12 o");
    }
}
