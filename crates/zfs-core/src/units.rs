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

/// Parses a size typed by a user: `10G`, `1.5T`, `512M`, `4096`, `16k`
/// (binary multiples, like `zfs`). Returns bytes.
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().replace(',', ".");
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let unit = unit.trim().to_ascii_uppercase();
    let unit = unit.trim_end_matches("IB").trim_end_matches('B');
    let power = match unit {
        "" => 0,
        "K" => 1,
        "M" => 2,
        "G" => 3,
        "T" => 4,
        "P" => 5,
        _ => return None,
    };
    let bytes = number * 1024f64.powi(power);
    (bytes.is_finite() && bytes >= 1.0 && bytes < u64::MAX as f64).then_some(bytes as u64)
}

#[cfg(test)]
mod tests {
    use super::{format_bytes, format_bytes_with, parse_size};

    #[test]
    fn parses_sizes() {
        assert_eq!(parse_size("10G"), Some(10 << 30));
        assert_eq!(parse_size("1,5 TiB"), Some(3 << 39));
        assert_eq!(parse_size("16k"), Some(16 << 10));
        assert_eq!(parse_size("4096"), Some(4096));
        assert_eq!(parse_size("2MB"), Some(2 << 20));
        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("ten"), None);
        assert_eq!(parse_size("5X"), None);
    }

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
