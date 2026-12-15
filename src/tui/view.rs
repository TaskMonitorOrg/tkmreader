// SPDX-License-Identifier: GPL-3.0-or-later

//! Drawing of the TUI screen.
//!
//! ```text
//! ┌ header: device, session, status, outputs ─────────────────────────────┐
//! ┌ cpu: total chart + per-core bars ─────────┐┌ mem: gauges + chart ─────┐
//! ┌ pressure chart ──┐┌ disks / wireless ────┐┌ system: events, vmstat ──┐
//! ┌ processes or contexts table ──────────────────────────────────────────┐
//! └ keys ─────────────────────────────────────────────────────────────────┘
//! ```
//!
//! The logs view keeps the header and footer and fills the rest with the log
//! entries table, newest first, under a line with the active filters.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Block, BorderType, Cell, Chart, Dataset, GraphType, Paragraph, Row, Table};

use super::{App, LEVELS, SortKey, Tab, View};
use crate::proto::logger::log_entry::Priority;
use crate::cli::Args;
use crate::model::{Model, Series};
use crate::reader::Engine;
use crate::sample::TimeSource;

/// Clock used on the chart x axes.
const CLOCK: TimeSource = TimeSource::Monotonic;
/// Text rows of the memory panel (two bars and four value lines).
const MEM_TEXT_ROWS: u16 = 6;
/// Fewest rows worth drawing the memory chart in.
const MIN_CHART_ROWS: u16 = 3;
/// Accent colour of panel titles.
const ACCENT: Color = Color::Cyan;

/// Draws the whole screen.
pub fn draw(f: &mut Frame, app: &mut App, engine: &Engine, args: &Args) {
    // The cpu/mem row never gets shorter than the memory text (MEM_TEXT_ROWS
    // plus borders), so its labels are not cut on short terminals.
    let h = f.area().height;
    let top_h = (h * 32 / 100).max(MEM_TEXT_ROWS + 2);
    let mid_h = (h * 26 / 100).max(6);
    let [header, top, mid, bottom, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(top_h),
        Constraint::Length(mid_h),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(f.area());
    draw_header(f, header, app, engine, args);
    if app.view == View::Logs {
        let body = Rect { height: footer.y.saturating_sub(top.y), ..top };
        draw_logs(f, body, app);
        draw_footer(f, footer, app);
        return;
    }

    let [cpu, mem] = Layout::horizontal([Constraint::Percentage(62), Constraint::Percentage(38)]).areas(top);
    draw_cpu(f, cpu, app);
    draw_mem(f, mem, app);

    let [psi, io, sys] =
        Layout::horizontal([Constraint::Percentage(36), Constraint::Percentage(34), Constraint::Percentage(30)]).areas(mid);
    draw_psi(f, psi, app);
    draw_io(f, io, &app.model);
    draw_sys(f, sys, &app.model);

    match app.tab {
        Tab::Processes => draw_procs(f, bottom, app),
        Tab::Contexts => draw_contexts(f, bottom, app),
    }
    draw_footer(f, footer, app);
}

/// A rounded panel with a coloured title.
fn panel(title: &str) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(Color::DarkGray))
        .title(Span::styled(format!(" {title} "), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)))
}

/// Green to red by load.
fn load_color(pct: f64) -> Color {
    match pct {
        p if p >= 85.0 => Color::Red,
        p if p >= 60.0 => Color::LightRed,
        p if p >= 35.0 => Color::Yellow,
        _ => Color::Green,
    }
}

/// A horizontal bar `■■■■····` of `width` cells for `pct` percent.
fn bar(pct: f64, width: usize) -> Vec<Span<'static>> {
    let filled = ((pct.clamp(0.0, 100.0) / 100.0) * width as f64).round() as usize;
    vec![
        Span::styled("■".repeat(filled), Style::new().fg(load_color(pct))),
        Span::styled("·".repeat(width.saturating_sub(filled)), Style::new().fg(Color::DarkGray)),
    ]
}

