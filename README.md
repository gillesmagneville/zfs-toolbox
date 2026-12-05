# ZFS Toolbox

A native GTK4 desktop application to manage OpenZFS on Linux: pools, datasets,
snapshots and retention, replication (send/receive), disk health and scrubs,
mounting and native encryption keys.

Available in English, French, German and Spanish. The interface follows the
system language and falls back to English for any other language.

> **Status:** version 1.2.0, see [CHANGELOG.md](CHANGELOG.md).
> The application reads everything without administrator rights (pools and
> their layout, datasets and volumes, encryption, snapshots and holds,
> scrubs and device errors, the complete property lists, ARC figures and
> module parameters) and makes changes: pools (create, import, export,
> scrub, trim, initialize, checkpoint, add, attach, replace, split,
> online/offline, upgrade, new identifier...), datasets and volumes
> (create, encrypt, rename, promote, set and inherit any property, mount,
> delegated permissions), snapshots and bookmarks (create, destroy, roll
> back, clone, hold, compare), encryption keys and module parameters (now
> or at every boot). It shows the history, I/O statistics and events of the
> pools and the space used per user, group or project, automates scheduled
> snapshots with retention, replication and notifications, exports the
> state of a server to compare it or apply it again (YAML, Ansible), and
> serves its metrics to Prometheus. [docs/coverage.md](docs/coverage.md)
> lists which OpenZFS commands and settings are covered.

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
with a forced command, polkit, running as root (`direct`), or the site's
own command.

The application checks what each server allows when it connects. Actions
that cannot run are shown greyed out with the reason: read-only server,
`sudo` rule missing, helper not installed, or the `zfs allow` permission
you lack on that dataset. The overview page sums this up and has a button
to test the helper.

| Elevation | How changes run |
| --- | --- |
| `none` | Read-only. |
| `zfs-allow` | `zfs` runs as you, within what `zfs allow` delegates. Pools, mounting and module parameters stay out of reach. Recorded in `~/.local/state/zfs-toolbox/audit.log`. |
| `polkit` | `pkexec zfs-toolbox-helper` (this computer only; asks for the administrator password). |
| `sudo-helper` | `sudo -n zfs-toolbox-helper`; needs a `NOPASSWD` rule for the helper only (see below). |
| `forced-command` | SSH account whose `authorized_keys` forces the helper. |
| `direct` | You are root: the helper runs directly. |
| `custom` | `elevation_command` followed by the helper. |

Example `sudo` rule (`/etc/sudoers.d/zfs-toolbox`):

```
%zfsadmins ALL=(root) NOPASSWD: /usr/libexec/zfs-toolbox/zfs-toolbox-helper
```

```sh
zfs-toolbox-tui --list-servers
zfs-toolbox-tui --server nas
```

## Module parameters

The Tuning page lists every parameter of the ZFS kernel module with its
current value. A change applies at once; tick *Also at every boot* to also
write it to `/etc/modprobe.d/zfs-toolbox.conf` (one `options zfs` line per
parameter, the file belongs to ZFS Toolbox). When the root file system is
on ZFS, rebuild the initramfs afterwards (`update-initramfs -u` or
`dracut -f`) so that the value is used before the pool is imported.

## Automation

Scheduled snapshots, their retention and replications are run on each
server by `zfs-toolbox-agent`, started every 15 minutes by
`zfs-toolbox-agent.timer` (enabled by the `.deb` and `.rpm` packages). They
keep running when no interface is open. They are set up from the
*Automation* page (GTK) or tab (terminal), or from the menu of a dataset,
and stored in `/etc/zfs-toolbox/automation.toml` (see
[`data/examples/automation.toml`](data/examples/automation.toml)).

- **Snapshots**: `ztb-YYYY-MM-DD_HHMM` (UTC) at the chosen frequency.
  Retention keeps the last *n* snapshots, then the newest of each of the
  last hours, days, weeks, months and years. It only removes the agent's
  own `ztb-…` snapshots, never held ones.
- **Replication**: `zfs send | zfs receive -s -u`, to a dataset on the same
  server or over SSH (as root, with a dedicated key). The first transfer is
  full, then incremental (`-I`). Interrupted transfers resume. Encrypted
  datasets are sent raw by default, so the target never needs the key. A
  hold (`ztb-repl-<name>`) keeps the base snapshot on the source, and the
  target has its own retention.
- **Health alerts**: at every run, even when no job is configured, the
  agent checks every pool: not ONLINE, read/write/checksum errors on a disk
  or data errors, raw fill of the pool above a limit (80% by default),
  space really usable by the datasets running low (warning at 80%,
  critical at 90% by default), last scrub older than a limit (35 days by
  default). The usable space is the AVAIL of the pool's root dataset, so
  reservations (thick volumes, `refreservation`) count as used; datasets
  limited by their own `quota` or `refquota` are checked too. A problem is notified when it
  appears and when it is resolved. Turning a check off is a sensitive
  change.
