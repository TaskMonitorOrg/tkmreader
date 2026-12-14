// SPDX-License-Identifier: GPL-3.0-or-later

//! TkmReader: reads data from TaskMonitor devices over TCP and stores it in
//! SQLite, PostgreSQL and/or JSON, with an optional btop-style terminal UI.
//!
//! Layers, from the wire up. The first group is shared with TkmViewer-RS
//! (<https://gitlab.com/taskmonitor/tkmviewer-rs>) and kept in sync with it,
//! so both tools speak the same protocol and write the same schema:
//! - [`proto`]: types generated from the LibTaskMonitor .proto files
//! - [`wire`]: envelope framing and `Any` packing
//! - [`client`]: TCP session state machine (descriptor, CreateSession, StartCollecting, streamed data)
//! - [`store`]: SQLite and PostgreSQL recorder using the TkmReader schema
//! - [`model`]: in-memory time series and snapshots the TUI draws from
//! - [`sample`] (decoded samples and their clocks) and [`hash`] (the Jenkins
//!   hash TaskMonitor uses for ids)
//!
//! TkmReader's own layers:
//! - [`cli`]: command-line options
//! - [`json`]: JSON-lines output, field for field as the C++ TkmReader
//! - [`outputs`]: database reset (`--init`) and fan-out of samples to the outputs
//! - [`reader`]: the headless run loop
//! - [`tui`]: the terminal UI (`--tui`)
//!
//! # Threads
//!
//! The network client and the database writer each run on their own thread
//! and talk to the main thread through channels.
//!
//! # Building these docs
//!
//! ```text
//! cargo doc --document-private-items --no-deps --open
//! ```

#![warn(missing_docs, clippy::missing_docs_in_private_items)]
#![allow(rustdoc::private_intra_doc_links)]

pub mod cli;
pub mod client;
pub mod hash;
pub mod json;
pub mod model;
pub mod outputs;
pub mod proto;
pub mod reader;
pub mod sample;
pub mod store;
pub mod tui;
pub mod wire;