/// Chart points of a series in the visible window.
fn pts(s: &Series, from: f64) -> Vec<(f64, f64)> {
    s.points(CLOCK, from).into_iter().map(|[x, y]| (x, y)).collect()
}

/// Human size from KiB.
fn kib(v: u64) -> String {
    let v = v as f64;
    if v >= 1024.0 * 1024.0 {
        format!("{:.1}G", v / 1024.0 / 1024.0)
    } else if v >= 1024.0 {
        format!("{:.1}M", v / 1024.0)
    } else {
        format!("{v:.0}K")
    }
}

/// Visible x range `[from, to]` of the charts.
fn x_range(app: &App) -> (f64, f64) {
    let to = app.model.now_x(CLOCK);
    (to - app.window_secs() as f64, to)
}

/// One line chart with fixed y bounds.
fn chart<'a>(datasets: Vec<Dataset<'a>>, (from, to): (f64, f64), ymax: f64, ylabel: &'a str) -> Chart<'a> {
    Chart::new(datasets)
        .x_axis(Axis::default().bounds([from, to.max(from + 1.0)]).style(Style::new().fg(Color::DarkGray)))
        .y_axis(
            Axis::default()
                .bounds([0.0, ymax])
                .labels([Span::raw("0"), Span::raw(format!("{ymax:.0}{ylabel}"))])
                .style(Style::new().fg(Color::DarkGray)),
        )
        .legend_position(None)
}

/// A named line dataset.
fn line<'a>(name: &'a str, data: &'a [(f64, f64)], color: Color) -> Dataset<'a> {
    Dataset::default().name(name).data(data).marker(Marker::Braille).graph_type(GraphType::Line).style(Style::new().fg(color))
}

/// A colour key for a panel's bottom border, e.g. `─ all usr sys ─`.
fn legend(items: &[(&str, Color)]) -> Line<'static> {
    let mut v = vec![Span::raw(" ")];
    for (n, c) in items {
        v.push(Span::styled(format!("━ {n} "), Style::new().fg(*c)));
    }
    Line::from(v)
}

/// Header: device, session, link status and outputs.
fn draw_header(f: &mut Frame, area: Rect, app: &App, engine: &Engine, args: &Args) {
    let session = engine.session.as_ref().map(|s| s.hash.as_str()).unwrap_or("-");
    let cores = engine.session.as_ref().map(|s| s.core_count).unwrap_or(0);
    let mut out = format!("{} · {} rows", engine.outputs.describe(), engine.outputs.rows());
    if let Some(e) = engine.outputs.last_error() {
        out = format!("{out} · DB error: {e}");
    }
    let tab = |label: String, on: bool| {
        if on {
            Span::styled(format!(" {label} "), Style::new().fg(Color::Black).bg(ACCENT).bold())
        } else {
            Span::styled(format!(" {label} "), Style::new().fg(Color::Gray))
        }
    };
    let l1 = Line::from(vec![
        tab("1 dashboard".into(), app.view == View::Dashboard),
        tab(format!("2 logs ({})", app.model.log_total), app.view == View::Logs),
        Span::raw("  "),
        Span::styled("tkmreader ", Style::new().fg(ACCENT).bold()),
        Span::raw(format!("{} ({}:{})", args.name, args.address, args.port)),
        Span::styled("  session ", Style::new().fg(Color::DarkGray)),
        Span::raw(session.to_string()),
        Span::styled("  cores ", Style::new().fg(Color::DarkGray)),
        Span::raw(cores.to_string()),
        Span::styled("  samples ", Style::new().fg(Color::DarkGray)),
        Span::raw(engine.samples.to_string()),
        Span::styled("  window ", Style::new().fg(Color::DarkGray)),
        Span::raw(format!("{}s", app.window_secs())),
    ]);
    let l2 = Line::from(vec![
        Span::styled(if engine.session.is_some() { "● " } else { "○ " }, Style::new().fg(if engine.session.is_some() { Color::Green } else { Color::Yellow })),
        Span::raw(engine.status.clone()),
        Span::styled("  → ", Style::new().fg(Color::DarkGray)),
        Span::raw(out),
    ]);
    f.render_widget(Paragraph::new(vec![l1, l2]).block(Block::new().borders(ratatui::widgets::Borders::BOTTOM).border_style(Style::new().fg(Color::DarkGray))), area);
}

