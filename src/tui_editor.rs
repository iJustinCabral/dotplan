use crate::config::{Config, UndoSnapshot};
use crate::git;
use crate::plan::{
    active_project, add_entry_for_project, carry_todos_to_today, edit_entry_at_line,
    list_projects, parse_document, parse_indexed_entries, parse_open_todos, parse_project_header,
    remove_entry_at_line, resolve_todo_at_line, set_entry_kind_at_line, update_project, EntryKind,
    IndexedEntry,
};
use anyhow::{Context, Result};
use chrono::Local;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Terminal;
use std::fs;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
enum InputPurpose {
    AddDone,
    AddTodo,
    AddFix,
    AddNote,
    ResolveWithNote { line_index: usize, orig_text: String },
    EditLine { line_index: usize, prefix: &'static str },
    SwitchProject,
}

impl InputPurpose {
    fn prompt_label(&self) -> &'static str {
        match self {
            InputPurpose::AddDone => " * Done: ",
            InputPurpose::AddTodo => " - Todo: ",
            InputPurpose::AddFix => " + Fix: ",
            InputPurpose::AddNote => "   Note: ",
            InputPurpose::ResolveWithNote { .. } => " + Resolution note (Enter to resolve as-is): ",
            InputPurpose::EditLine { prefix: "* ", .. } => " Edit (* ): ",
            InputPurpose::EditLine { prefix: "+ ", .. } => " Edit (+ ): ",
            InputPurpose::EditLine { prefix: "- ", .. } => " Edit (- ): ",
            InputPurpose::EditLine { .. } => " Edit note: ",
            InputPurpose::SwitchProject => " Project (switch or create): ",
        }
    }

