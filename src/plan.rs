use chrono::{NaiveDate, TimeZone, Utc};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Done,
    Todo,
    Fix,
    Note,
}

impl EntryKind {
    pub fn prefix(self) -> &'static str {
        match self {
            EntryKind::Done => "* ",
            EntryKind::Todo => "- ",
            EntryKind::Fix => "+ ",
            EntryKind::Note => "",
        }
    }

    /// Sort priority within a date or project block:
    /// `* ` (done) first, `+ ` (fix) next, `- ` (todo) last, freeform notes after.
    fn sort_rank(self) -> u8 {
        match self {
            EntryKind::Done => 0,
            EntryKind::Fix => 1,
            EntryKind::Todo => 2,
            EntryKind::Note => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanEntry {
    pub kind: EntryKind,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanSection {
    pub date: String,
    pub entries: Vec<PlanEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanDocument {
    pub login: Option<String>,
    pub name: Option<String>,
    pub project: Option<String>,
    pub projects: Vec<String>,
    pub updated: Option<String>,
    pub sections: Vec<PlanSection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenTodoSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecentNote {
    pub date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_project: Option<String>,
    pub projects: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    pub days: u32,
    pub since_date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_filter: Option<String>,
    pub open_count: usize,
    pub open_todos: Vec<OpenTodoSummary>,
    pub recent_notes: Vec<RecentNote>,
    pub recent_sections: Vec<PlanSection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTodo {
    pub line_index: usize,
    pub date: Option<String>,
    pub project: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedEntry {
    pub line_index: usize,
    pub date: Option<String>,
    pub project: Option<String>,
    pub kind: EntryKind,
    pub text: String,
}

/// Generate a fresh Carmack-style `plan.txt` header and empty `Plan:` section.
pub fn scaffold_plan(login: &str, name: &str, project: Option<&str>, date: &str) -> String {
    let mut lines = Vec::new();
    let login_col = format!("Login: {}", login.trim());
    if !name.trim().is_empty() {
        let pad = 39usize.saturating_sub(login_col.len()).max(2);
        lines.push(format!("{}{}Name: {}", login_col, " ".repeat(pad), name.trim()));
    } else {
        lines.push(login_col);
    }

    if let Some(proj) = project {
        let proj = proj.trim();
        if !proj.is_empty() {
            lines.push(format!("Project: {}", proj));
        }
    }

    lines.push(format!("Updated: {}", date));
    lines.push(String::new());
    lines.push("Plan:".to_string());

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Return all unique project names referenced in `plan.txt` (active `Project:` header first,
/// followed by any `# <Project>` subsection headings in order of appearance).
pub fn list_projects(content: &str) -> Vec<String> {
    let lines = split_lines_lossless(content);
    list_projects_from_lines(&lines)
}

/// Return the active `Project:` header value, if present.
pub fn active_project(content: &str) -> Option<String> {
    let lines = split_lines_lossless(content);
    active_project_from_lines(&lines)
}

/// Append a `* `, `- `, or `+ ` entry under `[date]` (and under `# <project>` when multiple
/// projects are in use or `target_project` is explicitly different), stably sorting the modified
/// block (`* ` -> `+ ` -> `- `) and bumping `Updated:` to `date`.
#[cfg(test)]
pub fn add_entry(content: &str, kind: EntryKind, message: &str, date: &str) -> String {
    add_entry_for_project(content, kind, message, date, None)
}

/// Same as `add_entry`, with an optional explicit `target_project` override.
pub fn add_entry_for_project(
    content: &str,
    kind: EntryKind,
    message: &str,
    date: &str,
    target_project: Option<&str>,
) -> String {
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    let header_project = active_project_from_lines(&lines);
    let effective_project = target_project
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| header_project.clone());

    let known_projects = list_projects_from_lines(&lines);

    update_updated_header(&mut lines, date);

    let entry_line = format!("{}{}", kind.prefix(), message.trim());
    let plan_idx = ensure_plan_header(&mut lines);
    let target_header = format!("[{}]", date);

    // Find the first non-blank line after `Plan:`
    let mut first_body = plan_idx + 1;
    while first_body < lines.len() && lines[first_body].trim().is_empty() {
        first_body += 1;
    }

    let date_header_idx = if first_body < lines.len() && lines[first_body].trim() == target_header {
        first_body
    } else {
        // Insert a new [YYYY-MM-DD] header directly below `Plan:`.
        let has_existing_body = first_body < lines.len();
        let insert_at = plan_idx + 1;

        if first_body > insert_at && has_existing_body {
            lines.drain(insert_at..first_body);
        } else if !has_existing_body {
            lines.truncate(insert_at);
        }

        if has_existing_body {
            lines.splice(insert_at..insert_at, [target_header, String::new()]);
        } else {
            lines.insert(insert_at, target_header);
        }
        insert_at
    };

    let date_end = find_date_section_end(&lines, date_header_idx);
    let date_has_project_headers = lines[date_header_idx + 1..date_end]
        .iter()
        .any(|l| parse_project_header(l).is_some());

    let target_differs_from_header = match (&effective_project, &header_project) {
        (Some(eff), Some(hdr)) => !eff.eq_ignore_ascii_case(hdr),
        (Some(_), None) => true,
        _ => false,
    };

    let use_project_heading = effective_project.is_some()
        && (date_has_project_headers || known_projects.len() > 1 || target_differs_from_header);

    if use_project_heading {
        let project_name = effective_project.unwrap_or_default();
        insert_entry_into_project_subsection(
            &mut lines,
            date_header_idx,
            &project_name,
            header_project.as_deref(),
            entry_line,
        );
    } else {
        // Single-project flat block directly under [YYYY-MM-DD].
        let mut insert_at = date_end;
        while insert_at > date_header_idx + 1 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        lines.insert(insert_at, entry_line);
        let block_end = insert_at + 1;
        sort_entry_range(&mut lines, date_header_idx + 1, block_end);
    }

    join_lines_lossless(&lines, eol, had_trailing_newline)
}

/// Replace an existing `- ` todo at `line_index` in place with `+ <final_message>`,
/// stably sort its surrounding entry block (`* ` -> `+ ` -> `- `), and bump `Updated:` to `date`.
pub fn resolve_todo_at_line(
    content: &str,
    line_index: usize,
    final_message: &str,
    date: &str,
) -> String {
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    if line_index < lines.len() {
        lines[line_index] = format!("+ {}", final_message.trim());
        let (start, end) = enclosing_entry_block(&lines, line_index);
        sort_entry_range(&mut lines, start, end);
    }
    update_updated_header(&mut lines, date);

    join_lines_lossless(&lines, eol, had_trailing_newline)
}

/// Resolve a matching open `- ` entry in place with `+ <message>` (and sort its block + bump `Updated:`),
/// or append `+ <message>` under today's `[date]` section if no matching `- ` entry exists.
pub fn resolve_or_add_fix(
    content: &str,
    message: &str,
    date: &str,
    target_project: Option<&str>,
) -> String {
    let trimmed = message.trim();
    let open = parse_open_todos(content);

    let matched = open.iter().find(|todo| {
        let project_ok = match target_project {
            Some(proj) => todo
                .project
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(proj.trim())),
            None => true,
        };
        project_ok && fix_matches_todo(trimmed, &todo.text)
    });

    if let Some(todo) = matched {
        return resolve_todo_at_line(content, todo.line_index, trimmed, date);
    }

    add_entry_for_project(content, EntryKind::Fix, trimmed, date, target_project)
}

/// Remove the entry at `line_index` (along with any indented continuation lines) and clean up
/// any now-empty `# <Project>` or `[YYYY-MM-DD]` headers, bumping `Updated:` to `date`.
pub fn remove_entry_at_line(content: &str, line_index: usize, date: &str) -> String {
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    if line_index < lines.len() {
        let mut end = line_index + 1;
        while end < lines.len()
            && !lines[end].is_empty()
            && (lines[end].starts_with(' ') || lines[end].starts_with('\t'))
        {
            end += 1;
        }
        lines.drain(line_index..end);
        prune_empty_headers(&mut lines);
    }

    update_updated_header(&mut lines, date);
    join_lines_lossless(&lines, eol, had_trailing_newline)
}

/// Move one or more open `- ` items (identified by their line indices in `content`) into `today`'s
/// date block, preserving each item's `# <Project>` subsection and removing the older copies.
pub fn carry_todos_to_today(content: &str, line_indices: &[usize], today: &str) -> String {
    let open = parse_open_todos(content);
    let mut selected: Vec<OpenTodo> = open
        .into_iter()
        .filter(|todo| line_indices.contains(&todo.line_index))
        .collect();
    if selected.is_empty() {
        return content.to_string();
    }

    // Remove in descending line-index order so earlier indices stay valid.
    let mut desc_indices: Vec<usize> = selected.iter().map(|t| t.line_index).collect();
    desc_indices.sort_unstable_by(|a, b| b.cmp(a));
    desc_indices.dedup();

    let mut updated = content.to_string();
    for idx in desc_indices {
        updated = remove_entry_at_line(&updated, idx, today);
    }

    // Re-insert into today's block in original appearance order.
    selected.sort_by_key(|t| t.line_index);
    for todo in selected {
        updated = add_entry_for_project(
            &updated,
            EntryKind::Todo,
            &todo.text,
            today,
            todo.project.as_deref(),
        );
    }

    updated
}

/// Replace the text of an entry in place while preserving its `* ` / `+ ` / `- ` / note prefix,
/// bumping `Updated:` to `date`. If `target_exact_line` is `Some(line)` and found under `Plan:`,
/// that exact entry is amended; otherwise the first entry in the newest date block is amended.
/// Returns `(updated_content, new_exact_line)`.
pub fn amend_entry(
    content: &str,
    target_exact_line: Option<&str>,
    new_text: &str,
    date: &str,
) -> Result<(String, String), String> {
    let trimmed_new = new_text.trim();
    if trimmed_new.is_empty() {
        return Err("replacement entry text cannot be empty".to_string());
    }

    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    let plan_idx = find_plan_header(&lines)
        .ok_or_else(|| "no `Plan:` section found in plan.txt".to_string())?;

    let matched_idx = target_exact_line
        .and_then(|needle| {
            let trimmed_needle = needle.trim();
            (plan_idx + 1..lines.len()).find(|&i| lines[i].trim() == trimmed_needle)
        })
        .or_else(|| {
            (plan_idx + 1..lines.len()).find(|&i| {
                let t = lines[i].trim();
                !t.is_empty()
                    && parse_date_header(t).is_none()
                    && parse_project_header(t).is_none()
            })
        })
        .ok_or_else(|| "no entries found under `Plan:` to amend".to_string())?;

    let kind = line_entry_kind(&lines[matched_idx]);
    let replacement = format!("{}{}", kind.prefix(), trimmed_new);
    lines[matched_idx] = replacement.clone();
    update_updated_header(&mut lines, date);

    Ok((
        join_lines_lossless(&lines, eol, had_trailing_newline),
        replacement,
    ))
}

/// Replace the text of the entry at `line_index` in place while preserving its prefix (`* `, `+ `,
/// `- `, or note), bumping `Updated:` to `date`. Returns `(updated_content, new_exact_line)`.
pub fn edit_entry_at_line(
    content: &str,
    line_index: usize,
    new_text: &str,
    date: &str,
) -> Result<(String, String), String> {
    let trimmed_new = new_text.trim();
    if trimmed_new.is_empty() {
        return Err("replacement entry text cannot be empty".to_string());
    }

    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    if line_index >= lines.len() {
        return Err("selected line is out of bounds".to_string());
    }

    let kind = line_entry_kind(&lines[line_index]);
    let replacement = format!("{}{}", kind.prefix(), trimmed_new);
    lines[line_index] = replacement.clone();
    update_updated_header(&mut lines, date);

    Ok((
        join_lines_lossless(&lines, eol, had_trailing_newline),
        replacement,
    ))
}

/// Change an entry's kind (`* `, `+ `, `- `, or note) at `line_index`, stably re-sort its
/// surrounding block (`* ` -> `+ ` -> `- `), and bump `Updated:` to `date`.
pub fn set_entry_kind_at_line(
    content: &str,
    line_index: usize,
    next_kind: EntryKind,
    date: &str,
) -> String {
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    if line_index < lines.len() {
        let parsed = parse_entry_line(lines[line_index].trim(), None);
        lines[line_index] = format!("{}{}", next_kind.prefix(), parsed.text);
        let (start, end) = enclosing_entry_block(&lines, line_index);
        sort_entry_range(&mut lines, start, end);
    }

    update_updated_header(&mut lines, date);
    join_lines_lossless(&lines, eol, had_trailing_newline)
}

/// Move an entry up (`delta < 0`) or down (`delta > 0`) by one position within the same
/// `EntryKind` group (`*`, `+`, `-`, or note) inside its enclosing date/project block.
///
/// Returns `Some((updated_content, new_line_index))` if moved, or `None` if already at the
/// boundary of its priority group or block.
pub fn move_entry_at_line(
    content: &str,
    line_index: usize,
    delta: isize,
    date: &str,
) -> Option<(String, usize)> {
    if delta == 0 {
        return None;
    }
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);
    if line_index >= lines.len() {
        return None;
    }

    let (block_start, block_end) = enclosing_entry_block(&lines, line_index);
    let cur_trimmed = lines[line_index].trim();
    if cur_trimmed.is_empty()
        || parse_date_header(cur_trimmed).is_some()
        || parse_project_header(cur_trimmed).is_some()
    {
        return None;
    }
    let cur_kind = parse_entry_line(cur_trimmed, None).kind;

    let target_index = if delta < 0 {
        let mut scan = line_index;
        let mut found = None;
        while scan > block_start {
            scan -= 1;
            let t = lines[scan].trim();
            if t.is_empty() {
                continue;
            }
            if lines[scan].starts_with(' ') || lines[scan].starts_with('\t') {
                continue;
            }
            if parse_entry_line(t, None).kind == cur_kind {
                found = Some(scan);
            }
            break;
        }
        found?
    } else {
        let mut scan = line_index + 1;
        let mut found = None;
        while scan < block_end {
            let t = lines[scan].trim();
            if t.is_empty() {
                scan += 1;
                continue;
            }
            if lines[scan].starts_with(' ') || lines[scan].starts_with('\t') {
                scan += 1;
                continue;
            }
            if parse_entry_line(t, None).kind == cur_kind {
                found = Some(scan);
            }
            break;
        }
        found?
    };

    lines.swap(line_index, target_index);
    update_updated_header(&mut lines, date);
    Some((
        join_lines_lossless(&lines, eol, had_trailing_newline),
        target_index,
    ))
}

/// Scan `plan.txt` under `Plan:` and return every entry line with its exact 0-based `line_index`.
pub fn parse_indexed_entries(content: &str) -> Vec<IndexedEntry> {
    let lines = split_lines_lossless(content);
    let Some(plan_idx) = find_plan_header(&lines) else {
        return Vec::new();
    };

    let mut current_date: Option<String> = None;
    let mut current_project: Option<String> = None;
    let mut out = Vec::new();

    for (idx, line) in lines.iter().enumerate().skip(plan_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Skip indented continuation lines so each logical entry is selectable once.
        if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            continue;
        }
        if let Some(date) = parse_date_header(trimmed) {
            current_date = Some(date.to_string());
            current_project = None;
            continue;
        }
        if let Some(proj) = parse_project_header(trimmed) {
            current_project = Some(proj.to_string());
            continue;
        }
        let parsed = parse_entry_line(trimmed, current_project.clone());
        out.push(IndexedEntry {
            line_index: idx,
            date: current_date.clone(),
            project: current_project.clone(),
            kind: parsed.kind,
            text: parsed.text,
        });
    }

    out
}

/// Render a filtered plain-text view of `plan.txt` for interactive TUI filter modes
/// (`open_only` keeps only `- ` entries; `project_filter` keeps only entries matching a project).
/// Preserves the header block (`Login:`, `Project:`, `Team:`, `Members:`, etc.) intact.
pub fn filter_plan_for_view(
    content: &str,
    open_only: bool,
    project_filter: Option<&str>,
) -> String {
    let proj_filter = project_filter.map(str::trim).filter(|s| !s.is_empty());
    if !open_only && proj_filter.is_none() {
        return content.to_string();
    }

    let lines = split_lines_lossless(content);
    let Some(plan_idx) = find_plan_header(&lines) else {
        return content.to_string();
    };

    let doc = parse_document(content);
    let mut out = String::new();
    for line in &lines[..=plan_idx] {
        out.push_str(line);
        out.push('\n');
    }

    let mut filtered_sections = Vec::new();
    for section in doc.sections {
        let entries: Vec<PlanEntry> = section
            .entries
            .into_iter()
            .filter(|e| {
                if open_only && e.kind != EntryKind::Todo {
                    return false;
                }
                if let Some(proj) = proj_filter {
                    let effective = e.project.as_deref().or(doc.project.as_deref());
                    return effective.is_some_and(|p| p.eq_ignore_ascii_case(proj));
                }
                true
            })
            .collect();
        if !entries.is_empty() {
            filtered_sections.push(PlanSection {
                date: section.date,
                entries,
            });
        }
    }

    if filtered_sections.is_empty() {
        let label = match (open_only, proj_filter) {
            (true, Some(p)) => format!("(no open `- ` items for project `{}`)\n", p),
            (true, None) => "(no open `- ` items)\n".to_string(),
            (false, Some(p)) => format!("(no entries for project `{}`)\n", p),
            (false, None) => "(plan is empty)\n".to_string(),
        };
        out.push_str(&label);
    } else {
        out.push_str(&render_log_text(&filtered_sections));
    }

    out
}

fn prune_empty_headers(lines: &mut Vec<String>) {
    let Some(plan_idx) = find_plan_header(lines) else {
        return;
    };

    // Pass 1: remove empty `# <Project>` headers.
    let mut i = plan_idx + 1;
    while i < lines.len() {
        if parse_project_header(&lines[i]).is_some() {
            let mut scan = i + 1;
            while scan < lines.len() && lines[scan].trim().is_empty() {
                scan += 1;
            }
            let is_empty = scan >= lines.len()
                || parse_project_header(&lines[scan]).is_some()
                || parse_date_header(&lines[scan]).is_some();
            if is_empty {
                lines.drain(i..scan);
                continue;
            }
        }
        i += 1;
    }

    // Pass 2: remove empty `[YYYY-MM-DD]` date headers.
    let mut j = plan_idx + 1;
    while j < lines.len() {
        if parse_date_header(&lines[j]).is_some() {
            let mut scan = j + 1;
            while scan < lines.len() && lines[scan].trim().is_empty() {
                scan += 1;
            }
            let is_empty = scan >= lines.len() || parse_date_header(&lines[scan]).is_some();
            if is_empty {
                lines.drain(j..scan);
                continue;
            }
        }
        j += 1;
    }

    // Pass 3: remove leading blank lines directly below `Plan:` and collapse double blanks.
    while plan_idx + 1 < lines.len() && lines[plan_idx + 1].trim().is_empty() {
        lines.remove(plan_idx + 1);
    }
    let mut k = plan_idx + 1;
    while k + 1 < lines.len() {
        if lines[k].trim().is_empty() && lines[k + 1].trim().is_empty() {
            lines.remove(k + 1);
        } else {
            k += 1;
        }
    }
    while lines.len() > plan_idx + 1 && lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
}

/// Switch (or set) the active `Project:` header line and bump `Updated:` to `date`.
///
/// If switching to a different project while today's `[date]` block already has ungrouped
/// entries without a `# ` project heading, those entries are preserved under `# <previous_project>`
/// so entries from the previous project stay cleanly separated.
pub fn update_project(content: &str, project: &str, date: &str) -> String {
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    let new_project = project.trim();
    let prev_project = active_project_from_lines(&lines);

    // If switching to a different project and today's block already has bare entries,
    // label them with `# <prev_project>` before switching the active header.
    if let Some(prev) = &prev_project {
        if !prev.eq_ignore_ascii_case(new_project) {
            if let Some(plan_idx) = find_plan_header(&lines) {
                let mut first_body = plan_idx + 1;
                while first_body < lines.len() && lines[first_body].trim().is_empty() {
                    first_body += 1;
                }
                let target_header = format!("[{}]", date);
                if first_body < lines.len() && lines[first_body].trim() == target_header {
                    let date_end = find_date_section_end(&lines, first_body);
                    let has_bare_entries = lines[first_body + 1..date_end]
                        .iter()
                        .any(|l| !l.trim().is_empty() && parse_project_header(l).is_none());
                    let has_project_headers = lines[first_body + 1..date_end]
                        .iter()
                        .any(|l| parse_project_header(l).is_some());
                    if has_bare_entries && !has_project_headers {
                        lines.insert(first_body + 1, format!("# {}", prev));
                    }
                }
            }
        }
    }

    set_project_header(&mut lines, new_project);
    update_updated_header(&mut lines, date);

    join_lines_lossless(&lines, eol, had_trailing_newline)
}

/// Rename an existing project title across `plan.txt` (both the `Project:` header if it matches
/// `old_name` and all `# <old_name>` subsection headers under `Plan:`), bumping `Updated:` to `date`.
/// Returns `(updated_content, active_header_changed)`.
pub fn rename_project(
    content: &str,
    old_name: &str,
    new_name: &str,
    date: &str,
) -> (String, bool) {
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    let old_trimmed = old_name.trim();
    let new_trimmed = new_name.trim();
    let mut active_changed = false;

    let header_end = find_plan_header(&lines).unwrap_or(lines.len());
    if let Some(idx) = find_header_field(&lines[..header_end], "project:") {
        if let Some(rest) = strip_prefix_ci(lines[idx].trim_start(), "project:") {
            if rest.trim().eq_ignore_ascii_case(old_trimmed) {
                lines[idx] = format!("Project: {}", new_trimmed);
                active_changed = true;
            }
        }
    }

    if let Some(plan_idx) = find_plan_header(&lines) {
        for line in &mut lines[plan_idx + 1..] {
            if let Some(proj) = parse_project_header(line) {
                if proj.eq_ignore_ascii_case(old_trimmed) {
                    *line = format!("# {}", new_trimmed);
                }
            }
        }
    }

    update_updated_header(&mut lines, date);

    (
        join_lines_lossless(&lines, eol, had_trailing_newline),
        active_changed,
    )
}

/// Parse `plan.txt` into a structured representation for `--json` output and tooling.
pub fn parse_document(content: &str) -> PlanDocument {
    let lines = split_lines_lossless(content);
    let plan_idx = find_plan_header(&lines);
    let header_end = plan_idx.unwrap_or(lines.len());

    let mut login = None;
    let mut name = None;
    let mut project = None;
    let mut updated = None;

    for line in &lines[..header_end] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(rest) = strip_prefix_ci(trimmed, "login:") {
            if let Some(name_pos) = find_ci(rest, "name:") {
                let user_part = rest[..name_pos].trim();
                let name_part = rest[name_pos + "name:".len()..].trim();
                if !user_part.is_empty() {
                    login = Some(user_part.to_string());
                }
                if !name_part.is_empty() {
                    name = Some(name_part.to_string());
                }
            } else {
                let user_part = rest.trim();
                if !user_part.is_empty() {
                    login = Some(user_part.to_string());
                }
            }
        } else if let Some(rest) = strip_prefix_ci(trimmed, "name:") {
            let val = rest.trim();
            if !val.is_empty() {
                name = Some(val.to_string());
            }
        } else if let Some(rest) = strip_prefix_ci(trimmed, "project:") {
            let val = rest.trim();
            if !val.is_empty() {
                project = Some(val.to_string());
            }
        } else if let Some(rest) = strip_prefix_ci(trimmed, "updated:") {
            let val = rest.trim();
            if !val.is_empty() {
                updated = Some(val.to_string());
            }
        }
    }

    let projects = list_projects_from_lines(&lines);
    let mut sections: Vec<PlanSection> = Vec::new();
    let mut current_project: Option<String> = None;

    if let Some(start) = plan_idx {
        for line in &lines[start + 1..] {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(date) = parse_date_header(trimmed) {
                current_project = None;
                sections.push(PlanSection {
                    date: date.to_string(),
                    entries: Vec::new(),
                });
                continue;
            }
            if let Some(proj) = parse_project_header(trimmed) {
                current_project = Some(proj.to_string());
                continue;
            }

            let entry = parse_entry_line(trimmed, current_project.clone());
            if let Some(current) = sections.last_mut() {
                current.entries.push(entry);
            } else {
                sections.push(PlanSection {
                    date: String::new(),
                    entries: vec![entry],
                });
            }
        }
    }

    PlanDocument {
        login,
        name,
        project,
        projects,
        updated,
        sections,
    }
}

/// Filter date sections on or after `since_date` (`YYYY-MM-DD`), optionally matching a project.
pub fn filter_log_sections(
    content: &str,
    since_date: &str,
    project_filter: Option<&str>,
) -> Vec<PlanSection> {
    let doc = parse_document(content);
    let filter_trimmed = project_filter.map(str::trim).filter(|s| !s.is_empty());

    let mut out = Vec::new();
    for section in doc.sections {
        if !section.date.is_empty() && section.date.as_str() < since_date {
            continue;
        }
        let entries: Vec<PlanEntry> = match filter_trimmed {
            Some(proj) => section
                .entries
                .into_iter()
                .filter(|e| {
                    e.project
                        .as_deref()
                        .or(doc.project.as_deref())
                        .is_some_and(|p| p.eq_ignore_ascii_case(proj))
                })
                .collect(),
            None => section.entries,
        };
        if !entries.is_empty() {
            out.push(PlanSection {
                date: section.date,
                entries,
            });
        }
    }
    out
}

/// Format filtered `PlanSection`s back into clean plain text (preserving `# <Project>` headings).
pub fn render_log_text(sections: &[PlanSection]) -> String {
    let mut out = String::new();
    for (idx, section) in sections.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if !section.date.is_empty() {
            out.push_str(&format!("[{}]\n", section.date));
        }
        let mut last_proj: Option<&str> = None;
        for entry in &section.entries {
            if let Some(proj) = entry.project.as_deref() {
                if last_proj != Some(proj) {
                    if last_proj.is_some() {
                        out.push('\n');
                    }
                    out.push_str(&format!("# {}\n", proj));
                    last_proj = Some(proj);
                }
            }
            out.push_str(&format!("{}{}\n", entry.kind.prefix(), entry.text));
        }
    }
    out
}

/// Build a structured, token-efficient session handoff brief from `plan.txt` for AI agents
/// and human catch-up (`dotplan context` / MCP `plan_context`).
pub fn build_context_brief(
    content: &str,
    days: u32,
    since_date: &str,
    project_filter: Option<&str>,
) -> PlanContext {
    let doc = parse_document(content);
    let proj_filter = project_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let open_todos: Vec<OpenTodoSummary> = parse_open_todos(content)
        .into_iter()
        .filter(|t| {
            if let Some(ref pf) = proj_filter {
                let eff = t.project.as_deref().or(doc.project.as_deref());
                eff.is_some_and(|p| p.eq_ignore_ascii_case(pf))
            } else {
                true
            }
        })
        .map(|t| OpenTodoSummary {
            date: t.date,
            project: t.project,
            text: t.text,
        })
        .collect();

    let recent_sections = filter_log_sections(content, since_date, proj_filter.as_deref());

    let mut recent_notes = Vec::new();
    for sec in &recent_sections {
        for entry in &sec.entries {
            if entry.kind == EntryKind::Note {
                recent_notes.push(RecentNote {
                    date: sec.date.clone(),
                    project: entry.project.clone(),
                    text: entry.text.clone(),
                });
            }
        }
    }

    let open_count = open_todos.len();
    PlanContext {
        login: doc.login,
        name: doc.name,
        active_project: doc.project,
        projects: doc.projects,
        updated: doc.updated,
        days,
        since_date: since_date.to_string(),
        project_filter: proj_filter,
        open_count,
        open_todos,
        recent_notes,
        recent_sections,
    }
}

/// Render a `PlanContext` into a crisp plain-text/Markdown session briefing for agents & humans.
pub fn render_context_brief(ctx: &PlanContext) -> String {
    let mut out = String::new();
    out.push_str("# .plan Session Handoff\n");
    if let Some(ref proj) = ctx.active_project {
        out.push_str(&format!("Active Project: {proj}\n"));
    }
    if !ctx.projects.is_empty() {
        out.push_str(&format!("Known Projects: {}\n", ctx.projects.join(", ")));
    }
    if let Some(ref upd) = ctx.updated {
        out.push_str(&format!("Last Updated: {upd}\n"));
    }
    if let Some(ref pf) = ctx.project_filter {
        out.push_str(&format!("Filter: project={pf}, "));
    }
    out.push_str(&format!(
        "Window: last {} day{} (since {})\n",
        ctx.days,
        if ctx.days == 1 { "" } else { "s" },
        ctx.since_date
    ));

    out.push_str(&format!("\n## Open Items (- ) [{}]\n", ctx.open_count));
    if ctx.open_todos.is_empty() {
        out.push_str("(none)\n");
    } else {
        for todo in &ctx.open_todos {
            let mut meta = Vec::new();
            if let Some(ref d) = todo.date {
                meta.push(format!("[{d}]"));
            }
            if let Some(ref p) = todo.project {
                meta.push(format!("(# {p})"));
            }
            if meta.is_empty() {
                out.push_str(&format!("- {}\n", todo.text));
            } else {
                out.push_str(&format!("- {} {}\n", meta.join(" "), todo.text));
            }
        }
    }

    if !ctx.recent_notes.is_empty() {
        out.push_str("\n## Recent Notes & Decisions\n");
        for note in &ctx.recent_notes {
            if let Some(ref p) = note.project {
                out.push_str(&format!("- [{}] (# {}) {}\n", note.date, p, note.text));
            } else {
                out.push_str(&format!("- [{}] {}\n", note.date, note.text));
            }
        }
    }

    out.push_str(&format!("\n## Recent Log (since {})\n", ctx.since_date));
    if ctx.recent_sections.is_empty() {
        out.push_str("(no entries in this window)\n");
    } else {
        out.push_str(&render_log_text(&ctx.recent_sections));
    }

    out
}

/// Generate a valid RSS 2.0 XML feed from `plan.txt` date sections (newest-first).
pub fn render_rss_feed(
    content: &str,
    link: &str,
    title_override: Option<&str>,
    limit: usize,
) -> String {
    let doc = parse_document(content);
    let default_title = match (&doc.name, &doc.login) {
        (Some(name), _) => format!("{} — .plan", name),
        (None, Some(login)) => format!("{} — .plan", login),
        (None, None) => "dotplan".to_string(),
    };
    let title = title_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_title);

    let description = match &doc.project {
        Some(proj) => format!("Active project: {}", proj),
        None => "Plain-text engineering .plan log".to_string(),
    };
    let guid_prefix = doc.login.as_deref().unwrap_or("plan");
    let clean_link = link.trim().trim_end_matches('#');

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<rss version=\"2.0\">\n");
    xml.push_str("  <channel>\n");
    xml.push_str(&format!("    <title>{}</title>\n", escape_xml(title)));
    xml.push_str(&format!("    <link>{}</link>\n", escape_xml(clean_link)));
    xml.push_str(&format!(
        "    <description>{}</description>\n",
        escape_xml(&description)
    ));
    xml.push_str(&format!(
        "    <generator>dotplan {}</generator>\n",
        env!("CARGO_PKG_VERSION")
    ));

    if let Some(updated) = doc.updated.as_deref().and_then(iso_to_rfc2822) {
        xml.push_str(&format!(
            "    <lastBuildDate>{}</lastBuildDate>\n",
            escape_xml(&updated)
        ));
    }

    for section in doc.sections.into_iter().take(limit.max(1)) {
        if section.entries.is_empty() {
            continue;
        }
        let date_label = if section.date.is_empty() {
            "undated"
        } else {
            &section.date
        };
        let item_title = format!("[{}]", date_label);
        let item_link = format!("{}#{}", clean_link, date_label);
        let guid = format!("dotplan-{}-{}", guid_prefix, date_label);

        let mut body = String::new();
        let mut last_proj: Option<&str> = None;
        for entry in &section.entries {
            if let Some(proj) = entry.project.as_deref() {
                if last_proj != Some(proj) {
                    if last_proj.is_some() {
                        body.push('\n');
                    }
                    body.push_str(&format!("# {}\n", proj));
                    last_proj = Some(proj);
                }
            }
            body.push_str(&format!("{}{}\n", entry.kind.prefix(), entry.text));
        }

        xml.push_str("    <item>\n");
        xml.push_str(&format!("      <title>{}</title>\n", escape_xml(&item_title)));
        xml.push_str(&format!("      <link>{}</link>\n", escape_xml(&item_link)));
        xml.push_str(&format!(
            "      <guid isPermaLink=\"false\">{}</guid>\n",
            escape_xml(&guid)
        ));
        if let Some(pub_date) = iso_to_rfc2822(date_label) {
            xml.push_str(&format!(
                "      <pubDate>{}</pubDate>\n",
                escape_xml(&pub_date)
            ));
        }
        xml.push_str(&format!(
            "      <description>{}</description>\n",
            escape_xml(body.trim_end())
        ));
        xml.push_str("    </item>\n");
    }

    xml.push_str("  </channel>\n");
    xml.push_str("</rss>\n");
    xml
}

fn iso_to_rfc2822(iso: &str) -> Option<String> {
    let date = NaiveDate::parse_from_str(iso, "%Y-%m-%d").ok()?;
    let dt = date.and_hms_opt(0, 0, 0)?;
    Some(Utc.from_utc_datetime(&dt).to_rfc2822())
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Scan `plan.txt` for existing open `- ` items (ordered as they appear in the file, newest-first).
/// Items that already have a matching `+ ` resolved entry are excluded.
pub fn parse_open_todos(content: &str) -> Vec<OpenTodo> {
    let lines = split_lines_lossless(content);
    let Some(plan_idx) = find_plan_header(&lines) else {
        return Vec::new();
    };

    let mut resolved: Vec<String> = Vec::new();
    for line in &lines[plan_idx + 1..] {
        if let Some(rest) = line.trim().strip_prefix("+ ") {
            resolved.push(rest.trim().to_string());
        }
    }

    let mut current_date: Option<String> = None;
    let mut current_project: Option<String> = None;
    let mut open = Vec::new();

    for (idx, line) in lines.iter().enumerate().skip(plan_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(date) = parse_date_header(trimmed) {
            current_date = Some(date.to_string());
            current_project = None;
            continue;
        }
        if let Some(proj) = parse_project_header(trimmed) {
            current_project = Some(proj.to_string());
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            let text = rest.trim().to_string();
            if !is_resolved(&text, &resolved) {
                open.push(OpenTodo {
                    line_index: idx,
                    date: current_date.clone(),
                    project: current_project.clone(),
                    text,
                });
            }
        }
    }

    open
}

fn insert_entry_into_project_subsection(
    lines: &mut Vec<String>,
    date_header_idx: usize,
    project_name: &str,
    fallback_existing_project: Option<&str>,
    entry_line: String,
) {
    let mut date_end = find_date_section_end(lines, date_header_idx);

    // If this date block has bare entries without any `# ` header yet, wrap them first.
    let has_project_headers = lines[date_header_idx + 1..date_end]
        .iter()
        .any(|l| parse_project_header(l).is_some());
    let has_non_blank = lines[date_header_idx + 1..date_end]
        .iter()
        .any(|l| !l.trim().is_empty());

    if !has_project_headers && has_non_blank {
        let label = fallback_existing_project.unwrap_or(project_name);
        lines.insert(date_header_idx + 1, format!("# {}", label));
        date_end += 1;
    }

    // Look for an existing `# <project_name>` header inside this date block.
    let existing_proj_idx = (date_header_idx + 1..date_end).find(|&i| {
        parse_project_header(&lines[i])
            .is_some_and(|p| p.eq_ignore_ascii_case(project_name))
    });

    if let Some(proj_idx) = existing_proj_idx {
        // Walk to end of this project subsection (next `# ` header or end of date block).
        let mut sub_end = proj_idx + 1;
        while sub_end < date_end && parse_project_header(&lines[sub_end]).is_none() {
            sub_end += 1;
        }
        let mut insert_at = sub_end;
        while insert_at > proj_idx + 1 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        lines.insert(insert_at, entry_line);
        sort_entry_range(lines, proj_idx + 1, insert_at + 1);
    } else {
        // Insert a new `# <project_name>` subsection at the top of this date block.
        let insert_at = date_header_idx + 1;
        let has_other_content = lines[insert_at..date_end]
            .iter()
            .any(|l| !l.trim().is_empty());
        let proj_header = format!("# {}", project_name);
        if has_other_content {
            lines.splice(
                insert_at..insert_at,
                [proj_header, entry_line, String::new()],
            );
        } else {
            lines.splice(insert_at..insert_at, [proj_header, entry_line]);
        }
    }
}

/// Find the `[start, end)` line range of the entry block (between `[YYYY-MM-DD]` or `# <Project>`
/// headers, excluding trailing blank lines) containing `line_index`.
fn enclosing_entry_block(lines: &[String], line_index: usize) -> (usize, usize) {
    let mut start = line_index;
    while start > 0 {
        let prev = &lines[start - 1];
        if parse_date_header(prev).is_some()
            || parse_project_header(prev).is_some()
            || prev.trim().eq_ignore_ascii_case("plan:")
        {
            break;
        }
        start -= 1;
    }

    let mut end = line_index + 1;
    while end < lines.len() {
        let cur = &lines[end];
        if parse_date_header(cur).is_some() || parse_project_header(cur).is_some() {
            break;
        }
        end += 1;
    }

    // Trim leading/trailing blank lines inside the block bounds.
    while start < end && lines[start].trim().is_empty() {
        start += 1;
    }
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }

    (start, end)
}

/// Stably sort logical entries in `lines[start..end]` by:
/// `* ` (done) -> `+ ` (fix) -> `- ` (todo) -> freeform notes.
/// Indented continuation lines remain attached to their preceding entry.
fn sort_entry_range(lines: &mut [String], start: usize, end: usize) {
    if start >= end {
        return;
    }

    let mut groups: Vec<(u8, Vec<String>)> = Vec::new();
    for line in &lines[start..end] {
        let is_continuation =
            !line.is_empty() && (line.starts_with(' ') || line.starts_with('\t')) && !groups.is_empty();
        if is_continuation {
            if let Some(last) = groups.last_mut() {
                last.1.push(line.clone());
            }
            continue;
        }

        let rank = line_entry_kind(line).sort_rank();
        groups.push((rank, vec![line.clone()]));
    }

    groups.sort_by_key(|(rank, _)| *rank);

    let mut idx = start;
    for (_, group_lines) in groups {
        for line in group_lines {
            lines[idx] = line;
            idx += 1;
        }
    }
}

fn line_entry_kind(line: &str) -> EntryKind {
    let trimmed = line.trim();
    if trimmed.starts_with("* ") {
        EntryKind::Done
    } else if trimmed.starts_with("+ ") {
        EntryKind::Fix
    } else if trimmed.starts_with("- ") {
        EntryKind::Todo
    } else {
        EntryKind::Note
    }
}

fn find_date_section_end(lines: &[String], date_header_idx: usize) -> usize {
    let mut scan = date_header_idx + 1;
    while scan < lines.len() && parse_date_header(&lines[scan]).is_none() {
        scan += 1;
    }
    scan
}

fn active_project_from_lines(lines: &[String]) -> Option<String> {
    let header_end = find_plan_header(lines).unwrap_or(lines.len());
    let idx = find_header_field(&lines[..header_end], "project:")?;
    let rest = strip_prefix_ci(lines[idx].trim_start(), "project:")?;
    let val = rest.trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

fn list_projects_from_lines(lines: &[String]) -> Vec<String> {
    let mut projects: Vec<String> = Vec::new();

    let push_unique = |list: &mut Vec<String>, candidate: &str| {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() && !list.iter().any(|p| p.eq_ignore_ascii_case(trimmed)) {
            list.push(trimmed.to_string());
        }
    };

    if let Some(active) = active_project_from_lines(lines) {
        push_unique(&mut projects, &active);
    }

    if let Some(plan_idx) = find_plan_header(lines) {
        for line in &lines[plan_idx + 1..] {
            if let Some(proj) = parse_project_header(line) {
                push_unique(&mut projects, proj);
            }
        }
    }

    projects
}

fn set_project_header(lines: &mut Vec<String>, project: &str) {
    let header_end = find_plan_header(lines).unwrap_or(lines.len());
    let new_project_line = format!("Project: {}", project.trim());

    if let Some(idx) = find_header_field(&lines[..header_end], "project:") {
        lines[idx] = new_project_line;
    } else if let Some(updated_idx) = find_header_field(&lines[..header_end], "updated:") {
        lines.insert(updated_idx, new_project_line);
    } else {
        let insert_at = last_non_blank_before(lines, header_end);
        lines.insert(insert_at, new_project_line);
    }
}

fn fix_matches_todo(fix_text: &str, todo_text: &str) -> bool {
    if fix_text == todo_text {
        return true;
    }
    if let Some(rest) = fix_text.strip_prefix(todo_text) {
        return rest.starts_with(" — ") || rest.starts_with(" - ") || rest.starts_with(" (");
    }
    false
}

fn is_resolved(todo_text: &str, resolved_items: &[String]) -> bool {
    resolved_items
        .iter()
        .any(|fix| fix_matches_todo(fix, todo_text))
}

fn parse_entry_line(trimmed: &str, project: Option<String>) -> PlanEntry {
    if let Some(rest) = trimmed.strip_prefix("* ") {
        PlanEntry {
            kind: EntryKind::Done,
            text: rest.trim().to_string(),
            project,
        }
    } else if let Some(rest) = trimmed.strip_prefix("- ") {
        PlanEntry {
            kind: EntryKind::Todo,
            text: rest.trim().to_string(),
            project,
        }
    } else if let Some(rest) = trimmed.strip_prefix("+ ") {
        PlanEntry {
            kind: EntryKind::Fix,
            text: rest.trim().to_string(),
            project,
        }
    } else {
        PlanEntry {
            kind: EntryKind::Note,
            text: trimmed.to_string(),
            project,
        }
    }
}

pub fn parse_project_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("# ")?;
    let name = rest.trim();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn parse_date_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?;
    let bytes = inner.as_bytes();
    if bytes.len() != 10 {
        return None;
    }
    let is_iso_date = bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit);
    if is_iso_date {
        Some(inner)
    } else {
        None
    }
}

