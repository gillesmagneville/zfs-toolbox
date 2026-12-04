// SPDX-License-Identifier: GPL-3.0-only
//! Compiles the translations (po/<lang>.po) into
//! target/data/locale/<lang>/LC_MESSAGES/zfs-toolbox.mo at every build
//! where a .po changed, so that a build never runs or packages catalogues
//! older than its strings: windows added since the last
//! `scripts/i18n.sh build` would otherwise show in English.
//!
//! Needs msgfmt (GNU gettext); without it, only warns:
//! `scripts/i18n.sh build` remains the full step (data files too).

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("../..");
    let po = root.join("po");
    println!("cargo:rerun-if-changed={}", po.join("LINGUAS").display());
    let Ok(linguas) = std::fs::read_to_string(po.join("LINGUAS")) else {
        return;
    };
    let Some(target) = target_dir() else {
        return;
    };
    for lang in linguas.split_whitespace().filter(|l| !l.starts_with('#')) {
        let source = po.join(format!("{lang}.po"));
        println!("cargo:rerun-if-changed={}", source.display());
        let dir = target.join("data/locale").join(lang).join("LC_MESSAGES");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            println!("cargo:warning={}: {e}", dir.display());
            return;
        }
        let out = dir.join("zfs-toolbox.mo");
        match Command::new("msgfmt")
            .arg("--check")
            .arg("-o")
            .arg(&out)
            .arg(&source)
            .status()
        {
            Ok(status) if status.success() => {}
            Ok(status) => println!("cargo:warning=msgfmt {}: {status}", source.display()),
            Err(_) => {
                println!("cargo:warning=msgfmt (gettext) not found: translations not compiled, run scripts/i18n.sh build");
                return;
            }
        }
    }
}

/// The target directory of the workspace (target/, which cargo marks
/// with CACHEDIR.TAG), above build/<crate>/out of target/<profile> or
/// target/<triple>/<profile>.
fn target_dir() -> Option<PathBuf> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR")?);
    out.ancestors()
        .find(|d| d.join("CACHEDIR.TAG").is_file())
        .map(Path::to_path_buf)
}
