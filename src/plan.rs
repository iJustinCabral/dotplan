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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanEntry {
    pub kind: EntryKind,
    pub text: String,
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
    pub updated: Option<String>,
    pub sections: Vec<PlanSection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTodo {
    pub line_index: usize,
    pub date: Option<String>,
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

/// Append a `* `, `- `, or `+ ` entry under `[date]` (creating the date section at the top
/// of `Plan:` if needed) and bump the `Updated:` header to `date`.
///
/// Untouched header lines (`Login:`, `Name:`, custom fields) and older date sections are
/// preserved byte-for-byte.
pub fn add_entry(content: &str, kind: EntryKind, message: &str, date: &str) -> String {
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    update_updated_header(&mut lines, date);

    let entry_line = format!("{}{}", kind.prefix(), message.trim());
    let plan_idx = ensure_plan_header(&mut lines);
    let target_header = format!("[{}]", date);

    // Find the first non-blank line after `Plan:`
    let mut first_body = plan_idx + 1;
    while first_body < lines.len() && lines[first_body].trim().is_empty() {
        first_body += 1;
    }

    if first_body < lines.len() && lines[first_body].trim() == target_header {
        // Today's date section already exists at the top of Plan:.
        // Walk until the next [YYYY-MM-DD] header (or EOF), then back up over trailing blank lines.
        let mut scan = first_body + 1;
        while scan < lines.len() && parse_date_header(&lines[scan]).is_none() {
            scan += 1;
        }
        let mut insert_at = scan;
        while insert_at > first_body + 1 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        lines.insert(insert_at, entry_line);
    } else {
        // Insert a new [YYYY-MM-DD] block directly below `Plan:`.
        let has_existing_body = first_body < lines.len();
        let insert_at = plan_idx + 1;

        // If there were blank lines right after `Plan:` before an existing section, remove them
        // so we control exact single-blank-line separation cleanly.
        if first_body > insert_at && has_existing_body {
            lines.drain(insert_at..first_body);
        } else if !has_existing_body {
            // Remove trailing blank lines after empty `Plan:`
            lines.truncate(insert_at);
        }

        if has_existing_body {
            lines.splice(
                insert_at..insert_at,
                [target_header, entry_line, String::new()],
            );
        } else {
            lines.splice(insert_at..insert_at, [target_header, entry_line]);
        }
    }

    join_lines_lossless(&lines, eol, had_trailing_newline)
}

/// Replace an existing `- ` todo at `line_index` in place with `+ <final_message>` and bump
/// the `Updated:` header to `date`. Preserves every other line byte-for-byte.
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
    }
    update_updated_header(&mut lines, date);

    join_lines_lossless(&lines, eol, had_trailing_newline)
}

/// Resolve a matching open `- ` entry in place with `+ <message>` (and bump `Updated:`),
/// or append `+ <message>` under today's `[date]` section if no matching `- ` entry exists.
pub fn resolve_or_add_fix(content: &str, message: &str, date: &str) -> String {
    let trimmed = message.trim();
    let open = parse_open_todos(content);

    if let Some(matched) = open.iter().find(|todo| fix_matches_todo(trimmed, &todo.text)) {
        return resolve_todo_at_line(content, matched.line_index, trimmed, date);
    }

    add_entry(content, EntryKind::Fix, trimmed, date)
}