fn update_updated_header(lines: &mut Vec<String>, date: &str) {
    let header_end = find_plan_header(lines).unwrap_or(lines.len());
    let new_line = format!("Updated: {}", date);

    if let Some(idx) = find_header_field(&lines[..header_end], "updated:") {
        lines[idx] = new_line;
    } else if let Some(proj_idx) = find_header_field(&lines[..header_end], "project:") {
        lines.insert(proj_idx + 1, new_line);
    } else {
        let insert_at = last_non_blank_before(lines, header_end);
        lines.insert(insert_at, new_line);
    }
}

fn ensure_plan_header(lines: &mut Vec<String>) -> usize {
    if let Some(idx) = find_plan_header(lines) {
        return idx;
    }
    if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.push(String::new());
    }
    lines.push("Plan:".to_string());
    lines.len() - 1
}

fn find_plan_header(lines: &[String]) -> Option<usize> {
    lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case("plan:"))
}

fn find_header_field(header_lines: &[String], prefix_lower: &str) -> Option<usize> {
    header_lines
        .iter()
        .position(|line| strip_prefix_ci(line.trim_start(), prefix_lower).is_some())
}

fn last_non_blank_before(lines: &[String], end: usize) -> usize {
    let mut idx = end;
    while idx > 0 && lines[idx - 1].trim().is_empty() {
        idx -= 1;
    }
    idx
}

