use crate::config::{write_file_atomic, Config, PlanLock, UndoSnapshot, DEFAULT_COMMIT_PREFIX};
use crate::git;
use crate::plan::{
    active_project, add_entry_for_project, build_context_brief, filter_log_sections,
    parse_document, parse_open_todos, rename_project, render_context_brief, render_log_text,
    resolve_or_add_fix, update_project, EntryKind,
};
use anyhow::{anyhow, Context, Result};
use chrono::{Duration as ChronoDuration, Local};
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

const PROTOCOL_VERSION: &str = "2024-11-05";

/// Run the built-in Model Context Protocol (MCP) server over stdio (newline-delimited JSON-RPC 2.0).
/// All protocol frames are written to stdout; diagnostics (if any) stay on stderr.
pub fn run_mcp(config_path: &Path, plan_override: Option<PathBuf>) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = line.context("failed reading JSON-RPC frame from stdin")?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(response) =
            handle_mcp_message(trimmed, config_path, plan_override.as_deref())
        {
            serde_json::to_writer(&mut out, &response)
                .context("failed serializing JSON-RPC response")?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }

    Ok(())
}

/// Process a single JSON-RPC 2.0 message and return an optional JSON-RPC response (`None` for notifications).
pub fn handle_mcp_message(
    raw: &str,
    config_path: &Path,
    plan_override: Option<&Path>,
) -> Option<Value> {
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(err) => {
            return Some(json_rpc_error(
                Value::Null,
                -32700,
                &format!("Parse error: {err}"),
            ));
        }
    };

    let id = req.get("id").cloned();
    let method = match req.get("method").and_then(Value::as_str) {
        Some(m) => m,
        None => {
            return id.map(|req_id| json_rpc_error(req_id, -32600, "Invalid Request: missing method"));
        }
    };
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    // Notifications carry no `id` and must not receive a JSON-RPC response.
    let req_id = id?;

    let response = match method {
        "initialize" => {
            let client_version = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSION);
            let negotiated = match client_version {
                "2025-03-26" | "2024-11-05" => client_version,
                _ => PROTOCOL_VERSION,
            };
            json_rpc_result(
                req_id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {},
                        "resources": {},
                        "prompts": {}
                    },
                    "serverInfo": {
                        "name": "dotplan",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )
        }
        "ping" => json_rpc_result(req_id, json!({})),
        "resources/list" => json_rpc_result(
            req_id,
            json!({
                "resources": [
                    {
                        "uri": "dotplan://plan.txt",
                        "name": "plan.txt",
                        "description": "Verbatim plain-text Carmack-style .plan file",
                        "mimeType": "text/plain"
                    },
                    {
                        "uri": "dotplan://status",
                        "name": "dotplan status",
                        "description": "Active project, last updated date, and open `- ` items as JSON",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "dotplan://context",
                        "name": "dotplan session context",
                        "description": "Token-efficient session handoff brief (active project, all open `- ` todos, recent notes/decisions, and 7-day log)",
                        "mimeType": "text/markdown"
                    }
                ]
            }),
        ),
        "resources/read" => match handle_resource_read(&params, config_path, plan_override) {
            Ok(val) => json_rpc_result(req_id, val),
            Err(err) => json_rpc_error(req_id, -32602, &format!("{err:#}")),
        },
        "prompts/list" => json_rpc_result(
            req_id,
            json!({
                "prompts": [
                    {
                        "name": "dotplan_briefing",
                        "description": "Catch up a fresh agent session on the user's current .plan state, open todos, and recent engineering decisions.",
                        "arguments": [
                            { "name": "days", "description": "Recent days to include (default: 7)", "required": false },
                            { "name": "project", "description": "Optional project filter", "required": false }
                        ]
                    }
                ]
            }),
        ),
        "prompts/get" => match handle_prompt_get(&params, config_path, plan_override) {
            Ok(val) => json_rpc_result(req_id, val),
            Err(err) => json_rpc_error(req_id, -32602, &format!("{err:#}")),
        },
        "tools/list" => json_rpc_result(req_id, json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let tool_name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match call_tool(tool_name, &arguments, config_path, plan_override) {
                Ok(text) => json_rpc_result(
                    req_id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }),
                ),
                Err(err) => json_rpc_result(
                    req_id,
                    json!({
                        "content": [{ "type": "text", "text": format!("error: {err:#}") }],
                        "isError": true
                    }),
                ),
            }
        }
        _ => json_rpc_error(req_id, -32601, &format!("Method not found: {method}")),
    };

    Some(response)
}