    fn prompt_color(&self) -> Color {
        match self {
            InputPurpose::AddDone => Color::Green,
            InputPurpose::AddTodo => Color::Yellow,
            InputPurpose::AddFix | InputPurpose::ResolveWithNote { .. } => Color::Cyan,
            InputPurpose::AddNote => Color::Gray,
            InputPurpose::EditLine { .. } => Color::Magenta,
            InputPurpose::SwitchProject => Color::Cyan,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum EditorMode {
    Normal,
    Input {
        purpose: InputPurpose,
        buffer: String,
        cursor: usize, // char index
    },
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Info,
    Ok,
    Err,
}

pub struct DailyTuiApp {
    config_path: PathBuf,
    cfg: Config,
    content: String,
    entries: Vec<IndexedEntry>,
    selected: usize,
    scroll: u16,
    mode: EditorMode,
    status_msg: String,
    status_tone: StatusTone,
    should_quit: bool,
}

impl DailyTuiApp {
    pub fn load(config_path: &Path, cfg: Config) -> Result<Self> {
        let content = fs::read_to_string(&cfg.plan_path).with_context(|| {
            format!(
                "failed to read plan file at {} (run `dotplan init` to create one)",
                cfg.plan_path.display()
            )
        })?;
        let entries = parse_indexed_entries(&content);
        let selected = pick_initial_selection(&entries);
        Ok(Self {
            config_path: config_path.to_path_buf(),
            cfg,
            content,
            entries,
            selected,
            scroll: 0,
            mode: EditorMode::Normal,
            status_msg: "Ready — d done · t todo · Space resolve · * + - change · P push".to_string(),
            status_tone: StatusTone::Info,
            should_quit: false,
        })
    }

    fn today(&self) -> String {
        Local::now().format("%Y-%m-%d").to_string()
    }

    fn selected_entry(&self) -> Option<&IndexedEntry> {
        self.entries.get(self.selected)
    }

    fn set_status(&mut self, tone: StatusTone, msg: impl Into<String>) {
        self.status_tone = tone;
        self.status_msg = msg.into();
    }

    fn persist_update(&mut self, updated: String, last_entry_line: Option<String>) -> Result<()> {
        let snapshot = UndoSnapshot {
            plan_path: self.cfg.plan_path.clone(),
            previous_content: self.content.clone(),
            last_entry_line,
        };
        let _ = snapshot.save(&self.config_path);
        fs::write(&self.cfg.plan_path, &updated).with_context(|| {
            format!("failed to write plan file at {}", self.cfg.plan_path.display())
        })?;
        self.content = updated;
        self.entries = parse_indexed_entries(&self.content);
        if self.entries.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.entries.len() {
            self.selected = self.entries.len() - 1;
        }
        Ok(())
    }

    fn select_by_exact_text(&mut self, text: &str) {
        if let Some(pos) = self.entries.iter().position(|e| e.text == text) {
            self.selected = pos;
        }
    }

    fn write_status_file(&self, project_name: &str) -> Result<()> {
        if let Some(status_path) = &self.cfg.status_file {
            if let Some(parent) = status_path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            fs::write(status_path, format!("NOW: {project_name}\n"))?;
        }
        Ok(())
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }

        // Ctrl+C exits cleanly in any mode.
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }

        match self.mode.clone() {
            EditorMode::Help => match key.code {
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Enter | KeyCode::Char(' ') => {
                    self.mode = EditorMode::Normal;
                }
                _ => {}
            },
            EditorMode::Input {
                purpose,
                mut buffer,
                mut cursor,
            } => {
                match key.code {
                    KeyCode::Esc => {
                        self.mode = EditorMode::Normal;
                        self.set_status(StatusTone::Info, "Cancelled.");
                    }
                    KeyCode::Enter => {
                        self.mode = EditorMode::Normal;
                        self.submit_input(purpose, &buffer);
                    }
                    KeyCode::Backspace => {
                        if cursor > 0 {
                            let byte_pos = char_to_byte_idx(&buffer, cursor - 1);
                            let next_pos = char_to_byte_idx(&buffer, cursor);
                            buffer.replace_range(byte_pos..next_pos, "");
                            cursor -= 1;
                        }
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                    KeyCode::Delete => {
                        let len = buffer.chars().count();
                        if cursor < len {
                            let byte_pos = char_to_byte_idx(&buffer, cursor);
                            let next_pos = char_to_byte_idx(&buffer, cursor + 1);
                            buffer.replace_range(byte_pos..next_pos, "");
                        }
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                    KeyCode::Left => {
                        cursor = cursor.saturating_sub(1);
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                    KeyCode::Right => {
                        cursor = (cursor + 1).min(buffer.chars().count());
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                    KeyCode::Home => {
                        cursor = 0;
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                    KeyCode::End => {
                        cursor = buffer.chars().count();
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        buffer.clear();
                        cursor = 0;
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                    KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        let byte_pos = char_to_byte_idx(&buffer, cursor);
                        buffer.insert(byte_pos, ch);
                        cursor += 1;
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                    _ => {
                        self.mode = EditorMode::Input { purpose, buffer, cursor };
                    }
                }
            }
            EditorMode::Normal => self.handle_normal_key(key),
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
            }
            KeyCode::Char('?') => {
                self.mode = EditorMode::Help;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if !self.entries.is_empty() && self.selected + 1 < self.entries.len() {
                    self.selected += 1;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.selected = 0;
            }
            KeyCode::Char('G') | KeyCode::End => {
                if !self.entries.is_empty() {
                    self.selected = self.entries.len() - 1;
                }
            }
            KeyCode::Char('d') => {
                self.open_input(InputPurpose::AddDone, String::new());
            }
            KeyCode::Char('t') => {
                self.open_input(InputPurpose::AddTodo, String::new());
            }
            KeyCode::Char('n') => {
                self.open_input(InputPurpose::AddNote, String::new());
            }
            KeyCode::Char('f') => {
                if let Some(entry) = self.selected_entry().cloned() {
                    if entry.kind == EntryKind::Todo {
                        self.open_input(
                            InputPurpose::ResolveWithNote {
                                line_index: entry.line_index,
                                orig_text: entry.text,
                            },
                            String::new(),
                        );
                        return;
                    }
                }
                self.open_input(InputPurpose::AddFix, String::new());
            }
            // Instant 1-keystroke status toggle/resolve: Space resolves `- ` -> `+ ` (or flips `+ ` / `* ` back to `- `)
            KeyCode::Char(' ') => {
                self.action_toggle_resolve();
            }
            // Direct symbol keys (`*`, `+`, `-`) mutate selected entry's kind in place & auto-sort!
            KeyCode::Char('*') => {
                self.action_set_kind(EntryKind::Done);
            }
            KeyCode::Char('+') => {
                self.action_set_kind(EntryKind::Fix);
            }
            KeyCode::Char('-') => {
                self.action_set_kind(EntryKind::Todo);
            }
            KeyCode::Char('e') | KeyCode::Char('a') | KeyCode::Enter => {
                if let Some(entry) = self.selected_entry().cloned() {
                    self.open_input(
                        InputPurpose::EditLine {
                            line_index: entry.line_index,
                            prefix: entry.kind.prefix(),
                        },
                        entry.text,
                    );
                } else {
                    self.open_input(InputPurpose::AddTodo, String::new());
                }
            }
            KeyCode::Char('x') | KeyCode::Backspace | KeyCode::Delete => {
                self.action_drop_selected();
            }
            KeyCode::Char('u') => {
                self.action_undo();
            }
            KeyCode::Char('c') => {
                self.action_carry_older();
            }
            KeyCode::Tab => {
                self.action_cycle_project();
            }
            KeyCode::Char('p') => {
                let initial = active_project(&self.content).unwrap_or_default();
                self.open_input(InputPurpose::SwitchProject, initial);
            }
            KeyCode::Char('P') => {
                self.action_git_push();
            }
            KeyCode::Char('r') => {
                self.action_reload();
            }
            _ => {}
        }
    }

    fn open_input(&mut self, purpose: InputPurpose, initial: String) {
        let cursor = initial.chars().count();
        self.mode = EditorMode::Input {
            purpose,
            buffer: initial,
            cursor,
        };
    }

    fn submit_input(&mut self, purpose: InputPurpose, raw: &str) {
        let trimmed = raw.trim();
        let today = self.today();

        match purpose {
            InputPurpose::AddDone | InputPurpose::AddTodo | InputPurpose::AddFix | InputPurpose::AddNote => {
                if trimmed.is_empty() {
                    self.set_status(StatusTone::Info, "Empty entry ignored.");
                    return;
                }
                let kind = match purpose {
                    InputPurpose::AddDone => EntryKind::Done,
                    InputPurpose::AddTodo => EntryKind::Todo,
                    InputPurpose::AddFix => EntryKind::Fix,
                    _ => EntryKind::Note,
                };
                let updated = add_entry_for_project(&self.content, kind, trimmed, &today, None);
                let exact = format!("{}{}", kind.prefix(), trimmed);
                match self.persist_update(updated, Some(exact.clone())) {
                    Ok(()) => {
                        self.select_by_exact_text(trimmed);
                        self.set_status(StatusTone::Ok, format!("Saved: {exact}"));
                    }
                    Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
                }
            }
            InputPurpose::ResolveWithNote {
                line_index,
                orig_text,
            } => {
                let final_msg = if trimmed.is_empty() {
                    orig_text
                } else {
                    format!("{orig_text} — {trimmed}")
                };
                let updated = resolve_todo_at_line(&self.content, line_index, &final_msg, &today);
                let exact = format!("+ {final_msg}");
                match self.persist_update(updated, Some(exact.clone())) {
                    Ok(()) => {
                        self.select_by_exact_text(&final_msg);
                        self.set_status(StatusTone::Ok, format!("Resolved: {exact}  (u to undo)"));
                    }
                    Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
                }
            }
            InputPurpose::EditLine { line_index, .. } => {
                if trimmed.is_empty() {
                    self.set_status(StatusTone::Info, "Edit cancelled (empty text).");
                    return;
                }
                match edit_entry_at_line(&self.content, line_index, trimmed, &today) {
                    Ok((updated, new_line)) => match self.persist_update(updated, Some(new_line.clone())) {
                        Ok(()) => {
                            self.select_by_exact_text(trimmed);
                            self.set_status(StatusTone::Ok, format!("Updated: {new_line}"));
                        }
                        Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
                    },
                    Err(msg) => self.set_status(StatusTone::Err, msg),
                }
            }
            InputPurpose::SwitchProject => {
                if trimmed.is_empty() {
                    self.set_status(StatusTone::Info, "Project unchanged.");
                    return;
                }
                let updated = update_project(&self.content, trimmed, &today);
                match self.persist_update(updated, None) {
                    Ok(()) => {
                        let _ = self.write_status_file(trimmed);
                        self.set_status(StatusTone::Ok, format!("Active project: {trimmed}"));
                    }
                    Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
                }
            }
        }
    }

    fn action_toggle_resolve(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            self.set_status(StatusTone::Info, "No entry selected — press d or t to add one.");
            return;
        };
        let next_kind = match entry.kind {
            EntryKind::Todo => EntryKind::Fix,
            EntryKind::Fix | EntryKind::Done => EntryKind::Todo,
            EntryKind::Note => {
                self.set_status(StatusTone::Info, "Notes can be edited with `e` or switched with `*`/`+`/`-`.");
                return;
            }
        };
        self.action_set_kind(next_kind);
    }

    fn action_set_kind(&mut self, next_kind: EntryKind) {
        let Some(entry) = self.selected_entry().cloned() else {
            // If no entry exists yet, `*`/`+`/`-` opens the quick add prompt!
            match next_kind {
                EntryKind::Done => self.open_input(InputPurpose::AddDone, String::new()),
                EntryKind::Fix => self.open_input(InputPurpose::AddFix, String::new()),
                EntryKind::Todo => self.open_input(InputPurpose::AddTodo, String::new()),
                EntryKind::Note => self.open_input(InputPurpose::AddNote, String::new()),
            }
            return;
        };
        if entry.kind == next_kind {
            return;
        }
        let today = self.today();
        let updated = set_entry_kind_at_line(&self.content, entry.line_index, next_kind, &today);
        let exact = format!("{}{}", next_kind.prefix(), entry.text);
        match self.persist_update(updated, Some(exact.clone())) {
            Ok(()) => {
                self.select_by_exact_text(&entry.text);
                self.set_status(StatusTone::Ok, format!("Updated: {exact}  (u to undo)"));
            }
            Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
        }
    }

    fn action_drop_selected(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        let today = self.today();
        let updated = remove_entry_at_line(&self.content, entry.line_index, &today);
        match self.persist_update(updated, None) {
            Ok(()) => {
                self.set_status(
                    StatusTone::Ok,
                    format!("Removed `{}`  (press u to undo)", entry.text),
                );
            }
            Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
        }
    }

    fn action_undo(&mut self) {
        let Some(snapshot) = UndoSnapshot::load(&self.config_path) else {
            self.set_status(StatusTone::Info, "Nothing to undo.");
            return;
        };
        if snapshot.plan_path != self.cfg.plan_path {
            self.set_status(StatusTone::Err, "Last undo snapshot belongs to another plan file.");
            return;
        }
        match self.persist_update(snapshot.previous_content, None) {
            Ok(()) => self.set_status(StatusTone::Ok, "Restored previous state (press u again to redo)."),
            Err(err) => self.set_status(StatusTone::Err, format!("Undo failed: {err:#}")),
        }
    }

    fn action_carry_older(&mut self) {
        let today = self.today();
        let older_indices: Vec<usize> = parse_open_todos(&self.content)
            .into_iter()
            .filter(|t| t.date.as_deref().is_some_and(|d| d < today.as_str()))
            .map(|t| t.line_index)
            .collect();
        if older_indices.is_empty() {
            self.set_status(StatusTone::Info, "No older open `- ` items to carry forward.");
            return;
        }
        let count = older_indices.len();
        let updated = carry_todos_to_today(&self.content, &older_indices, &today);
        match self.persist_update(updated, None) {
            Ok(()) => {
                self.selected = pick_initial_selection(&self.entries);
                self.set_status(
                    StatusTone::Ok,
                    format!(
                        "Carried {count} open item{} into [{today}]  (u to undo)",
                        if count == 1 { "" } else { "s" }
                    ),
                );
            }
            Err(err) => self.set_status(StatusTone::Err, format!("Carry failed: {err:#}")),
        }
    }

    fn action_cycle_project(&mut self) {
        let projects = list_projects(&self.content);
        if projects.len() <= 1 {
            self.set_status(
                StatusTone::Info,
                "Only 1 project defined — press `p` to create or switch.",
            );
            return;
        }
        let active = active_project(&self.content);
        let next = match active
            .as_deref()
            .and_then(|a| projects.iter().position(|p| p.eq_ignore_ascii_case(a)))
        {
            Some(idx) => &projects[(idx + 1) % projects.len()],
            None => &projects[0],
        };
        let next_owned = next.clone();
        let today = self.today();
        let updated = update_project(&self.content, &next_owned, &today);
        match self.persist_update(updated, None) {
            Ok(()) => {
                let _ = self.write_status_file(&next_owned);
                self.set_status(StatusTone::Ok, format!("Switched project -> {next_owned}"));
            }
            Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
        }
    }

    fn action_git_push(&mut self) {
        let today = self.today();
        match git::push_plan(&self.cfg.plan_path, &self.cfg.commit_prefix, &today, None) {
            Ok(res) => self.set_status(StatusTone::Ok, format!("✓ Pushed ({})", res.commit_message)),
            Err(err) => self.set_status(StatusTone::Err, format!("Push failed: {err:#}")),
        }
    }

    fn action_reload(&mut self) {
        match fs::read_to_string(&self.cfg.plan_path) {
            Ok(fresh) => {
                self.content = fresh;
                self.entries = parse_indexed_entries(&self.content);
                if self.entries.is_empty() {
                    self.selected = 0;
                } else if self.selected >= self.entries.len() {
                    self.selected = self.entries.len() - 1;
                }
                self.set_status(StatusTone::Ok, "Reloaded plan.txt from disk.");
            }
            Err(err) => self.set_status(StatusTone::Err, format!("Reload failed: {err}")),
        }
    }

    fn draw(&mut self, frame: &mut ratatui::Frame<'_>) {
        let area = frame.area();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(area);

        // 1. Header bar
        let doc = parse_document(&self.content);
        let open_count = parse_open_todos(&self.content).len();
        let proj = doc.project.as_deref().unwrap_or("(no project)");
        let updated = doc.updated.as_deref().unwrap_or("—");
        let file_name = self
            .cfg
            .plan_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("plan.txt");

        let open_style = if open_count > 0 {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD)
        };

        let header = Paragraph::new(Line::from(vec![
            Span::styled(
                " >. dotplan ",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("│ ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                proj.to_string(),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" · updated {updated} · "),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(format!("[{open_count} open]"), open_style),
            Span::styled(
                format!("  ({file_name})"),
                Style::default().fg(Color::DarkGray),
            ),
        ]));
        frame.render_widget(header, chunks[0]);

        // 2. Main scrollable plan body
        let selected_line_index = self.selected_entry().map(|e| e.line_index);
        let today = self.today();
        let (body_lines, selected_visual_row) =
            build_styled_body(&self.content, selected_line_index, &today, chunks[1].width);

        let body_h = chunks[1].height.max(1) as usize;
        if let Some(sel_row) = selected_visual_row {
            let cur_scroll = self.scroll as usize;
            if sel_row < cur_scroll + 2 {
                self.scroll = sel_row.saturating_sub(2) as u16;
            } else if sel_row + 3 > cur_scroll + body_h {
                self.scroll = (sel_row + 3).saturating_sub(body_h) as u16;
            }
        }

        let body = Paragraph::new(body_lines)
            .block(
                Block::default()
                    .borders(Borders::TOP | Borders::BOTTOM)
                    .border_style(Style::default().fg(Color::DarkGray)),
            )
            .wrap(Wrap { trim: false })
            .scroll((self.scroll, 0));
        frame.render_widget(body, chunks[1]);

        // 3. Status or inline input bar
        match &self.mode {
            EditorMode::Input {
                purpose,
                buffer,
                cursor,
            } => {
                let prompt = purpose.prompt_label();
                let byte_idx = char_to_byte_idx(buffer, *cursor);
                let before = &buffer[..byte_idx];
                let after = &buffer[byte_idx..];
                let line = Line::from(vec![
                    Span::styled(
                        prompt,
                        Style::default()
                            .fg(purpose.prompt_color())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(before.to_string(), Style::default().fg(Color::White)),
                    Span::styled(
                        "█",
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(after.to_string(), Style::default().fg(Color::White)),
                ]);
                frame.render_widget(Paragraph::new(line), chunks[2]);
            }
            _ => {
                let color = match self.status_tone {
                    StatusTone::Ok => Color::Green,
                    StatusTone::Err => Color::Red,
                    StatusTone::Info => Color::Gray,
                };
                let status = Paragraph::new(Line::from(Span::styled(
                    format!(" {}", self.status_msg),
                    Style::default().fg(color),
                )));
                frame.render_widget(status, chunks[2]);
            }
        }

        // 4. Keybinding hint strip
        let hints = match &self.mode {
            EditorMode::Input { .. } => " Enter save · Esc cancel · Ctrl+U clear · ←/→ move cursor",
            _ => " j/k move · d done · t todo · Space fix · */+/- kind · e edit · x drop · u undo · c carry · p proj · P push · ? help · q quit",
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                hints,
                Style::default().fg(Color::DarkGray),
            ))),
            chunks[3],
        );

        if self.mode == EditorMode::Help {
            render_help_modal(frame, area);
        }
    }
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let mut stdout = io::stdout();
        let _ = execute!(stdout, LeaveAlternateScreen);
    }
}

/// Launch the interactive daily `.plan` TUI editor when bare `dotplan` is invoked in a TTY.
pub fn run_daily_tui(config_path: &Path, cfg: Config) -> Result<()> {
    let mut app = DailyTuiApp::load(config_path, cfg)?;

    enable_raw_mode().context("failed to enable terminal raw mode")?;
    let mut stdout: Stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).context("failed to enter alternate screen")?;
    let _guard = TerminalGuard;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).context("failed to initialize TUI terminal")?;

    while !app.should_quit {
        terminal.draw(|frame| app.draw(frame))?;

        if event::poll(Duration::from_millis(200))? {
            if let Event::Key(key) = event::read()? {
                app.handle_key(key);
            }
        }
    }

    Ok(())
}

fn pick_initial_selection(entries: &[IndexedEntry]) -> usize {
    // Prefer the first open `- ` item in the file; otherwise the top entry.
    entries
        .iter()
        .position(|e| e.kind == EntryKind::Todo)
        .unwrap_or(0)
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

fn build_styled_body(
    content: &str,
    selected_line: Option<usize>,
    today: &str,
    viewport_width: u16,
) -> (Vec<Line<'static>>, Option<usize>) {
    let all_lines: Vec<&str> = content.lines().collect();
    let plan_idx = all_lines
        .iter()
        .position(|l| l.trim().eq_ignore_ascii_case("plan:"));
    let start_idx = plan_idx.map(|i| i + 1).unwrap_or(0);

    let mut out = Vec::new();
    let mut selected_visual_row = None;
    let mut visual_row = 0usize;
    let width = (viewport_width as usize).max(20);

    for (idx, raw) in all_lines.iter().enumerate().skip(start_idx) {
        let trimmed = raw.trim();
        let is_selected = selected_line == Some(idx);
        if is_selected {
            selected_visual_row = Some(visual_row);
        }

        let gutter = if is_selected {
            Span::styled(
                " ▸ ",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw("   ")
        };

        let mut line = if trimmed.is_empty() {
            Line::raw("")
        } else if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() == 12 {
            let date_inner = &trimmed[1..11];
            let mut spans = vec![
                Span::raw(" "),
                Span::styled(
                    raw.to_string(),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            if date_inner == today {
                spans.push(Span::styled(
                    "  TODAY",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            Line::from(spans)
        } else if let Some(proj) = parse_project_header(trimmed) {
            Line::from(vec![
                Span::styled(
                    "   # ",
                    Style::default()
                        .fg(Color::DarkGray)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    proj.to_string(),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                ),
            ])
        } else if let Some(rest) = trimmed.strip_prefix("* ") {
            Line::from(vec![
                gutter,
                Span::styled(
                    "* ",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ])
        } else if let Some(rest) = trimmed.strip_prefix("+ ") {
            Line::from(vec![
                gutter,
                Span::styled(
                    "+ ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ])
        } else if let Some(rest) = trimmed.strip_prefix("- ") {
            Line::from(vec![
                gutter,
                Span::styled(
                    "- ",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(rest.to_string()),
            ])
        } else {
            Line::from(vec![
                gutter,
                Span::styled(raw.to_string(), Style::default().fg(Color::Gray)),
            ])
        };

        if is_selected {
            line = line.patch_style(
                Style::default()
                    .bg(Color::DarkGray)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            );
        }

        let char_len = raw.chars().count() + 4;
        visual_row += if char_len == 0 {
            1
        } else {
            char_len.div_ceil(width)
        };
        out.push(line);
    }

    if out.iter().all(|l| l.width() == 0) {
        out.clear();
        out.push(Line::raw(""));
        out.push(Line::from(vec![
            Span::raw("   "),
            Span::styled(
                "No entries yet. Press ",
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(
                "d",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" (done), ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                "t",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" (todo), or ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                "n",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" (note) to begin.", Style::default().fg(Color::DarkGray)),
        ]));
    }

    (out, selected_visual_row)
}

fn render_help_modal(frame: &mut ratatui::Frame<'_>, area: Rect) {
    let popup_w = area.width.saturating_sub(2).clamp(28, 60);
    let popup_h = area.height.saturating_sub(2).clamp(8, 17);
    let x = area.x + area.width.saturating_sub(popup_w) / 2;
    let y = area.y + area.height.saturating_sub(popup_h) / 2;
    let rect = Rect::new(x, y, popup_w, popup_h);

    let k = Style::default()
        .fg(Color::Green)
        .add_modifier(Modifier::BOLD);
    let lines = vec![
        Line::from(vec![Span::styled("  j / k, ↑ / ↓   ", k), Span::raw("Move cursor between entries")]),
        Line::from(vec![Span::styled("  g / G          ", k), Span::raw("Jump to top / bottom")]),
        Line::from(vec![Span::styled("  d / t / f / n  ", k), Span::raw("Add * done / - todo / + fix / note")]),
        Line::from(vec![Span::styled("  Space          ", k), Span::raw("Resolve `- ` -> `+ ` (or reopen)")]),
        Line::from(vec![Span::styled("  * / + / -      ", k), Span::raw("Set selected entry symbol directly")]),
        Line::from(vec![Span::styled("  e / Enter      ", k), Span::raw("Edit selected entry in place")]),
        Line::from(vec![Span::styled("  x / Backspace  ", k), Span::raw("Drop / remove selected entry")]),
        Line::from(vec![Span::styled("  u              ", k), Span::raw("Undo / redo last change")]),
        Line::from(vec![Span::styled("  c              ", k), Span::raw("Carry older open `- ` items to today")]),
        Line::from(vec![Span::styled("  p / Tab        ", k), Span::raw("Switch/create or cycle # Project")]),
        Line::from(vec![Span::styled("  P (Shift+P)    ", k), Span::raw("Git commit & push plan.txt")]),
        Line::from(vec![Span::styled("  r              ", k), Span::raw("Reload plan.txt from disk")]),
        Line::from(vec![Span::styled("  ? / q / Esc    ", k), Span::raw("Toggle help / quit")]),
    ];

    let block = Block::default()
        .title(" >. dotplan interactive studio (? or Esc to close) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Green));

    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_COMMIT_PREFIX;
    use tempfile::tempdir;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_text(app: &mut DailyTuiApp, text: &str) {
        for ch in text.chars() {
            app.handle_key(press(KeyCode::Char(ch)));
        }
        app.handle_key(press(KeyCode::Enter));
    }

    #[test]
    fn daily_tui_add_resolve_edit_drop_undo_and_carry() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let plan_path = dir.path().join("plan.txt");
        fs::write(
            &plan_path,
            "Login: alice\nProject: Bench\nUpdated: 2026-12-10\n\nPlan:\n[2026-12-10]\n- Old Pi 5 task\n",
        )
        .unwrap();

        let cfg = Config {
            plan_path: plan_path.clone(),
            status_file: None,
            commit_prefix: DEFAULT_COMMIT_PREFIX.to_string(),
        };
        let mut app = DailyTuiApp::load(&cfg_path, cfg).unwrap();

        // Starts focused on the first open `- ` item
        assert_eq!(app.selected_entry().unwrap().text, "Old Pi 5 task");

        // Carry older item forward (`c`)
        app.handle_key(press(KeyCode::Char('c')));
        assert!(!app.content.contains("[2026-12-10]"));
        assert!(app.content.contains("- Old Pi 5 task"));

        // Add a new done item (`d`)
        app.handle_key(press(KeyCode::Char('d')));
        type_text(&mut app, "Built daily TUI");
        assert!(app.content.contains("* Built daily TUI"));

        // Edit the selected entry (`e`)
        app.handle_key(press(KeyCode::Char('e')));
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_text(&mut app, "Shipped daily TUI");
        assert!(app.content.contains("* Shipped daily TUI"));

        // Move down to `- Old Pi 5 task` and resolve in 1 keystroke (`Space`)
        app.handle_key(press(KeyCode::Char('j')));
        assert_eq!(app.selected_entry().unwrap().kind, EntryKind::Todo);
        app.handle_key(press(KeyCode::Char(' ')));
        assert!(app.content.contains("+ Old Pi 5 task"));

        // Flip directly to done (`*`)
        app.handle_key(press(KeyCode::Char('*')));
        assert!(app.content.contains("* Old Pi 5 task"));

        // Drop (`x`) then undo (`u`)
        app.handle_key(press(KeyCode::Char('x')));
        assert!(!app.content.contains("Old Pi 5 task"));
        app.handle_key(press(KeyCode::Char('u')));
        assert!(app.content.contains("* Old Pi 5 task"));

        // Quit (`q`)
        app.handle_key(press(KeyCode::Char('q')));
        assert!(app.should_quit);
    }
}
