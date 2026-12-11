# Changelog

All notable changes to ZFS Toolbox are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project
uses [semantic versioning](https://semver.org/).

## [Unreleased]

## [1.3.4] - 2026-12-11

Quitting ZFS Toolbox keeps the desktop notifications; a separate entry
stops them.

### Changed

- Quitting ZFS Toolbox (Quit in the main menu or the menu of the
  notification area icon, Ctrl+Q) now keeps the desktop notifications:
  the user timer goes on checking the followed servers and ZFS Toolbox
  comes back in the notification area at login. A new entry, "Quit and
  stop the desktop notifications", in both menus while this desktop
  follows servers, pauses them until ZFS Toolbox is opened again, as
  quitting did before. The help says that the agents and the metrics
  exporters of the servers keep running in every case: they are system
  services that ZFS Toolbox never stops when it quits.

## [1.3.3] - 2026-12-09

Every configuration window opens with the focus on its first input and
Enter validates it, and the "About ZFS Toolbox" window has a single page
with the credits below the license text.

### Changed

- Every window that applies a setting or changes a property (actions,
  creating a dataset, zvol or pool, changing a property, send/receive,
  schedules, settings, metrics, Grafana, installations, the plan of a
  configuration file, messages) opens with the focus on its first input,
  and Enter validates it. What has to be typed comes first: the first
  text field (the value of a property, the name of a new dataset), else
  the typed confirmation of a dangerous operation, then the first choice
  or switch, then the ticket number. Enter goes through the validation
  button and its checks: a missing typed confirmation or ticket number
  shows its error and moves the focus to that field, and nothing happens
  while the button is disabled. Enter keeps its own meaning on the other
  buttons (Cancel, Copy, ⓘ), in an open list of choices and in text on
  several lines. Progress windows (send/receive, installations) keep
  Enter from stopping the work. A test checks that every window of the
  GTK application has these keys. In the terminal interface, a form
  without a text field opens on the typed confirmation, and a missing
  confirmation or ticket number moves the cursor to it.
- The "About ZFS Toolbox" window has a single page: the "Credits" tab is
  gone, and below "This program comes with absolutely no warranty" it
  shows, centred, "Developed by Gilles MAGNEVILLE", "Designed with the
  help of Claude.ai (Anthropic)" (Claude.ai links to https://claude.ai,
  in orange) and "Distributed under the GNU GPL v3 license", translated
  into French, German and Spanish.

## [1.3.2] - 2026-12-07