fn json_rpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn json_rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn load_cfg(config_path: &Path, plan_override: Option<&Path>) -> Result<Config> {
    match Config::load(config_path) {
        Ok(mut cfg) => {
            if let Some(p) = plan_override {
                cfg.plan_path = p.to_path_buf();
            }
            Ok(cfg)
        }
        Err(err) => {
            if let Some(p) = plan_override {
                Ok(Config {
                    plan_path: p.to_path_buf(),
                    status_file: None,
                    commit_prefix: DEFAULT_COMMIT_PREFIX.to_string(),
                    card_handle: None,
                    card_theme: None,
                })
            } else {
                Err(err)
            }
        }
    }
}

fn write_plan_with_undo(
    config_path: &Path,
    plan_path: &Path,
    previous: &str,
    updated: &str,
    last_entry_line: Option<String>,
) -> Result<()> {
    let snapshot = UndoSnapshot {
        plan_path: plan_path.to_path_buf(),
        previous_content: previous.to_string(),
        last_entry_line,
    };
    let _ = snapshot.save(config_path);
    write_file_atomic(plan_path, updated)
        .with_context(|| format!("failed to write plan file at {}", plan_path.display()))
}

fn write_status_file(cfg: &Config, project_name: &str) -> Result<()> {
    if let Some(status_path) = &cfg.status_file {
        write_file_atomic(status_path, &format!("NOW: {}\n", project_name))?;
    }
    Ok(())
}

fn handle_resource_read(
    params: &Value,
    config_path: &Path,
    plan_override: Option<&Path>,
) -> Result<Value> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing required `uri` parameter"))?;
    let cfg = load_cfg(config_path, plan_override)?;
    let content = fs::read_to_string(&cfg.plan_path)
        .with_context(|| format!("failed to read plan at {}", cfg.plan_path.display()))?;

    match uri {
        "dotplan://plan.txt" => Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/plain",
                "text": content
            }]
        })),
        "dotplan://status" => {
            let status_json = build_status_json(&content)?;
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "application/json",
                    "text": status_json
                }]
            }))
        }
        "dotplan://context" => {
            let since_date = (Local::now().date_naive() - ChronoDuration::days(6))
                .format("%Y-%m-%d")
                .to_string();
            let ctx = build_context_brief(&content, 7, &since_date, None);
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "text/markdown",
                    "text": render_context_brief(&ctx)
                }]
            }))
        }
        _ => Err(anyhow!("unknown resource URI: {uri}")),
    }
}

fn handle_prompt_get(
    params: &Value,
    config_path: &Path,
    plan_override: Option<&Path>,
) -> Result<Value> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing required `name` parameter"))?;
    if name != "dotplan_briefing" {
        return Err(anyhow!("unknown prompt: {name}"));
    }
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let days = args
        .get("days")
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(7)
        .clamp(1, 3650) as u32;
    let project = args.get("project").and_then(Value::as_str);

    let cfg = load_cfg(config_path, plan_override)?;
    let content = fs::read_to_string(&cfg.plan_path)
        .with_context(|| format!("failed to read plan at {}", cfg.plan_path.display()))?;
    let days_back = i64::from(days.max(1) - 1);
    let since_date = (Local::now().date_naive() - ChronoDuration::days(days_back))
        .format("%Y-%m-%d")
        .to_string();
    let ctx = build_context_brief(&content, days, &since_date, project);
    let brief = render_context_brief(&ctx);

    Ok(json!({
        "description": "Current .plan session handoff briefing",
        "messages": [
            {
                "role": "user",
                "content": {
                    "type": "text",
                    "text": format!(
                        "Here is my current dotplan session handoff. Review where we are, highlight open priorities, and keep plan.txt synced via dotplan MCP as we work:\n\n{brief}"
                    )
                }
            }
        ]
    }))
}