/// CPU: total usage chart and per-core bars.
fn draw_cpu(f: &mut Frame, area: Rect, app: &App) {
    let m = &app.model;
    let total = m.cpu.as_ref().and_then(|c| c.cpu.as_ref()).map(|c| c.all).unwrap_or(0);
    let block = panel("cpu")
        .title_top(Line::from(format!(" {total}% ")).right_aligned())
        .title_bottom(legend(&[("all", Color::Green), ("usr", Color::Blue), ("sys", Color::Red), ("iow", Color::Yellow)]));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let ncores = m.cpu.as_ref().map(|c| c.core.len()).unwrap_or(0);
    let cols = if ncores > 16 { 2 } else { 1 };
    let core_w = if ncores == 0 { 0 } else { 22 * cols as u16 };
    let [plot, cores] = Layout::horizontal([Constraint::Min(10), Constraint::Length(core_w)]).areas(inner);

    let xr = x_range(app);
    let (all, usr, sys, iow) = (pts(&m.cpu_total.all, xr.0), pts(&m.cpu_total.usr, xr.0), pts(&m.cpu_total.sys, xr.0), pts(&m.cpu_total.iow, xr.0));
    let ds = vec![line("all", &all, Color::Green), line("usr", &usr, Color::Blue), line("sys", &sys, Color::Red), line("iow", &iow, Color::Yellow)];
    f.render_widget(chart(ds, xr, 100.0, "%"), plot);

    if let Some(st) = &m.cpu {
        let rows_per_col = (ncores as f64 / cols as f64).ceil() as usize;
        let col_areas = Layout::horizontal(vec![Constraint::Ratio(1, cols as u32); cols]).split(cores);
        for (ci, ca) in col_areas.iter().enumerate() {
            let lines: Vec<Line> = st
                .core
                .iter()
                .skip(ci * rows_per_col)
                .take(rows_per_col)
                .map(|c| {
                    let mut v = vec![Span::styled(format!("{:>5} ", c.name), Style::new().fg(Color::Gray))];
                    v.extend(bar(c.all as f64, 10));
                    v.push(Span::raw(format!("{:>4}%", c.all)));
                    Line::from(v)
                })
                .collect();
            f.render_widget(Paragraph::new(lines), *ca);
        }
    }
}

/// Memory: gauges and a usage chart.
fn draw_mem(f: &mut Frame, area: Rect, app: &App) {
    let m = &app.model;
    let block = panel("mem").title_bottom(legend(&[("mem", Color::Magenta), ("swap", Color::LightRed)]));
    let inner = block.inner(area);
    f.render_widget(block, area);
    // The labels come first; the chart only takes the rows left over, and
    // is left out when fewer than MIN_CHART_ROWS remain.
    let chart_rows = inner.height.saturating_sub(MEM_TEXT_ROWS);
    let chart_rows = if chart_rows >= MIN_CHART_ROWS { chart_rows } else { 0 };
    let [text, plot] = Layout::vertical([Constraint::Min(0), Constraint::Length(chart_rows)]).areas(inner);

    let mut lines = Vec::new();
    if let Some(mi) = &m.mem {
        let used = mi.mem_total.saturating_sub(mi.mem_available);
        let used_pct = if mi.mem_total > 0 { used as f64 / mi.mem_total as f64 * 100.0 } else { 0.0 };
        let swap_used = mi.swap_total.saturating_sub(mi.swap_free);
        let swap_pct = if mi.swap_total > 0 { swap_used as f64 / mi.swap_total as f64 * 100.0 } else { 0.0 };
        let w = (text.width as usize).saturating_sub(24).clamp(4, 40);
        let mut l = vec![Span::raw(format!("used  {:>7} ", kib(used)))];
        l.extend(bar(used_pct, w));
        l.push(Span::raw(format!(" {used_pct:>3.0}%")));
        lines.push(Line::from(l));
        let mut l = vec![Span::raw(format!("swap  {:>7} ", kib(swap_used)))];
        l.extend(bar(swap_pct, w));
        l.push(Span::raw(format!(" {swap_pct:>3.0}%")));
        lines.push(Line::from(l));
        lines.push(Line::from(format!("total {:>7}  avail {:>7}", kib(mi.mem_total), kib(mi.mem_available))));
        lines.push(Line::from(format!("cache {:>7}  slab  {:>7}", kib(mi.mem_cached), kib(mi.slab))));
        lines.push(Line::from(format!("activ {:>7}  inact {:>7}", kib(mi.active), kib(mi.inactive))));
        lines.push(Line::from(format!("swapT {:>7}  swapC {:>7}", kib(mi.swap_total), kib(mi.swap_cached))));
    } else {
        lines.push(Line::from("waiting for meminfo…".dark_gray()));
    }
    f.render_widget(Paragraph::new(lines), text);

    if plot.height == 0 {
        return;
    }
    let xr = x_range(app);
    let (mem, swap) = (pts(&m.mem_used_pct, xr.0), pts(&m.swap_used_pct, xr.0));
    f.render_widget(chart(vec![line("mem", &mem, Color::Magenta), line("swap", &swap, Color::LightRed)], xr, 100.0, "%"), plot);
}

