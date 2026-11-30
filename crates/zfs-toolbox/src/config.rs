// SPDX-License-Identifier: GPL-3.0-only
//! Build-time and install-time settings.

/// Application identifier, used by GTK, the `.desktop` file and polkit.
pub const APP_ID: &str = "io.github.gillesmagneville.ZfsToolbox";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