fn build_status_json(content: &str) -> Result<String> {
    let doc = parse_document(content);
    let open = parse_open_todos(content);
    let todos: Vec<Value> = open
        .iter()
        .map(|t| {
            json!({
                "date": t.date,
                "project": t.project,
                "text": t.text
            })
        })
        .collect();
    let payload = json!({
        "project": doc.project,
        "projects": doc.projects,
        "updated": doc.updated,
        "open_count": open.len(),
        "open_todos": todos
    });
    serde_json::to_string_pretty(&payload).context("failed to serialize status JSON")
}

fn call_tool(
    name: &str,
    args: &Value,
    config_path: &Path,
    plan_override: Option<&Path>,
) -> Result<String> {
    let cfg = load_cfg(config_path, plan_override)?;
    let today = Local::now().format("%Y-%m-%d").to_string();

    match name {
        "plan_context" => {
            let content = fs::read_to_string(&cfg.plan_path)?;
            let days = args
                .get("days")
                .and_then(Value::as_u64)
                .unwrap_or(7)
                .clamp(1, 3650) as u32;
            let project = args.get("project").and_then(Value::as_str);
            let as_json = args.get("json").and_then(Value::as_bool).unwrap_or(false);
            let days_back = i64::from(days.max(1) - 1);
            let since_date = (Local::now().date_naive() - ChronoDuration::days(days_back))
                .format("%Y-%m-%d")
                .to_string();
            let ctx = build_context_brief(&content, days, &since_date, project);
            if as_json {
                Ok(serde_json::to_string_pretty(&ctx)?)
            } else {
                Ok(render_context_brief(&ctx))
            }
        }
        "plan_status" => {
            let content = fs::read_to_string(&cfg.plan_path)?;
            build_status_json(&content)
        }
        "plan_show" => {
            let content = fs::read_to_string(&cfg.plan_path)?;
            if args.get("json").and_then(Value::as_bool).unwrap_or(false) {
                let doc = parse_document(&content);
                Ok(serde_json::to_string_pretty(&doc)?)
            } else {
                Ok(content)
            }
        }
        "plan_log" => {
            let content = fs::read_to_string(&cfg.plan_path)?;
            let days = args
                .get("days")
                .and_then(Value::as_u64)
                .unwrap_or(7)
                .clamp(1, 3650) as u32;
            let project = args.get("project").and_then(Value::as_str);
            let days_back = i64::from(days.max(1) - 1);
            let since_date = (Local::now().date_naive() - ChronoDuration::days(days_back))
                .format("%Y-%m-%d")
                .to_string();
            let sections = filter_log_sections(&content, &since_date, project);
            if sections.is_empty() {
                Ok(format!("(no entries since {since_date})"))
            } else {
                Ok(render_log_text(&sections))
            }
        }
        "plan_done" | "plan_todo" | "plan_note" => {
            let kind = match name {
                "plan_done" => EntryKind::Done,
                "plan_todo" => EntryKind::Todo,
                _ => EntryKind::Note,
            };
            let msg = required_nonempty_str(args, "message")?;
            let project = args.get("project").and_then(Value::as_str);
            let push = args.get("push").and_then(Value::as_bool).unwrap_or(false);

            let _lock = PlanLock::acquire(&cfg.plan_path)?;
            let existing = fs::read_to_string(&cfg.plan_path)?;
            let updated = add_entry_for_project(&existing, kind, msg, &today, project);
            let entry_line = format!("{}{}", kind.prefix(), msg);
            write_plan_with_undo(
                config_path,
                &cfg.plan_path,
                &existing,
                &updated,
                Some(entry_line.clone()),
            )?;
            drop(_lock);

            if push {
                let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
                Ok(format!("{entry_line}\nPushed ({})", res.commit_message))
            } else {
                Ok(entry_line)
            }
        }
        "plan_fix" => {
            let msg = required_nonempty_str(args, "message")?;
            let project = args.get("project").and_then(Value::as_str);
            let push = args.get("push").and_then(Value::as_bool).unwrap_or(false);

            let _lock = PlanLock::acquire(&cfg.plan_path)?;
            let existing = fs::read_to_string(&cfg.plan_path)?;
            let updated = resolve_or_add_fix(&existing, msg, &today, project);
            let entry_line = format!("+ {msg}");
            write_plan_with_undo(
                config_path,
                &cfg.plan_path,
                &existing,
                &updated,
                Some(entry_line.clone()),
            )?;
            drop(_lock);

            if push {
                let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
                Ok(format!("{entry_line}\nPushed ({})", res.commit_message))
            } else {
                Ok(entry_line)
            }
        }
        "plan_project" => {
            let _lock = PlanLock::acquire(&cfg.plan_path)?;
            let existing = fs::read_to_string(&cfg.plan_path)?;
            let push = args.get("push").and_then(Value::as_bool).unwrap_or(false);

            let summary = if let Some(new_title) = args
                .get("rename")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let old_title = match args
                    .get("from")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(from) => from.to_string(),
                    None => active_project(&existing).ok_or_else(|| {
                        anyhow!("no active Project: header found; provide `from` explicitly")
                    })?,
                };
                let (updated, active_changed) =
                    rename_project(&existing, &old_title, new_title, &today);
                write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
                if active_changed {
                    write_status_file(&cfg, new_title)?;
                }
                format!("Renamed project: {old_title} -> {new_title}")
            } else if let Some(new_name) = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let updated = update_project(&existing, new_name, &today);
                write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
                write_status_file(&cfg, new_name)?;
                format!("Project: {new_name}")
            } else {
                return Err(anyhow!(
                    "provide either `name` (to switch/create) or `rename` (with optional `from`)"
                ));
            };

            if push {
                let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
                Ok(format!("{summary}\nPushed ({})", res.commit_message))
            } else {
                Ok(summary)
            }
        }
        "plan_push" => {
            let msg = args
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, msg)?;
            Ok(format!("Pushed ({})", res.commit_message))
        }
        _ => Err(anyhow!("unknown tool `{name}`")),
    }
}

