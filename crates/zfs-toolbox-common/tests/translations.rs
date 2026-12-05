// SPDX-License-Identifier: GPL-3.0-only
//! Every string of the interface is translated in every language.
//!
//! `scripts/i18n.sh check` (CI) does it with gettext; these tests make
//! `cargo test` fail too, without gettext installed, when:
//! - a source file calling gettext is missing from po/POTFILES.in (its
//!   strings would never be extracted, so shown in English);
//! - a string of po/zfs-toolbox.pot is missing, empty or fuzzy in a
//!   po/<lang>.po;
//! - a translation does not keep the `{}` placeholders of its source.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// One entry of a PO file.
#[derive(Default, Debug)]
struct Entry {
    context: Option<String>,
    id: String,
    plural: Option<String>,
    strs: Vec<String>,
    fuzzy: bool,
}

/// Unquotes a PO string line `"..."`.
fn unquote(line: &str) -> String {
    let inner = line.trim().trim_start_matches('"').trim_end_matches('"');
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The entries of a PO file by (context, msgid), header and obsolete
/// entries left out.
fn parse(text: &str) -> BTreeMap<(Option<String>, String), Entry> {
    let mut entries = BTreeMap::new();
    let mut entry = Entry::default();
    // Which string the continuation lines add to.
    enum Part {
        None,
        Context,
        Id,
        Plural,
        Str(usize),
    }
    let mut part = Part::None;
    let mut started = false;
    let mut finish = |entry: &mut Entry, started: &mut bool| {
        if *started && !entry.id.is_empty() {
            let done = std::mem::take(entry);
            entries.insert((done.context.clone(), done.id.clone()), done);
        }
        *entry = Entry::default();
        *started = false;
    };
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            finish(&mut entry, &mut started);
            part = Part::None;
        } else if line.starts_with("#~") {
            continue;
        } else if let Some(flags) = line.strip_prefix("#,") {
            entry.fuzzy |= flags.split(',').any(|f| f.trim() == "fuzzy");
        } else if line.starts_with('#') {
            continue;
        } else if let Some(rest) = line.strip_prefix("msgctxt ") {
            if matches!(part, Part::Str(_)) {
                finish(&mut entry, &mut started);
            }
            started = true;
            entry.context = Some(unquote(rest));
            part = Part::Context;
        } else if let Some(rest) = line.strip_prefix("msgid_plural ") {
            entry.plural = Some(unquote(rest));
            part = Part::Plural;
        } else if let Some(rest) = line.strip_prefix("msgid ") {
            if matches!(part, Part::Str(_)) {
                finish(&mut entry, &mut started);
            }
            started = true;
            entry.id = unquote(rest);
            part = Part::Id;
        } else if let Some(rest) = line.strip_prefix("msgstr[") {
            let (index, value) = rest.split_once("] ").expect("msgstr[n]");
            let index: usize = index.parse().expect("plural index");
            if entry.strs.len() <= index {
                entry.strs.resize(index + 1, String::new());
            }
            entry.strs[index] = unquote(value);
            part = Part::Str(index);
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            entry.strs = vec![unquote(rest)];
            part = Part::Str(0);
        } else if line.starts_with('"') {
            let more = unquote(line);
            match part {
                Part::Context => entry
                    .context
                    .get_or_insert_with(String::new)
                    .push_str(&more),
                Part::Id => entry.id.push_str(&more),
                Part::Plural => entry.plural.get_or_insert_with(String::new).push_str(&more),
                Part::Str(i) => entry.strs[i].push_str(&more),
                Part::None => {}
            }
        }
    }
    finish(&mut entry, &mut started);
    entries
}

fn languages() -> Vec<String> {
    read("po/LINGUAS")
        .split_whitespace()
        .filter(|l| !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

fn potfiles() -> Vec<String> {
    read("po/POTFILES.in")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_source_with_strings_is_extracted() {
    let listed = potfiles();
    let mut missing = Vec::new();
    let crates = root().join("crates");
    for krate in std::fs::read_dir(&crates).unwrap().flatten() {
        let src = krate.path().join("src");
        let Ok(files) = std::fs::read_dir(&src) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let calls = text.contains("gettext(\"")
                || text.contains("gettext_f(\"")
                || text.contains("gettext(\n");
            let relative = format!(
                "crates/{}/src/{}",
                krate.file_name().to_string_lossy(),
                file.file_name().to_string_lossy()
            );
            if calls && !listed.contains(&relative) {
                missing.push(relative);
            }
        }
    }
    assert!(
        missing.is_empty(),
        "add to po/POTFILES.in, then run scripts/i18n.sh update: {missing:?}"
    );
}

#[test]
fn every_string_is_translated_in_every_language() {
    let template = parse(&read("po/zfs-toolbox.pot"));
    assert!(template.len() > 500, "po/zfs-toolbox.pot looks empty");
    let mut problems = Vec::new();
    for lang in languages() {
        let catalogue = parse(&read(&format!("po/{lang}.po")));
        for (key, source) in &template {
            match catalogue.get(key) {
                None => problems.push(format!("{lang}: missing {:?}", source.id)),
                Some(entry) if entry.fuzzy => {
                    problems.push(format!("{lang}: fuzzy {:?}", source.id))
                }
                Some(entry) if entry.strs.is_empty() || entry.strs.iter().any(String::is_empty) => {
                    problems.push(format!("{lang}: untranslated {:?}", source.id))
                }
                Some(entry) => {
                    let wanted = source.id.matches("{}").count();
                    for text in &entry.strs {
                        if text.matches("{}").count() != wanted {
                            problems.push(format!(
                                "{lang}: {:?} has not the {wanted} placeholder(s) {{}} of {:?}",
                                text, source.id
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{} problem(s), run scripts/i18n.sh update and translate:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

/// The windows added lately are in the catalogues, so the test above
/// covers them (they were shown in English with catalogues older than
/// the program).
#[test]
fn recent_windows_are_in_the_catalogues() {
    let template = parse(&read("po/zfs-toolbox.pot"));
    for id in [
        // Prometheus and Grafana: check, installation, repositories.
        "Prometheus and Grafana",
        "Install Prometheus and Grafana?",
        "Install…",
        "Install from the repositories…",
        "Install in containers…",
        "From the repositories (recommended)",
        "In containers",
        "Install them by hand",
        "Don't ask again: use ZFS Toolbox without Prometheus and Grafana",
        "This changes the installation of the system, as administrator (your password will be asked): ZFS Toolbox installs packages, changes their configuration and starts services.",
        "Every step is written to the audit log of the helper.",
        "Open Grafana anyway",
        // Administrator rights once per window.
        "Administrator rights active (Ctrl+L gives them back)",
        "Administrator rights given back: the next change will ask for the password.",
        // Choice of the language.
        "Language…",
    ] {
        assert!(
            template.contains_key(&(None, id.to_owned())),
            "not in po/zfs-toolbox.pot: {id:?}"
        );
    }
}
