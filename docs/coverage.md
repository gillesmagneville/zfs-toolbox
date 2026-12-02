# Coverage of OpenZFS

ZFS Toolbox aims to expose every OpenZFS setting and command that makes sense
for an administrator, in all three interfaces (GTK local, GTK over SSH and
the terminal interface). This page lists what is covered and what is not
yet, ranked by usefulness. It was last reviewed against OpenZFS 2.2/2.3.

## Properties

| Kind | Covered |
| --- | --- |
| Pool properties (`zpool get all`), including `feature@…` | Read all; set any settable one (free name and value, with help for the common ones). |
| Dataset, volume and snapshot properties (`zfs get all`) | Read all with their source; set or inherit any settable one. |
| User properties (`module:name`) | Read, set, inherit. |
| Properties at creation (`zpool create -o/-O`, `zfs create -o`) | Yes, including encryption, `volsize`, `volblocksize`, sparse volumes. |
| Module parameters (`/sys/module/zfs/parameters`) | Read all; change now, and optionally at every boot through `/etc/modprobe.d/zfs-toolbox.conf`. |
| Declarative export of properties | Locally set properties of pools and datasets, plus automation (YAML, Ansible). |

## Commands

### `zpool`

| Command | Covered |
| --- | --- |
| `list`, `status`, `get` | Yes (overview, pools, health). |
| `create`, `destroy`, `import` (list, by name or identifier, new name, force), `export` | Yes. |
| `add`, `remove`, `attach`, `detach`, `replace`, `online`, `offline`, `clear` | Yes. |
| `scrub` (start, pause, stop), `trim` (start, stop) | Yes. |
| `set` | Yes. |
| `checkpoint` (create, discard) | Yes (since 0.1.0). |
| `initialize` (start, suspend, cancel; pool or device) | Yes (since 0.1.0). |
| `upgrade` | Yes, per pool (since 0.1.0). |
| `reguid`, `split`, `labelclear` | Yes (since 0.1.0). |
| `history -l`, `iostat -v`, `events` | Yes, shown in a window (since 0.1.0). |
| `import -o readonly=on`, `-R` (other root), `--rewind-to-checkpoint`, `-F` (recovery) | No: first gap below. |
| `trim -r` (rate), `trim -d` (secure) | No. |
| `scrub -e` (error scrub, 2.3) | No. |
| `resilver`, `reopen`, `sync`, `wait` | No: low value in an interactive tool. |
| `iostat` / `status` in continuous mode | No: the metrics exporter and Grafana cover the trends. |

### `zfs`

| Command | Covered |
| --- | --- |
| `list`, `get` | Yes. |
| `create` (filesystem, volume, encrypted), `destroy` (recursive) | Yes. |
| `snapshot` (recursive), `destroy` of a snapshot, `rollback` | Yes. |
| `clone`, `promote`, `rename` | Yes. |
| `set`, `inherit` | Yes. |
| `mount`, `unmount` | Yes. |
| `load-key`, `unload-key`, `change-key` | Yes. |
| `hold`, `release`, `holds` | Yes. |
| `send` / `receive` | By hand (after 0.1.0): full or incremental (`-i`/`-I`, snapshot or bookmark base), `-R`, `-w`, `-c`, `-L`, `-e`, `-p`, `-h`, estimate `-n -v -P`, resume `-t`; `receive -F -u -s -o -x -d -e -h`, abandon `-A`. To the same server, another server of the list (through this computer), a host over the server's SSH, or a file on the server or this computer, with progress and stop. Also the replication jobs of the agent. |
| `bookmark`, `destroy` of a bookmark, list of bookmarks | Yes (since 0.1.0). |
| `diff` | Yes (since 0.1.0). Classed sensitive: it shows file names. |
| `userspace`, `groupspace`, `projectspace` | Yes (since 0.1.0). |
| `allow`, `unallow` | Yes (since 0.1.0), for users, groups and everyone, local or descendants. Permission sets (`-s @name`) and create-time permissions (`-c`) are not created by the tool, but can be granted once defined. |
| `share`, `unshare` | Through the `sharenfs` and `sharesmb` properties. |
| `send --saved` (`-S`), `send -b`, `send --redact`, `receive -c` (corrective) | No. |
| `upgrade` (filesystem version) | No: every supported system already creates version 5. |
| `project`, `projectquota` assignment of directories | Quotas are properties; assigning directories to projects is not done. |
| `redact`, `program` (channel programs), `jail`/`zone` | No. |
| `wait`, `version` | No. |

## Ranking of the remaining gaps

From most to least useful:

1. Import options: read-only, other root, recovery (`-F`) and
   `--rewind-to-checkpoint`, to go back to a checkpoint from the interface.
2. Trim rate and secure trim.
3. Error scrub (`zpool scrub -e`, OpenZFS 2.3).
4. Permission sets and create-time permissions (`zfs allow -s`, `-c`).
5. Assigning directories to projects (`zfs project`).
6. `zfs send -S`/`-b`/`--redact`, corrective receive (`-c`).
7. `zfs upgrade`, `redact`, `program`, `wait`, `resilver`, `reopen`, `sync`.