- **Notification area**: while this desktop follows servers, closing the
  window only closes the window: ZFS Toolbox stays in the notification
  area (StatusNotifierItem) and starts there at login. A click on its icon
  opens the window; the right-click menu opens it, or quits and stops the
  monitoring of this desktop (until ZFS Toolbox is opened again; the
  agents on the servers keep running). The icon needs a StatusNotifierItem
  host: KDE, Xfce, Cinnamon, MATE and Ubuntu have one; on other GNOME
  systems, install and enable the AppIndicator extension
  (`gnome-shell-extension-appindicator`). Without one, closing the window
  quits the application and the notifications keep coming.
- **Notifications**: by e-mail (the server's `sendmail`) and to a webhook
  (JSON; the URL is kept in `/etc/zfs-toolbox/webhook`, mode 0600), when a
  job fails or works again and when a health problem appears or is
  resolved, or after every run. *Send a test message* checks the chain.

What the agent did last is in `/var/lib/zfs-toolbox/agent-state.json`,
shown by both interfaces. Each run is also recorded in the journal and in the
audit log (`via: agent`). `zfs-toolbox-agent --dry-run` shows what would be
done.

### Desktop notifications

A desktop notification only makes sense on the computer you sit at, so it
is set up there, per user, and never on the servers. In the *Desktop
notifications* group of the *Automation* page (or tab 7 of the terminal
interface), *Show on this desktop* adds the server shown to
`~/.config/zfs-toolbox/notify.toml` and enables the user timer
`zfs-toolbox-notify.timer`. Every 5 minutes, even with the application
closed, it runs `zfs-toolbox-tui notify`, which reads the agent's state of
each followed server (this computer directly, remote servers over SSH, with
the same `servers.toml` entries and keys as the application) and shows a
notification (`notify-send`, or D-Bus through `gdbus`) when a job fails, a
health problem appears, a server becomes unreachable, or one of these is
resolved. The SSH key must be usable without a prompt from the user's
systemd session (a key in the desktop's SSH agent, or a dedicated key).

Over a plain SSH or console session, where there is no desktop, the
actions are greyed out with the reason: follow the servers from the
desktop instead, or rely on e-mail and the webhook.

## Declarative state

The *Configuration* page (GTK) or tab (terminal) exports a server as a YAML
file: its pools, its datasets and volumes with their local properties, and
its automation. Keep the file in version control, compare it with the
server later to see what drifted, or apply it to another server. See
[`data/examples/state.yaml`](data/examples/state.yaml).

Comparing a file with a server shows a plan before anything changes:
datasets to create, properties to set or to give back to inheritance,
automation to update. Only the datasets listed in the file are managed:
the others are listed and left alone, and nothing is ever destroyed. What
can only be chosen when a dataset is created (encryption, case
sensitivity...) is listed as a step to do by hand. Applying the plan goes
through the helper like any other change, with the same ticket number and
audit log.

The same is available from the command line, for scripts and GitOps
pipelines:

```sh
zfs-toolbox-tui --server nas export -o nas.yaml       # or --ansible
zfs-toolbox-tui --server nas plan nas.yaml            # exit code 2 on drift
zfs-toolbox-tui --server nas apply nas.yaml --ticket CHG-1234 --yes
```

The Ansible export is a playbook using the `community.general.zfs`
module, for sites that already deploy with Ansible.

## Metrics

`zfs-toolbox-exporter` serves the state of a server in the Prometheus text
format: pool size, use, fragmentation and health, device errors, scrubs
and resilvers (state, progress, end, errors), datasets (space, mounted,
encryption key), snapshot count and newest snapshot per dataset, ARC and
L2ARC, and the agent's jobs (last run, last success, result). It runs
without administrator rights (`DynamicUser`) and reads ZFS at most every
10 seconds whatever the number of scrapers.

The exporter is installed but off. Start it from the *Metrics* group of
the *Automation* page (GTK) or tab (terminal): it listens on
`127.0.0.1:9811` by default, so that only the server itself (a reverse
proxy, node_exporter) can read it. Listening on another address, such as
`0.0.0.0:9811`, reveals the layout of the server to the network and is
classed as a sensitive change, like stopping the exporter. The address is
kept in `/etc/zfs-toolbox/exporter.toml`.

```sh
zfs-toolbox-tui --server nas metrics            # print the metrics of any server
/usr/libexec/zfs-toolbox/zfs-toolbox-exporter --textfile \
    /var/lib/prometheus/node-exporter/zfs.prom  # for node_exporter, from a timer
```

[`data/examples/prometheus-alerts.yml`](data/examples/prometheus-alerts.yml)
has alerting rules: pool not online, device or data errors, pool almost
full (raw), usable space low (`zfs_space_used_ratio`, warning and
critical), scrub older than 35 days, failing or late snapshot and replication
jobs. The problems found by the agent's health checks are exported too
(`zfs_toolbox_alerts_active`, `zfs_toolbox_alert_since_timestamp_seconds`).

### Grafana

[`data/grafana/zfs-toolbox-dashboard.json`](data/grafana/zfs-toolbox-dashboard.json)
(installed in `/usr/share/zfs-toolbox/grafana/`) is a dashboard for these
metrics: overview (ZFS readable, pools not online, disk errors, fullest
pool, health alerts, failed jobs), pool space, state and fragmentation,
days since the last scrub, disk errors, scrub progress, largest datasets,
snapshot age and count, ARC size and hit ratio, jobs and active alerts. It
asks for the Prometheus data source and lets you pick one or several
servers. Import it in Grafana (*Dashboards → New → Import*), or save it
from the menu of the *Metrics* group (*Save the Grafana dashboard…*) or
with `zfs-toolbox-tui grafana -o FILE`.

Once Grafana is running, the *Grafana* row at the top of the *Health*
page opens the dashboard in the browser (*Open Grafana*). Its “⋮” menu
sets the address of Grafana, for example `http://127.0.0.1:3000`, and the
instance of each server (the Prometheus target of its exporter, to show
only that server). They are stored for the user in
`~/.config/zfs-toolbox/grafana.toml`; an administrator can set them for
everyone in `/etc/zfs-toolbox/grafana.toml`:

```toml
url = "https://grafana.example.org"

[instances]
nas = "nas.example.org:9811"
```

When the window opens, and before opening Grafana, ZFS Toolbox checks
that Prometheus (`http://127.0.0.1:9090` by default) and Grafana answer.
If not, it says that the metrics cannot be viewed and offers to install
them on this computer, two ways. Each has its own *Copy the commands*
button (the commands of that way only), and *Install…* opens a warning
that says in one sentence what changes in the system, then the details,
to confirm. The administrator password is asked once per window.

- **From the repositories** (recommended): the packages `prometheus` and
  `grafana`, installed as administrator through the helper and run as
  services. Debian and Ubuntu have `prometheus`, but Grafana is only in
  Grafana Labs' repository (apt.grafana.com); RHEL 9 has `grafana` in
  AppStream, but Prometheus is only in EPEL. When that repository is
  missing, the installation adds it first, and its confirmation gives its
  address, the files written and, for Grafana Labs, the fingerprint of
  its key (`B53A E77B ADB6 30A6 8304 6005 963F A277 1045 8545`): the key
  is downloaded over HTTPS and refused if its fingerprint differs, and
  the source `/etc/apt/sources.list.d/grafana.sources` (deb822 format,
  never the old one-line `.list`) trusts only this key. Adding a
  repository is a sensitive operation (a site policy can require a
  ticket). Then: a `zfs-toolbox` scrape job and the alerting rules in
  `/etc/prometheus/prometheus.yml` (saved first, checked with
  `promtool`), the data source and dashboard provisioned in Grafana,
  Grafana listening on 127.0.0.1 when installed now, the exporter started
  if needed, and the services enabled.
- **In containers**: the stack below, run as your user in
  `~/zfs-monitoring`. When no Compose tool is installed, Podman is
  installed first as administrator (`podman`, `uidmap` and
  `podman-compose` on Debian and Ubuntu; on RHEL, `podman-compose` comes
  from EPEL, added after the same confirmation).

Refusing a confirmation comes back to the explanation. Who does not want
Prometheus and Grafana ticks *Don't ask again* in that dialog: ZFS
Toolbox no longer checks or proposes them at start-up (turn it back on
in *Grafana address…*). The same installations are in the menu of the
Grafana row (Health page), and in the terminal interface.

[`data/examples/monitoring/`](data/examples/monitoring/) is a ready
Docker/Podman Compose stack (Prometheus with the alerting rules, Grafana
with the data source and dashboard provisioned), listening on 127.0.0.1;
see its README.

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
  zfs-toolbox-agent/   Automation agent, run by a systemd timer.
  zfs-toolbox-exporter/ Prometheus metrics exporter (systemd service).
data/                  .desktop, AppStream metainfo, polkit rule, icon,
                       systemd units, example configuration files.
po/                    Translations (gettext).
packaging/             AppImage build script.
```

Reading the state of ZFS needs no administrator rights and never touches the
content of the data (no `zfs diff`, no `zpool status -v`). Every change goes
through `zfs-toolbox-helper`, and so do the readings run on request (pool
history, I/O statistics, events, space per user, delegated permissions,
bookmarks), whose result is shown in a window. Comparing snapshots (`zfs diff`) shows file names,
so it is classed as a sensitive operation and asked for explicitly. The application sends one JSON request on the
helper's standard input. The helper only knows a fixed list of operations,
validates every name and runs `zfs`/`zpool` without a shell.

Manual transfers (*Send…* on a snapshot, *Receive a stream…* on a dataset)
cover `zfs send` (full, incremental `-i`/`-I` from a snapshot or a bookmark,
`-R`, `-w`, `-c`, `-L`, `-e`, `-p`, `-h`, size estimate `-n -v -P`, resume
`-t`) and `zfs receive` (`-F`, `-u`, `-s`, `-o`, `-x`, `-d`/`-e`, `-h`,
abandon `-A`). The stream goes to another dataset of the same server, to a
dataset of another server of the list (through this computer, each side
with its own elevation), to a host reached by the server's own `ssh`, or to
a file on the server or on this computer, with its progress, speed and time
left; it can be stopped at any time and, with `-s`, resumed later (the
resume token is read on the target). The helper never overwrites a file:
it only creates new ones (mode 0600) and only reads regular files. Sending
anything outside the server, and overwriting a target (`-F`), are
sensitive operations; `-F` also asks to type the name of the target.

Operations are classed as *read*, *standard* or *sensitive* (destroy,
rollback, key changes...). The site policy
(`/etc/zfs-toolbox/helper.toml`, see
[`data/examples/helper.toml`](data/examples/helper.toml)) can require a
change ticket number for sensitive operations or for every change. Every
request, accepted or refused, is recorded in
`/var/log/zfs-toolbox/audit.log` (JSON Lines: time, operator, channel,
operation, class, targets, ticket, outcome) and sent to syslog (`authpriv`).
Passphrases travel on standard input only and are never recorded.

Destructive actions also ask you to type the name of what will be
destroyed.

On the local machine, the password is asked once per window: the first
change starts an *administrator session* (`zfs-toolbox-helper --session`,
through `pkexec`), which then starts the helper for each later change
without asking again. The rights are given back when the window (or the
TUI) is closed, with the lock button of the window (`Ctrl+L` in the TUI),
when the screen is locked, or after 30 minutes without any change. The
password is never seen nor kept by the application; every request is
checked and audited as before (channel `pkexec-session`), and sensitive
operations keep their confirmation. A site can turn sessions off with
`admin_session = false` in `/etc/zfs-toolbox/helper.toml`.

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
ZFS_TOOLBOX_HELPER=$PWD/target/release/zfs-toolbox-helper \
  target/release/zfs-toolbox
```

Every build compiles the translations into `target/data/locale` (when
gettext is installed), and a program run from `target/` reads them there:
the catalogues of an installed package, older, would show the newer
windows in English.

Packages (also built by the CI on every push):

```sh
cargo deb -p zfs-toolbox --no-build             # needs cargo-deb
cargo generate-rpm -p crates/zfs-toolbox        # needs cargo-generate-rpm
packaging/appimage/build.sh
```

Pushing a `v*` tag publishes the three packages as a GitHub release.

### When the window is slow

Quit the application first (Ctrl+Q, or Quit in the notification area:
otherwise the command only brings the running window forward), then:

```sh
ZFS_TOOLBOX_TIMING=1 zfs-toolbox 2>&1 | tee ~/zfs-toolbox-timing.log
```

The log gives the duration of each step (reading the server, building
each page, building and showing each actions menu) and every time the
window stopped answering for more than 0.3 s, with what it was doing.

## Translations

Source strings are in English, in the code and in `data/*.in`.

- `scripts/i18n.sh update` extracts the strings into `po/zfs-toolbox.pot` and
  merges them into `po/fr.po`, `po/de.po` and `po/es.po`.
- `scripts/i18n.sh check` fails when a string is missing or fuzzy in any
  language. The CI runs it.
- `cargo test` fails too when a string is missing, fuzzy or without its
  `{}` placeholders in a language, or when a source file calling gettext
  is not listed in `po/POTFILES.in`.

The interface follows the language of the system (English when it is not
French, German or Spanish). Each user can choose another one: *Language…*
in the main menu of the window, `L` in the terminal interface. The choice
is kept in `~/.config/zfs-toolbox/language.toml` and applies at the next
start, to the window, the terminal interface and the desktop
notifications.

In Rust, keep translatable strings on a single line, in `gettext("…")`,
`ngettext("…", "…", n)` or `gettext_f("… {} …", &[…])`.

To add a language, add its code to `po/LINGUAS`, run
`scripts/i18n.sh update`, translate the new `po/<code>.po` and add the `.mo`
file to the package lists in `crates/zfs-toolbox/Cargo.toml`.

## License

ZFS Toolbox is free software, released under the
[GNU General Public License v3.0 only](LICENSE).
