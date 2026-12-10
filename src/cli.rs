// SPDX-License-Identifier: GPL-3.0-or-later

//! Command-line options.
//!
//! The options keep the names and short forms of the C++ TkmReader so
//! existing scripts keep working. Differences:
//! - `--group` is gone: only TCP connections are supported.
//! - `--port` takes `N` or `N/tcp` (`/udp` is refused).
//! - `--database` also takes a `postgresql://` URL.
//! - `--tui` starts the terminal UI.

use std::time::Duration;

use clap::Parser;

use crate::client::{DEFAULT_PORT, DeviceTarget};
use crate::store::DbTarget;

/// Smallest accepted `--timeout`, seconds (as the C++ TkmReader).
pub const MIN_TIMEOUT_SECS: u64 = 3;

/// Parsed command line.
#[derive(Parser, Debug, Clone)]
#[command(
    name = "tkmreader",
    about = "TaskMonitorReader: read and store data from taskmonitor service",
    disable_version_flag = true,
    after_help = "Database: an SQLite file path or postgresql://USER[:PASSWORD]@HOST[:PORT]/DBNAME\n\
                  (the password can also come from PGPASSWORD).\n\
                  JSON: a file path (appended to, one object per line) or 'stdout'."
)]
pub struct Args {
    /// Device name.
    #[arg(short = 'n', long, default_value = "unknown", help_heading = "General")]
    pub name: String,
    /// Device IP address or host name.
    #[arg(short = 'a', long, default_value = "localhost", help_heading = "General")]
    pub address: String,
    /// Device TCP port (N or N/tcp).
    #[arg(short = 'p', long, default_value = "3357", value_parser = parse_port, help_heading = "General")]
    pub port: u16,
    /// Seconds (>= 3) without data before the session is dropped and the
    /// connection retried.
    #[arg(short = 't', long, default_value_t = MIN_TIMEOUT_SECS, help_heading = "General")]
    pub timeout: u64,
    /// Stop if the device's libtkm version differs from this reader's.
    #[arg(short = 's', long, help_heading = "General")]
    pub strict: bool,
    /// Print version information.
    #[arg(short = 'v', long, help_heading = "General")]
    pub version: bool,
    /// Print debug messages.
    #[arg(short = 'x', long, help_heading = "General")]
    pub verbose: bool,
    /// Force output initialization: drop the existing database tables first.
    #[arg(short = 'i', long, help_heading = "Output")]
    pub init: bool,
    /// Output database: SQLite file or postgresql:// URL. If not set, DB output is disabled.
    #[arg(short = 'd', long, value_name = "PATH|URL", help_heading = "Output")]
    pub database: Option<String>,
    /// Output JSON file, or 'stdout'. If not set, JSON output is disabled.
    #[arg(short = 'j', long, value_name = "PATH|stdout", help_heading = "Output")]
    pub json: Option<String>,
    /// Show the live terminal UI while recording.
    #[arg(long, help_heading = "Output")]
    pub tui: bool,
}

/// Parses `--port`: `N` or `N/tcp`.
///
/// # Errors
/// A message for clap when the value is not a port or names another protocol.
fn parse_port(s: &str) -> Result<u16, String> {
    let (num, proto) = match s.split_once('/') {
        Some((n, p)) => (n, p),
        None => (s, "tcp"),
    };
    if !proto.eq_ignore_ascii_case("tcp") {
        return Err(format!("only TCP is supported, got '{proto}'"));
    }
    num.trim().parse::<u16>().map_err(|e| format!("invalid port '{num}': {e}"))
}

impl Args {
    /// The device to connect to.
    pub fn target(&self) -> DeviceTarget {
        DeviceTarget { name: self.name.clone(), address: self.address.clone(), port: self.port }
    }

    /// The database output, if any.
    pub fn db(&self) -> Option<DbTarget> {
        self.database.as_deref().map(DbTarget::from_arg)
    }

    /// The inactivity timeout, raised to [`MIN_TIMEOUT_SECS`] if lower.
    pub fn inactivity_timeout(&self) -> Duration {
        if self.timeout < MIN_TIMEOUT_SECS {
            log::warn!("invalid timeout {} s, using {MIN_TIMEOUT_SECS} s", self.timeout);
        }
        Duration::from_secs(self.timeout.max(MIN_TIMEOUT_SECS))
    }
}

/// Default port, re-exported for the help text and tests.
pub const PORT: u16 = DEFAULT_PORT;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports() {
        assert_eq!(parse_port("3357"), Ok(3357));
        assert_eq!(parse_port("4000/tcp"), Ok(4000));
        assert!(parse_port("3357/udp").is_err());
        assert!(parse_port("x").is_err());
    }

    #[test]
    fn defaults_match_cpp_reader() {
        let a = Args::parse_from(["tkmreader"]);
        assert_eq!((a.name.as_str(), a.address.as_str(), a.port, a.timeout), ("unknown", "localhost", PORT, 3));
        assert!(!a.tui && !a.init && a.database.is_none() && a.json.is_none());
    }

    #[test]
    fn short_options() {
        let a = Args::parse_from(["tkmreader", "-n", "board", "-a", "10.0.0.2", "-p", "4000/tcp", "-d", "x.db", "-j", "stdout", "-i", "-s", "-x"]);
        assert_eq!(a.target().port, 4000);
        assert!(matches!(a.db(), Some(DbTarget::Sqlite(_))));
        assert!(a.init && a.strict && a.verbose);
        let a = Args::parse_from(["tkmreader", "-d", "postgresql://u@h/db", "-t", "1"]);
        assert!(matches!(a.db(), Some(DbTarget::Postgres(_))));
        assert_eq!(a.inactivity_timeout(), Duration::from_secs(3));
    }
}
