// SPDX-License-Identifier: GPL-3.0-or-later

//! The reader engine: runs the [`client`] and feeds every
//! session and sample into the [`Outputs`]. Used by the headless run
//! ([`run_headless`]) and by the [TUI](crate::tui).
//!
//! Behaviour follows the C++ TkmReader:
//! - the connection is retried every 3 s until the reader is stopped;
//! - a session with no data for `--timeout` seconds is dropped and the
//!   connection retried (the limit is raised to the fastest lane interval
//!   plus one second, so slow lanes never trip it);
//! - with `--strict`, a device whose libtkm version differs from the schemas
//!   this reader was built with ([`SCHEMA_VERSION`]) stops the reader;
//! - a `Status` reply of `Error` or `Busy` is printed and stops the reader.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::cli::Args;
use crate::client::{self, ClientConfig, ClientEvent, ClientHandle, LaneInfo};
use crate::outputs::Outputs;
use crate::proto::{SCHEMA_VERSION, monitor, monitor::session_info::DataSource};
use crate::sample::Sample;

/// Descriptor id the reader sends; it seeds the session hash on the device
/// (the C++ reader sends the same).
pub const DESCRIPTOR_ID: &str = "Reader";

/// What the caller should do after [`Engine::poll`].
#[derive(Debug, PartialEq, Eq)]
pub enum Control {
    /// Keep going.
    Continue,
    /// Stop: `None` for a normal end, `Some(message)` for an error.
    Quit(Option<String>),
}

/// Something that happened, for the TUI's event log and the model.
#[derive(Debug, Clone)]
pub enum Note {
    /// A new session started.
    Session(monitor::SessionInfo, Vec<LaneInfo>),
    /// A sample arrived.
    Sample(Arc<Sample>),
    /// Status text changed (connecting, disconnected, ...).
    Status(String),
}

/// Runs the client and writes what it receives.
pub struct Engine {
    /// Command line.
    args: Args,
    /// Database and JSON outputs.
    pub outputs: Outputs,
    /// The running client.
    client: Option<ClientHandle>,
    /// Generation of `client`; events of older clients are ignored.
    generation: u64,
    /// Sender cloned into each client's sink.
    tx: Sender<(u64, ClientEvent)>,
    /// Client events.
    rx: Receiver<(u64, ClientEvent)>,
    /// The device's session, while one is open.
    pub session: Option<monitor::SessionInfo>,
    /// Lanes of the open session.
    pub lanes: Vec<LaneInfo>,
    /// When data last arrived (or the session started).
    last_data: Instant,
    /// Inactivity limit of the open session.
    watchdog: Duration,
    /// Samples received in this run.
    pub samples: u64,
    /// Latest status text.
    pub status: String,
}

impl Engine {
    /// Opens the outputs and starts the client.
    ///
    /// # Errors
    /// A message when an output cannot be opened.
    pub fn start(args: &Args) -> Result<Self, String> {
        let outputs = Outputs::open(args.db().as_ref(), args.init, args.json.as_deref(), &args.name)?;
        let (tx, rx) = mpsc::channel();
        let mut e = Self {
            args: args.clone(),
            outputs,
            client: None,
            generation: 0,
            tx,
            rx,
            session: None,
            lanes: Vec::new(),
            last_data: Instant::now(),
            watchdog: args.inactivity_timeout(),
            samples: 0,
            status: String::new(),
        };
        e.spawn_client();
        Ok(e)
    }

    /// Starts a new client, ending the current one and its session.
    fn spawn_client(&mut self) {
        self.client.take();
        self.close_session();
        self.generation += 1;
        let (tx, generation) = (self.tx.clone(), self.generation);
        let cfg = ClientConfig { target: self.args.target(), auto_reconnect: true, descriptor_id: DESCRIPTOR_ID.into() };
        self.client = Some(client::spawn(cfg, move |ev| {
            let _ = tx.send((generation, ev));
        }));
    }

    /// Ends the open session in the outputs.
    fn close_session(&mut self) {
        if self.session.take().is_some() {
            self.outputs.end();
        }
        self.lanes.clear();
    }

    /// Waits up to `wait` for client events and handles all that are queued.
    ///
    /// # Arguments
    /// * `wait` - Longest time to block for the first event.
    /// * `note` - Called for each session, sample and status change.
    pub fn poll(&mut self, wait: Duration, mut note: impl FnMut(Note)) -> Control {
        let mut next = match self.rx.recv_timeout(wait) {
            Ok(ev) => Some(ev),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Control::Quit(Some("client stopped".into())),
        };
        while let Some((generation, ev)) = next {
            if generation == self.generation {
                let c = self.handle(ev, &mut note);
                if c != Control::Continue {
                    return c;
                }
            }
            next = self.rx.try_recv().ok();
        }
        if self.session.is_some() && self.last_data.elapsed() > self.watchdog {
            let msg = format!("no data for {} s, reconnecting", self.watchdog.as_secs());
            log::warn!("{msg}");
            self.set_status(msg, &mut note);
            self.spawn_client();
        }
        Control::Continue
    }