/// Pressure stall information (avg10).
fn draw_psi(f: &mut Frame, area: Rect, app: &App) {
    let m = &app.model;
    let xr = x_range(app);
    let series = [
        ("cpu some", &m.psi_cpu_some, Color::Green),
        ("mem some", &m.psi_mem_some, Color::Magenta),
        ("mem full", &m.psi_mem_full, Color::LightMagenta),
        ("io some", &m.psi_io_some, Color::Yellow),
        ("io full", &m.psi_io_full, Color::LightRed),
    ];
    let data: Vec<Vec<(f64, f64)>> = series.iter().map(|(_, s, _)| pts(s, xr.0)).collect();
    let ymax = series.iter().map(|(_, s, _)| s.max_in(CLOCK, xr.0)).fold(10.0, f64::max).ceil();
    let ds = series.iter().zip(&data).map(|((n, _, c), d)| line(n, d, *c)).collect();
    let block = panel("pressure avg10").title_bottom(legend(&[("cpu", Color::Green), ("mem", Color::Magenta), ("mem full", Color::LightMagenta), ("io", Color::Yellow), ("io full", Color::LightRed)]));
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(chart(ds, xr, ymax, "%"), inner);
}

/// Disks and wireless interfaces.
fn draw_io(f: &mut Frame, area: Rect, m: &Model) {
    let block = panel("disks · wireless");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let hdr = Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD);
    let mut rows: Vec<Row> = m
        .disks
        .iter()
        .map(|(name, d)| {
            Row::new(vec![
                Cell::from(name.clone()),
                Cell::from(format!("{:.1}", d.reads_ps)),
                Cell::from(format!("{:.1}", d.writes_ps)),
                Cell::from(Line::from(format!("{:.0}%", d.busy_pct)).style(Style::new().fg(load_color(d.busy_pct)))),
            ])
        })
        .collect();
    for (name, w) in &m.wlan {
        rows.push(
            Row::new(vec![
                Cell::from(format!("{name} (wl)")),
                Cell::from(format!("lnk {}", w.latest.quality_link)),
                Cell::from(format!("lvl {}", w.latest.quality_level)),
                Cell::from(format!("nse {}", w.latest.quality_noise)),
            ])
            .style(Style::new().fg(Color::LightBlue)),
        );
    }
    let t = Table::new(rows, [Constraint::Min(8), Constraint::Length(8), Constraint::Length(8), Constraint::Length(7)])
        .header(Row::new(["device", "rd/s", "wr/s", "busy"]).style(hdr));
    f.render_widget(t, inner);
}

