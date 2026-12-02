# Changelog

All notable changes to ZFS Toolbox are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project
uses [semantic versioning](https://semver.org/).

## [Unreleased]

### Added

- *Create a dataset or zvol…* button on the Datasets page, and a **+** next
  to each pool: the form starts in the dataset last unfolded (or in that
  pool) and lets choose the parent among the filesystems where creating is
  allowed. In the TUI, key `n` in the Pools and Datasets sections, inside
  the selection, shown in the status bar and the help. The entry of the ⋮
  menu stays.
- `zfs send` and `zfs receive` by hand, in GTK and the TUI: *Send…* on a
  snapshot (full, incremental from an earlier snapshot chosen in a list or
  from a bookmark, with or without the snapshots in between, `-R`, raw `-w`
  by default for encrypted datasets, `-c`, `-L`, `-e`, `-p`, `-h`, or only
  the size estimate) to another dataset of the server, a dataset of
  another server of the list (through this computer), a host reached by
  the server's SSH keys, or a file on the server or on this computer;
  *Receive a stream…* on a dataset, from a file; receive options `-F`,
  `-u`, `-s`, `-o`, `-x`, `-d`/`-e`, `-h`. A window shows the progress,
  speed and time left and can stop the transfer; an interrupted transfer
  (`-s`) is shown on its dataset and can be resumed (token read on the
  target) or abandoned (`zfs receive -A`). Overwriting a target (`-F`) is
  sensitive and asks to type its name; sending raw data in clear, outside
  the server or to a file is explained in orange.
- Helper protocol 4: the request is one line, and transfers stream their
  data on the standard input and output and report on the standard error.
  Servers need the helper of the same version.

- Health alert on the space the datasets can really use: for each pool, the
  AVAIL of its root dataset (reservations of volumes counted as used), and
  for each dataset limited by its own `quota` or `refquota`. Warning at 80%
  and critical at 90% by default, set from GTK and the TUI; sent by e-mail,
  webhook and desktop notification.
- Exporter metrics `zfs_pool_available_bytes` and `zfs_space_used_ratio`,
  example Prometheus rules `ZfsSpaceLow` and `ZfsSpaceCritical`; the Grafana
  dashboard shows the usable space.

- Icon in the notification area while this desktop follows servers:
  closing the window keeps ZFS Toolbox there (and it starts there at
  login); its menu opens the window, or quits and stops the monitoring of
  this desktop. Needs a StatusNotifierItem host (on vanilla GNOME, the
  AppIndicator extension).
- Help on every property of pools, datasets, volumes and snapshots: what
  it is, its values, whether and how it can be changed and what a change
  can do. Tooltip and “ⓘ” popover in GTK, help panel under the property
  list of the TUI. One table (`zfs_core::propinfo`) serves both, and the
  texts are translated.
- Property changes (pencil next to each property, “Set a property…”)
  offer the known values in a list and show what the chosen value risks
  (data loss, unavailability even brief, remount, writes refused, cannot
  be undone, boot...). Changes at risk ask to type the name of the
  dataset or pool to confirm. Properties fixed at creation or import are
  greyed out with the reason.
- The property list shows the changeable properties first, then the
  read-only ones, each under a heading; sizes and dates are readable
  (exact value in the tooltip); “read-only” replaces the “-” origin.
- “Create a dataset…” offers every property that can be given at creation
  (including those fixed afterwards: volblocksize, casesensitivity,
  normalization, utf8only, encryption), by theme, as lists when the values
  can be listed (every compression level, block sizes...). Each chosen
  value is marked green, orange or red; a dangerous one makes the creation
  sensitive. Volumes: thin provisioning, volmode, snapdev. Encryption with
  a passphrase or a key file on the server. The terminal form scrolls and
  jumps to a value by its first letter.

### Changed

- `zfs set` and `zpool set` with a value that can lose data, make it
  unreachable or cannot be undone (`readonly=on`, `sync=disabled`,
  `canmount=off`, `mountpoint=none`, `volsize`, `feature@...=enabled`,
  `failmode=panic`, `sharenfs`...) are sensitive operations, in the helper
  too: a ticket number is asked when the site policy wants one.
- New windows are 1180 × 900 (fitted to smaller screens), and every page
  has room above and below its content.

- Quitting ZFS Toolbox (menu, Ctrl+Q or the icon) pauses the desktop
  notifications until it is opened again.
- The Pools page shows the space available to the datasets first, then the
  raw free space of the pool with what is set aside (reservations, space kept
  back by ZFS, RAIDZ parity).
- `zfs_toolbox_alert_since_timestamp_seconds` has a `dataset` label.
- The existing capacity alert is named the raw fill of the pool.

### Fixed

- The actions menu (⋮) sometimes did not open for a minute or two: the
  icon in the notification area was refreshed every 30 seconds from the
  window's thread, which waited for the panel over D-Bus. It is refreshed
  in the background now, and each menu is built before it opens.

## [0.1.0] - 2026-11-30

First version.

### Interfaces

- GTK4 + libadwaita application (`zfs-toolbox`), on this computer or driving
  remote servers over SSH.
- Terminal interface (`zfs-toolbox-tui`) with the same information and
  actions, for servers without a desktop or behind an administration
  bastion.
- English, French, German and Spanish; follows the system language and
  falls back to English.

### Monitoring

- Overview, pools and their layout, datasets and volumes, snapshots and
  holds, health (scrubs, device errors), ARC figures and module parameters.
- Complete property lists of pools, datasets, volumes and snapshots, with
  their source.
- On request: pool history, I/O statistics, ZFS events, bookmarks, space
  per user, group or project, delegated permissions, and the files changed
  since a snapshot (`zfs diff`), in a scrollable window.

### Actions

- Pools: create, destroy, import, export, scrub, trim, initialize,
  checkpoint, clear errors, add, remove, attach, detach, replace, online,
  offline, split, enable all features, new identifier, erase a ZFS label,
  set any property.
- Datasets and volumes: create (including encryption), destroy, rename,
  promote, mount, unmount, set and inherit any property, delegate and
  remove permissions (`zfs allow`).
- Snapshots and bookmarks: create, destroy, roll back, clone, hold, release,
  bookmark, compare.
- Encryption keys: load, unload, change.
- Module parameters: change now, and optionally at every boot through
  `/etc/modprobe.d/zfs-toolbox.conf`.

### Administration and security

- Configurable elevation per server: read-only, `zfs allow` delegation,
  polkit, restricted `sudo`, SSH forced command, root, or the site's own
  command. Unavailable actions are greyed out with the reason.
- Privileged helper (`zfs-toolbox-helper`) that knows a fixed list of
  operations, validates every name and runs `zfs`/`zpool` without a shell.
- Operations classed as read, standard or sensitive; the site policy can
  require a change ticket number. Every request is recorded in a JSON Lines
  audit log and in syslog.

### Automation

- Agent run by a systemd timer: scheduled snapshots with retention,
  replication (incremental, local or over SSH, raw for encrypted datasets)
  and job reports by e-mail or webhook.
- Health alerts (pool state, space, scrub age, device errors) with
  notification when they are resolved.
- Desktop notifications for the servers followed by the desktop.

### Declarative state

- Export of a server as YAML or as an Ansible playbook; plan (drift
  detection) and apply.

### Metrics

- Prometheus exporter (off by default, on 127.0.0.1:9811) and a Grafana
  dashboard, with a Docker Compose example.

### Packaging

- `.deb` (Debian 12+, Ubuntu 22.04+), `.rpm` (RHEL 9 and derivatives) and
  AppImage.

[Unreleased]: https://github.com/gillesmagneville/zfs-toolbox/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/gillesmagneville/zfs-toolbox/releases/tag/v0.1.0
