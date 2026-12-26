use crate::card::{render_plan_card_png, resolve_card_date, CardOptions, CardTheme};
use crate::config::{write_file_atomic, Config, PlanLock, UndoSnapshot};
use crate::git;
use crate::plan::{
    active_project, add_entry_for_project, carry_todos_to_today, edit_entry_at_line,
    list_projects, move_entry_at_line, parse_document, parse_indexed_entries, parse_open_todos,
    parse_project_header, remove_entry_at_line, resolve_todo_at_line, set_entry_kind_at_line,
    update_project, EntryKind, IndexedEntry,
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
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[derive(Debug, Clone, PartialEq, Eq)]
enum InputPurpose {
    AddDone,
    AddTodo,
    AddFix,
    AddNote,
    ResolveWithNote { line_index: usize, orig_text: String },
    EditLine { line_index: usize, prefix: &'static str },
    SwitchProject,
    Search,
}

impl InputPurpose {
    fn prompt_label(&self) -> &'static str {
        match self {
            InputPurpose::AddDone => " * Done: ",
            InputPurpose::AddTodo => " - Todo: ",
            InputPurpose::AddFix => " + Fix: ",
            InputPurpose::AddNote => "   Note: ",
            InputPurpose::ResolveWithNote { .. } => {
                " + Resolution note (Enter to resolve as-is): "
            }
            InputPurpose::EditLine { prefix: "* ", .. } => " Edit (* ): ",
            InputPurpose::EditLine { prefix: "+ ", .. } => " Edit (+ ): ",
            InputPurpose::EditLine { prefix: "- ", .. } => " Edit (- ): ",
            InputPurpose::EditLine { .. } => " Edit note: ",
            InputPurpose::SwitchProject => " Project (switch or create): ",
            InputPurpose::Search => " / Search: ",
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
            InputPurpose::Search => Color::Yellow,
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
    ProjectPicker {
        projects: Vec<String>,
        selected: usize, // `projects.len()` = "+ New project..."
    },
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Info,
    Ok,
    Err,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewFilter {
    All,
    Open,
    Today,
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some((modified, meta.len()))
}

pub struct DailyTuiApp {
    config_path: PathBuf,
    cfg: Config,
    content: String,
    entries: Vec<IndexedEntry>,
    selected: usize,
    scroll: u16,
    mode: EditorMode,
    filter: ViewFilter,
    folded_dates: HashSet<String>,
    search_query: String,
    zen_mode: bool,
    last_disk_stamp: Option<(SystemTime, u64)>,
    last_poll: Instant,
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
        let last_disk_stamp = file_stamp(&cfg.plan_path);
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
            filter: ViewFilter::All,
            folded_dates: HashSet::new(),
            search_query: String::new(),
            zen_mode: false,
            last_disk_stamp,
            last_poll: Instant::now(),
            status_msg: "Ready — d done · t todo · Space resolve · J/K move · Z fold · z zen"
                .to_string(),
            status_tone: StatusTone::Info,
            should_quit: false,
        })
    }

    fn today(&self) -> String {
        Local::now().format("%Y-%m-%d").to_string()
    }

    fn entry_visible(&self, entry: &IndexedEntry, today: &str) -> bool {
        if let Some(d) = entry.date.as_deref() {
            if self.folded_dates.contains(d) {
                return false;
            }
        }
        match self.filter {
            ViewFilter::All => true,
            ViewFilter::Open => entry.kind == EntryKind::Todo,
            ViewFilter::Today => entry.date.as_deref() == Some(today),
        }
    }

    fn visible_entry_indices(&self) -> Vec<usize> {
        let today = self.today();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.entry_visible(e, &today))
            .map(|(i, _)| i)
            .collect()
    }

    fn ensure_valid_selection(&mut self) {
        let vis = self.visible_entry_indices();
        if vis.is_empty() {
            return;
        }
        if !vis.contains(&self.selected) {
            self.selected = vis[0];
        }
    }

    fn selected_entry(&self) -> Option<&IndexedEntry> {
        let vis = self.visible_entry_indices();
        if vis.contains(&self.selected) {
            self.entries.get(self.selected)
        } else {
            vis.first().and_then(|&i| self.entries.get(i))
        }
    }

    fn set_status(&mut self, tone: StatusTone, msg: impl Into<String>) {
        self.status_tone = tone;
        self.status_msg = msg.into();
    }

    fn persist_update(&mut self, updated: String, last_entry_line: Option<String>) -> Result<()> {
        let _lock = PlanLock::acquire(&self.cfg.plan_path)?;
        let snapshot = UndoSnapshot {
            plan_path: self.cfg.plan_path.clone(),
            previous_content: self.content.clone(),
            last_entry_line,
        };
        let _ = snapshot.save(&self.config_path);
        write_file_atomic(&self.cfg.plan_path, &updated).with_context(|| {
            format!("failed to write plan file at {}", self.cfg.plan_path.display())
        })?;
        self.last_disk_stamp = file_stamp(&self.cfg.plan_path);
        self.content = updated;
        self.entries = parse_indexed_entries(&self.content);
        if self.entries.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.entries.len() {
            self.selected = self.entries.len() - 1;
        }
        self.ensure_valid_selection();
        Ok(())
    }

    fn select_by_exact_text(&mut self, text: &str) {
        if let Some(pos) = self.entries.iter().position(|e| e.text == text) {
            if let Some(d) = self.entries[pos].date.clone() {
                self.folded_dates.remove(&d);
            }
            self.selected = pos;
            self.ensure_valid_selection();
        }
    }

    fn select_by_line_index(&mut self, line_index: usize) {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| e.line_index == line_index)
        {
            self.selected = pos;
            self.ensure_valid_selection();
        }
    }

    fn write_status_file(&self, project_name: &str) -> Result<()> {
        if let Some(status_path) = &self.cfg.status_file {
            write_file_atomic(status_path, &format!("NOW: {project_name}\n"))?;
        }
        Ok(())
    }

    /// Poll `plan.txt` on disk every ~500ms while in Normal mode so external edits
    /// (e.g. an AI agent running `dotplan mcp` while you stream) appear live automatically.
    pub fn poll_disk_reload(&mut self) -> bool {
        if self.mode != EditorMode::Normal {
            return false;
        }
        if self.last_poll.elapsed() < Duration::from_millis(500) {
            return false;
        }
        self.last_poll = Instant::now();
        self.check_disk_reload_now()
    }

    /// Immediately check if `plan.txt` changed on disk and reload if its contents differ.
    pub fn check_disk_reload_now(&mut self) -> bool {
        let stamp = file_stamp(&self.cfg.plan_path);
        if stamp.is_none() || stamp == self.last_disk_stamp {
            // Fall back to content check when filesystem mtime granularity is coarse (e.g. 1s).
            if let Ok(fresh) = fs::read_to_string(&self.cfg.plan_path) {
                if fresh == self.content {
                    return false;
                }
                self.apply_external_reload(fresh, stamp);
                return true;
            }
            return false;
        }
        if let Ok(fresh) = fs::read_to_string(&self.cfg.plan_path) {
            self.last_disk_stamp = stamp;
            if fresh != self.content {
                self.apply_external_reload(fresh, stamp);
                return true;
            }
        }
        false
    }

    fn apply_external_reload(&mut self, fresh: String, stamp: Option<(SystemTime, u64)>) {
        let prev_text = self.selected_entry().map(|e| e.text.clone());
        self.last_disk_stamp = stamp;
        self.content = fresh;
        self.entries = parse_indexed_entries(&self.content);
        if let Some(txt) = prev_text {
            if let Some(pos) = self.entries.iter().position(|e| e.text == txt) {
                self.selected = pos;
            } else {
                self.selected = pick_initial_selection(&self.entries);
            }
        } else {
            self.selected = pick_initial_selection(&self.entries);
        }
        self.ensure_valid_selection();
        self.set_status(StatusTone::Ok, "↻ Live reload — plan.txt updated externally");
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
                KeyCode::Esc
                | KeyCode::Char('?')
                | KeyCode::Char('q')
                | KeyCode::Enter
                | KeyCode::Char(' ') => {
                    self.mode = EditorMode::Normal;
                }
                _ => {}
            },
            EditorMode::ProjectPicker {
                projects,
                mut selected,
            } => {
                let total = projects.len() + 1; // last row = "+ New project..."
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.mode = EditorMode::Normal;
                        self.set_status(StatusTone::Info, "Project unchanged.");
                    }
                    KeyCode::Char('j') | KeyCode::Down => {
                        selected = (selected + 1) % total;
                        self.mode = EditorMode::ProjectPicker { projects, selected };
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        selected = if selected == 0 { total - 1 } else { selected - 1 };
                        self.mode = EditorMode::ProjectPicker { projects, selected };
                    }
                    KeyCode::Char('n') => {
                        self.open_input(InputPurpose::SwitchProject, String::new());
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        if let Some(chosen) = projects.get(selected).cloned() {
                            self.mode = EditorMode::Normal;
                            self.switch_to_project(&chosen);
                        } else {
                            self.open_input(InputPurpose::SwitchProject, String::new());
                        }
                    }
                    _ => {
                        self.mode = EditorMode::ProjectPicker { projects, selected };
                    }
                }
            }
            EditorMode::Input {
                purpose,
                mut buffer,
                mut cursor,
            } => match key.code {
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
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
                KeyCode::Delete => {
                    let len = buffer.chars().count();
                    if cursor < len {
                        let byte_pos = char_to_byte_idx(&buffer, cursor);
                        let next_pos = char_to_byte_idx(&buffer, cursor + 1);
                        buffer.replace_range(byte_pos..next_pos, "");
                    }
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
                KeyCode::Left => {
                    cursor = cursor.saturating_sub(1);
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
                KeyCode::Right => {
                    cursor = (cursor + 1).min(buffer.chars().count());
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
                KeyCode::Home => {
                    cursor = 0;
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
                KeyCode::End => {
                    cursor = buffer.chars().count();
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    buffer.clear();
                    cursor = 0;
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    let byte_pos = char_to_byte_idx(&buffer, cursor);
                    buffer.insert(byte_pos, ch);
                    cursor += 1;
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
                _ => {
                    self.mode = EditorMode::Input {
                        purpose,
                        buffer,
                        cursor,
                    };
                }
            },
            EditorMode::Normal => self.handle_normal_key(key),
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => {
                self.should_quit = true;
            }
            KeyCode::Esc => {
                if !self.search_query.is_empty() || self.filter != ViewFilter::All {
                    self.search_query.clear();
                    self.filter = ViewFilter::All;
                    self.ensure_valid_selection();
                    self.set_status(StatusTone::Info, "Cleared filter & search.");
                } else {
                    self.should_quit = true;
                }
            }
            KeyCode::Char('?') => {
                self.mode = EditorMode::Help;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                let vis = self.visible_entry_indices();
                if let Some(pos) = vis.iter().position(|&i| i == self.selected) {
                    if pos + 1 < vis.len() {
                        self.selected = vis[pos + 1];
                    }
                } else if let Some(&first) = vis.first() {
                    self.selected = first;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                let vis = self.visible_entry_indices();
                if let Some(pos) = vis.iter().position(|&i| i == self.selected) {
                    if pos > 0 {
                        self.selected = vis[pos - 1];
                    }
                } else if let Some(&first) = vis.first() {
                    self.selected = first;
                }
            }
            KeyCode::Char('g') | KeyCode::Home => {
                if let Some(&first) = self.visible_entry_indices().first() {
                    self.selected = first;
                }
            }
            KeyCode::Char('G') | KeyCode::End => {
                if let Some(&last) = self.visible_entry_indices().last() {
                    self.selected = last;
                }
            }
            // Reorder within same priority group (`J` down, `K` up)
            KeyCode::Char('J') => {
                self.action_move_selected(1);
            }
            KeyCode::Char('K') => {
                self.action_move_selected(-1);
            }
            // Filters: `1` all, `2`/`o` open only, `3`/`T` today only
            KeyCode::Char('1') => {
                self.filter = ViewFilter::All;
                self.ensure_valid_selection();
                self.set_status(StatusTone::Info, "Filter: [ALL]");
            }
            KeyCode::Char('2') | KeyCode::Char('o') => {
                self.filter = if self.filter == ViewFilter::Open {
                    ViewFilter::All
                } else {
                    ViewFilter::Open
                };
                self.ensure_valid_selection();
                let label = if self.filter == ViewFilter::Open {
                    "[OPEN]"
                } else {
                    "[ALL]"
                };
                self.set_status(StatusTone::Info, format!("Filter: {label}"));
            }
            KeyCode::Char('3') | KeyCode::Char('T') => {
                self.filter = if self.filter == ViewFilter::Today {
                    ViewFilter::All
                } else {
                    ViewFilter::Today
                };
                self.ensure_valid_selection();
                let label = if self.filter == ViewFilter::Today {
                    "[TODAY]"
                } else {
                    "[ALL]"
                };
                self.set_status(StatusTone::Info, format!("Filter: {label}"));
            }
            // Org-mode date folding: `F` fold current date, `Z` / Shift+Tab fold/unfold all older dates
            KeyCode::Char('F') => {
                self.action_toggle_fold_selected_date();
            }
            KeyCode::Char('Z') | KeyCode::BackTab => {
                self.action_toggle_fold_older_dates();
            }
            // Zen / Stream mode (`z`)
            KeyCode::Char('z') => {
                self.zen_mode = !self.zen_mode;
                self.set_status(
                    StatusTone::Info,
                    if self.zen_mode {
                        "Zen / stream mode enabled (press z to exit)"
                    } else {
                        "Exited zen mode"
                    },
                );
            }
            // Incremental search (`/`) + match stepping (`]` next, `[` prev)
            KeyCode::Char('/') => {
                let initial = self.search_query.clone();
                self.open_input(InputPurpose::Search, initial);
            }
            KeyCode::Char(']') => {
                self.action_jump_search(1);
            }
            KeyCode::Char('[') => {
                self.action_jump_search(-1);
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
            KeyCode::Char('C') => {
                self.action_export_card();
            }
            KeyCode::Tab => {
                self.action_cycle_project();
            }
            KeyCode::Char('p') => {
                self.open_project_picker();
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
            InputPurpose::AddDone
            | InputPurpose::AddTodo
            | InputPurpose::AddFix
            | InputPurpose::AddNote => {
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
                self.folded_dates.remove(&today);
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
                        self.set_status(
                            StatusTone::Ok,
                            format!("Resolved: {exact}  (u to undo)"),
                        );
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
                    Ok((updated, new_line)) => {
                        match self.persist_update(updated, Some(new_line.clone())) {
                            Ok(()) => {
                                self.select_by_exact_text(trimmed);
                                self.set_status(StatusTone::Ok, format!("Updated: {new_line}"));
                            }
                            Err(err) => {
                                self.set_status(StatusTone::Err, format!("Error: {err:#}"))
                            }
                        }
                    }
                    Err(msg) => self.set_status(StatusTone::Err, msg),
                }
            }
            InputPurpose::SwitchProject => {
                if trimmed.is_empty() {
                    self.set_status(StatusTone::Info, "Project unchanged.");
                    return;
                }
                self.switch_to_project(trimmed);
            }
            InputPurpose::Search => {
                self.search_query = trimmed.to_string();
                if self.search_query.is_empty() {
                    self.set_status(StatusTone::Info, "Search cleared.");
                    return;
                }
                // Auto-unfold any date blocks containing a match so results are immediately visible.
                let q = self.search_query.to_lowercase();
                let matching_dates: Vec<String> = self
                    .entries
                    .iter()
                    .filter(|e| e.text.to_lowercase().contains(&q))
                    .filter_map(|e| e.date.clone())
                    .collect();
                for d in matching_dates {
                    self.folded_dates.remove(&d);
                }
                let matches = self.search_match_indices();
                if let Some(&first) = matches.first() {
                    self.selected = first;
                    self.set_status(
                        StatusTone::Ok,
                        format!(
                            "Search \"/{}\": 1/{} match{}  (]/[ next/prev · Esc clear)",
                            self.search_query,
                            matches.len(),
                            if matches.len() == 1 { "" } else { "es" }
                        ),
                    );
                } else {
                    self.set_status(
                        StatusTone::Info,
                        format!("No visible entries matching \"/{}\"", self.search_query),
                    );
                }
            }
        }
    }

    fn search_match_indices(&self) -> Vec<usize> {
        if self.search_query.is_empty() {
            return Vec::new();
        }
        let q = self.search_query.to_lowercase();
        self.visible_entry_indices()
            .into_iter()
            .filter(|&idx| self.entries[idx].text.to_lowercase().contains(&q))
            .collect()
    }

    fn action_jump_search(&mut self, delta: isize) {
        if self.search_query.is_empty() {
            self.set_status(StatusTone::Info, "Press `/` to search entries.");
            return;
        }
        let matches = self.search_match_indices();
        if matches.is_empty() {
            self.set_status(
                StatusTone::Info,
                format!("No visible entries matching \"/{}\"", self.search_query),
            );
            return;
        }
        let cur_pos = matches.iter().position(|&i| i == self.selected);
        let next_pos = match cur_pos {
            Some(pos) => {
                if delta >= 0 {
                    (pos + 1) % matches.len()
                } else if pos == 0 {
                    matches.len() - 1
                } else {
                    pos - 1
                }
            }
            None => 0,
        };
        self.selected = matches[next_pos];
        self.set_status(
            StatusTone::Ok,
            format!(
                "Search \"/{}\": {}/{}  (]/[ next/prev · Esc clear)",
                self.search_query,
                next_pos + 1,
                matches.len()
            ),
        );
    }

    fn action_move_selected(&mut self, delta: isize) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        let today = self.today();
        match move_entry_at_line(&self.content, entry.line_index, delta, &today) {
            Some((updated, new_line_idx)) => match self.persist_update(updated, None) {
                Ok(()) => {
                    self.select_by_line_index(new_line_idx);
                    self.set_status(
                        StatusTone::Ok,
                        if delta < 0 {
                            "Moved up within group  (u to undo)"
                        } else {
                            "Moved down within group  (u to undo)"
                        },
                    );
                }
                Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
            },
            None => {
                self.set_status(
                    StatusTone::Info,
                    if delta < 0 {
                        "Already at top of its symbol group (* / + / -)."
                    } else {
                        "Already at bottom of its symbol group (* / + / -)."
                    },
                );
            }
        }
    }

    fn action_toggle_fold_selected_date(&mut self) {
        if let Some(date) = self.selected_entry().and_then(|e| e.date.clone()) {
            if self.folded_dates.contains(&date) {
                self.folded_dates.remove(&date);
                self.set_status(StatusTone::Info, format!("Expanded [{date}]"));
            } else {
                self.folded_dates.insert(date.clone());
                self.ensure_valid_selection();
                self.set_status(
                    StatusTone::Info,
                    format!("Folded [{date}]  (Shift+Tab or Z to unfold all)"),
                );
            }
        } else if !self.folded_dates.is_empty() {
            self.folded_dates.clear();
            self.ensure_valid_selection();
            self.set_status(StatusTone::Info, "Expanded all folded date blocks.");
        }
    }

    fn action_toggle_fold_older_dates(&mut self) {
        let today = self.today();
        let older_dates: Vec<String> = parse_document(&self.content)
            .sections
            .into_iter()
            .map(|s| s.date)
            .filter(|d| !d.is_empty() && d != &today)
            .collect();

        if older_dates.is_empty() {
            self.set_status(StatusTone::Info, "No older date blocks to fold.");
            return;
        }

        let any_folded = older_dates.iter().any(|d| self.folded_dates.contains(d));
        if any_folded {
            for d in &older_dates {
                self.folded_dates.remove(d);
            }
            self.ensure_valid_selection();
            self.set_status(StatusTone::Info, "Expanded all older date blocks.");
        } else {
            let count = older_dates.len();
            for d in older_dates {
                self.folded_dates.insert(d);
            }
            self.ensure_valid_selection();
            self.set_status(
                StatusTone::Ok,
                format!(
                    "Folded {count} older date block{} (Shift+Tab / Z to expand)",
                    if count == 1 { "" } else { "s" }
                ),
            );
        }
    }

    fn action_toggle_resolve(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            self.set_status(
                StatusTone::Info,
                "No entry selected — press d or t to add one.",
            );
            return;
        };
        let next_kind = match entry.kind {
            EntryKind::Todo => EntryKind::Fix,
            EntryKind::Fix | EntryKind::Done => EntryKind::Todo,
            EntryKind::Note => {
                self.set_status(
                    StatusTone::Info,
                    "Notes can be edited with `e` or switched with `*`/`+`/`-`.",
                );
                return;
            }
        };
        self.action_set_kind(next_kind);
    }

    fn action_set_kind(&mut self, next_kind: EntryKind) {
        let Some(entry) = self.selected_entry().cloned() else {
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
            self.set_status(
                StatusTone::Err,
                "Last undo snapshot belongs to another plan file.",
            );
            return;
        }
        match self.persist_update(snapshot.previous_content, None) {
            Ok(()) => self.set_status(
                StatusTone::Ok,
                "Restored previous state (press u again to redo).",
            ),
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
        self.folded_dates.remove(&today);
        match self.persist_update(updated, None) {
            Ok(()) => {
                self.selected = pick_initial_selection(&self.entries);
                self.ensure_valid_selection();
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

    fn open_project_picker(&mut self) {
        let projects = list_projects(&self.content);
        if projects.is_empty() {
            self.open_input(InputPurpose::SwitchProject, String::new());
            return;
        }
        let active = active_project(&self.content);
        let selected = active
            .as_deref()
            .and_then(|a| projects.iter().position(|p| p.eq_ignore_ascii_case(a)))
            .unwrap_or(0);
        self.mode = EditorMode::ProjectPicker { projects, selected };
    }

    fn switch_to_project(&mut self, name: &str) {
        let today = self.today();
        let updated = update_project(&self.content, name, &today);
        match self.persist_update(updated, None) {
            Ok(()) => {
                let _ = self.write_status_file(name);
                self.set_status(StatusTone::Ok, format!("Active project: {name}"));
            }
            Err(err) => self.set_status(StatusTone::Err, format!("Error: {err:#}")),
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

    fn action_export_card(&mut self) {
        let selected_date = self.selected_entry().and_then(|e| e.date.clone());
        let date = resolve_card_date(&self.content, selected_date.as_deref())
            .unwrap_or_else(|| self.today());
        let filename = format!("dotplan-{date}.png");
        let out_path = PathBuf::from(&filename);
        let theme = self
            .cfg
            .card_theme
            .as_deref()
            .and_then(CardTheme::from_config_str)
            .unwrap_or(CardTheme::Green);
        let opts = CardOptions {
            date: Some(date.clone()),
            project: None,
            theme,
            handle: self.cfg.card_handle.clone(),
            crt: true,
        };
        match render_plan_card_png(&self.content, &opts, &out_path) {
            Ok((rendered_date, count)) => self.set_status(
                StatusTone::Ok,
                format!(
                    "✓ Saved card: {filename} ([{rendered_date}], {count} {})",
                    if count == 1 { "entry" } else { "entries" }
                ),
            ),
            Err(err) => self.set_status(StatusTone::Err, format!("Card export failed: {err:#}")),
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
                self.last_disk_stamp = file_stamp(&self.cfg.plan_path);
                self.content = fresh;
                self.entries = parse_indexed_entries(&self.content);
                if self.entries.is_empty() {
                    self.selected = 0;
                } else if self.selected >= self.entries.len() {
                    self.selected = self.entries.len() - 1;
                }
                self.ensure_valid_selection();
                self.set_status(StatusTone::Ok, "Reloaded plan.txt from disk.");
            }
            Err(err) => self.set_status(StatusTone::Err, format!("Reload failed: {err}")),
        }
    }

    fn draw(&mut self, frame: &mut ratatui::Frame<'_>) {
        let area = frame.area();
        let is_input = matches!(self.mode, EditorMode::Input { .. });
        let constraints = if self.zen_mode && !is_input {
            vec![
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
            ]
        } else {
            vec![
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ]
        };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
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

        let mut header_spans = vec![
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
        ];

        if !self.zen_mode {
            header_spans.push(Span::styled(
                format!(" · updated {updated} · "),
                Style::default().fg(Color::DarkGray),
            ));
        } else {
            header_spans.push(Span::styled(" · ", Style::default().fg(Color::DarkGray)));
        }

        header_spans.push(Span::styled(format!("[{open_count} open]"), open_style));

        match self.filter {
            ViewFilter::All => {}
            ViewFilter::Open => header_spans.push(Span::styled(
                "  [OPEN]",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )),
            ViewFilter::Today => header_spans.push(Span::styled(
                "  [TODAY]",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
        }

        if !self.search_query.is_empty() {
            header_spans.push(Span::styled(
                format!("  /{}", self.search_query),
                Style::default()
                    .fg(Color::Magenta)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        if !self.zen_mode {
            header_spans.push(Span::styled(
                format!("  ({file_name})"),
                Style::default().fg(Color::DarkGray),
            ));
        }

        frame.render_widget(Paragraph::new(Line::from(header_spans)), chunks[0]);

        // 2. Main scrollable plan body
        let selected_line_index = self.selected_entry().map(|e| e.line_index);
        let today = self.today();
        let (body_lines, selected_visual_row) = build_styled_body(
            &self.content,
            selected_line_index,
            &today,
            chunks[1].width,
            self.filter,
            &self.folded_dates,
            &self.search_query,
        );

        let body_h = chunks[1].height.max(1) as usize;
        if let Some(sel_row) = selected_visual_row {
            let cur_scroll = self.scroll as usize;
            if sel_row < cur_scroll + 2 {
                self.scroll = sel_row.saturating_sub(2) as u16;
            } else if sel_row + 3 > cur_scroll + body_h {
                self.scroll = (sel_row + 3).saturating_sub(body_h) as u16;
            }
        } else {
            self.scroll = 0;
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

        // 3. Status / Zen footer / Inline input bar
        if self.zen_mode && !is_input {
            let mut zen_spans = vec![
                Span::styled(
                    " >. dotplan.sh",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("  ·  ", Style::default().fg(Color::DarkGray)),
            ];
            if self.status_tone == StatusTone::Ok || self.status_tone == StatusTone::Err {
                let c = if self.status_tone == StatusTone::Ok {
                    Color::Green
                } else {
                    Color::Red
                };
                zen_spans.push(Span::styled(self.status_msg.clone(), Style::default().fg(c)));
            } else {
                zen_spans.push(Span::styled(
                    "LIVE · z exit zen · ? help",
                    Style::default().fg(Color::DarkGray),
                ));
            }
            frame.render_widget(Paragraph::new(Line::from(zen_spans)), chunks[2]);
        } else {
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
                EditorMode::Input { .. } => {
                    " Enter save · Esc cancel · Ctrl+U clear · ←/→ move cursor"
                }
                _ => " j/k move · J/K reorder · d/t/f/n add · Space fix · o/T filter · / search · Z fold · z zen · C card · P push · ? help · q quit",
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    hints,
                    Style::default().fg(Color::DarkGray),
                ))),
                chunks[3],
            );
        }

        if self.mode == EditorMode::Help {
            render_help_modal(frame, area);
        } else if let EditorMode::ProjectPicker {
            ref projects,
            selected,
        } = self.mode
        {
            let active = active_project(&self.content);
            render_project_picker_modal(frame, area, projects, active.as_deref(), selected);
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
        app.poll_disk_reload();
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
    filter: ViewFilter,
    folded_dates: &HashSet<String>,
    search_query: &str,
) -> (Vec<Line<'static>>, Option<usize>) {
    let all_lines: Vec<&str> = content.lines().collect();
    let plan_idx = all_lines
        .iter()
        .position(|l| l.trim().eq_ignore_ascii_case("plan:"));
    let start_idx = plan_idx.map(|i| i + 1).unwrap_or(0);

    // Pre-count entries per date for folded block summaries.
    let mut counts_by_date: HashMap<String, usize> = HashMap::new();
    for entry in parse_indexed_entries(content) {
        if let Some(d) = entry.date {
            *counts_by_date.entry(d).or_insert(0) += 1;
        }
    }

    let query_lower = search_query.to_lowercase();
    let mut out = Vec::new();
    let mut selected_visual_row = None;
    let mut visual_row = 0usize;
    let width = (viewport_width as usize).max(20);
    let mut current_date: Option<String> = None;

    for (idx, raw) in all_lines.iter().enumerate().skip(start_idx) {
        let trimmed = raw.trim();

        // Date header
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() == 12 {
            let date_inner = &trimmed[1..11];
            current_date = Some(date_inner.to_string());

            if filter == ViewFilter::Today && date_inner != today {
                continue;
            }

            let is_folded = folded_dates.contains(date_inner);
            let arrow = if is_folded { "▸ " } else { "▾ " };
            let mut spans = vec![
                Span::styled(
                    format!(" {arrow}"),
                    Style::default().fg(if is_folded {
                        Color::Yellow
                    } else {
                        Color::DarkGray
                    }),
                ),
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
            if is_folded {
                let count = counts_by_date.get(date_inner).copied().unwrap_or(0);
                spans.push(Span::styled(
                    format!(
                        "  ({count} item{} folded — Shift+Tab / Z to expand)",
                        if count == 1 { "" } else { "s" }
                    ),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            out.push(Line::from(spans));
            visual_row += 1;
            continue;
        }

        // Skip body lines inside folded or filtered-out dates
        if let Some(d) = current_date.as_deref() {
            if folded_dates.contains(d) {
                continue;
            }
            if filter == ViewFilter::Today && d != today {
                continue;
            }
        }

        if trimmed.is_empty() {
            if filter == ViewFilter::Open {
                continue;
            }
            out.push(Line::raw(""));
            visual_row += 1;
            continue;
        }

        if let Some(proj) = parse_project_header(trimmed) {
            out.push(Line::from(vec![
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
            ]));
            visual_row += 1;
            continue;
        }

        // Open-only filter skips non-todo entries
        if filter == ViewFilter::Open && !trimmed.starts_with("- ") {
            continue;
        }

        let is_selected = selected_line == Some(idx);
        if is_selected {
            selected_visual_row = Some(visual_row);
        }
        let is_search_hit = !query_lower.is_empty() && raw.to_lowercase().contains(&query_lower);

        let gutter = if is_selected {
            Span::styled(
                " ▸ ",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else if is_search_hit {
            Span::styled(
                " / ",
                Style::default()
                    .fg(Color::Magenta)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw("   ")
        };

        let mut line = if let Some(rest) = trimmed.strip_prefix("* ") {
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
        } else if is_search_hit {
            line = line.patch_style(Style::default().fg(Color::Magenta));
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
        let msg = match filter {
            ViewFilter::Open => "   No open `- ` items. Press `1` or `o` to show all entries.",
            ViewFilter::Today => "   No entries for today yet. Press `d`/`t` to add, or `1`/`T` for all days.",
            ViewFilter::All => "   No entries yet. Press d (done), t (todo), or n (note) to begin.",
        };
        out.push(Line::from(Span::styled(
            msg,
            Style::default().fg(Color::DarkGray),
        )));
    }

    (out, selected_visual_row)
}

fn render_help_modal(frame: &mut ratatui::Frame<'_>, area: Rect) {
    let popup_w = area.width.saturating_sub(2).clamp(32, 66);
    let popup_h = area.height.saturating_sub(2).clamp(10, 22);
    let x = area.x + area.width.saturating_sub(popup_w) / 2;
    let y = area.y + area.height.saturating_sub(popup_h) / 2;
    let rect = Rect::new(x, y, popup_w, popup_h);

    let k = Style::default()
        .fg(Color::Green)
        .add_modifier(Modifier::BOLD);
    let lines = vec![
        Line::from(vec![Span::styled("  j / k, ↑ / ↓     ", k), Span::raw("Move cursor between entries")]),
        Line::from(vec![Span::styled("  J / K            ", k), Span::raw("Reorder entry within * / + / - group")]),
        Line::from(vec![Span::styled("  g / G            ", k), Span::raw("Jump to top / bottom")]),
        Line::from(vec![Span::styled("  d / t / f / n    ", k), Span::raw("Add * done / - todo / + fix / note")]),
        Line::from(vec![Span::styled("  Space            ", k), Span::raw("Resolve `- ` -> `+ ` (or reopen)")]),
        Line::from(vec![Span::styled("  * / + / -        ", k), Span::raw("Set selected entry symbol directly")]),
        Line::from(vec![Span::styled("  e / Enter        ", k), Span::raw("Edit selected entry in place")]),
        Line::from(vec![Span::styled("  x / Backspace    ", k), Span::raw("Drop / remove selected entry")]),
        Line::from(vec![Span::styled("  u / c            ", k), Span::raw("Undo / carry older open `- ` to today")]),
        Line::from(vec![Span::styled("  1 / o / T        ", k), Span::raw("Filter: [ALL] / [OPEN] / [TODAY]")]),
        Line::from(vec![Span::styled("  /  and  ] / [    ", k), Span::raw("Search entries & jump next/prev match")]),
        Line::from(vec![Span::styled("  F / Z / Shift+Tab", k), Span::raw("Fold current date / fold all older dates")]),
        Line::from(vec![Span::styled("  z                ", k), Span::raw("Toggle Zen / Stream mode (minimal UI)")]),
        Line::from(vec![Span::styled("  p / Tab          ", k), Span::raw("Switch/create or cycle # Project")]),
        Line::from(vec![Span::styled("  P / C            ", k), Span::raw("Git commit & push / export 16:9 PNG card")]),
        Line::from(vec![Span::styled("  r                ", k), Span::raw("Reload plan.txt (auto-reloads live)")]),
        Line::from(vec![Span::styled("  ? / q / Esc      ", k), Span::raw("Toggle help / quit / clear filter")]),
    ];

    let block = Block::default()
        .title(" >. dotplan interactive studio (? or Esc to close) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Green));

    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

fn render_project_picker_modal(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    projects: &[String],
    active: Option<&str>,
    selected: usize,
) {
    let total_rows = projects.len() + 1;
    let popup_w = area.width.saturating_sub(2).clamp(32, 54);
    let popup_h = area
        .height
        .saturating_sub(2)
        .clamp(6, (total_rows as u16 + 4).min(18));
    let x = area.x + area.width.saturating_sub(popup_w) / 2;
    let y = area.y + area.height.saturating_sub(popup_h) / 2;
    let rect = Rect::new(x, y, popup_w, popup_h);

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(total_rows + 2);
    for (idx, proj) in projects.iter().enumerate() {
        let is_sel = idx == selected;
        let is_active = active.is_some_and(|a| a.eq_ignore_ascii_case(proj));
        let mut line = Line::from(vec![
            Span::styled(
                if is_sel { " ▸ " } else { "   " },
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if is_active { "* " } else { "  " },
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(proj.clone()),
        ]);
        if is_sel {
            line = line.patch_style(
                Style::default()
                    .bg(Color::DarkGray)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            );
        }
        lines.push(line);
    }

    let is_new_sel = selected == projects.len();
    let mut new_line = Line::from(vec![
        Span::styled(
            if is_new_sel { " ▸ " } else { "   " },
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "+ New project...",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    if is_new_sel {
        new_line = new_line.patch_style(
            Style::default()
                .bg(Color::DarkGray)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );
    }
    lines.push(new_line);
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "  j/k select · Enter switch · n new · Esc cancel",
        Style::default().fg(Color::DarkGray),
    )));

    let block = Block::default()
        .title(" Switch Project (p) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));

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
            card_handle: None,
            card_theme: None,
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

    #[test]
    fn daily_tui_live_reload_fold_filter_search_reorder_and_zen() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let plan_path = dir.path().join("plan.txt");
        let today = Local::now().format("%Y-%m-%d").to_string();
        fs::write(
            &plan_path,
            format!(
                "Login: alice\nProject: Stream\nUpdated: {today}\n\nPlan:\n[{today}]\n* Shipped live stream\n- Task Alpha\n- Task Beta\n\n[2026-12-01]\n* Ancient archive item\n"
            ),
        )
        .unwrap();

        let cfg = Config {
            plan_path: plan_path.clone(),
            status_file: None,
            commit_prefix: DEFAULT_COMMIT_PREFIX.to_string(),
            card_handle: None,
            card_theme: None,
        };
        let mut app = DailyTuiApp::load(&cfg_path, cfg).unwrap();

        // Starts on `- Task Alpha`; move down to `- Task Beta` and reorder up (`K`)
        assert_eq!(app.selected_entry().unwrap().text, "Task Alpha");
        app.handle_key(press(KeyCode::Char('j')));
        assert_eq!(app.selected_entry().unwrap().text, "Task Beta");
        app.handle_key(press(KeyCode::Char('K')));
        assert!(app.content.contains("- Task Beta\n- Task Alpha\n"));
        assert_eq!(app.selected_entry().unwrap().text, "Task Beta");

        // Org-mode fold older dates (`Z`)
        app.handle_key(press(KeyCode::Char('Z')));
        assert!(app.folded_dates.contains("2026-12-01"));
        assert_eq!(app.visible_entry_indices().len(), 3);

        // Search (`/`) auto-unfolds folded date containing match!
        app.handle_key(press(KeyCode::Char('/')));
        type_text(&mut app, "Ancient");
        assert!(!app.folded_dates.contains("2026-12-01"));
        assert_eq!(app.selected_entry().unwrap().text, "Ancient archive item");

        // Esc clears search without quitting
        app.handle_key(press(KeyCode::Esc));
        assert!(app.search_query.is_empty());
        assert!(!app.should_quit);

        // Open filter (`o`) shows only the 2 open todos
        app.handle_key(press(KeyCode::Char('o')));
        assert_eq!(app.filter, ViewFilter::Open);
        assert_eq!(app.visible_entry_indices().len(), 2);

        // Zen / Stream mode (`z`)
        app.handle_key(press(KeyCode::Char('z')));
        assert!(app.zen_mode);
        app.handle_key(press(KeyCode::Char('z')));
        assert!(!app.zen_mode);

        // Live auto-reload when external process (e.g. MCP agent) modifies plan.txt
        let external = format!("{}* Logged by MCP agent\n", app.content);
        fs::write(&plan_path, external).unwrap();
        assert!(app.check_disk_reload_now());
        assert!(app.content.contains("* Logged by MCP agent"));
    }

    #[test]
    fn daily_tui_interactive_project_picker_switches_and_creates_without_typos() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let plan_path = dir.path().join("plan.txt");
        let today = Local::now().format("%Y-%m-%d").to_string();
        fs::write(
            &plan_path,
            format!(
                "Login: alice\nProject: oss\nUpdated: {today}\n\nPlan:\n[{today}]\n# oss\n* Benchmark run\n\n# Just Vibes\n* Shipped dotplan\n"
            ),
        )
        .unwrap();

        let cfg = Config {
            plan_path: plan_path.clone(),
            status_file: None,
            commit_prefix: DEFAULT_COMMIT_PREFIX.to_string(),
            card_handle: None,
            card_theme: None,
        };
        let mut app = DailyTuiApp::load(&cfg_path, cfg).unwrap();

        // Press `p` -> opens ProjectPicker modal pre-selected on `oss`
        app.handle_key(press(KeyCode::Char('p')));
        assert!(matches!(app.mode, EditorMode::ProjectPicker { selected: 0, .. }));

        // Move down (`j`) to `Just Vibes` and press Enter -> switches cleanly!
        app.handle_key(press(KeyCode::Char('j')));
        app.handle_key(press(KeyCode::Enter));
        assert_eq!(app.mode, EditorMode::Normal);
        assert_eq!(active_project(&app.content).as_deref(), Some("Just Vibes"));

        // Press `p` then `n` -> jumps straight into new project input prompt
        app.handle_key(press(KeyCode::Char('p')));
        app.handle_key(press(KeyCode::Char('n')));
        type_text(&mut app, "AI Workbench");
        assert_eq!(active_project(&app.content).as_deref(), Some("AI Workbench"));
    }
}
