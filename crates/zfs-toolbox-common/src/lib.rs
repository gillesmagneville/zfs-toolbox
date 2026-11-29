// SPDX-License-Identifier: GPL-3.0-only
//! Code shared by the GTK application and the terminal interface: the
//! translation set-up and every translated label. Keeping the labels here
//! guarantees that both interfaces show the same information in the same
//! words.

pub mod i18n;
pub mod labels;

/// Name of the gettext translation domain (`zfs-toolbox.mo`).
pub const GETTEXT_PACKAGE: &str = "zfs-toolbox";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
