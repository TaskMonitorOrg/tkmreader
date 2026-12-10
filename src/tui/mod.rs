// SPDX-License-Identifier: GPL-3.0-or-later

//! Terminal UI (`tkmreader --tui`), in the spirit of btop: live charts for
//! CPU, memory and pressure, tables for disks, wireless and processes,
//! while the [`Engine`] keeps recording to the selected outputs.
//!
//! Built on ratatui (<https://ratatui.rs>) with the crossterm backend.
//!
//! # Keys
//! `q`/`Esc`/`Ctrl-C` quit, `Tab` switches processes/contexts, `↑`/`↓`/
//! `PgUp`/`PgDn` move the selection, `c`/`m`/`p`/`n` sort by CPU, memory,
//! PID or name, `r` reverses the order, `+`/`-` change the chart window.

mod view;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::widgets::TableState;

use crate::cli::Args;
use crate::model::Model;
use crate::reader::{Control, Engine, Note};

/// Chart windows offered by `+`/`-`, seconds.
const WINDOWS: [u64; 6] = [30, 60, 120, 300, 600, 1800];
/// Redraw period when nothing else triggers one.
const FRAME: Duration = Duration::from_millis(250);
/// Shortest time between redraws caused by incoming data.
const DATA_FRAME: Duration = Duration::from_millis(100);
/// Lines kept in the event log.
const LOG_LINES: usize = 50;

/// Which table the bottom panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// Processes from ProcInfo.
    Processes,
    /// Contexts from ContextInfo.
    Contexts,
}

/// Sort key of the process and context tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    /// CPU percent.
    Cpu,
    /// Resident memory.
    Mem,
    /// PID (or context id).
    Pid,
    /// Name.
    Name,
}

/// UI state.
pub struct App {
    /// Live data drawn by the views.
    pub model: Model,
    /// Index into [`WINDOWS`].
    pub window: usize,
    /// Bottom table.
    pub tab: Tab,
    /// Table sort key.
    pub sort: SortKey,
    /// Descending sort when true.
    pub desc: bool,
    /// Selection in the bottom table.
    pub table: TableState,
    /// Recent status messages, newest last.
    pub log: VecDeque<String>,
}

impl App {
    /// Empty UI state.
    fn new() -> Self {
        Self {
            model: Model::new(),
            window: 2,
            tab: Tab::Processes,
            sort: SortKey::Cpu,
            desc: true,
            table: TableState::default().with_selected(Some(0)),
            log: VecDeque::new(),
        }
    }

    /// Chart window in seconds.
    pub fn window_secs(&self) -> u64 {
        WINDOWS[self.window]
    }

    /// Applies an engine notification.
    fn note(&mut self, n: Note) {
        match n {
            Note::Session(info, _) => {
                self.model = Model::new();
                self.push_log(format!("session {} (cores {}, libtkm {})", info.hash, info.core_count, info.libtkm_version));
            }
            Note::Sample(s) => self.model.ingest(&s),
            Note::Status(s) => self.push_log(s),
        }
    }

    /// Adds a log line with the local time.
    fn push_log(&mut self, s: String) {
        if self.log.len() >= LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(format!("{} {s}", chrono::Local::now().format("%H:%M:%S")));
    }

    /// Handles a key; returns false to quit.
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        let sort = |app: &mut App, k: SortKey| {
            if app.sort == k {
                app.desc = !app.desc;
            } else {
                app.sort = k;
                app.desc = matches!(k, SortKey::Cpu | SortKey::Mem);
            }
        };
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return false,
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => return false,
            KeyCode::Tab | KeyCode::BackTab => {
                self.tab = if self.tab == Tab::Processes { Tab::Contexts } else { Tab::Processes };
                self.table.select(Some(0));
            }
            KeyCode::Down | KeyCode::Char('j') => self.table.scroll_down_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.table.scroll_up_by(1),
            KeyCode::PageDown => self.table.scroll_down_by(10),
            KeyCode::PageUp => self.table.scroll_up_by(10),
            KeyCode::Home => self.table.select_first(),
            KeyCode::End => self.table.select_last(),
            KeyCode::Char('c') => sort(self, SortKey::Cpu),
            KeyCode::Char('m') => sort(self, SortKey::Mem),
            KeyCode::Char('p') => sort(self, SortKey::Pid),
            KeyCode::Char('n') => sort(self, SortKey::Name),
            KeyCode::Char('r') => self.desc = !self.desc,
            KeyCode::Char('+') | KeyCode::Char('=') => self.window = (self.window + 1).min(WINDOWS.len() - 1),
            KeyCode::Char('-') => self.window = self.window.saturating_sub(1),
            _ => {}
        }
        true
    }
}

/// Runs the TUI until the user quits.
///
/// # Errors
/// A message when an output cannot be opened, the terminal fails, or the
/// engine stops with an error.
pub fn run(args: &Args) -> Result<(), String> {
    if args.json.as_deref() == Some("stdout") {
        return Err("--json stdout cannot be combined with --tui; give a file path".into());
    }
    let mut engine = Engine::start(args)?;
    let mut app = App::new();
    let mut terminal = ratatui::init();
    let result = (|| -> Result<(), String> {
        let mut last_draw = Instant::now() - FRAME;
        loop {
            let (mut dirty, mut key_dirty) = (false, false);
            match engine.poll(Duration::from_millis(30), |n| {
                dirty = true;
                app.note(n);
            }) {
                Control::Continue => {}
                Control::Quit(None) => return Ok(()),
                Control::Quit(Some(e)) => return Err(e),
            }
            while event::poll(Duration::ZERO).map_err(|e| e.to_string())? {
                match event::read().map_err(|e| e.to_string())? {
                    Event::Key(k) if k.kind != KeyEventKind::Release => {
                        if !app.key(k.code, k.modifiers) {
                            return Ok(());
                        }
                        key_dirty = true;
                    }
                    Event::Resize(..) => key_dirty = true,
                    _ => {}
                }
            }
            let since = last_draw.elapsed();
            if key_dirty || (dirty && since >= DATA_FRAME) || since >= FRAME {
                terminal.draw(|f| view::draw(f, &mut app, &engine, args)).map_err(|e| e.to_string())?;
                last_draw = Instant::now();
            }
        }
    })();
    ratatui::restore();
    engine.stop();
    result
}
