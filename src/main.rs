// SPDX-License-Identifier: GPL-3.0-or-later

//! `tkmreader`: read and store data from a TaskMonitor device.
//!
//! See `tkmreader --help`. Log output goes to stderr; `--verbose` turns on
//! debug messages, and `RUST_LOG` overrides the level. With `--tui` logging
//! is off so it does not draw over the screen.

use std::process::ExitCode;

use clap::Parser;
use tkmreader::cli::Args;

fn main() -> ExitCode {
    let args = Args::parse();
    if args.version {
        println!("tkmreader: {} libtkm: {}", env!("CARGO_PKG_VERSION"), tkmreader::proto::SCHEMA_VERSION);
        return ExitCode::SUCCESS;
    }
    let level = if args.tui {
        "off"
    } else if args.verbose {
        "debug"
    } else {
        "warn"
    };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(level)).init();

    let result = if args.tui { tkmreader::tui::run(&args) } else { tkmreader::reader::run_headless(&args) };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tkmreader: {e}");
            ExitCode::FAILURE
        }
    }
}
