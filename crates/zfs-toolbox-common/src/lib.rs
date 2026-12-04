// SPDX-License-Identifier: GPL-3.0-only
//! Code shared by the GTK application and the terminal interface: the
//! translation set-up, every translated label and the catalog of actions. Keeping the labels here
//! guarantees that both interfaces show the same information in the same
//! words.

pub mod actions;
pub mod declarative;
pub mod desktop;
pub mod grafana;
pub mod i18n;
pub mod labels;
pub mod monitoring;
pub mod propinfo;
pub mod sendrecv;
pub mod tone;

/// Name of the gettext translation domain (`zfs-toolbox.mo`).
pub const GETTEXT_PACKAGE: &str = "zfs-toolbox";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
