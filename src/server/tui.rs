use anyhow::Result;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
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
    content: String,
    width: u16,
    height: u16,
    scroll: u16,
}

impl PlanTui {
    pub fn new(content: String, cols: u16, rows: u16) -> Result<Self> {
        let width = cols.max(20);
        let height = rows.max(6);
        let writer = BufferWriter::default();
        let terminal = build_terminal(writer.clone(), width, height)?;
        Ok(Self {
            terminal,
            writer,
            content,
            width,
            height,
            scroll: 0,
        })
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

    /// Update the cached plan text and clamp scroll offset.
    pub fn set_content(&mut self, content: String) {
        self.content = content;
        self.clamp_scroll();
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
            InputAction::None | InputAction::Quit => return false,
        }

        self.clamp_scroll();
        self.scroll != prev
    }

    pub fn render(&mut self) -> Result<Vec<u8>> {
        self.clamp_scroll();
        let styled_lines = style_plan_lines(&self.content);
        let total_wrapped = self.wrapped_line_count();
        let body_h = self.body_height() as usize;
        let max_scroll = self.max_scroll();
        let scroll = self.scroll;

        let title = header_summary(&self.content);
        let pos_label = if max_scroll == 0 {
            "ALL".to_string()
        } else {
            let pct = ((scroll as usize) * 100) / (max_scroll as usize).max(1);
            format!(
                "{}-{}/{} ({}%)",
                scroll as usize + 1,
                ((scroll as usize) + body_h).min(total_wrapped),
                total_wrapped,
                pct
            )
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

            let header = Paragraph::new(Line::from(vec![
                Span::styled(
                    " dotplan ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(title, Style::default().fg(Color::DarkGray)),
            ]));
            frame.render_widget(header, chunks[0]);

            let body = Paragraph::new(styled_lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0));
            frame.render_widget(body, chunks[1]);

            let footer_text = format!(
                " j/k ↑/↓ scroll · PgUp/PgDn · g/G top/end · r refresh · q quit   [{}]",
                pos_label
            );
            let footer = Paragraph::new(Line::from(Span::styled(
                footer_text,
                Style::default().fg(Color::DarkGray),
            )));
            frame.render_widget(footer, chunks[2]);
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

fn style_plan_lines(content: &str) -> Vec<Line<'static>> {
    let mut in_plan = false;
    let mut out = Vec::new();

    for raw_line in content.lines() {
        let trimmed = raw_line.trim();

        if !in_plan && trimmed.eq_ignore_ascii_case("plan:") {
            in_plan = true;
            out.push(Line::from(Span::styled(
                raw_line.to_string(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )));
            continue;
        }

        if !in_plan {
            if let Some(colon) = raw_line.find(':') {
                let (key, rest) = raw_line.split_at(colon + 1);
                out.push(Line::from(vec![
                    Span::styled(
                        key.to_string(),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(rest.to_string()),
                ]));
            } else {
                out.push(Line::raw(raw_line.to_string()));
            }
            continue;
        }

        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() == 12 {
            out.push(Line::from(Span::styled(
                raw_line.to_string(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )));
        } else if let Some(rest) = raw_line.strip_prefix("# ") {
            out.push(Line::from(vec![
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
            ]));
        } else if let Some(rest) = raw_line.strip_prefix("* ") {
            out.push(Line::from(vec![
                Span::styled(
                    "* ",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ]));
        } else if let Some(rest) = raw_line.strip_prefix("- ") {
            out.push(Line::from(vec![
                Span::styled(
                    "- ",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ]));
        } else if let Some(rest) = raw_line.strip_prefix("+ ") {
            out.push(Line::from(vec![
                Span::styled(
                    "+ ",
                    Style::default()
                        .fg(Color::Magenta)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ]));
        } else {
            out.push(Line::raw(raw_line.to_string()));
        }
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

    // Standalone Escape key quits.
    if data == [0x1b] {
        return InputAction::Quit;
    }

    // Check common ANSI escape sequences first.
    if data.starts_with(b"\x1b[") || data.starts_with(b"\x1bO") {
        return match data {
            b"\x1b[A" | b"\x1bOA" => InputAction::ScrollUp(1),
            b"\x1b[B" | b"\x1bOB" => InputAction::ScrollDown(1),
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
        _ => InputAction::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_bindings_correctly() {
        assert_eq!(parse_input(b"q"), InputAction::Quit);
        assert_eq!(parse_input(b"\x1b"), InputAction::Quit);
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
    }

    #[test]
    fn renders_and_clamps_scrolling() {
        let mut content = String::from("Login: alice\nProject: Test\nUpdated: 2026-12-15\n\nPlan:\n[2026-12-15]\n");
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

        // Scrolling past bottom does not exceed max.
        assert!(!tui.apply_action(InputAction::ScrollDown(10)));
        assert_eq!(tui.scroll, max);

        assert!(tui.apply_action(InputAction::Top));
        assert_eq!(tui.scroll, 0);

        let resized = tui.resize(100, 20).unwrap();
        assert!(!resized.is_empty());
    }
}