fn required_nonempty_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    let val = args
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing required non-empty string argument `{key}`"))?;
    Ok(val)
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "plan_context",
            "description": "One-call session handoff brief: returns active project, all open `- ` todos, recent prose notes/decisions, and the last N days of log so a fresh agent catches up immediately.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": { "type": "integer", "minimum": 1, "default": 7, "description": "Number of recent days to include in the handoff log." },
                    "project": { "type": "string", "description": "Optional project filter." },
                    "json": { "type": "boolean", "default": false, "description": "Return structured JSON instead of Markdown brief." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plan_status",
            "description": "Return active project, known projects, last updated date, and open `- ` todos from plan.txt as JSON.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "plan_show",
            "description": "Read the full plain-text plan.txt file (or parsed JSON document when json=true).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "json": { "type": "boolean", "description": "Return parsed JSON document instead of raw text." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plan_log",
            "description": "Read recent date blocks from plan.txt (useful for weekly standups or changelogs).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": { "type": "integer", "minimum": 1, "default": 7, "description": "Number of recent days to include." },
                    "project": { "type": "string", "description": "Optional project name filter." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plan_done",
            "description": "Append a completed `* ` item under today's date in plan.txt (auto-sorted).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "message": { "type": "string", "description": "Completed milestone text." },
                    "project": { "type": "string", "description": "Optional target project subsection." },
                    "push": { "type": "boolean", "default": false, "description": "Immediately git commit and push plan.txt." }
                },
                "required": ["message"],
                "additionalProperties": false
            }
        },
        {
            "name": "plan_todo",
            "description": "Append an open `- ` item under today's date in plan.txt.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "message": { "type": "string", "description": "Open task or next-up item text." },
                    "project": { "type": "string", "description": "Optional target project subsection." },
                    "push": { "type": "boolean", "default": false, "description": "Immediately git commit and push plan.txt." }
                },
                "required": ["message"],
                "additionalProperties": false
            }
        },
        {
            "name": "plan_fix",
            "description": "Resolve a matching open `- ` item in place as `+ `, or append a standalone `+ ` fix under today's date.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "message": { "type": "string", "description": "Resolved item text (can match an existing `- ` item or append a note with ` — ...`)." },
                    "project": { "type": "string", "description": "Optional target project subsection." },
                    "push": { "type": "boolean", "default": false, "description": "Immediately git commit and push plan.txt." }
                },
                "required": ["message"],
                "additionalProperties": false
            }
        },
        {
            "name": "plan_note",
            "description": "Append a Carmack-style prose reflection note (no bullet prefix) under today's date.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "message": { "type": "string", "description": "Prose reflection note text." },
                    "project": { "type": "string", "description": "Optional target project subsection." },
                    "push": { "type": "boolean", "default": false, "description": "Immediately git commit and push plan.txt." }
                },
                "required": ["message"],
                "additionalProperties": false
            }
        },
        {
            "name": "plan_project",
            "description": "Switch to/create an active project (`name`) or rename an existing project (`rename` + optional `from`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Project title to switch to or create." },
                    "rename": { "type": "string", "description": "New project title when renaming." },
                    "from": { "type": "string", "description": "Existing project title to rename (defaults to active project)." },
                    "push": { "type": "boolean", "default": false, "description": "Immediately git commit and push plan.txt." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "plan_push",
            "description": "Stage, commit, and push plan.txt in its containing git repository.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "message": { "type": "string", "description": "Optional custom git commit message." }
                },
                "additionalProperties": false
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::scaffold_plan;
    use tempfile::tempdir;

    #[test]
    fn mcp_lifecycle_and_tool_calls_roundtrip() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let plan_path = dir.path().join("plan.txt");
        fs::write(
            &plan_path,
            scaffold_plan("alice", "Alice", Some("dotplan"), "2026-12-16"),
        )
        .unwrap();

        // 1. Initialize
        let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#;
        let init_res = handle_mcp_message(init_req, &cfg_path, Some(&plan_path)).unwrap();
        assert_eq!(init_res["result"]["serverInfo"]["name"], "dotplan");

        // 2. Notification produces no reply
        let notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert!(handle_mcp_message(notif, &cfg_path, Some(&plan_path)).is_none());

        // 3. List tools
        let list_req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let list_res = handle_mcp_message(list_req, &cfg_path, Some(&plan_path)).unwrap();
        let tools = list_res["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "plan_done"));
        assert!(tools.iter().any(|t| t["name"] == "plan_status"));

        // 4. Call plan_todo then plan_fix then plan_status
        let todo_req = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"plan_todo","arguments":{"message":"Add MCP server"}}}"#;
        let todo_res = handle_mcp_message(todo_req, &cfg_path, Some(&plan_path)).unwrap();
        assert_eq!(todo_res["result"]["isError"], false);

        let fix_req = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"plan_fix","arguments":{"message":"Add MCP server — shipped in v0.4"}}}"#;
        let fix_res = handle_mcp_message(fix_req, &cfg_path, Some(&plan_path)).unwrap();
        assert_eq!(fix_res["result"]["isError"], false);

        let status_req = r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"plan_status","arguments":{}}}"#;
        let status_res = handle_mcp_message(status_req, &cfg_path, Some(&plan_path)).unwrap();
        let status_text = status_res["result"]["content"][0]["text"].as_str().unwrap();
        let status_val: Value = serde_json::from_str(status_text).unwrap();
        assert_eq!(status_val["open_count"], 0);

        // 5. Resource read returns raw plan.txt containing resolved item
        let read_req = r#"{"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"dotplan://plan.txt"}}"#;
        let read_res = handle_mcp_message(read_req, &cfg_path, Some(&plan_path)).unwrap();
        let text = read_res["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(text.contains("+ Add MCP server — shipped in v0.4"));

        // 6. One-call plan_context tool + dotplan://context resource + dotplan_briefing prompt
        let ctx_req = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"plan_context","arguments":{"days":7}}}"#;
        let ctx_res = handle_mcp_message(ctx_req, &cfg_path, Some(&plan_path)).unwrap();
        assert_eq!(ctx_res["result"]["isError"], false);
        let ctx_text = ctx_res["result"]["content"][0]["text"].as_str().unwrap();
        assert!(ctx_text.contains("# .plan Session Handoff"));
        assert!(ctx_text.contains("Add MCP server"));

        let res_ctx = handle_mcp_message(
            r#"{"jsonrpc":"2.0","id":8,"method":"resources/read","params":{"uri":"dotplan://context"}}"#,
            &cfg_path,
            Some(&plan_path),
        )
        .unwrap();
        assert!(res_ctx["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("# .plan Session Handoff"));

        let prompt_res = handle_mcp_message(
            r#"{"jsonrpc":"2.0","id":9,"method":"prompts/get","params":{"name":"dotplan_briefing","arguments":{"days":7}}}"#,
            &cfg_path,
            Some(&plan_path),
        )
        .unwrap();
        assert!(prompt_res["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("dotplan session handoff"));
    }
}