fn strip_prefix_ci<'a>(s: &'a str, prefix_lower: &str) -> Option<&'a str> {
    if s.len() < prefix_lower.len() {
        return None;
    }
    let head = s.get(..prefix_lower.len())?;
    if head.eq_ignore_ascii_case(prefix_lower) {
        Some(&s[prefix_lower.len()..])
    } else {
        None
    }
}

fn find_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    let hay_lower = haystack.to_ascii_lowercase();
    hay_lower.find(needle_lower)
}

fn detect_eol(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn split_lines_lossless(content: &str) -> Vec<String> {
    if content.is_empty() {
        return Vec::new();
    }
    let trimmed = content
        .strip_suffix("\r\n")
        .or_else(|| content.strip_suffix('\n'))
        .unwrap_or(content);
    trimmed
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect()
}

fn join_lines_lossless(lines: &[String], eol: &str, trailing_newline: bool) -> String {
    let mut out = lines.join(eol);
    if trailing_newline && !out.is_empty() {
        out.push_str(eol);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_PLAN: &str = "\
Login: alice                           Name: Alice (Lab)
Project: Bench Computer v1
Updated: 2026-12-15

Plan:
[2026-12-15]
* Initialized hardware bench.
- Flash OS onto Pi 5 and test latency.
- Wire /plan.txt into terminal view.
";

    #[test]
    fn sorts_entries_done_then_fix_then_todo_stably() {
        let step1 = add_entry(
            SAMPLE_PLAN,
            EntryKind::Done,
            "Verified power supply rails.",
            "2026-12-15",
        );
        let step2 = add_entry(
            &step1,
            EntryKind::Fix,
            "Fixed UART ground loop.",
            "2026-12-15",
        );

        let expected = "\
Login: alice                           Name: Alice (Lab)
Project: Bench Computer v1
Updated: 2026-12-15

Plan:
[2026-12-15]
* Initialized hardware bench.
* Verified power supply rails.
+ Fixed UART ground loop.
- Flash OS onto Pi 5 and test latency.
- Wire /plan.txt into terminal view.
";
        assert_eq!(step2, expected);
    }

    #[test]
    fn inserts_new_date_header_at_top_with_blank_line_separator() {
        let updated = add_entry(
            SAMPLE_PLAN,
            EntryKind::Todo,
            "Benchmark local inference.",
            "2026-12-16",
        );

        let expected = "\
Login: alice                           Name: Alice (Lab)
Project: Bench Computer v1
Updated: 2026-12-16

Plan:
[2026-12-16]
- Benchmark local inference.

[2026-12-15]
* Initialized hardware bench.
- Flash OS onto Pi 5 and test latency.
- Wire /plan.txt into terminal view.
";
        assert_eq!(updated, expected);
    }

    #[test]
    fn preserves_login_name_indented_notes_and_older_entries_byte_for_byte() {
        let hand_edited = "\
Login: alice                           Name: Alice (Custom   Spacing)
Location: Workshop #2
Project: Rover v1
Updated: 2026-12-10

Plan:
[2026-12-10]
* Completed chassis cut.
  Indented hand-written note about torque specs.
- Check servo current draw.

[2026-12-09]
- Calibrate IMU drift.
";

        let after_same_day = add_entry(
            hand_edited,
            EntryKind::Fix,
            "Patched motor controller.",
            "2026-12-10",
        );
        assert!(after_same_day.contains(
            "Login: alice                           Name: Alice (Custom   Spacing)\n"
        ));
        assert!(after_same_day.contains("Location: Workshop #2\n"));
        assert!(after_same_day.contains(
            "* Completed chassis cut.\n  Indented hand-written note about torque specs.\n+ Patched motor controller.\n- Check servo current draw.\n\n[2026-12-09]\n- Calibrate IMU drift.\n"
        ));

        let after_new_day = add_entry(&after_same_day, EntryKind::Done, "Field test.", "2026-12-15");
        assert!(after_new_day.contains("Updated: 2026-12-15\n"));
        assert!(after_new_day.contains("[2026-12-15]\n* Field test.\n\n[2026-12-10]\n"));
        assert!(after_new_day.contains("[2026-12-09]\n- Calibrate IMU drift.\n"));
    }

    #[test]
    fn updates_project_and_wraps_same_day_bare_entries_when_switching() {
        let switched = update_project(SAMPLE_PLAN, "dotplan", "2026-12-15");
        let after_done = add_entry(&switched, EntryKind::Done, "Added sorting.", "2026-12-15");

        let expected = "\
Login: alice                           Name: Alice (Lab)
Project: dotplan
Updated: 2026-12-15

Plan:
[2026-12-15]
# dotplan
* Added sorting.

# Bench Computer v1
* Initialized hardware bench.
- Flash OS onto Pi 5 and test latency.
- Wire /plan.txt into terminal view.
";
        assert_eq!(after_done, expected);
        assert_eq!(
            list_projects(&after_done),
            vec!["dotplan".to_string(), "Bench Computer v1".to_string()]
        );
    }

    #[test]
    fn renames_project_in_header_and_all_subsections() {
        let multi = "\
Login: alice                           Name: Alice (Lab)
Project: Bench Computer v1
Updated: 2026-12-15

Plan:
[2026-12-15]
# Bench Computer v1
* Initialized hardware bench.

# dotplan
* Shipped v0.1.0.

[2026-12-14]
# Bench Computer v1
- Order power supply.
";

        let (renamed, active_changed) =
            rename_project(multi, "Bench Computer v1", "Bench Computer v2", "2026-12-16");
        assert!(active_changed);
        assert!(renamed.contains("Project: Bench Computer v2\nUpdated: 2026-12-16\n"));
        assert_eq!(renamed.matches("# Bench Computer v2").count(), 2);
        assert!(!renamed.contains("Bench Computer v1"));
        assert!(renamed.contains("# dotplan\n"));

        // Renaming a non-active project leaves Project: header untouched.
        let (renamed_other, active_changed_other) =
            rename_project(&renamed, "dotplan", "dotplan CLI", "2026-12-16");
        assert!(!active_changed_other);
        assert!(renamed_other.contains("Project: Bench Computer v2\n"));
        assert!(renamed_other.contains("# dotplan CLI\n"));
    }

    #[test]
    fn resolves_todo_in_place_and_bubbles_fix_above_remaining_todos() {
        let open = parse_open_todos(SAMPLE_PLAN);
        assert_eq!(open.len(), 2);

        let updated = resolve_todo_at_line(
            SAMPLE_PLAN,
            open[1].line_index,
            "Wire /plan.txt into terminal view. — built in Rust",
            "2026-12-16",
        );

        let expected = "\
Login: alice                           Name: Alice (Lab)
Project: Bench Computer v1
Updated: 2026-12-16

Plan:
[2026-12-15]
* Initialized hardware bench.
+ Wire /plan.txt into terminal view. — built in Rust
- Flash OS onto Pi 5 and test latency.
";
        assert_eq!(updated, expected);
    }

    #[test]
    fn resolve_or_add_fix_replaces_matching_todo_or_appends_new_fix() {
        let replaced = resolve_or_add_fix(
            SAMPLE_PLAN,
            "Flash OS onto Pi 5 and test latency. — 42ms",
            "2026-12-16",
            None,
        );
        assert!(replaced.contains(
            "* Initialized hardware bench.\n+ Flash OS onto Pi 5 and test latency. — 42ms\n- Wire /plan.txt into terminal view.\n"
        ));

        let standalone = resolve_or_add_fix(
            SAMPLE_PLAN,
            "Fixed unrelated serial cable",
            "2026-12-16",
            None,
        );
        assert!(standalone.contains("[2026-12-16]\n+ Fixed unrelated serial cable\n\n[2026-12-15]\n"));
    }

    #[test]
    fn parses_open_todos_and_excludes_resolved_items() {
        let with_fix = add_entry(
            SAMPLE_PLAN,
            EntryKind::Fix,
            "Flash OS onto Pi 5 and test latency. — measured 42ms",
            "2026-12-16",
        );

        let todos = parse_open_todos(&with_fix);
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].date.as_deref(), Some("2026-12-15"));
        assert_eq!(todos[0].text, "Wire /plan.txt into terminal view.");
    }

    #[test]
    fn parses_structured_document_with_projects_for_json() {
        let doc = parse_document(SAMPLE_PLAN);
        assert_eq!(doc.login.as_deref(), Some("alice"));
        assert_eq!(doc.name.as_deref(), Some("Alice (Lab)"));
        assert_eq!(doc.project.as_deref(), Some("Bench Computer v1"));
        assert_eq!(doc.projects, vec!["Bench Computer v1".to_string()]);
        assert_eq!(doc.updated.as_deref(), Some("2026-12-15"));
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.sections[0].date, "2026-12-15");
        assert_eq!(doc.sections[0].entries.len(), 3);
        assert_eq!(doc.sections[0].entries[0].kind, EntryKind::Done);
        assert_eq!(doc.sections[0].entries[1].kind, EntryKind::Todo);
    }

    #[test]
    fn filters_log_by_date_and_project() {
        let multi = "\
Login: alice                           Name: Alice (Lab)
Project: dotplan
Updated: 2026-12-16

Plan:
[2026-12-16]
# dotplan
* Shipped v0.3.0.

# Rover
- Test servo torque.

[2026-12-10]
* Older entry.
";
        let recent = filter_log_sections(multi, "2026-12-14", None);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].date, "2026-12-16");
        assert_eq!(recent[0].entries.len(), 2);

        let only_rover = filter_log_sections(multi, "2026-12-01", Some("rover"));
        assert_eq!(only_rover.len(), 1);
        assert_eq!(only_rover[0].entries.len(), 1);
        assert_eq!(only_rover[0].entries[0].text, "Test servo torque.");
        assert!(render_log_text(&only_rover).contains("# Rover\n- Test servo torque.\n"));
    }

    #[test]
    fn renders_valid_rss_feed_with_xml_escaping() {
        let plan = "\
Login: alice                           Name: Alice & Co
Project: Hardware <v1>
Updated: 2026-12-16

Plan:
[2026-12-16]
* Verified I2C & SPI buses.
- Check <5V rail.
";
        let rss = render_rss_feed(plan, "https://example.com/plan.txt", None, 10);
        assert!(rss.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\">"));
        assert!(rss.contains("<title>Alice &amp; Co — .plan</title>"));
        assert!(rss.contains("<description>Active project: Hardware &lt;v1&gt;</description>"));
        assert!(rss.contains("<pubDate>Wed, 16 Dec 2026 00:00:00 +0000</pubDate>"));
        assert!(rss.contains("* Verified I2C &amp; SPI buses."));
        assert!(rss.contains("- Check &lt;5V rail."));
    }

    #[test]
    fn scaffolds_valid_plan_and_accepts_first_entry() {
        let starter = scaffold_plan("alice", "Alice", Some("Starter"), "2026-12-15");
        let after = add_entry(&starter, EntryKind::Done, "First log entry", "2026-12-15");
        assert!(after.contains("Plan:\n[2026-12-15]\n* First log entry\n"));
        assert!(!after.contains("Plan:\n\n"));
    }

    #[test]
    fn removes_dropped_entry_and_prunes_empty_headers() {
        let sample = "\
Login: alice
Project: Alpha
Updated: 2026-12-15

Plan:
[2026-12-15]
# Alpha
* Shipped v1

# Beta
- Stale task
";
        let open = parse_open_todos(sample);
        assert_eq!(open.len(), 1);
        let updated = remove_entry_at_line(sample, open[0].line_index, "2026-12-16");
        assert!(updated.contains("Updated: 2026-12-16"));
        assert!(updated.contains("# Alpha\n* Shipped v1"));
        assert!(!updated.contains("# Beta"));
        assert!(!updated.contains("Stale task"));
    }

    #[test]
    fn carries_older_todos_to_today_preserving_projects() {
        let sample = "\
Login: alice
Project: Alpha
Updated: 2026-12-14

Plan:
[2026-12-16]
# Alpha
* Built MCP server

[2026-12-14]
# Alpha
- Finish docs

# Beta
- Test hardware rail
";
        let open = parse_open_todos(sample);
        assert_eq!(open.len(), 2);
        let indices: Vec<usize> = open.iter().map(|t| t.line_index).collect();
        let carried = carry_todos_to_today(sample, &indices, "2026-12-16");
        assert!(!carried.contains("[2026-12-14]"));
        assert!(carried.contains("# Alpha\n* Built MCP server\n- Finish docs"));
        assert!(carried.contains("# Beta\n- Test hardware rail"));
    }

    #[test]
    fn amends_last_entry_preserving_prefix() {
        let sample = "\
Login: alice
Updated: 2026-12-16

Plan:
[2026-12-16]
* Shiped v0.4
- Next item
";
        let (amended, new_line) =
            amend_entry(sample, Some("* Shiped v0.4"), "Shipped v0.4", "2026-12-16").unwrap();
        assert_eq!(new_line, "* Shipped v0.4");
        assert!(amended.contains("* Shipped v0.4\n- Next item\n"));
        assert!(!amended.contains("Shiped"));
    }

    #[test]
    fn filters_plan_view_by_open_and_project() {
        let sample = "\
Login: alice
Project: Alpha
Updated: 2026-12-16

Plan:
[2026-12-16]
# Alpha
* Done work
- Open alpha task

# Beta
* Done beta
- Open beta task
";
        let open_only = filter_plan_for_view(sample, true, None);
        assert!(open_only.contains("- Open alpha task"));
        assert!(open_only.contains("- Open beta task"));
        assert!(!open_only.contains("* Done work"));

        let beta_only = filter_plan_for_view(sample, false, Some("beta"));
        assert!(beta_only.contains("# Beta"));
        assert!(beta_only.contains("* Done beta"));
        assert!(!beta_only.contains("Open alpha task"));
    }

    #[test]
    fn indexes_edits_and_toggles_entries_at_exact_line() {
        let sample = "\
Login: alice
Project: Engine
Updated: 2026-12-16

Plan:
[2026-12-16]
* Built shader cache
- Profile frame pacing
";
        let entries = parse_indexed_entries(sample);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].kind, EntryKind::Done);
        assert_eq!(entries[1].kind, EntryKind::Todo);

        let (edited, new_line) =
            edit_entry_at_line(sample, entries[1].line_index, "Profile 120fps frame pacing", "2026-12-18")
                .unwrap();
        assert_eq!(new_line, "- Profile 120fps frame pacing");
        assert!(edited.contains("- Profile 120fps frame pacing"));

        let toggled =
            set_entry_kind_at_line(&edited, entries[1].line_index, EntryKind::Done, "2026-12-18");
        assert!(toggled.contains("* Built shader cache\n* Profile 120fps frame pacing\n"));
    }

    #[test]
    fn moves_entries_within_same_kind_group_without_crossing_priority_bounds() {
        let sample = "\
Login: alice
Project: Engine
Updated: 2026-12-16

Plan:
[2026-12-16]
* First win
* Second win
- First todo
- Second todo
";
        let entries = parse_indexed_entries(sample);
        // Move `- Second todo` up above `- First todo`
        let (moved_up, new_idx) =
            move_entry_at_line(sample, entries[3].line_index, -1, "2026-12-18").unwrap();
        assert_eq!(new_idx, entries[2].line_index);
        assert!(moved_up.contains("* Second win\n- Second todo\n- First todo\n"));

        // Attempting to move `- Second todo` further up across `* Second win` returns None
        assert!(move_entry_at_line(&moved_up, new_idx, -1, "2026-12-18").is_none());

        // Move it back down
        let (moved_down, back_idx) =
            move_entry_at_line(&moved_up, new_idx, 1, "2026-12-18").unwrap();
        assert_eq!(back_idx, entries[3].line_index);
        assert!(moved_down.contains("- First todo\n- Second todo\n"));
    }

    #[test]
    fn builds_and_renders_agent_context_handoff_brief() {
        let sample = "\
Login: justin                          Name: Justin
Project: AI Workbench
Updated: 2026-12-25

Plan:
[2026-12-25]
# AI Workbench
* Brought up Pi 5 bench with overhead cam and 3 foot pedals
- Build first hardware project live on stream
Keeping plan.txt in Git beats Notion for instant agent catch-up.

[2026-12-10]
- Carry older pi5 thermal test
";
        let ctx = build_context_brief(sample, 7, "2026-12-19", None);
        assert_eq!(ctx.active_project.as_deref(), Some("AI Workbench"));
        assert_eq!(ctx.open_count, 2);
        assert_eq!(ctx.recent_notes.len(), 1);
        assert_eq!(ctx.recent_sections.len(), 1);

        let brief = render_context_brief(&ctx);
        assert!(brief.contains("Active Project: AI Workbench"));
        assert!(brief.contains("Open Items (- ) [2]"));
        assert!(brief.contains("Carry older pi5 thermal test"));
        assert!(brief.contains("Recent Notes & Decisions"));
        assert!(brief.contains("beats Notion"));
    }

    #[test]
    fn golden_edge_cases_crlf_unicode_bom_and_messy_hand_edits() {
        // 1. Windows CRLF preservation across edits
        let crlf_plan = "Login: winuser\r\nProject: WinBuild\r\nUpdated: 2026-12-20\r\n\r\nPlan:\r\n[2026-12-20]\r\n- Wire Windows icon 🚀\r\n";
        let updated = add_entry_for_project(crlf_plan, EntryKind::Done, "Embedded >. ICO", "2026-12-20", None);
        assert!(updated.contains("\r\n"), "CRLF line endings must be preserved");
        assert!(!updated.replace("\r\n", "").contains('\n'));
        assert!(updated.contains("* Embedded >. ICO\r\n- Wire Windows icon 🚀\r\n"));

        // 2. Empty file degrades cleanly without panicking
        let empty_doc = parse_document("");
        assert!(empty_doc.sections.is_empty());
        assert!(parse_open_todos("").is_empty());
        assert!(parse_indexed_entries("").is_empty());

        // 3. UTF-8 BOM + Unicode entries parse cleanly
        let bom_plan = "\u{feff}Login: alice\nProject: Café\nUpdated: 2026-12-26\n\nPlan:\n[2026-12-26]\n* Shipped 日本語 & emoji 🎯\n- Verify café parser\n";
        let doc = parse_document(bom_plan);
        assert_eq!(doc.project.as_deref(), Some("Café"));
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.sections[0].entries.len(), 2);
        assert_eq!(parse_open_todos(bom_plan).len(), 1);
    }
}