    /// Updates the status text and tells the caller.
    fn set_status(&mut self, s: String, note: &mut impl FnMut(Note)) {
        self.status = s.clone();
        note(Note::Status(s));
    }

    /// Handles one client event.
    fn handle(&mut self, ev: ClientEvent, note: &mut impl FnMut(Note)) -> Control {
        match ev {
            ClientEvent::Connecting { attempt, target } => {
                let s = if attempt == 1 {
                    format!("connecting to {}:{}", target.address, target.port)
                } else {
                    format!("reconnecting to {}:{} (attempt {attempt})", target.address, target.port)
                };
                log::info!("{s}");
                self.set_status(s, note);
            }
            ClientEvent::Connected { peer } => {
                log::info!("connected to {peer}, requesting session");
                self.set_status(format!("connected to {peer}"), note);
            }
            ClientEvent::SessionStarted { info, lanes, target, started } => {
                log::info!("monitor accepted session with id: {}", info.hash);
                if info.libtkm_version.is_empty() {
                    log::warn!("libtkm version not provided by monitor for session {}", info.hash);
                } else if info.libtkm_version != SCHEMA_VERSION {
                    let msg = format!(
                        "target data interface mismatch (device: v{} reader: v{SCHEMA_VERSION}); invalid data may be recorded",
                        info.libtkm_version
                    );
                    if self.args.strict {
                        return Control::Quit(Some(msg));
                    }
                    log::warn!("{msg}");
                }
                for l in &lanes {
                    log::debug!("lane {} every {:?}: {:?}", l.name, l.interval, l.sources);
                }
                // Log packages only come when there are entries, so a lane
                // with nothing else doesn't say when data is due.
                let fastest = lanes
                    .iter()
                    .filter(|l| !l.interval.is_zero() && l.sources.iter().any(|s| *s != DataSource::LogPackage))
                    .map(|l| l.interval)
                    .min();
                self.watchdog = self.args.inactivity_timeout().max(fastest.unwrap_or_default() + Duration::from_secs(1));
                self.outputs.begin(&info, &target, started);
                self.last_data = Instant::now();
                self.session = Some(info.clone());
                self.lanes = lanes.clone();
                log::info!("reading data started for session: {}", info.hash);
                self.set_status(format!("session {} on {}", info.hash, target.name), note);
                note(Note::Session(info, lanes));
            }
            ClientEvent::Sample(s) => {
                self.last_data = Instant::now();
                self.samples += 1;
                self.outputs.sample(&s);
                note(Note::Sample(s));
            }
            ClientEvent::Status(st) => {
                use monitor::status::What;
                match What::try_from(st.what) {
                    Ok(What::Ok) | Ok(What::Progress) => log::debug!("monitor status ({}): {:?} {}", st.request_id, st.what, st.reason),
                    w => {
                        let what = match w {
                            Ok(What::Busy) => "Busy",
                            _ => "Error",
                        };
                        let msg = format!("Status: {what} Reason: {}", st.reason);
                        eprintln!("--------------------------------------------------\n{msg}\n--------------------------------------------------");
                        self.set_status(msg, note);
                        return Control::Quit(None);
                    }
                }
            }
            ClientEvent::Disconnected { reason } => {
                log::warn!("disconnected: {reason}");
                self.close_session();
                self.set_status(format!("disconnected: {reason}"), note);
            }
            ClientEvent::Finished => {}
        }
        Control::Continue
    }

    /// Stops the client (waiting up to 0.5 s for it to send
    /// `StopCollecting` and close) and closes the session (the database is
    /// flushed when the engine is dropped).
    pub fn stop(&mut self) {
        if let Some(c) = self.client.take() {
            c.stop();
            // Give the client a moment to send StopCollecting and close.
            let deadline = Instant::now() + Duration::from_millis(500);
            while !c.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.close_session();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Runs without the TUI until SIGINT/SIGTERM or a fatal condition.
///
/// # Returns
/// `Ok(())` on a normal end; an error message otherwise.
pub fn run_headless(args: &Args) -> Result<(), String> {
    if args.database.is_none() && args.json.is_none() {
        log::warn!("no output selected; use --database, --json or --tui");
    }
    let (sig_tx, sig_rx) = mpsc::channel();
    ctrlc::set_handler(move || {
        let _ = sig_tx.send(());
    })
    .map_err(|e| format!("cannot install signal handler: {e}"))?;

    let mut engine = Engine::start(args)?;
    loop {
        if sig_rx.try_recv().is_ok() {
            log::info!("signal received, stopping");
            break;
        }
        match engine.poll(Duration::from_millis(200), |_| {}) {
            Control::Continue => {}
            Control::Quit(None) => break,
            Control::Quit(Some(e)) => return Err(e),
        }
    }
    engine.stop();
    log::info!("{} samples received", engine.samples);
    Ok(())
}
