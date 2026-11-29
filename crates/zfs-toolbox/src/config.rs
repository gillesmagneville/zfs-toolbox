// SPDX-License-Identifier: GPL-3.0-only
//! Build-time and install-time settings.

use std::path::PathBuf;

/// Application identifier, used by GTK, the `.desktop` file and polkit.
pub const APP_ID: &str = "io.github.gillesmagneville.ZfsToolbox";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Installation directory of the helper, overridable at build time.
const LIBEXECDIR: &str = match option_env!("ZFS_TOOLBOX_LIBEXECDIR") {
    Some(dir) => dir,
    None => "/usr/libexec/zfs-toolbox",
};

/// Path of the privileged helper.
///
/// `ZFS_TOOLBOX_HELPER` overrides it for development. The helper still goes
/// through `pkexec` and polkit, so this grants no extra privilege.
pub fn helper_path() -> PathBuf {
    std::env::var_os("ZFS_TOOLBOX_HELPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(LIBEXECDIR).join("zfs-toolbox-helper"))
}
