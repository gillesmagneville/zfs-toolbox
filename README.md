# ZFS Toolbox

A native GTK4 desktop application to manage OpenZFS on Linux: pools, datasets,
snapshots and retention, replication (send/receive), disk health and scrubs,
mounting and native encryption keys.

Available in English, French, German and Spanish. The interface follows the
system language and falls back to English for any other language.

> **Status:** early development. The current version reads everything
> without administrator rights: pools and their layout, datasets and
> volumes, encryption and key locations, snapshots and holds, scrubs and
> device errors, and the complete property lists. Changes (creating,
> mounting, loading keys, replication...) arrive in the next versions.

## Ways of working

Every piece of information and every action is available in all modes:

- **GTK application** (`zfs-toolbox`) on the computer that holds the pools;
- **GTK application driving remote servers over SSH**;
- **terminal interface** (`zfs-toolbox-tui`), for servers without a
  desktop or reached through an administration bastion.

Servers are listed in `/etc/zfs-toolbox/servers.toml` (for every user) and
`~/.config/zfs-toolbox/servers.toml` (your own list); see
[`data/examples/servers.toml`](data/examples/servers.toml). Each server
says how administrator rights are obtained for changes: none (read-only),
`zfs allow` delegation, `sudo` restricted to the helper, an SSH account
with a forced command, polkit, or the site's own command.

```sh
zfs-toolbox-tui --list-servers
zfs-toolbox-tui --server nas
```

## Supported systems

| Family | Minimum version | Package |
| --- | --- | --- |
| Debian, Ubuntu and derivatives | Debian 12, Ubuntu 22.04 | `.deb` |
| Red Hat, Rocky, Alma and derivatives | 9 (with EPEL) | `.rpm` |
| Any recent distribution | glibc 2.35 | AppImage |

OpenZFS itself must be installed (`zfsutils-linux` on Debian and Ubuntu,
`zfs` on Red Hat). The minimum versions are GTK 4.4, libadwaita 1.1 and
Pango 1.46.

The AppImage contains the application only. Administrator actions need the
helper and its polkit rule, which are installed by the `.deb` and `.rpm`
packages.

## Architecture

```
crates/
  zfs-core/            Library independent of any interface: runs
                       `zfs`/`zpool` locally or over SSH in script mode
                       (-H -p), parses their output, validates names, reads
                       the server lists and defines the helper protocol.
                       Unit-tested.
  zfs-toolbox-common/  Translations and labels shared by both interfaces.
  zfs-toolbox/         The GTK4 + libadwaita application. Runs as the user.
  zfs-toolbox-tui/     The terminal interface (ratatui).
  zfs-toolbox-helper/  Privileged helper (pkexec, sudo or forced command).
data/                  .desktop, AppStream metainfo, polkit rule, icon.
po/                    Translations (gettext).
packaging/             AppImage build script.
```

Reading the state of ZFS needs no administrator rights and never touches the
content of the data (no `zfs diff`, no `zpool status -v`). Every change goes
through `zfs-toolbox-helper`. The application sends one JSON request on the
helper's standard input. The helper only knows a fixed list of operations,
validates every name and runs `zfs`/`zpool` without a shell.

Operations are classed as *read*, *standard* or *sensitive* (destroy,
rollback, key changes...). The site policy
(`/etc/zfs-toolbox/helper.toml`, see
[`data/examples/helper.toml`](data/examples/helper.toml)) can require a
change ticket number for sensitive operations or for every change. Every
request, accepted or refused, is recorded in
`/var/log/zfs-toolbox/audit.log` (JSON Lines: time, operator, channel,
operation, class, targets, ticket, outcome) and sent to syslog (`authpriv`).

## Building

Dependencies on Debian and Ubuntu:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev gettext
```

On Red Hat 9 and derivatives:

```sh
sudo dnf install epel-release && sudo dnf config-manager --set-enabled crb
sudo dnf install gcc pkgconf-pkg-config gtk4-devel libadwaita-devel gettext
```

Then install Rust with [rustup](https://rustup.rs) and run:

```sh
cargo build --release --workspace
scripts/i18n.sh build                    # translations and data files
ZFS_TOOLBOX_LOCALEDIR=target/data/locale \
ZFS_TOOLBOX_HELPER=$PWD/target/release/zfs-toolbox-helper \
  target/release/zfs-toolbox
```

Packages (also built by the CI on every push):

```sh
cargo deb -p zfs-toolbox --no-build             # needs cargo-deb
cargo generate-rpm -p crates/zfs-toolbox        # needs cargo-generate-rpm
packaging/appimage/build.sh
```

Pushing a `v*` tag publishes the three packages as a GitHub release.

## Translations

Source strings are in English, in the code and in `data/*.in`.

- `scripts/i18n.sh update` extracts the strings into `po/zfs-toolbox.pot` and
  merges them into `po/fr.po`, `po/de.po` and `po/es.po`.
- `scripts/i18n.sh check` fails when a string is missing or fuzzy in any
  language. The CI runs it.

In Rust, keep translatable strings on a single line, in `gettext("…")`,
`ngettext("…", "…", n)` or `gettext_f("… {} …", &[…])`.

To add a language, add its code to `po/LINGUAS`, run
`scripts/i18n.sh update`, translate the new `po/<code>.po` and add the `.mo`
file to the package lists in `crates/zfs-toolbox/Cargo.toml`.

## License

ZFS Toolbox is free software, released under the
[GNU General Public License v3.0 only](LICENSE).
