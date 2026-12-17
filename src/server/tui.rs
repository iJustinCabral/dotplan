use crate::plan::{filter_plan_for_view, list_projects};
use anyhow::Result;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::{Terminal, TerminalOptions, Viewport};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

const ENTER_ALT_SCREEN: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H";
const LEAVE_ALT_SCREEN: &[u8] = b"\x1b[?25h\x1b[?1049l";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputAction {
    None,
    Quit,
    ScrollUp(u16),
    ScrollDown(u16),
    PageUp,
    PageDown,
    HalfPageUp,
    HalfPageDown,
    Top,
    Bottom,
    Refresh,
    StartSearch,
    NextMatch,
    PrevMatch,
    FilterAll,
    FilterOpen,
    CycleProject,
    NextView,
    PrevView,
    ToggleHelp,
    Escape,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TuiOutcome {
    Ignored,
    Redraw(Vec<u8>),
    Refresh,
    SwitchView(String),
    Quit(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FilterMode {
    All,
    OpenOnly,
    Project(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Normal,
    Search,
    Help,
}

#[derive(Clone, Default)]
struct BufferWriter {
    buf: Arc<Mutex<Vec<u8>>>,
}

impl BufferWriter {
    fn take(&self) -> Vec<u8> {
        let mut guard = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }
}

impl Write for BufferWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut guard = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        guard.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct PlanTui {
    terminal: Terminal<CrosstermBackend<BufferWriter>>,
    writer: BufferWriter,
    raw_content: String,
    content: String,
    width: u16,
    height: u16,
    scroll: u16,
    mode: ViewMode,
    filter: FilterMode,
    views: Vec<String>,
    active_view_idx: usize,
    search_query: String,
    match_lines: Vec<usize>,
    current_match: Option<usize>,
}

impl PlanTui {
    #[cfg(test)]
    pub fn new(content: String, cols: u16, rows: u16) -> Result<Self> {
        Self::new_with_views(content, cols, rows, Vec::new(), None)
    }

    pub fn new_with_views(
        content: String,
        cols: u16,
        rows: u16,
        views: Vec<String>,
        initial_view: Option<&str>,
    ) -> Result<Self> {
        let width = cols.max(20);
        let height = rows.max(6);
        let writer = BufferWriter::default();
        let terminal = build_terminal(writer.clone(), width, height)?;
        let active_view_idx = initial_view
            .and_then(|v| views.iter().position(|item| item.eq_ignore_ascii_case(v)))
            .unwrap_or(0);
        Ok(Self {
            terminal,
            writer,
            raw_content: content.clone(),
            content,
            width,
            height,
            scroll: 0,
            mode: ViewMode::Normal,
            filter: FilterMode::All,
            views,
            active_view_idx,
            search_query: String::new(),
            match_lines: Vec::new(),
            current_match: None,
        })
    }

    /// Update the available multi-user views (keeps current selection aligned if still present).
    pub fn set_views(&mut self, views: Vec<String>, current_view: Option<&str>) {
        self.views = views;
        if let Some(cur) = current_view {
            if let Some(pos) = self
                .views
                .iter()
                .position(|item| item.eq_ignore_ascii_case(cur))
            {
                self.active_view_idx = pos;
                return;
            }
        }
        if self.active_view_idx >= self.views.len() {
            self.active_view_idx = 0;
        }
    }

    /// Enter alternate screen and render the initial frame.
    pub fn enter(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(ENTER_ALT_SCREEN.len() + 1024);
        out.extend_from_slice(ENTER_ALT_SCREEN);
        out.extend_from_slice(&self.render()?);
        Ok(out)
    }

    /// Restore the client's terminal when exiting.
    pub fn leave(&self) -> Vec<u8> {
        LEAVE_ALT_SCREEN.to_vec()
    }

    /// Update the cached plan text, reapply active filter, refresh search matches, and clamp scroll offset.
    pub fn set_content(&mut self, content: String) {
        self.raw_content = content;
        self.rebuild_filtered_content(false);
    }

    fn rebuild_filtered_content(&mut self, reset_scroll: bool) {
        self.content = match &self.filter {
            FilterMode::All => self.raw_content.clone(),
            FilterMode::OpenOnly => filter_plan_for_view(&self.raw_content, true, None),
            FilterMode::Project(proj) => {
                filter_plan_for_view(&self.raw_content, false, Some(proj))
            }
        };
        if reset_scroll {
            self.scroll = 0;
        }
        self.recompute_matches(false);
        self.clamp_scroll();
    }

    fn filter_badge(&self) -> String {
        match &self.filter {
            FilterMode::All => "ALL".to_string(),
            FilterMode::OpenOnly => "OPEN".to_string(),
            FilterMode::Project(p) => format!("PROJ: {p}"),
        }
    }

    /// Resize the viewport cleanly and return a full redraw.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<Vec<u8>> {
        self.width = cols.max(20);
        self.height = rows.max(6);
        self.terminal = build_terminal(self.writer.clone(), self.width, self.height)?;
        self.clamp_scroll();
        let mut out = b"\x1b[2J\x1b[H".to_vec();
        out.extend_from_slice(&self.render()?);
        Ok(out)
    }

    /// Handle raw SSH channel input bytes according to the current TUI mode.
    pub fn handle_bytes(&mut self, data: &[u8]) -> Result<TuiOutcome> {
        if data.is_empty() {
            return Ok(TuiOutcome::Ignored);
        }

        // Ctrl+C always exits cleanly in any mode.
        if data == [0x03] {
            return Ok(TuiOutcome::Quit(self.leave()));
        }

        match self.mode {
            ViewMode::Search => self.handle_search_bytes(data),
            ViewMode::Help => self.handle_help_bytes(data),
            ViewMode::Normal => self.handle_normal_bytes(data),
        }
    }

    fn handle_search_bytes(&mut self, data: &[u8]) -> Result<TuiOutcome> {
        // Standalone Esc cancels search and clears query.
        if data == [0x1b] {
            self.mode = ViewMode::Normal;
            self.search_query.clear();
            self.match_lines.clear();
            self.current_match = None;
            return Ok(TuiOutcome::Redraw(self.render()?));
        }

        // Ignore multi-byte ANSI escape sequences while typing in search prompt.
        if data.starts_with(b"\x1b") {
            return Ok(TuiOutcome::Ignored);
        }

        let mut changed = false;
        let Ok(text) = std::str::from_utf8(data) else {
            return Ok(TuiOutcome::Ignored);
        };

        for ch in text.chars() {
            match ch {
                '\r' | '\n' => {
                    self.mode = ViewMode::Normal;
                    changed = true;
                    break;
                }
                '\u{7f}' | '\u{08}' => {
                    if self.search_query.pop().is_some() {
                        self.recompute_matches(true);
                        changed = true;
                    }
                }
                c if !c.is_control() && self.search_query.chars().count() < 64 => {
                    self.search_query.push(c);
                    self.recompute_matches(true);
                    changed = true;
                }
                _ => {}
            }
        }

        if changed {
            Ok(TuiOutcome::Redraw(self.render()?))
        } else {
            Ok(TuiOutcome::Ignored)
        }
    }

    fn handle_help_bytes(&mut self, data: &[u8]) -> Result<TuiOutcome> {
        let action = parse_input(data);
        if action == InputAction::Quit {
            return Ok(TuiOutcome::Quit(self.leave()));
        }
        if matches!(action, InputAction::ToggleHelp | InputAction::Escape)
            || matches!(data, b" " | b"\r" | b"\n")
        {
            self.mode = ViewMode::Normal;
            return Ok(TuiOutcome::Redraw(self.render()?));
        }
        Ok(TuiOutcome::Ignored)
    }

    fn handle_normal_bytes(&mut self, data: &[u8]) -> Result<TuiOutcome> {
        let action = parse_input(data);
        match action {
            InputAction::None => Ok(TuiOutcome::Ignored),
            InputAction::Quit => Ok(TuiOutcome::Quit(self.leave())),
            InputAction::Escape => {
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.match_lines.clear();
                    self.current_match = None;
                    Ok(TuiOutcome::Redraw(self.render()?))
                } else if self.filter != FilterMode::All {
                    self.filter = FilterMode::All;
                    self.rebuild_filtered_content(true);
                    Ok(TuiOutcome::Redraw(self.render()?))
                } else {
                    Ok(TuiOutcome::Quit(self.leave()))
                }
            }
            InputAction::Refresh => Ok(TuiOutcome::Refresh),
            InputAction::FilterAll => {
                if self.filter != FilterMode::All {
                    self.filter = FilterMode::All;
                    self.rebuild_filtered_content(true);
                    Ok(TuiOutcome::Redraw(self.render()?))
                } else {
                    Ok(TuiOutcome::Ignored)
                }
            }
            InputAction::FilterOpen => {
                self.filter = if self.filter == FilterMode::OpenOnly {
                    FilterMode::All
                } else {
                    FilterMode::OpenOnly
                };
                self.rebuild_filtered_content(true);
                Ok(TuiOutcome::Redraw(self.render()?))
            }
            InputAction::CycleProject => {
                let projects = list_projects(&self.raw_content);
                if projects.is_empty() {
                    return Ok(TuiOutcome::Ignored);
                }
                self.filter = match &self.filter {
                    FilterMode::Project(cur) => {
                        match projects.iter().position(|p| p.eq_ignore_ascii_case(cur)) {
                            Some(idx) if idx + 1 < projects.len() => {
                                FilterMode::Project(projects[idx + 1].clone())
                            }
                            _ => FilterMode::All,
                        }
                    }
                    _ => FilterMode::Project(projects[0].clone()),
                };
                self.rebuild_filtered_content(true);
                Ok(TuiOutcome::Redraw(self.render()?))
            }
            InputAction::NextView => {
                if self.views.len() > 1 {
                    self.active_view_idx = (self.active_view_idx + 1) % self.views.len();
                    self.filter = FilterMode::All;
                    self.scroll = 0;
                    Ok(TuiOutcome::SwitchView(
                        self.views[self.active_view_idx].clone(),
                    ))
                } else {
                    Ok(TuiOutcome::Ignored)
                }
            }
            InputAction::PrevView => {
                if self.views.len() > 1 {
                    self.active_view_idx =
                        (self.active_view_idx + self.views.len() - 1) % self.views.len();
                    self.filter = FilterMode::All;
                    self.scroll = 0;
                    Ok(TuiOutcome::SwitchView(
                        self.views[self.active_view_idx].clone(),
                    ))
                } else {
                    Ok(TuiOutcome::Ignored)
                }
            }
            InputAction::StartSearch => {
                self.mode = ViewMode::Search;
                self.search_query.clear();
                self.match_lines.clear();
                self.current_match = None;
                Ok(TuiOutcome::Redraw(self.render()?))
            }
            InputAction::ToggleHelp => {
                self.mode = ViewMode::Help;
                Ok(TuiOutcome::Redraw(self.render()?))
            }
            InputAction::NextMatch => {
                if self.jump_match(true) {
                    Ok(TuiOutcome::Redraw(self.render()?))
                } else {
                    Ok(TuiOutcome::Ignored)
                }
            }
            InputAction::PrevMatch => {
                if self.jump_match(false) {
                    Ok(TuiOutcome::Redraw(self.render()?))
                } else {
                    Ok(TuiOutcome::Ignored)
                }
            }
            other => {
                if self.apply_action(other) {
                    Ok(TuiOutcome::Redraw(self.render()?))
                } else {
                    Ok(TuiOutcome::Ignored)
                }
            }
        }
    }

    /// Apply a navigation action; returns `true` if a redraw is needed.
    pub fn apply_action(&mut self, action: InputAction) -> bool {
        let prev = self.scroll;
        let page = self.body_height().saturating_sub(1).max(1);
        let half = (page / 2).max(1);

        match action {
            InputAction::ScrollUp(n) => {
                self.scroll = self.scroll.saturating_sub(n);
            }
            InputAction::ScrollDown(n) => {
                self.scroll = self.scroll.saturating_add(n);
            }
            InputAction::PageUp => {
                self.scroll = self.scroll.saturating_sub(page);
            }
            InputAction::PageDown => {
                self.scroll = self.scroll.saturating_add(page);
            }
            InputAction::HalfPageUp => {
                self.scroll = self.scroll.saturating_sub(half);
            }
            InputAction::HalfPageDown => {
                self.scroll = self.scroll.saturating_add(half);
            }
            InputAction::Top => {
                self.scroll = 0;
            }
            InputAction::Bottom => {
                self.scroll = self.max_scroll();
            }
            InputAction::Refresh => {
                self.clamp_scroll();
                return true;
            }
            _ => return false,
        }

        self.clamp_scroll();
        self.scroll != prev
    }

    fn recompute_matches(&mut self, jump_to_first: bool) {
        self.match_lines.clear();
        let query = self.search_query.trim().to_ascii_lowercase();
        if query.is_empty() {
            self.current_match = None;
            return;
        }

        for (idx, line) in self.content.lines().enumerate() {
            if line.to_ascii_lowercase().contains(&query) {
                self.match_lines.push(idx);
            }
        }

        if self.match_lines.is_empty() {
            self.current_match = None;
        } else if jump_to_first {
            self.current_match = Some(0);
            self.scroll_to_line(self.match_lines[0]);
        } else {
            self.current_match = Some(
                self.current_match
                    .map_or(0, |m| m.min(self.match_lines.len() - 1)),
            );
        }
    }

    fn jump_match(&mut self, forward: bool) -> bool {
        if self.match_lines.is_empty() {
            return false;
        }
        let len = self.match_lines.len();
        let next = match self.current_match {
            Some(idx) if forward => (idx + 1) % len,
            Some(idx) => (idx + len - 1) % len,
            None => 0,
        };
        self.current_match = Some(next);
        self.scroll_to_line(self.match_lines[next]);
        true
    }

    fn scroll_to_line(&mut self, raw_line_idx: usize) {
        let w = (self.width as usize).max(1);
        let mut visual_row = 0usize;
        for line in self.content.lines().take(raw_line_idx) {
            let len = line.chars().count();
            visual_row += if len == 0 { 1 } else { len.div_ceil(w) };
        }
        self.scroll = visual_row.min(u16::MAX as usize) as u16;
        self.clamp_scroll();
    }

    pub fn render(&mut self) -> Result<Vec<u8>> {
        self.clamp_scroll();
        let active_match_line = self
            .current_match
            .and_then(|idx| self.match_lines.get(idx).copied());
        let styled_lines = style_plan_lines(
            &self.content,
            &self.search_query,
            &self.match_lines,
            active_match_line,
        );
        let total_wrapped = self.wrapped_line_count();
        let body_h = self.body_height() as usize;
        let max_scroll = self.max_scroll();
        let scroll = self.scroll;
        let mode = self.mode;

        let title = header_summary(&self.raw_content);
        let filter_badge = self.filter_badge();
        let is_filtered = self.filter != FilterMode::All;
        let has_multi_views = self.views.len() > 1;
        let views_snapshot = self.views.clone();
        let active_view_idx = self.active_view_idx;
        let pos_label = if max_scroll == 0 {
            filter_badge.clone()
        } else {
            let pct = ((scroll as usize) * 100) / (max_scroll as usize).max(1);
            format!(
                "{} · {}-{}/{} ({}%)",
                filter_badge,
                scroll as usize + 1,
                ((scroll as usize) + body_h).min(total_wrapped),
                total_wrapped,
                pct
            )
        };

        let footer_line = match self.mode {
            ViewMode::Search => {
                let status = if self.search_query.is_empty() {
                    "type to search · Enter confirm · Esc cancel".to_string()
                } else if self.match_lines.is_empty() {
                    "no matches · Esc cancel".to_string()
                } else {
                    format!(
                        "{} match{} · Enter confirm · Esc cancel",
                        self.match_lines.len(),
                        if self.match_lines.len() == 1 { "" } else { "es" }
                    )
                };
                Line::from(vec![
                    Span::styled(
                        " /",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{}_  ", self.search_query),
                        Style::default().fg(Color::White),
                    ),
                    Span::styled(status, Style::default().fg(Color::DarkGray)),
                ])
            }
            ViewMode::Normal if !self.search_query.is_empty() => {
                let match_info = match self.current_match {
                    Some(idx) => format!("{}/{}", idx + 1, self.match_lines.len()),
                    None => "0/0".to_string(),
                };
                Line::from(vec![
                    Span::styled(
                        format!(" /{} [{}] ", self.search_query, match_info),
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("· n/N next/prev · Esc clear · ? help · q quit   [{}]", pos_label),
                        Style::default().fg(Color::DarkGray),
                    ),
                ])
            }
            _ => {
                let nav_hint = if has_multi_views {
                    format!(
                        " j/k scroll · Tab view · a/o/p filter · / search · ? help · q quit   [{}]",
                        pos_label
                    )
                } else {
                    format!(
                        " j/k ↑/↓ scroll · a/o/p filter · / search · ? help · r refresh · q quit   [{}]",
                        pos_label
                    )
                };
                Line::from(Span::styled(nav_hint, Style::default().fg(Color::DarkGray)))
            }
        };

        self.terminal.draw(|frame| {
            let area = frame.area();
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1),
                    Constraint::Min(1),
                    Constraint::Length(1),
                ])
                .split(area);

            let mut header_spans = vec![Span::styled(
                " dotplan ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )];

            if views_snapshot.len() > 1 {
                header_spans.push(Span::styled("· ", Style::default().fg(Color::DarkGray)));
                for (idx, handle) in views_snapshot.iter().enumerate() {
                    if idx > 0 {
                        header_spans.push(Span::raw(" "));
                    }
                    if idx == active_view_idx {
                        header_spans.push(Span::styled(
                            format!("[{handle}]"),
                            Style::default()
                                .fg(Color::Yellow)
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        header_spans.push(Span::styled(
                            handle.clone(),
                            Style::default().fg(Color::DarkGray),
                        ));
                    }
                }
            } else {
                header_spans.push(Span::styled(
                    title.clone(),
                    Style::default().fg(Color::DarkGray),
                ));
            }

            if is_filtered {
                header_spans.push(Span::styled(
                    format!("  [{}]", filter_badge),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ));
            }

            let header = Paragraph::new(Line::from(header_spans));
            frame.render_widget(header, chunks[0]);

            let body = Paragraph::new(styled_lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0));
            frame.render_widget(body, chunks[1]);

            let footer = Paragraph::new(footer_line);
            frame.render_widget(footer, chunks[2]);

            if mode == ViewMode::Help {
                render_help_overlay(frame, area);
            }
        })?;

        Ok(self.writer.take())
    }

    fn body_height(&self) -> u16 {
        self.height.saturating_sub(2).max(1)
    }

    fn wrapped_line_count(&self) -> usize {
        let w = (self.width as usize).max(1);
        let mut count = 0usize;
        for line in self.content.lines() {
            let len = line.chars().count();
            count += if len == 0 { 1 } else { len.div_ceil(w) };
        }
        count.max(1)
    }

    fn max_scroll(&self) -> u16 {
        let total = self.wrapped_line_count();
        let body = self.body_height() as usize;
        total.saturating_sub(body).min(u16::MAX as usize) as u16
    }

    fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        if self.scroll > max {
            self.scroll = max;
        }
    }
}

fn render_help_overlay(frame: &mut ratatui::Frame<'_>, area: Rect) {
    let popup_w = area.width.saturating_sub(2).clamp(20, 56);
    let popup_h = area.height.saturating_sub(2).clamp(6, 15);
    let x = area.x + area.width.saturating_sub(popup_w) / 2;
    let y = area.y + area.height.saturating_sub(popup_h) / 2;
    let rect = Rect::new(x, y, popup_w, popup_h);

    let key_style = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let help_lines = vec![
        Line::from(vec![
            Span::styled("  j / k, ↑ / ↓   ", key_style),
            Span::raw("Scroll down / up"),
        ]),
        Line::from(vec![
            Span::styled("  PgUp / PgDn    ", key_style),
            Span::raw("Scroll page up / down"),
        ]),
        Line::from(vec![
            Span::styled("  u / d, g / G   ", key_style),
            Span::raw("Half-page or top / bottom"),
        ]),
        Line::from(vec![
            Span::styled("  a / o / p      ", key_style),
            Span::raw("Filter: All / Open (-) / Project"),
        ]),
        Line::from(vec![
            Span::styled("  Tab / ← →      ", key_style),
            Span::raw("Switch member (.plans/ mode)"),
        ]),
        Line::from(vec![
            Span::styled("  /              ", key_style),
            Span::raw("Search text (Enter confirm)"),
        ]),
        Line::from(vec![
            Span::styled("  n / N          ", key_style),
            Span::raw("Next / previous search match"),
        ]),
        Line::from(vec![
            Span::styled("  r              ", key_style),
            Span::raw("Refresh plan from server cache"),
        ]),
        Line::from(vec![
            Span::styled("  ? / Esc        ", key_style),
            Span::raw("Toggle help / clear filter/search"),
        ]),
        Line::from(vec![
            Span::styled("  q / Ctrl+C     ", key_style),
            Span::raw("Quit"),
        ]),
    ];

    let block = Block::default()
        .title(" dotplan keys (Esc or ? to close) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));

    frame.render_widget(Clear, rect);
    let widget = Paragraph::new(help_lines).block(block);
    frame.render_widget(widget, rect);
}

fn build_terminal(
    writer: BufferWriter,
    width: u16,
    height: u16,
) -> Result<Terminal<CrosstermBackend<BufferWriter>>> {
    let backend = CrosstermBackend::new(writer);
    let terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, width, height)),
        },
    )?;
    Ok(terminal)
}