/// Update (or insert) the `Project:` header line and bump `Updated:` to `date`.
/// Preserves all other header lines and the entire `Plan:` body byte-for-byte.
pub fn update_project(content: &str, project: &str, date: &str) -> String {
    let eol = detect_eol(content);
    let had_trailing_newline = content.ends_with('\n') || content.is_empty();
    let mut lines = split_lines_lossless(content);

    let header_end = find_plan_header(&lines).unwrap_or(lines.len());
    let new_project_line = format!("Project: {}", project.trim());

    if let Some(idx) = find_header_field(&lines[..header_end], "project:") {
        lines[idx] = new_project_line;
    } else if let Some(updated_idx) = find_header_field(&lines[..header_end], "updated:") {
        lines.insert(updated_idx, new_project_line);
    } else {
        let insert_at = last_non_blank_before(&lines, header_end);
        lines.insert(insert_at, new_project_line);
    }

    update_updated_header(&mut lines, date);

    join_lines_lossless(&lines, eol, had_trailing_newline)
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
            // Support combined finger-style header: `Login: user   Name: Full Name`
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

    let mut sections: Vec<PlanSection> = Vec::new();
    if let Some(start) = plan_idx {
        for line in &lines[start + 1..] {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(date) = parse_date_header(trimmed) {
                sections.push(PlanSection {
                    date: date.to_string(),
                    entries: Vec::new(),
                });
                continue;
            }

            let entry = parse_entry_line(trimmed);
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
        updated,
        sections,
    }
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
    let mut open = Vec::new();

    for (idx, line) in lines.iter().enumerate().skip(plan_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(date) = parse_date_header(trimmed) {
            current_date = Some(date.to_string());
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            let text = rest.trim().to_string();
            if !is_resolved(&text, &resolved) {
                open.push(OpenTodo {
                    line_index: idx,
                    date: current_date.clone(),
                    text,
                });
            }
        }
    }

    open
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

fn parse_entry_line(trimmed: &str) -> PlanEntry {
    if let Some(rest) = trimmed.strip_prefix("* ") {
        PlanEntry {
            kind: EntryKind::Done,
            text: rest.trim().to_string(),
        }
    } else if let Some(rest) = trimmed.strip_prefix("- ") {
        PlanEntry {
            kind: EntryKind::Todo,
            text: rest.trim().to_string(),
        }
    } else if let Some(rest) = trimmed.strip_prefix("+ ") {
        PlanEntry {
            kind: EntryKind::Fix,
            text: rest.trim().to_string(),
        }
    } else {
        PlanEntry {
            kind: EntryKind::Note,
            text: trimmed.to_string(),
        }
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
    let trimmed = content.strip_suffix("\r\n").or_else(|| content.strip_suffix('\n')).unwrap_or(content);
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
    fn appends_to_existing_date_section() {
        let updated = add_entry(
            SAMPLE_PLAN,
            EntryKind::Done,
            "Verified power supply rails.",
            "2026-12-15",
        );

        let expected = "\
Login: alice                           Name: Alice (Lab)
Project: Bench Computer v1
Updated: 2026-12-15

Plan:
[2026-12-15]
* Initialized hardware bench.
- Flash OS onto Pi 5 and test latency.
- Wire /plan.txt into terminal view.
* Verified power supply rails.
";
        assert_eq!(updated, expected);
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
    fn preserves_login_name_and_older_entries_byte_for_byte() {
        let hand_edited = "\
Login: alice                           Name: Alice (Custom   Spacing)
Location: Workshop #2
Project: Rover v1
Updated: 2026-12-10

Plan:
[2026-12-10]
* Completed chassis cut.
  Indented hand-written note about torque specs.

[2026-12-09]
- Calibrate IMU drift.
";

        let after_same_day = add_entry(hand_edited, EntryKind::Fix, "Calibrate IMU drift.", "2026-12-10");
        assert!(after_same_day.contains("Login: alice                           Name: Alice (Custom   Spacing)\n"));
        assert!(after_same_day.contains("Location: Workshop #2\n"));
        assert!(after_same_day.contains("  Indented hand-written note about torque specs.\n+ Calibrate IMU drift.\n\n[2026-12-09]\n- Calibrate IMU drift.\n"));

        let after_new_day = add_entry(&after_same_day, EntryKind::Done, "Field test.", "2026-12-15");
        assert!(after_new_day.contains("Updated: 2026-12-15\n"));
        assert!(after_new_day.contains("[2026-12-15]\n* Field test.\n\n[2026-12-10]\n"));
        assert!(after_new_day.contains("[2026-12-09]\n- Calibrate IMU drift.\n"));
    }

    #[test]
    fn updates_project_and_updated_headers() {
        let updated = update_project(SAMPLE_PLAN, "Gutter Rover v2", "2026-12-18");

        let expected = "\
Login: alice                           Name: Alice (Lab)
Project: Gutter Rover v2
Updated: 2026-12-18

Plan:
[2026-12-15]
* Initialized hardware bench.
- Flash OS onto Pi 5 and test latency.
- Wire /plan.txt into terminal view.
";
        assert_eq!(updated, expected);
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
    fn parses_structured_document_for_json() {
        let doc = parse_document(SAMPLE_PLAN);
        assert_eq!(doc.login.as_deref(), Some("alice"));
        assert_eq!(doc.name.as_deref(), Some("Alice (Lab)"));
        assert_eq!(doc.project.as_deref(), Some("Bench Computer v1"));
        assert_eq!(doc.updated.as_deref(), Some("2026-12-15"));
        assert_eq!(doc.sections.len(), 1);
        assert_eq!(doc.sections[0].date, "2026-12-15");
        assert_eq!(doc.sections[0].entries.len(), 3);
        assert_eq!(doc.sections[0].entries[0].kind, EntryKind::Done);
        assert_eq!(doc.sections[0].entries[1].kind, EntryKind::Todo);
    }

    #[test]
    fn resolves_todo_in_place_without_duplicating() {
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
- Flash OS onto Pi 5 and test latency.
+ Wire /plan.txt into terminal view. — built in Rust
";
        assert_eq!(updated, expected);
    }

    #[test]
    fn resolve_or_add_fix_replaces_matching_todo_or_appends_new_fix() {
        let replaced = resolve_or_add_fix(
            SAMPLE_PLAN,
            "Flash OS onto Pi 5 and test latency. — 42ms",
            "2026-12-16",
        );
        assert!(replaced.contains("+ Flash OS onto Pi 5 and test latency. — 42ms\n"));
        assert!(!replaced.contains("- Flash OS onto Pi 5 and test latency.\n"));

        let standalone = resolve_or_add_fix(
            SAMPLE_PLAN,
            "Fixed unrelated serial cable",
            "2026-12-16",
        );
        assert!(standalone.contains("[2026-12-16]\n+ Fixed unrelated serial cable\n\n[2026-12-15]\n"));
    }

    #[test]
    fn scaffolds_valid_plan_and_accepts_first_entry() {
        let starter = scaffold_plan("alice", "Alice", Some("Starter"), "2026-12-15");
        let after = add_entry(&starter, EntryKind::Done, "First log entry", "2026-12-15");
        assert!(after.contains("Plan:\n[2026-12-15]\n* First log entry\n"));
        assert!(!after.contains("Plan:\n\n"));
    }
}
