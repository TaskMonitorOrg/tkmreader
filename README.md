# TkmReader

Reads data from a [TaskMonitor](https://github.com/TaskMonitorOrg/taskmonitor)
device over TCP and stores it in **SQLite**, **PostgreSQL** and/or **JSON**,
with an optional btop-style **terminal UI** (`--tui`).

This is the Rust rewrite of the original C++ TkmReader, which it replaces. It
shares its protocol, schema and recorder code with
[TkmViewer-RS](https://github.com/TaskMonitorOrg/tkmviewer), so sessions
recorded by either tool can be opened by the other.

## Features

- All TaskMonitor data sources: ProcAcct, ProcInfo, ProcEvent, ContextInfo,
  SysProcStat, SysProcMemInfo, SysProcPressure, SysProcDiskStats,
  SysProcBuddyInfo, SysProcWireless, SysProcVMStat and the system logger's
  LogPackages.
- Streaming collection: the reader sends `StartCollecting` once, requesting
  every data source the device announces in its `SessionInfo`, and reads
  what the device sends on its lane timers; it never polls.
- SQLite output in the TkmReader schema, PostgreSQL output in the same tables
  TkmCollector uses.
- JSON output (one object per line, to a file or `stdout`) with the same
  objects and field names as the C++ reader.
- Terminal UI: a dashboard with CPU (total and per core), memory, pressure,
  disks, wireless, process events, vmstat rates and a sortable process /
  context table, and a logs view with the newest log entries, filtered by
  level and message text, while recording continues in the background.
- Reconnects automatically every 3 s, and drops a session that stays silent
  longer than `--timeout`.

TCP is the only transport; the C++ reader's UDP/multicast mode (`--group`) is
not supported.

## Interface version

TkmReader uses the
[LibTaskMonitor v1.5.0](https://github.com/TaskMonitorOrg/libtaskmonitor/tree/v1.5.0)
interface. The `.proto` schemas in `proto/` (Envelope, Collector, Monitor,
Logger, Types) are vendored unchanged from that release, and `tkmreader --version`
reports it as `libtkm: 1.5.0`. With `--strict`, the reader stops when a device
announces a different libtkm version.

LibTaskMonitor v1.2.0 removed the `Get*` collector requests. After
`CreateSession` the reader sends `GetStartupData` and `StartCollecting`, and
the device then sends every data source on its own lane interval
(`taskmonitor.conf`) until the reader sends `StopCollecting` or disconnects.
The only other request the reader sends is `KeepAlive`. The same release adds
the Logger interface: the device forwards log entries it collects as
`LogPackage` data, which the reader stores in `tkmLogs`, writes to JSON and
shows in the TUI logs view. v1.3.0 adds `cpid` to `LogEntry` (the process id
in the logger's own pid namespace; `pid` is the id in the root namespace) and
renumbers the fields after it, so a v1.3.0 reader cannot decode log entries
from a v1.2.0 device. v1.4.0 adds `nstgid` to `ProcInfoEntry` (the process id
in its own pid namespace, used to map log entries to their process) and
likewise renumbers the fields after it, so a v1.4.0 reader cannot decode
process info from an older device. v1.4.1 adds `system_time_usec` and
`monotonic_time_usec` to `LogEntry` (the microseconds of the entry's
`system_time_sec` and `monotonic_time_sec`) and moves `monotonic_time_sec`
to a new field number, so a v1.4.1 reader cannot decode the monotonic time of
log entries from an older device.

LibTaskMonitor v1.5.0 moves the data types (`ProcInfo`, `SysProcStat`,
`LogEntry`, `LogPackage`, ...) from the Monitor and Logger modules to the new
Types module (`Types.proto`, package `tkm.msg.types`), and replaces the
`Data.What` and `SessionInfo.DataSource` enums with the single
`DataSourceType` enum. The fields of the types don't change, but the type
names in the `Any` payloads do (`tkm.msg.types.SysProcStat` instead of
`tkm.msg.monitor.SysProcStat`), and `LogPackage` data now carries the
package directly, so data from an older device does not decode. The same
release makes the collector choose the data it receives: `StartCollecting`
carries a `collector::DataSources` message in its `data` field, and the
device sends only the listed sources. The reader requests every source of the three
`SessionInfo` lanes; a v1.5.0 device closes the connection of a reader that
sends `StartCollecting` without them. Only the protocol changes: the SQLite,
PostgreSQL and JSON outputs are the same as before.

## Build

Requires Rust 1.88 or newer. `protoc` is vendored, so nothing else is needed.

```sh
cargo build --release
# binary: target/release/tkmreader
```

## Packages

Each release on the
[Releases page](https://github.com/TaskMonitorOrg/tkmreader/releases) has
Debian packages for Ubuntu 24.04 LTS and 26.04 LTS and a snap (core24), for
amd64 and arm64.

```sh
# Ubuntu 24.04 LTS or 26.04 LTS
sudo apt install ./tkmreader-v2.0.1-ubuntu24.04-amd64.deb

# Snap (not from the Snap Store, hence --dangerous)
sudo snap install --dangerous ./tkmreader-v2.0.1-amd64.snap
sudo snap connect tkmreader:removable-media   # optional, for USB drives
```

The snap is strictly confined: it can reach the network (devices and
PostgreSQL servers) and files in the home folder, plus removable media once
connected as above.

### Building the packages

Debian package, with [cargo-deb](https://crates.io/crates/cargo-deb) (the
metadata is in `Cargo.toml`, `[package.metadata.deb]`):

```sh
cargo install cargo-deb
cargo deb --locked
# target/debian/tkmreader_<version>_<arch>.deb
```

Snap, from the recipe in `snap/snapcraft.yaml` (Ubuntu with snapd, and LXD
for the build container):

```sh
sudo snap install snapcraft --classic
snapcraft pack                      # or --destructive-mode on Ubuntu 24.04
```

### Releasing

1. Set `version` in `Cargo.toml` (and run `cargo check` to update
   `Cargo.lock`), for example `2.0.1`, and merge it to `main`.
2. Push the tag `v` + that version without the `-`, for example
   `git tag -a v2.0.1 -m "TkmReader v2.0.1" && git push origin v2.0.1`,
   or create the release with that new tag on the Releases page.
3. The `Packages` workflow runs the CI checks, checks that the tag matches
   `Cargo.toml`, builds the six packages and creates (or completes) the GitHub
   release with them attached.

## Usage

```text
tkmreader [OPTIONS]

General:
  -n, --name <NAME>          Device name [default: unknown]
  -a, --address <ADDRESS>    Device IP address or host name [default: localhost]
  -p, --port <PORT>          Device TCP port, N or N/tcp [default: 3357]
  -t, --timeout <SECONDS>    Seconds (>= 3) without data before reconnecting [default: 3]
  -s, --strict               Stop if the device's libtkm version differs from this reader's
  -v, --version              Print version information
  -x, --verbose              Print debug messages
Output:
  -i, --init                 Reinitialize the database: drop the tables and create them empty
  -d, --database <PATH|URL>  SQLite file or postgresql:// URL
  -j, --json <PATH|stdout>   JSON lines output
      --tui                  Show the live terminal UI while recording
```

Examples:

```sh
# Record to SQLite and print JSON to the terminal
tkmreader -n board -a 192.168.0.2 -d board.db -j stdout

# Record to PostgreSQL (password from PGPASSWORD) with the terminal UI
PGPASSWORD=secret tkmreader -n board -a 192.168.0.2 \
    -d postgresql://tkm@dbhost:5432/taskmonitor --tui

# Start over with empty tables (SQLite or PostgreSQL)
tkmreader -a 192.168.0.2 -d board.db --init
tkmreader -a 192.168.0.2 -d postgresql://tkm@dbhost/taskmonitor --init
```

Stop with `Ctrl-C`; the open session gets its end time and the database is
flushed. Log messages go to stderr (`RUST_LOG` overrides the level).

### Terminal UI keys

| Key | Action |
| --- | --- |
| `q`, `Esc`, `Ctrl-C` | Quit |
| `1` / `2` (`F1` / `F2`, `v` toggles) | Dashboard / logs view |

Dashboard:

| Key | Action |
| --- | --- |
| `Tab` | Switch between processes and contexts |
| `↑` `↓` `PgUp` `PgDn` `Home` `End` | Move the selection |
| `c` `m` `p` `n` | Sort by CPU, memory, PID or name (again to reverse) |
| `r` | Reverse the sort order |
| `+` `-` | Widen or narrow the chart window (30 s to 30 min) |

Logs view (newest entry first; the last 10,000 entries are kept). The `time`
column is the entry's device wall clock in local time and `mono` its
monotonic clock in seconds, both to the microsecond
(`12-15 14:03:07.084512`, `14634.209331`):

| Key | Action |
| --- | --- |
| `l` | Cycle the lowest level shown (verbose, debug, ... fatal) |
| `[` `]` | Show fewer or more levels |
| `/` | Edit the text filter (case-insensitive match on the message); `Enter` keeps it, `Esc` clears it |
| `x` | Clear both filters |
| `↑` `↓` `PgUp` `PgDn` `Home` `End` | Move the selection |

`--tui` cannot be combined with `--json stdout`; give a file path instead.

## Output formats

**Database.** `tkmDevices`, `tkmSessions` and one table per data source
(`tkmSysProcStat`, `tkmProcInfo`, ...), each row stamped with `SystemTime`,
`MonotonicTime`, `ReceiveTime` and its `SessionId`. Sessions are named
`<device>.<YYYYmmdd-HHMMSS>`. The schema is defined in `src/store.rs`.

`tkmLogs` holds one row per log entry, linked to its session by `SessionId`
(foreign key to `tkmSessions.Id`, deleted with the session). Its other
columns are the `Logger.LogEntry` fields: `AppName`, `PID` (root pid
namespace), `CPID` (the logger's pid namespace), `ContextId` (text,
as in `tkmProcInfo`), `Priority` (0 fatal, 1 error, 2 warn, 3 notice, 4 info,
5 debug, 6 verbose, so `Priority <= 2` selects warnings and worse) and
`Message`, with the entry's own `system_time_sec` and `monotonic_time_sec` in
`SystemTime` and `MonotonicTime` and their microsecond parts
(`system_time_usec`, `monotonic_time_usec`) in `SystemTimeUsec` and
`MonotonicTimeUsec`. `ReceiveTime` is when the package reached the reader, as
in every other table.

`tkmProcInfo` has a `CPID` column after `PPID` that holds the
`ProcInfoEntry.nstgid` field: the process id in the process's own pid
namespace, matching `CPID` in `tkmLogs`.

`--init` drops every TkmReader table (data, sessions and devices) and creates
the current schema empty, in one transaction, on SQLite and PostgreSQL alike.
Databases from earlier versions get `tkmLogs` added on first use, and a
`tkmLogs` or `tkmProcInfo` without `CPID`, and a `tkmLogs` without
`SystemTimeUsec` or `MonotonicTimeUsec`, gets the column (0 in old rows),
without `--init`.

**JSON.** Each session starts with
`{"device":"board","session":"<hash>","type":"session"}`, followed by one
object per sample with `type`, `system_time`, `monotonic_time`,
`receive_time`, `session` and the sample's fields. Types: `acct`, `procinfo`,
`ctxinfo`, `procstats`, `stat`, `buddyinfo`, `wireless`, `meminfo`,
`diskstats`, `psi`, `vmstat`, `logpackage`. A `logpackage` object holds the
package's entries in an `entry` array, each with the `LogEntry` fields
(`app_name`, `pid`, `cpid`, `cid`, `prio`, `message`, `system_time_sec`,
`system_time_usec`, `monotonic_time_sec`, `monotonic_time_usec`) and `prio` given by name (`warn`, `info`, ...). Each
`procinfo` process carries `nstgid` (stored as `CPID` in the database). One fix compared with the C++ reader: `acct.swap`
holds the swap-in counters (the C++ reader repeated `acct.ctx` there).

## Trying it without a device

A mock TaskMonitor device is included:

```sh
cargo run --example mock_device -- --port 3357
cargo run -- -a 127.0.0.1 -d mock.db --tui
```

## Development

```sh
cargo clippy --all-targets -- -D warnings
cargo test
cargo doc --document-private-items --no-deps --open
```

`TKMREADER_TEST_PG=postgresql://user@host/db cargo test` also runs the
PostgreSQL round-trip, logs and `--init` test. It drops every TkmReader table
on that server, so point it at a scratch database.

### Code layout

| Module | Origin | Purpose |
| --- | --- | --- |
| `proto`, `wire`, `client`, `hash`, `sample`, `store`, `model` | TkmViewer-RS | Protocol, TCP client, recorder, time series |
| `cli` | TkmReader | Command-line options |
| `json` | TkmReader | JSON output |
| `outputs` | TkmReader | `--init` and fan-out to the outputs |
| `reader` | TkmReader | Run loop (reconnect, timeout, strict mode) |
| `tui` | TkmReader | Terminal UI (ratatui + crossterm) |

The shared modules are copied from TkmViewer-RS with only names changed;
keep them in sync when the protocol or schema changes there.

## License

GPL-3.0-or-later, see [COPYING](COPYING). The vendored `.proto` files are MIT
(LibTaskMonitor).