fn header_summary(content: &str) -> String {
    let mut project = None;
    let mut updated = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("plan:") {
            break;
        }
        if let Some(rest) = trimmed
            .strip_prefix("Project:")
            .or_else(|| trimmed.strip_prefix("project:"))
        {
            let val = rest.trim();
            if !val.is_empty() {
                project = Some(val.to_string());
            }
        } else if let Some(rest) = trimmed
            .strip_prefix("Updated:")
            .or_else(|| trimmed.strip_prefix("updated:"))
        {
            let val = rest.trim();
            if !val.is_empty() {
                updated = Some(val.to_string());
            }
        }
    }

    match (project, updated) {
        (Some(p), Some(u)) => format!("· {} · updated {}", p, u),
        (Some(p), None) => format!("· {}", p),
        (None, Some(u)) => format!("· updated {}", u),
        (None, None) => "· read-only .plan viewer".to_string(),
    }
}

fn style_plan_lines(
    content: &str,
    search_query: &str,
    match_lines: &[usize],
    active_match_line: Option<usize>,
) -> Vec<Line<'static>> {
    let mut in_plan = false;
    let mut out = Vec::new();
    let has_search = !search_query.trim().is_empty();

    for (idx, raw_line) in content.lines().enumerate() {
        let trimmed = raw_line.trim();
        let is_match = has_search && match_lines.contains(&idx);
        let is_active = active_match_line == Some(idx);

        let mut line = if !in_plan && trimmed.eq_ignore_ascii_case("plan:") {
            in_plan = true;
            Line::from(Span::styled(
                raw_line.to_string(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ))
        } else if !in_plan {
            if let Some(colon) = raw_line.find(':') {
                let (key, rest) = raw_line.split_at(colon + 1);
                Line::from(vec![
                    Span::styled(
                        key.to_string(),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(rest.to_string()),
                ])
            } else {
                Line::raw(raw_line.to_string())
            }
        } else if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() == 12 {
            Line::from(Span::styled(
                raw_line.to_string(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ))
        } else if let Some(rest) = raw_line.strip_prefix("# ") {
            Line::from(vec![
                Span::styled(
                    "# ",
                    Style::default()
                        .fg(Color::DarkGray)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    rest.to_string(),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                ),
            ])
        } else if let Some(rest) = raw_line.strip_prefix("* ") {
            Line::from(vec![
                Span::styled(
                    "* ",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ])
        } else if let Some(rest) = raw_line.strip_prefix("- ") {
            Line::from(vec![
                Span::styled(
                    "- ",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ])
        } else if let Some(rest) = raw_line.strip_prefix("+ ") {
            Line::from(vec![
                Span::styled(
                    "+ ",
                    Style::default()
                        .fg(Color::Magenta)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ])
        } else {
            Line::raw(raw_line.to_string())
        };

        if is_active {
            line = line.patch_style(
                Style::default()
                    .bg(Color::Yellow)
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD),
            );
        } else if is_match {
            line = line.patch_style(Style::default().add_modifier(Modifier::REVERSED));
        }

        out.push(line);
    }

    if out.is_empty() {
        out.push(Line::styled(
            "(plan is empty)",
            Style::default().fg(Color::DarkGray),
        ));
    }

    out
}

/// Parse raw SSH channel input bytes into a TUI navigation or exit action.
pub fn parse_input(data: &[u8]) -> InputAction {
    if data.is_empty() {
        return InputAction::None;
    }

    if data == [0x1b] {
        return InputAction::Escape;
    }

    if data.starts_with(b"\x1b[") || data.starts_with(b"\x1bO") {
        return match data {
            b"\x1b[A" | b"\x1bOA" => InputAction::ScrollUp(1),
            b"\x1b[B" | b"\x1bOB" => InputAction::ScrollDown(1),
            b"\x1b[C" | b"\x1bOC" => InputAction::NextView,
            b"\x1b[D" | b"\x1bOD" => InputAction::PrevView,
            b"\x1b[Z" => InputAction::PrevView,
            b"\x1b[5~" => InputAction::PageUp,
            b"\x1b[6~" => InputAction::PageDown,
            b"\x1b[H" | b"\x1b[1~" | b"\x1bOH" => InputAction::Top,
            b"\x1b[F" | b"\x1b[4~" | b"\x1bOF" => InputAction::Bottom,
            _ => InputAction::None,
        };
    }

    match data[0] {
        b'q' | b'Q' | 0x03 | 0x04 => InputAction::Quit,
        b'j' => InputAction::ScrollDown(1),
        b'k' => InputAction::ScrollUp(1),
        b' ' | 0x06 => InputAction::PageDown,
        b'b' | 0x02 => InputAction::PageUp,
        b'd' => InputAction::HalfPageDown,
        b'u' | 0x15 => InputAction::HalfPageUp,
        b'g' => InputAction::Top,
        b'G' => InputAction::Bottom,
        b'r' | b'R' | 0x0c => InputAction::Refresh,
        b'a' => InputAction::FilterAll,
        b'o' => InputAction::FilterOpen,
        b'p' => InputAction::CycleProject,
        b'\t' => InputAction::NextView,
        b'/' => InputAction::StartSearch,
        b'n' => InputAction::NextMatch,
        b'N' => InputAction::PrevMatch,
        b'?' => InputAction::ToggleHelp,
        _ => InputAction::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_bindings_correctly() {
        assert_eq!(parse_input(b"q"), InputAction::Quit);
        assert_eq!(parse_input(b"\x1b"), InputAction::Escape);
        assert_eq!(parse_input(b"\x03"), InputAction::Quit);
        assert_eq!(parse_input(b"j"), InputAction::ScrollDown(1));
        assert_eq!(parse_input(b"k"), InputAction::ScrollUp(1));
        assert_eq!(parse_input(b"\x1b[A"), InputAction::ScrollUp(1));
        assert_eq!(parse_input(b"\x1b[B"), InputAction::ScrollDown(1));
        assert_eq!(parse_input(b"\x1b[5~"), InputAction::PageUp);
        assert_eq!(parse_input(b"\x1b[6~"), InputAction::PageDown);
        assert_eq!(parse_input(b"g"), InputAction::Top);
        assert_eq!(parse_input(b"G"), InputAction::Bottom);
        assert_eq!(parse_input(b"r"), InputAction::Refresh);
        assert_eq!(parse_input(b"/"), InputAction::StartSearch);
        assert_eq!(parse_input(b"n"), InputAction::NextMatch);
        assert_eq!(parse_input(b"N"), InputAction::PrevMatch);
        assert_eq!(parse_input(b"?"), InputAction::ToggleHelp);
    }

    #[test]
    fn renders_and_clamps_scrolling() {
        let mut content = String::from(
            "Login: alice\nProject: Test\nUpdated: 2026-12-15\n\nPlan:\n[2026-12-15]\n",
        );
        for i in 0..30 {
            content.push_str(&format!("* Completed task #{i}\n"));
        }

        let mut tui = PlanTui::new(content, 80, 12).unwrap();
        let init_bytes = tui.enter().unwrap();
        assert!(init_bytes.starts_with(ENTER_ALT_SCREEN));
        assert!(init_bytes.len() > ENTER_ALT_SCREEN.len());

        assert!(tui.apply_action(InputAction::ScrollDown(5)));
        assert_eq!(tui.scroll, 5);

        assert!(tui.apply_action(InputAction::Bottom));
        let max = tui.scroll;
        assert!(max > 5);

        assert!(!tui.apply_action(InputAction::ScrollDown(10)));
        assert_eq!(tui.scroll, max);

        assert!(tui.apply_action(InputAction::Top));
        assert_eq!(tui.scroll, 0);

        let resized = tui.resize(100, 20).unwrap();
        assert!(!resized.is_empty());
    }

    #[test]
    fn supports_search_navigation_and_help_overlay() {
        let mut content = String::from(
            "Login: alice\nProject: Rover\nUpdated: 2026-12-16\n\nPlan:\n[2026-12-16]\n",
        );
        for i in 0..20 {
            content.push_str(&format!("* Regular item {i}\n"));
        }
        content.push_str("- Calibrate whisper latency\n");
        content.push_str("+ Fixed whisper mic gain\n");

        let mut tui = PlanTui::new(content, 80, 14).unwrap();
        tui.enter().unwrap();

        // Enter search mode and type "whisper"
        assert!(matches!(tui.handle_bytes(b"/").unwrap(), TuiOutcome::Redraw(_)));
        assert_eq!(tui.mode, ViewMode::Search);
        assert!(matches!(
            tui.handle_bytes(b"whisper").unwrap(),
            TuiOutcome::Redraw(_)
        ));
        assert_eq!(tui.match_lines.len(), 2);
        assert_eq!(tui.current_match, Some(0));

        // Confirm search and jump to next match
        assert!(matches!(tui.handle_bytes(b"\r").unwrap(), TuiOutcome::Redraw(_)));
        assert_eq!(tui.mode, ViewMode::Normal);
        assert!(matches!(tui.handle_bytes(b"n").unwrap(), TuiOutcome::Redraw(_)));
        assert_eq!(tui.current_match, Some(1));

        // First Esc clears search instead of quitting; second Esc quits
        assert!(matches!(tui.handle_bytes(b"\x1b").unwrap(), TuiOutcome::Redraw(_)));
        assert!(tui.search_query.is_empty());

        // Toggle help overlay on and off
        let help_out = tui.handle_bytes(b"?").unwrap();
        assert!(matches!(help_out, TuiOutcome::Redraw(_)));
        assert_eq!(tui.mode, ViewMode::Help);
        assert!(matches!(tui.handle_bytes(b"?").unwrap(), TuiOutcome::Redraw(_)));
        assert_eq!(tui.mode, ViewMode::Normal);

        // Esc with no active search quits cleanly
        assert!(matches!(tui.handle_bytes(b"\x1b").unwrap(), TuiOutcome::Quit(_)));
    }

    #[test]
    fn supports_filter_hotkeys_and_multi_user_view_switching() {
        let content = "\
Login: alice
Project: Alpha
Updated: 2026-12-16

Plan:
[2026-12-16]
# Alpha
* Shipped v0.4
- Polish docs

# Beta
- Test sensors
"
        .to_string();

        let views = vec!["team".to_string(), "alice".to_string(), "bob".to_string()];
        let mut tui =
            PlanTui::new_with_views(content, 90, 18, views, Some("team")).unwrap();
        tui.enter().unwrap();

        // Filter open only (`o`)
        assert!(matches!(tui.handle_bytes(b"o").unwrap(), TuiOutcome::Redraw(_)));
        assert_eq!(tui.filter, FilterMode::OpenOnly);
        assert!(tui.content.contains("- Polish docs"));
        assert!(!tui.content.contains("* Shipped v0.4"));

        // Cycle project (`p`): Alpha -> Beta -> All
        assert!(matches!(tui.handle_bytes(b"p").unwrap(), TuiOutcome::Redraw(_)));
        assert_eq!(tui.filter, FilterMode::Project("Alpha".to_string()));
        assert!(!tui.content.contains("Test sensors"));

        assert!(matches!(tui.handle_bytes(b"p").unwrap(), TuiOutcome::Redraw(_)));
        assert_eq!(tui.filter, FilterMode::Project("Beta".to_string()));
        assert!(tui.content.contains("Test sensors"));

        // Reset with `a`
        assert!(matches!(tui.handle_bytes(b"a").unwrap(), TuiOutcome::Redraw(_)));
        assert_eq!(tui.filter, FilterMode::All);

        // Switch multi-user views with Tab and Shift+Tab
        assert_eq!(
            tui.handle_bytes(b"\t").unwrap(),
            TuiOutcome::SwitchView("alice".to_string())
        );
        assert_eq!(
            tui.handle_bytes(b"\x1b[Z").unwrap(),
            TuiOutcome::SwitchView("team".to_string())
        );
    }
}
