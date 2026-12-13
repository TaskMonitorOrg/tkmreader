# TkmReader

Reads data from a [TaskMonitor](https://gitlab.com/taskmonitor/taskmonitor)
device over TCP and stores it in **SQLite**, **PostgreSQL** and/or **JSON**,
with an optional btop-style **terminal UI** (`--tui`).

This is the Rust rewrite of the C++
[tkm-reader](https://gitlab.com/taskmonitor/tkm-reader). It shares its
protocol, schema and recorder code with
[TkmViewer-RS](https://gitlab.com/taskmonitor/tkmviewer-rs), so sessions
recorded by either tool can be opened by the other.

## Features

- All TaskMonitor data sources: ProcAcct, ProcInfo, ProcEvent, ContextInfo,
  SysProcStat, SysProcMemInfo, SysProcPressure, SysProcDiskStats,
  SysProcBuddyInfo, SysProcWireless and SysProcVMStat.
- SQLite output in the TkmReader schema, PostgreSQL output in the same tables
  TkmCollector uses.
- JSON output (one object per line, to a file or `stdout`) with the same
  objects and field names as the C++ reader.
- Terminal UI: CPU (total and per core), memory, pressure, disks, wireless,
  process events, vmstat rates, and a sortable process / context table, while
  recording continues in the background.
- Reconnects automatically every 3 s, and drops a session that stays silent
  longer than `--timeout`.

TCP is the only transport; the C++ reader's UDP/multicast mode (`--group`) is
not supported.

## Interface version

TkmReader uses the
[LibTaskMonitor v1.1.4](https://gitlab.com/taskmonitor/libtaskmonitor/-/tags/v1.1.4)
interface. The `.proto` schemas in `proto/` (Envelope, Collector, Monitor) are
vendored unchanged from that release, and `tkmreader --version` reports it as
`libtkm: 1.1.4`. With `--strict`, the reader stops when a device announces a
different libtkm version.

LibTaskMonitor v1.1.4 removed the deprecated protobuf control module
(`Control.proto`, package `tkm.msg.control`). TkmReader never used it, and it is
no longer vendored or generated here.

## Build

Requires Rust 1.88 or newer. `protoc` is vendored, so nothing else is needed.

```sh
cargo build --release
# binary: target/release/tkmreader
```

## Packages

Each release on the
[Releases page](https://gitlab.com/taskmonitor/tkmreader/-/releases) has
Debian packages for Ubuntu 24.04 LTS and 26.04 LTS and a snap (core24), for
amd64 and arm64. The files are kept in the project's
[package registry](https://gitlab.com/taskmonitor/tkmreader/-/packages)
under `tkmreader/<tag>`.

```sh
# Ubuntu 24.04 LTS or 26.04 LTS
sudo apt install ./tkmreader-v2.0.0beta1-ubuntu24.04-amd64.deb

# Snap (not from the Snap Store, hence --dangerous)
sudo snap install --dangerous ./tkmreader-v2.0.0beta1-amd64.snap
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
   `Cargo.lock`), for example `2.0.0-beta1`, and merge it to `main`.
2. Push the tag `v` + that version without the `-`, for example
   `git tag -a v2.0.0beta1 -m "TkmReader v2.0.0beta1" && git push origin v2.0.0beta1`,
   or create the release with that new tag under Deploy > Releases.
3. The tag pipeline checks that the tag matches `Cargo.toml`, builds the six
   packages, uploads them to the package registry and creates (or completes)
   the GitLab release with links to them.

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
  -i, --init                 Drop the existing database tables first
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

# Start over with empty tables
tkmreader -a 192.168.0.2 -d board.db --init
```

Stop with `Ctrl-C`; the open session gets its end time and the database is
flushed. Log messages go to stderr (`RUST_LOG` overrides the level).

### Terminal UI keys

| Key | Action |
| --- | --- |
| `q`, `Esc`, `Ctrl-C` | Quit |
| `Tab` | Switch between processes and contexts |
| `↑` `↓` `PgUp` `PgDn` `Home` `End` | Move the selection |
| `c` `m` `p` `n` | Sort by CPU, memory, PID or name (again to reverse) |
| `r` | Reverse the sort order |
| `+` `-` | Widen or narrow the chart window (30 s to 30 min) |

`--tui` cannot be combined with `--json stdout`; give a file path instead.

## Output formats

**Database.** `tkmDevices`, `tkmSessions` and one table per data source
(`tkmSysProcStat`, `tkmProcInfo`, ...), each row stamped with `SystemTime`,
`MonotonicTime`, `ReceiveTime` and its `SessionId`. Sessions are named
`<device>.<YYYYmmdd-HHMMSS>`. The schema is defined in `src/store.rs`.

**JSON.** Each session starts with
`{"device":"board","session":"<hash>","type":"session"}`, followed by one
object per sample with `type`, `system_time`, `monotonic_time`,
`receive_time`, `session` and the sample's fields. Types: `acct`, `procinfo`,
`ctxinfo`, `procstats`, `stat`, `buddyinfo`, `wireless`, `meminfo`,
`diskstats`, `psi`, `vmstat`. One fix compared with the C++ reader: `acct.swap`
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
PostgreSQL round-trip test.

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