/// Process events and vmstat rates.
fn draw_sys(f: &mut Frame, area: Rect, m: &Model) {
    let block = panel("system");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let k = |s: &'static str| Span::styled(format!("{s:<12}"), Style::new().fg(Color::Gray));
    let mut lines = Vec::new();
    if let Some(e) = &m.proc_event {
        lines.push(Line::from(vec![k("fork/exec"), Span::raw(format!("{} / {}", e.fork_count, e.exec_count))]));
        lines.push(Line::from(vec![k("exit"), Span::raw(e.exit_count.to_string())]));
    }
    if m.vm.is_some() {
        let r = &m.vm_rates;
        lines.push(Line::from(vec![k("pgin/out"), Span::raw(format!("{:.0} / {:.0} /s", r[0], r[1]))]));
        lines.push(Line::from(vec![k("swpin/out"), Span::raw(format!("{:.0} / {:.0} /s", r[2], r[3]))]));
        lines.push(Line::from(vec![k("majfault"), Span::raw(format!("{:.1} /s", r[4]))]));
        let oom = m.vm.as_ref().map(|(v, _)| v.oom_kill).unwrap_or(0);
        lines.push(Line::from(vec![k("oom_kill"), Span::styled(oom.to_string(), Style::new().fg(if oom > 0 { Color::Red } else { Color::Reset }))]));
    }
    lines.push(Line::from(vec![k("processes"), Span::raw(m.procs.len().to_string())]));
    lines.push(Line::from(vec![k("contexts"), Span::raw(m.contexts.len().to_string())]));
    if lines.len() == 2 && m.samples == 0 {
        lines.insert(0, Line::from("waiting for data…".dark_gray()));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// Title of the bottom table with its sort marker.
fn table_title(app: &App, what: &str, n: usize) -> String {
    let key = match app.sort {
        SortKey::Cpu => "cpu",
        SortKey::Mem => "mem",
        SortKey::Pid => "pid",
        SortKey::Name => "name",
    };
    format!("{what} ({n}) · sort {key} {}", if app.desc { "↓" } else { "↑" })
}

/// Row highlight for the selected line.
fn selected() -> Style {
    Style::new().bg(Color::DarkGray).add_modifier(Modifier::BOLD)
}

/// Process table.
fn draw_procs(f: &mut Frame, area: Rect, app: &mut App) {
    let mut v: Vec<_> = app.model.procs.iter().collect();
    v.sort_by(|a, b| match app.sort {
        SortKey::Cpu => a.cpu_percent.cmp(&b.cpu_percent).then(a.pid.cmp(&b.pid)),
        SortKey::Mem => a.mem_rss.cmp(&b.mem_rss).then(a.pid.cmp(&b.pid)),
        SortKey::Pid => a.pid.cmp(&b.pid),
        SortKey::Name => a.comm.cmp(&b.comm).then(a.pid.cmp(&b.pid)),
    });
    if app.desc {
        v.reverse();
    }
    let rows: Vec<Row> = v
        .iter()
        .map(|p| {
            Row::new(vec![
                Cell::from(p.pid.to_string()),
                Cell::from(p.nstgid.to_string()),
                Cell::from(p.ppid.to_string()),
                Cell::from(p.comm.clone()),
                Cell::from(p.ctx_name.clone()),
                Cell::from(Line::from(format!("{}", p.cpu_percent)).style(Style::new().fg(load_color(p.cpu_percent as f64)))),
                Cell::from(kib(p.mem_rss)),
                Cell::from(kib(p.mem_pss)),
                Cell::from(p.fd_count.to_string()),
                Cell::from(p.cpu_time.to_string()),
            ])
        })
        .collect();
    let n = rows.len();
    let t = Table::new(
        rows,
        [
            Constraint::Length(7),
            Constraint::Length(7),
            Constraint::Length(7),
            Constraint::Min(16),
            Constraint::Min(12),
            Constraint::Length(5),
            Constraint::Length(8),
            Constraint::Length(8),
            Constraint::Length(5),
            Constraint::Length(10),
        ],
    )
    .header(Row::new(["pid", "cpid", "ppid", "name", "context", "cpu%", "rss", "pss", "fds", "cpu time"]).style(Style::new().fg(Color::Gray).bold()))
    .row_highlight_style(selected())
    .block(panel(&table_title(app, "processes", n)));
    f.render_stateful_widget(t, area, &mut app.table);
}

/// Context table.
fn draw_contexts(f: &mut Frame, area: Rect, app: &mut App) {
    let mut v: Vec<_> = app.model.contexts.iter().collect();
    v.sort_by(|a, b| match app.sort {
        SortKey::Cpu => a.total_cpu_percent.cmp(&b.total_cpu_percent).then(a.ctx_id.cmp(&b.ctx_id)),
        SortKey::Mem => a.total_mem_rss.cmp(&b.total_mem_rss).then(a.ctx_id.cmp(&b.ctx_id)),
        SortKey::Pid => a.ctx_id.cmp(&b.ctx_id),
        SortKey::Name => a.ctx_name.cmp(&b.ctx_name),
    });
    if app.desc {
        v.reverse();
    }
    let rows: Vec<Row> = v
        .iter()
        .map(|c| {
            Row::new(vec![
                Cell::from(c.ctx_name.clone()),
                Cell::from(format!("{:016x}", c.ctx_id)),
                Cell::from(Line::from(c.total_cpu_percent.to_string()).style(Style::new().fg(load_color(c.total_cpu_percent as f64)))),
                Cell::from(kib(c.total_mem_rss)),
                Cell::from(kib(c.total_mem_pss)),
                Cell::from(c.total_fd_count.to_string()),
                Cell::from(c.total_cpu_time.to_string()),
            ])
        })
        .collect();
    let n = rows.len();
    let t = Table::new(
        rows,
        [
            Constraint::Min(16),
            Constraint::Length(17),
            Constraint::Length(5),
            Constraint::Length(8),
            Constraint::Length(8),
            Constraint::Length(6),
            Constraint::Length(10),
        ],
    )
    .header(Row::new(["context", "id", "cpu%", "rss", "pss", "fds", "cpu time"]).style(Style::new().fg(Color::Gray).bold()))
    .row_highlight_style(selected())
    .block(panel(&table_title(app, "contexts", n)));
    f.render_stateful_widget(t, area, &mut app.table);
}

/// Key help and the newest log line.
fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let key = |k: &'static str| Span::styled(k, Style::new().fg(ACCENT).bold());
    let mut spans = if app.log_filter.editing {
        vec![key("enter"), Span::raw(" keep filter  "), key("esc"), Span::raw(" clear filter  ")]
    } else if app.view == View::Logs {
        vec![
            key("q"), Span::raw(" quit  "),
            key("1 2"), Span::raw(" view  "),
            key("l [ ]"), Span::raw(" level  "),
            key("/"), Span::raw(" text filter  "),
            key("x"), Span::raw(" clear filters  "),
        ]
    } else {
        vec![
            key("q"), Span::raw(" quit  "),
            key("1 2"), Span::raw(" view  "),
            key("tab"), Span::raw(" procs/contexts  "),
            key("c m p n"), Span::raw(" sort  "),
            key("r"), Span::raw(" reverse  "),
            key("+ -"), Span::raw(" window  "),
        ]
    };
    if let Some(l) = app.log.back() {
        spans.push(Span::styled(format!("│ {l}"), Style::new().fg(Color::DarkGray)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Colour of a log level.
fn level_color(prio: i32) -> Color {
    match Priority::try_from(prio) {
        Ok(Priority::Fatal) => Color::Magenta,
        Ok(Priority::Error) => Color::Red,
        Ok(Priority::Warn) => Color::Yellow,
        Ok(Priority::Notice) => Color::Cyan,
        Ok(Priority::Info) => Color::Green,
        Ok(Priority::Debug) => Color::Gray,
        _ => Color::DarkGray,
    }
}

/// Local date and time of an epoch second, `MM-DD HH:MM:SS`, followed by
/// the microseconds of that second, `.uuuuuu`.
fn local_time(secs: u64, usecs: u32) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|d| format!("{}.{usecs:06}", d.with_timezone(&chrono::Local).format("%m-%d %H:%M:%S")))
        .unwrap_or_else(|| mono_time(secs, usecs))
}

/// Seconds and microseconds of a clock as `S.uuuuuu`.
fn mono_time(secs: u64, usecs: u32) -> String {
    format!("{secs}.{usecs:06}")
}

/// Logs view: a filter line and the entries that pass it, newest first.
fn draw_logs(f: &mut Frame, area: Rect, app: &mut App) {
    let [filter_area, table_area] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    let lf = &app.log_filter;
    let needle = lf.text.to_lowercase();
    let rows: Vec<Row> = app
        .model
        .logs
        .iter()
        .rev()
        .filter(|e| lf.matches(e, &needle))
        .map(|e| {
            let color = level_color(e.prio);
            Row::new(vec![
                Cell::from(local_time(e.system_time_sec, e.system_time_usec)),
                Cell::from(mono_time(e.monotonic_time_sec, e.monotonic_time_usec)),
                Cell::from(Span::styled(crate::json::prio_name(e.prio), Style::new().fg(color).bold())),
                Cell::from(e.app_name.clone()),
                Cell::from(e.pid.to_string()),
                Cell::from(e.cpid.to_string()),
                Cell::from(app.model.context_name(e.cid, e.pid).map(str::to_string).unwrap_or_else(|| format!("{:x}", e.cid))),
                Cell::from(Span::styled(e.message.clone(), Style::new().fg(if e.prio <= Priority::Warn as i32 { color } else { Color::Reset }))),
            ])
        })
        .collect();
    let shown = rows.len();

    // Filter line: the level buttons, then the text filter.
    let mut spans = vec![
        Span::styled(" level ", Style::new().fg(Color::DarkGray)),
        Span::styled(format!("{:<7}", format!("{}+", lf.level.as_str_name())), Style::new().fg(level_color(lf.level as i32)).bold()),
        Span::styled(" │ ", Style::new().fg(Color::DarkGray)),
    ];
    for l in LEVELS {
        let on = (l as i32) <= (lf.level as i32);
        let style = if on { Style::new().fg(level_color(l as i32)).bold() } else { Style::new().fg(Color::DarkGray) };
        spans.push(Span::styled(format!("{} ", l.as_str_name()), style));
    }
    spans.push(Span::styled("  text ", Style::new().fg(Color::DarkGray)));
    if lf.editing {
        spans.push(Span::styled(format!("{}▏", lf.text), Style::new().fg(Color::White).bg(Color::DarkGray)));
    } else if lf.text.is_empty() {
        spans.push(Span::styled("(none, / to edit)", Style::new().fg(Color::DarkGray)));
    } else {
        spans.push(Span::styled(format!("\"{}\"", lf.text), Style::new().fg(ACCENT)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), filter_area);

    let kept = app.model.logs.len();
    let title = if lf.active() {
        format!("logs · {shown} of {kept} kept · {} received", app.model.log_total)
    } else {
        format!("logs · {kept} kept · {} received", app.model.log_total)
    };
    let t = Table::new(
        rows,
        [
            Constraint::Length(21),
            Constraint::Length(15),
            Constraint::Length(7),
            Constraint::Length(16),
            Constraint::Length(7),
            Constraint::Length(7),
            Constraint::Length(16),
            Constraint::Min(20),
        ],
    )
    .header(Row::new(["time", "mono", "level", "app", "pid", "cpid", "context", "message"]).style(Style::new().fg(Color::Gray).bold()))
    .row_highlight_style(selected())
    .block(panel(&title));
    if shown == 0 {
        app.log_table.select(Some(0));
    } else if app.log_table.selected().is_some_and(|k| k >= shown) {
        app.log_table.select(Some(shown - 1));
    }
    f.render_stateful_widget(t, table_area, &mut app.log_table);
}
