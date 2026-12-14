// SPDX-License-Identifier: GPL-3.0-or-later

//! The outputs a session is written to: the database [`Recorder`] and the
//! [`JsonWriter`], plus `--init` (drop the existing tables and create them
//! empty, see [`store::reinit`]).

use std::sync::Arc;

use crate::client::DeviceTarget;
use crate::json::JsonWriter;
use crate::proto::monitor;
use crate::sample::Sample;
use crate::store::{self, DbTarget, Recorder};

/// Database and JSON outputs of one run.
pub struct Outputs {
    /// Database writer, when `--database` is set.
    pub recorder: Option<Recorder>,
    /// JSON writer, when `--json` is set.
    json: Option<JsonWriter>,
    /// Device name written in the JSON session header.
    device_name: String,
    /// Hash of the session being recorded, if one is open.
    session: Option<String>,
}

impl Outputs {
    /// Opens the outputs.
    ///
    /// # Arguments
    /// * `db` - Database, if any; with `init` it is reinitialized first.
    /// * `json` - JSON destination (`stdout` or a path), if any.
    /// * `device_name` - Name for the JSON session header.
    ///
    /// # Errors
    /// A message naming the output that failed to open.
    pub fn open(db: Option<&DbTarget>, init: bool, json: Option<&str>, device_name: &str) -> Result<Self, String> {
        let recorder = match db {
            Some(db) => {
                if init {
                    store::reinit(db).map_err(|e| format!("cannot initialize database {}: {e}", db.detail()))?;
                    log::info!("database {} initialized", db.detail());
                }
                Some(Recorder::open(db).map_err(|e| format!("cannot open database {}: {e}", db.detail()))?)
            }
            None => {
                if init {
                    log::warn!("--init has no effect without --database");
                }
                None
            }
        };
        let json = match json {
            Some(dest) => Some(JsonWriter::open(dest).map_err(|e| format!("cannot open JSON output {dest}: {e}"))?),
            None => None,
        };
        Ok(Self { recorder, json, device_name: device_name.to_string(), session: None })
    }

    /// Starts a session in every output.
    pub fn begin(&mut self, info: &monitor::SessionInfo, target: &DeviceTarget, started: u64) {
        self.session = Some(info.hash.clone());
        if let Some(j) = &mut self.json
            && let Err(e) = j.session(&self.device_name, &info.hash)
        {
            log::error!("JSON output: {e}");
        }
        if let Some(r) = &self.recorder {
            r.begin_session(info.clone(), target.clone(), started);
        }
    }

    /// Writes a sample to every output; ignored outside a session.
    pub fn sample(&mut self, s: &Arc<Sample>) {
        let Some(hash) = &self.session else { return };
        if let Some(j) = &mut self.json
            && let Err(e) = j.sample(hash, s)
        {
            log::error!("JSON output: {e}");
        }
        if let Some(r) = &self.recorder {
            r.sample(s.clone());
        }
    }

    /// Ends the open session, if any.
    pub fn end(&mut self) {
        if self.session.take().is_some()
            && let Some(r) = &self.recorder
        {
            r.end_session(crate::sample::now_secs());
        }
    }

    /// Rows written to the database so far.
    pub fn rows(&self) -> u64 {
        self.recorder.as_ref().map(|r| r.stats.rows.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(0)
    }

    /// Last database error, if any.
    pub fn last_error(&self) -> Option<String> {
        self.recorder.as_ref().and_then(|r| r.stats.last_error.lock().unwrap().clone())
    }

    /// Short description of the outputs for status lines.
    pub fn describe(&self) -> String {
        let mut v = Vec::new();
        if let Some(r) = &self.recorder {
            v.push(r.target.label());
        }
        if self.json.is_some() {
            v.push("JSON".into());
        }
        if v.is_empty() { "no outputs".into() } else { v.join(" + ") }
    }
}

impl Drop for Outputs {
    fn drop(&mut self) {
        self.end();
    }
}

/// Re-exported for callers that list sessions after a run.
pub use store::list_sessions;
