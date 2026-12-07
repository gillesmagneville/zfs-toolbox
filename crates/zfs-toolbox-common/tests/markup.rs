// SPDX-License-Identifier: GPL-3.0-only
//! No XML entity such as `&apos;` can reach the screen.
//!
//! The GTK rows read their texts as Pango markup, so the program escapes
//! them (`widgets::escape`); a text escaped for a widget that shows plain
//! text showed “Date d&apos;accès”. These tests fail when:
//! - a string of the catalogues or of the sources holds an entity (the
//!   texts are plain, only the GTK interface escapes them);
//! - a combo row or a toast of the GTK interface is built without the
//!   helpers of `widgets.rs` that keep markup and escaping together.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

const ENTITIES: [&str; 6] = ["&apos;", "&quot;", "&amp;", "&lt;", "&gt;", "&#"];

/// The `.po`, `.pot` and Rust sources of the repository.
fn files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root().join("po")).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "po" || e == "pot") {
            files.push(path);
        }
    }
    for krate in std::fs::read_dir(root().join("crates")).unwrap().flatten() {
        let mut dirs = vec![krate.path().join("src")];
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
    }
    files
}

#[test]
fn no_entity_in_the_texts() {
    let mut found = Vec::new();
    for path in files() {
        let text = std::fs::read_to_string(&path).unwrap();
        for (n, line) in text.lines().enumerate() {
            // Comments may name the bug.
            let code = line.trim_start();
            if code.starts_with("//") || code.starts_with('#') {
                continue;
            }
            if ENTITIES.iter().any(|e| line.contains(e)) {
                found.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "write the character itself, the GTK interface escapes it:\n{}",
        found.join("\n")
    );
}

#[test]
fn gtk_combo_rows_and_toasts_use_the_helpers() {
    let src = root().join("crates/zfs-toolbox/src");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&src).unwrap().flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|n| n == "widgets.rs") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (n, line) in text.lines().enumerate() {
            for (raw, helper) in [
                ("adw::ComboRow::builder(", "widgets::combo_row"),
                ("adw::ComboRow::new(", "widgets::combo_row"),
                ("adw::Toast::new(", "widgets::toast"),
                ("adw::Toast::builder(", "widgets::toast"),
            ] {
                if line.contains(raw) {
                    found.push(format!("{}:{}: use {helper}", path.display(), n + 1));
                }
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}
