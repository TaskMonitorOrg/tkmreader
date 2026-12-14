// SPDX-License-Identifier: GPL-3.0-or-later

//! Terminal UI (`tkmreader --tui`), in the spirit of btop: a dashboard with
//! live charts for CPU, memory and pressure and tables for disks, wireless
//! and processes, and a logs view with the newest log entries of the
//! session, while the [`Engine`] keeps recording to the selected outputs.
//!
//! Built on ratatui (<https://ratatui.rs>) with the crossterm backend.
//!
//! # Keys
//! `q`/`Esc`/`Ctrl-C` quit, `1`/`2` (or `F1`/`F2`, `v` to toggle) switch
//! between the dashboard and the logs view, `↑`/`↓`/`PgUp`/`PgDn` move the
//! selection.
//!
//! Dashboard: `Tab` switches processes/contexts, `c`/`m`/`p`/`n` sort by
//! CPU, memory, PID or name, `r` reverses the order, `+`/`-` change the
//! chart window.
//!
//! Logs: `l` (or `[`/`]`) sets the lowest level shown, `/` edits the text
//! filter (`Enter` keeps it, `Esc` clears it), `x` clears both filters.

mod view;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::widgets::TableState;

use crate::cli::Args;
use crate::model::Model;
use crate::proto::logger::{self, log_entry::Priority};
use crate::reader::{Control, Engine, Note};

/// Chart windows offered by `+`/`-`, seconds.
const WINDOWS: [u64; 6] = [30, 60, 120, 300, 600, 1800];
/// Redraw period when nothing else triggers one.
const FRAME: Duration = Duration::from_millis(250);
/// Shortest time between redraws caused by incoming data.
const DATA_FRAME: Duration = Duration::from_millis(100);
/// Lines kept in the event log.
const LOG_LINES: usize = 50;

/// The screen shown below the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Charts and the process/context table.
    Dashboard,
    /// The log entries table.
    Logs,
}

/// Log levels from most to least severe, as `LogEntry.Priority` numbers them.
pub const LEVELS: [Priority; 7] = [
    Priority::Fatal,
    Priority::Error,
    Priority::Warn,
    Priority::Notice,
    Priority::Info,
    Priority::Debug,
    Priority::Verbose,
];

/// Filters of the logs view.
#[derive(Debug, Clone)]
pub struct LogFilter {
    /// Least severe level shown: entries with `prio <= level` pass.
    pub level: Priority,
    /// Text the message must contain (case-insensitive); empty for all.
    pub text: String,
    /// The text filter is being typed.
    pub editing: bool,
}

impl Default for LogFilter {
    fn default() -> Self {
        Self { level: Priority::Verbose, text: String::new(), editing: false }
    }
}

impl LogFilter {
    /// Whether an entry passes both filters.
    ///
    /// # Arguments
    /// * `e` - The entry.
    /// * `needle` - [`text`](Self::text) in lower case (computed once per frame).
    pub fn matches(&self, e: &logger::LogEntry, needle: &str) -> bool {
        e.prio <= self.level as i32 && (needle.is_empty() || e.message.to_lowercase().contains(needle))
    }

    /// Whether any filter is set.
    pub fn active(&self) -> bool {
        self.level != Priority::Verbose || !self.text.is_empty()
    }

    /// Shows one more (`up`) or one fewer level, stopping at the ends.
    fn step_level(&mut self, more: bool) {
        let k = LEVELS.iter().position(|l| *l == self.level).unwrap_or(LEVELS.len() - 1);
        let k = if more { (k + 1).min(LEVELS.len() - 1) } else { k.saturating_sub(1) };
        self.level = LEVELS[k];
    }

    /// Cycles the level from most to least verbose and around.
    fn cycle_level(&mut self) {
        let k = LEVELS.iter().position(|l| *l == self.level).unwrap_or(0);
        self.level = LEVELS[(k + LEVELS.len() - 1) % LEVELS.len()];
    }
}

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
    /// Screen shown.
    pub view: View,
    /// Selection in the logs table; row 0 is the newest entry.
    pub log_table: TableState,
    /// Filters of the logs view.
    pub log_filter: LogFilter,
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
            view: View::Dashboard,
            log_table: TableState::default().with_selected(Some(0)),
            log_filter: LogFilter::default(),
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
        if mods.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return false;
        }
        if self.log_filter.editing {
            self.edit_filter(code);
            return true;
        }
        match code {
            KeyCode::Char('1') | KeyCode::F(1) => {
                self.view = View::Dashboard;
                return true;
            }
            KeyCode::Char('2') | KeyCode::F(2) => {
                self.view = View::Logs;
                return true;
            }
            KeyCode::Char('v') => {
                self.view = if self.view == View::Logs { View::Dashboard } else { View::Logs };
                return true;
            }
            _ => {}
        }
        if self.view == View::Logs {
            return self.logs_key(code);
        }
        self.dashboard_key(code, mods)
    }

    /// Keys while the text filter is being typed.
    fn edit_filter(&mut self, code: KeyCode) {
        let f = &mut self.log_filter;
        match code {
            KeyCode::Enter => f.editing = false,
            KeyCode::Esc => {
                f.text.clear();
                f.editing = false;
            }
            KeyCode::Backspace => {
                f.text.pop();
            }
            KeyCode::Char(c) => f.text.push(c),
            _ => return,
        }
        self.log_table.select(Some(0));
    }

    /// Keys of the logs view; returns false to quit.
    fn logs_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return false,
            KeyCode::Char('/') => self.log_filter.editing = true,
            KeyCode::Char('l') => self.log_filter.cycle_level(),
            KeyCode::Char(']') => self.log_filter.step_level(true),
            KeyCode::Char('[') => self.log_filter.step_level(false),
            KeyCode::Char('x') => self.log_filter = LogFilter::default(),
            KeyCode::Down | KeyCode::Char('j') => self.log_table.scroll_down_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.log_table.scroll_up_by(1),
            KeyCode::PageDown => self.log_table.scroll_down_by(10),
            KeyCode::PageUp => self.log_table.scroll_up_by(10),
            KeyCode::Home => self.log_table.select_first(),
            KeyCode::End => self.log_table.select_last(),
            _ => return true,
        }
        if matches!(code, KeyCode::Char('l' | '[' | ']' | 'x')) {
            self.log_table.select(Some(0));
        }
        true
    }

    /// Keys of the dashboard; returns false to quit.
    fn dashboard_key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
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