Datasets whose mount point has an accented character can be mounted, the
creation forms recommend formD as Unicode normalization (and "Create a
pool" offers utf8only and normalization), and the lists of choices no
longer show "&amp;apos;" instead of an apostrophe. The README screenshots
are retaken from version 1.3.1.

### Added

- Creating a dataset or a pool: the Unicode normalization of file names
  recommends formD. Its list says what each value means (formD:
  decomposed, recommended; formC: composed; formKC and formKD:
  compatibility, avoid; none: no normalization), the help under the field
  says formD goes with utf8only=on and that both are fixed at creation,
  and the mark next to it explains why none (look-alike names) or formKC
  and formKD (different characters merged) are not advised. utf8only=on
  without a normalization advises formD. A normalization with
  utf8only=off is refused before running, as ZFS would refuse it.
  "Create a pool" now offers utf8only and normalization for the root
  dataset (`zpool create -O`), the only time they can be chosen for it.

### Fixed

- The lists of choices of the forms (for example the Files section of the
  dataset properties) showed “Date d&amp;apos;accès” instead of “Date d'accès”
  with libadwaita 1.2 and later, which shows their titles as plain text: the
  application now makes them read markup like its other rows. The messages
  at the bottom of the window, the Prometheus and Grafana choice and the
  installation steps escape their text too, so a “&” or a “<” in a path or an
  error no longer hides them. A test fails if a translation or a source
  holds an entity such as `&amp;apos;`.
- A dataset whose mount point has an accented or other non-ASCII character
  (such as `/home/gilles/Photos-classées`) can be mounted: `zfs` and
  `zpool` now run with the `C.UTF-8` locale instead of `C`, locally, through
  the helper, by the agent and over SSH. Before, `zfs` failed with "failed
  to create mountpoint: Invalid or incomplete multibyte or wide character".
  Messages and numbers stay in the plain format that the program reads.

### Changed

- README (English and French): the screenshots are retaken from version
  1.3.1, in the dark theme, with consistent example data.

## [1.3.1] - 2026-12-06

The installation of Prometheus and Grafana shows its progress live, no
longer stops on a broken third-party APT repository, and starts the
exporter so that Grafana no longer shows only "No data". The README links
and checksums point to the 1.3.0 packages.

### Added

- The installation of Prometheus and Grafana, from the repositories or in
  containers (with Podman when it is missing), shows its progress: each step
  (repositories, update of the package lists, packages, Prometheus, Grafana,
  exporter, services, containers) is marked as running, done, not needed or
  failed, and the lines of apt-get, dnf, Podman or Docker appear as they
  come. In the window, the output and then the result are in the same
  window; in the terminal interface, on the terminal, with the marked steps
  at the top of the result. The helper reports them on its standard error
  (`ZTB-STAGE`, `ZTB-LOG` lines); the protocol is unchanged.

### Fixed

- Grafana showed only "No data" after *Install from the repositories…*
  when the exporter had been set up once and stopped since: its
  configuration was still there, so the installation did not start it,
  and Prometheus had nothing to read. The installation now starts the
  exporter when it is not enabled at boot (keeping its configured
  address), restarts it when it is enabled but not running, and adds the
  Prometheus job at the address where the exporter really serves
  (`0.0.0.0` and `[::]` are read on the loopback) instead of always
  127.0.0.1:9811. The confirmation and the result say what happens to the
  exporter.
- Installing Prometheus and Grafana (or Podman) from the repositories no
  longer stops when `apt-get update` cannot read a third-party repository
  that has nothing to do with them (for example a PPA without a release for
  this version of Ubuntu, answering 404). APT updates the other
  repositories, the installation goes on with them, and the result names
  each repository that could not be read, the file that declares it and the
  command that disables it; ZFS Toolbox does not change it. When Grafana
  Labs' repository is the one that cannot be read, Grafana is left out and
  this is said. Any other failure of `apt-get update` still stops the
  installation.
- A failed administrator command now says “The command failed.” instead of
  “The ZFS command failed.”, which was wrong for APT, DNF or systemctl.

## [1.3.0] - 2026-12-05

New features: Prometheus and Grafana are installed from the repositories
or in containers, each choice with its warning and its own commands;
Podman is installed when missing. Fixed the installations not offered by
the start-up check. The README was rewritten, in English and French.

### Changed

- Installation of Prometheus and Grafana: two clear choices, *Install
  from the repositories…* and *Install in containers…*. Each opens with a
  one-sentence warning of what changes in the system (repository and key
  added, packages, configuration files with a copy kept, services), then
  the details, to confirm, and has its own *Copy the commands* (the
  commands of that choice only, no longer both mixed). The installation
  from the repositories adds the missing repository (Grafana Labs or
  EPEL) itself, as listed in its confirmation, instead of a separate
  action.
- Installation in containers without a Compose tool: Podman is installed
  first, as administrator through the helper (new operation
  `container-tool-install`; `podman`, `uidmap`, `podman-compose`, EPEL on
  RHEL after confirmation), then the stack starts as the user. With
  Podman, the containers start again at each login
  (`podman-restart.service` of the user, `restart: always`), and the
  images are named in full (`docker.io/…`) so that Podman never asks
  which registry to use. The helper keeps protocol 4: the new operation
  only goes to the helper of this computer.

### Fixed

- The window shown at start-up when Prometheus or Grafana is missing only
  offered to copy commands: the check ended before the pages of this
  computer were loaded, so the installations were not offered. They are
  now always offered (greyed with the reason when this computer cannot
  install them, for example without the helper).

### Documentation

- The README was rewritten in the layout of Planche-Contact (icon,
  badges, download links and checksums, features, comparison,
  screenshots of the current version, history of the versions, then the
  user guide), and now has a French version (README.fr.md), reached from
  the flag at the top.

## [1.2.0] - 2026-12-04

New feature: the choice of the language of the interface. Fixed windows
shown in English because of older translation catalogues.

### Added

- Choice of the language: *Language…* in the main menu of the window, `L`
  in the terminal interface. Automatic (the language of the system,
  English when it is not translated), Français, English, Deutsch or
  Español, kept per user in `~/.config/zfs-toolbox/language.toml` and
  applied at the next start (also to the desktop notifications), even
  when the system runs in the C locale.

### Fixed

- Windows added since the last translation build (installation of
  Prometheus and Grafana, repositories, administrator rights) showed in
  English: a build run from `target/`, or packaged without running
  `scripts/i18n.sh build` again, used older catalogues. Every build now
  compiles the translations and a program run from `target/` reads them.
  Errors of reading a server (OpenZFS missing, SSH connection failed…)
  are translated too. `cargo test` checks that every string is translated
  in every language.

## [1.1.0] - 2026-12-04

New features: the administrator password asked once per window,
Grafana from the Health page and the notification area, checking
Prometheus and Grafana and installing them from the packages of the
system, staying in the notification area when the window is closed, and
starting in the notification area only.

### Added

- The administrator password is asked once per window: the first change
  on this computer starts an administrator session
  (`zfs-toolbox-helper --session`, through `pkexec`), which then starts
  the helper for every later change, transfers included, without asking
  again. The rights are given back when the window is closed (or hidden
  in the notification area), with the *Administrator* button of the
  header bar, when the screen is locked, or after 30 minutes without any
  change; in the terminal interface, when it quits or with Ctrl+L. The
  password is never seen nor kept by the application; every request is
  still checked and audited (channel `pkexec-session`), and sensitive
  operations keep their typed confirmation and ticket number. A site can
  turn sessions off with `admin_session = false` in
  `/etc/zfs-toolbox/helper.toml`. Remote servers are unchanged (they
  never ask for a password).
- Closing the window while this desktop follows no server now offers to
  stay in the notification area: “Follow and stay there” follows the
  server shown (its problems are notified on this desktop) and keeps
  ZFS Toolbox in the top bar; “Quit” closes as before; “Don't ask
  again” is remembered. Until now the icon only appeared once “Show on
  this desktop” had been chosen on the Automation page, which was easy
  to miss.
- Health page: a *Grafana* row with an *Open Grafana* button opens the
  ZFS Toolbox dashboard of the server in the browser, filtered on its
  instance when one is set. Its “⋮” menu sets the address of Grafana
  (for every server) and the instance of this server, stored in
  `~/.config/zfs-toolbox/grafana.toml` (an administrator can set them in
  `/etc/zfs-toolbox/grafana.toml`), and saves the dashboard. Without an
  address, the button asks for it. In the terminal interface, the same
  row and actions are at the top of Health: the browser opens when there
  is a graphical session, otherwise the address is shown to copy.
- Prometheus and Grafana are checked when the window opens and before
  Grafana is opened: when one of them does not answer, a dialog says so
  (the metrics cannot be viewed) and offers *Install Prometheus and
  Grafana…*; it has *Don't ask again* for those who use ZFS Toolbox
  without them. They are installed from the packages of the system, as
  administrator through the helper of this computer (polkit or the
  elevation set for it): `apt-get` on Debian and Ubuntu, `dnf` on RHEL 9
  and derivatives. On Debian and Ubuntu Grafana is only in Grafana Labs'
  repository, and on RHEL Prometheus only in EPEL: when it is missing,
  *Add the repository of Grafana Labs and install…* (or *Add EPEL and
  install…*) adds it first, as a sensitive operation, after a
  confirmation that gives its address, the files written and the
  fingerprint of Grafana Labs' key; the downloaded key is refused if its
  fingerprint differs. The APT source is
  `/etc/apt/sources.list.d/grafana.sources`, in the deb822 format.
  Refusing that confirmation leaves that package out and gives the
  commands to add its repository yourself. The installation adds a
  `zfs-toolbox` scrape job and the alerting rules to
  `/etc/prometheus/prometheus.yml` (a copy is saved first, the result is
  checked with `promtool` and put back when rejected), provisions a data
  source and the ZFS Toolbox dashboard in Grafana, makes a Grafana
  installed now listen on 127.0.0.1 only, starts the exporter when it is
  not set up, and enables and restarts the services. The confirmation
  lists every package, file and service; the result says what was done.
  As a secondary option, *Install in containers instead…* installs the
  example stack as your user with Podman or Docker Compose in
  `~/zfs-monitoring`. The start-up check can also be turned off with
  *Grafana address…*, which also sets the address of Prometheus. Same
  check and actions in the terminal interface (*Check Prometheus and
  Grafana*, *Install Prometheus and Grafana…*). The helper keeps
  protocol 4: the new operations only go to the helper of this computer.
- The menu of the icon in the notification area has *Open Grafana*
  (dashboard of every server), with the same check.
- *Start-up…* in the menu of *Desktop notifications* (Automation page):
  ZFS Toolbox can start in the notification area only, without its
  window, when this desktop follows a server; without a notification
  area, the window opens after a few seconds.

### Fixed

- Full-page messages no longer show escaped characters in their title
  (“OpenZFS n&apos;est pas installé” in French).

## [1.0.1] - 2026-12-03

Corrective version: the Actions menus, the window with many snapshots,
the Datasets and Health pages, and the `.deb` version.

### Fixed

- The Health page no longer says that some points need attention (in
  orange) without showing any: the space of each pool (available to the
  datasets, raw fill), which counts in that summary and in the dot of
  the sidebar, is now shown there with its colour, and a scrub older
  than the scrub limit gives its age. Same fix in the terminal interface.
- Datasets page: the “⋮” buttons stay aligned in one column; the
  “Key not loaded” and “Quota nearly reached” badges are shown to their
  left.
- The “⋮” Actions menus open at once again: each button now keeps one
  menu for its whole life, laid out with the page, and only its content
  is made again at each opening. A new menu given to the button at each
  opening was at times shown on screen only much later (up to a minute).
  Long menus scroll beyond half the window's height.
- The window no longer freezes on servers with many snapshots (the
  “⋮” Actions menus took a minute or more to open): the earlier
  snapshots offered by each snapshot's send form were looked up again
  for every snapshot (quadratic), and are now read once and shared. The
  snapshots of a dataset are shown when it is unfolded. Same fix in the
  terminal interface.
- Nothing slow runs in the window's thread any more: the icon of the
  notification area is started and stopped in the background, and the
  state of desktop notifications (`systemctl`, `gdbus`) is read with the
  server's status.

### Added

- `ZFS_TOOLBOX_TIMING=1 zfs-toolbox` writes a timing log to the standard
  error: the duration of each step (reading the server, each page, each
  actions menu) and every time the window stops answering, with what it
  was doing.

### Changed

- The `.deb` package no longer has a Debian revision: its version is the
  project's version (`zfs-toolbox_1.0.1_amd64.deb`, not `1.0.1-1`), as for
  any native package.

## [1.0.0] - 2026-12-02

First stable version. The 0.1.0 version was never published: everything
it contained is listed here.

### Interfaces

- GTK4 + libadwaita application (`zfs-toolbox`), on this computer or driving
  remote servers over SSH.
- Terminal interface (`zfs-toolbox-tui`) with the same information and
  actions, for servers without a desktop or behind an administration
  bastion.
- English, French, German and Spanish; follows the system language and
  falls back to English.
- State colours: health, errors, usable space (against the alert limits),
  scrub age and risky property values are shown neutral, green, orange or
  red, as badges, stripes and gauges in GTK (light and dark themes) and as
  ✔ ▲ ✖ with colours in the terminal.
- Icon in the notification area while this desktop follows servers:
  closing the window keeps ZFS Toolbox there (and it starts there at
  login); its menu opens the window, or quits and pauses the desktop
  notifications until it is opened again. Needs a StatusNotifierItem host
  (on vanilla GNOME, the AppIndicator extension).

### Monitoring

- Overview, pools and their layout, datasets and volumes, snapshots and
  holds, health (scrubs, device errors), ARC figures and module parameters.
- The Pools page shows the space available to the datasets first, then the
  raw free space of the pool with what is set aside (reservations, space
  kept back by ZFS, RAIDZ parity).
- Complete property lists of pools, datasets, volumes and snapshots: the
  changeable properties first, then the read-only ones, with their source
  and readable sizes and dates (exact value in the tooltip).
- Help on every property: what it is, its values, whether and how it can
  be changed and what a change can do (tooltip and “ⓘ” in GTK, help panel
  in the terminal).
- On request: pool history, I/O statistics, ZFS events, bookmarks, space
  per user, group or project, delegated permissions, and the files changed
  since a snapshot (`zfs diff`), in a scrollable window.

### Actions

- Pools: create, destroy, import, export, scrub, trim, initialize,
  checkpoint, clear errors, add, remove, attach, detach, replace, online,
  offline, split, enable all features, new identifier, erase a ZFS label,
  set any property.
- Datasets and volumes: create from a button on the Datasets page (or a
  **+** next to each pool, key `n` in the terminal), with every property
  that can be given at creation, by theme and as lists of choices
  (compression levels, block sizes, encryption, thin provisioning,
  `volmode`, `snapdev`...), each chosen value marked green, orange or red.
  Also destroy, rename, promote, mount, unmount, set and inherit any
  property, delegate and remove permissions (`zfs allow`).
- Property changes offer the known values in a list and say what the chosen
  value risks (data loss, unavailability, remount, writes refused, cannot
  be undone, boot...); risky changes ask to type the name of the dataset or
  pool. Properties fixed at creation or import are greyed out with the
  reason.
- Snapshots and bookmarks: create, destroy, roll back, clone, hold, release,
  bookmark, compare.
- Send and receive by hand: full or incremental (from a snapshot or a
  bookmark), replication streams, raw sends of encrypted datasets, size
  estimate; to another dataset of the server, a dataset of another server
  of the list (through this computer), a host over the server's SSH, or a
  file; receive from a file. A window shows progress, speed and time left
  and can stop the transfer; interrupted transfers can be resumed or
  abandoned. Overwriting a target (`receive -F`) asks to type its name.
- Encryption keys: load, unload, change.
- Module parameters: change now, and optionally at every boot through
  `/etc/modprobe.d/zfs-toolbox.conf`.

### Administration and security

- Configurable elevation per server: read-only, `zfs allow` delegation,
  polkit, restricted `sudo`, SSH forced command, root, or the site's own
  command. Unavailable actions are greyed out with the reason.
- Privileged helper (`zfs-toolbox-helper`, protocol 4) that knows a fixed
  list of operations, validates every name and runs `zfs`/`zpool` without
  a shell. Remote servers need the helper of the same version.
- Operations classed as read, standard or sensitive; a property value that
  can lose data, make it unreachable or cannot be undone makes `zfs set`,
  `zpool set` and creation sensitive. The site policy can require a change
  ticket number. Every request is recorded in a JSON Lines audit log and in
  syslog.

### Automation

- Agent run by a systemd timer: scheduled snapshots with retention,
  replication (incremental, local or over SSH, raw for encrypted datasets)
  and job reports by e-mail or webhook.
- Health alerts (pool state, raw pool fill, usable space of each pool and
  of each dataset limited by its own quota, scrub age, device errors) by
  e-mail and webhook, with notification when they are resolved. Usable
  space warns at 80% and is critical at 90% by default.
- Desktop notifications for the servers followed by the desktop (remote
  servers are polled over SSH).

### Declarative state

- Export of a server as YAML or as an Ansible playbook; plan (drift
  detection) and apply.

### Metrics

- Prometheus exporter (off by default, on 127.0.0.1:9811) with usable-space
  metrics, example alert rules, a Grafana dashboard and a Docker Compose
  example.

### Packaging

- `.deb` (Debian 12+, Ubuntu 22.04+), `.rpm` (RHEL 9 and derivatives) and
  AppImage. The AppImage cannot run the privileged helper: changes on this
  computer need the `.deb` or `.rpm`.

[Unreleased]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.3.4...HEAD
[1.3.4]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.3.3...v1.3.4
[1.3.3]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.3.2...v1.3.3
[1.3.2]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.3.1...v1.3.2
[1.3.1]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.3.0...v1.3.1
[1.3.0]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.0.1...v1.1.0
[1.0.1]: https://github.com/gillesmagneville/zfs-toolbox/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/gillesmagneville/zfs-toolbox/releases/tag/v1.0.0
