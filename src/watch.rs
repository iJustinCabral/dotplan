use crate::plan::{parse_document, parse_indexed_entries, parse_open_todos, EntryKind};
use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WatchFilterKind {
    Any,
    Done,
    Fix,
    Todo,
    Note,
}

impl WatchFilterKind {
    fn matches(self, kind: EntryKind) -> bool {
        match self {
            WatchFilterKind::Any => true,
            WatchFilterKind::Done => kind == EntryKind::Done,
            WatchFilterKind::Fix => kind == EntryKind::Fix,
            WatchFilterKind::Todo => kind == EntryKind::Todo,
            WatchFilterKind::Note => kind == EntryKind::Note,
        }
    }
}

#[derive(Debug, Clone, Args)]
pub struct WatchArgs {
    /// File (plan.txt) or directory (.plans/) to watch (defaults to configured plan_path)
    #[arg(long)]
    pub source: Option<PathBuf>,

    /// Only trigger on entries of this symbol kind
    #[arg(long, value_enum, default_value_t = WatchFilterKind::Any)]
    pub on: WatchFilterKind,

    /// Only trigger when an entry mentions this tag (e.g. "@claude"); may be repeated
    #[arg(long = "mention", short = 'm')]
    pub mentions: Vec<String>,

    /// HTTP(S) webhook URL to POST each matching event as JSON
    #[arg(long)]
    pub webhook: Option<String>,

    /// Shell command to execute on each matching event (receives JSON on stdin + DOTPLAN_EVENT_* env vars)
    #[arg(long)]
    pub exec: Option<String>,

    /// Poll interval in milliseconds
    #[arg(long, default_value_t = 500)]
    pub poll_ms: u64,

    /// Emit matching events as NDJSON on stdout (enabled automatically if --webhook and --exec are unset)
    #[arg(long)]
    pub json: bool,

    /// Emit existing matching entries on startup instead of only newly added/changed entries
    #[arg(long)]
    pub emit_existing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WatchEvent {
    pub timestamp: String,
    pub event: String,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub text: String,
    pub open_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct EntryKey {
    kind: &'static str,
    text: String,
}

#[derive(Debug, Clone)]
struct FileSnapshot {
    stamp: Option<(SystemTime, u64)>,
    content: String,
    keys: HashSet<EntryKey>,
}

pub struct PlanWatcher {
    source: PathBuf,
    is_dir: bool,
    on: WatchFilterKind,
    mentions_lower: Vec<String>,
    snapshots: HashMap<PathBuf, FileSnapshot>,
}

impl PlanWatcher {
    pub fn new(
        source: PathBuf,
        on: WatchFilterKind,
        mentions: &[String],
        emit_existing: bool,
    ) -> Result<(Self, Vec<WatchEvent>)> {
        if !source.exists() {
            return Err(anyhow!(
                "watch source does not exist: {}",
                source.display()
            ));
        }
        let is_dir = source.is_dir();
        let mentions_lower: Vec<String> = mentions
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let mut watcher = Self {
            source,
            is_dir,
            on,
            mentions_lower,
            snapshots: HashMap::new(),
        };

        let initial_events = watcher.scan_once(emit_existing)?;
        Ok((watcher, initial_events))
    }

    /// Poll the watched file or `.plans/` directory and return any newly added or changed matching events.
    pub fn poll(&mut self) -> Result<Vec<WatchEvent>> {
        self.scan_once(true)
    }

    fn scan_once(&mut self, emit: bool) -> Result<Vec<WatchEvent>> {
        let files = self.discover_files()?;
        let mut events = Vec::new();
        let live_set: HashSet<PathBuf> = files.iter().cloned().collect();
        self.snapshots.retain(|path, _| live_set.contains(path));

        for path in files {
            let stamp = file_stamp(&path);
            if let Some(prev) = self.snapshots.get(&path) {
                if stamp.is_some() && stamp == prev.stamp {
                    continue;
                }
            }

            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };

            if let Some(prev) = self.snapshots.get_mut(&path) {
                if prev.content == content {
                    prev.stamp = stamp;
                    continue;
                }
                let (new_keys, diff_events) = extract_events(
                    self.is_dir,
                    self.on,
                    &self.mentions_lower,
                    &path,
                    &content,
                    Some(&prev.keys),
                );
                prev.stamp = stamp;
                prev.content = content;
                prev.keys = new_keys;
                if emit {
                    events.extend(diff_events);
                }
            } else {
                let (new_keys, diff_events) = extract_events(
                    self.is_dir,
                    self.on,
                    &self.mentions_lower,
                    &path,
                    &content,
                    None,
                );
                self.snapshots.insert(
                    path,
                    FileSnapshot {
                        stamp,
                        content,
                        keys: new_keys,
                    },
                );
                if emit {
                    events.extend(diff_events);
                }
            }
        }

        Ok(events)
    }

    fn discover_files(&self) -> Result<Vec<PathBuf>> {
        if !self.is_dir {
            return Ok(vec![self.source.clone()]);
        }

        let mut out = Vec::new();
        for entry in fs::read_dir(&self.source)
            .with_context(|| format!("failed to read directory {}", self.source.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // Ignore hidden temp files (including atomic write siblings `.plan.txt.tmp-*`).
            if name.starts_with('.') {
                continue;
            }
            let ext_ok = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("plan"));
            if ext_ok {
                out.push(path);
            }
        }
        out.sort();
        Ok(out)
    }
}

fn extract_events(
    is_dir: bool,
    on: WatchFilterKind,
    mentions_lower: &[String],
    path: &Path,
    content: &str,
    previous_keys: Option<&HashSet<EntryKey>>,
) -> (HashSet<EntryKey>, Vec<WatchEvent>) {
    let indexed = parse_indexed_entries(content);
    let open_count = parse_open_todos(content).len();
    let doc = parse_document(content);
    let actor = if is_dir {
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
    } else {
        doc.login.clone()
    };

    let mut current_keys = HashSet::with_capacity(indexed.len());
    let mut events = Vec::new();
    let now = Utc::now().to_rfc3339();
    let file_str = path.display().to_string();

    for entry in indexed {
        let kind_str = kind_name(entry.kind);
        let key = EntryKey {
            kind: kind_str,
            text: entry.text.clone(),
        };
        let is_new = match previous_keys {
            Some(prev) => !prev.contains(&key),
            None => true,
        };
        current_keys.insert(key);

        if !is_new {
            continue;
        }
        if !on.matches(entry.kind) {
            continue;
        }
        if !matches_mentions(mentions_lower, &entry.text) {
            continue;
        }

        let effective_project = entry.project.or_else(|| doc.project.clone());
        events.push(WatchEvent {
            timestamp: now.clone(),
            event: "entry_added".to_string(),
            file: file_str.clone(),
            actor: actor.clone(),
            kind: kind_str.to_string(),
            date: entry.date,
            project: effective_project,
            text: entry.text,
            open_count,
        });
    }

    (current_keys, events)
}

fn matches_mentions(mentions_lower: &[String], text: &str) -> bool {
    if mentions_lower.is_empty() {
        return true;
    }
    let lower = text.to_lowercase();
    mentions_lower.iter().any(|m| lower.contains(m))
}

fn kind_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Done => "done",
        EntryKind::Fix => "fix",
        EntryKind::Todo => "todo",
        EntryKind::Note => "note",
    }
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

pub async fn run_watch(args: WatchArgs, resolved_source: PathBuf) -> Result<()> {
    let emit_stdout_json = args.json || (args.webhook.is_none() && args.exec.is_none());
    let poll_interval = Duration::from_millis(args.poll_ms.clamp(100, 60_000));

    if let Some(ref url) = args.webhook {
        let lower = url.to_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            return Err(anyhow!(
                "--webhook URL must start with http:// or https:// (got `{url}`)"
            ));
        }
    }

    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("dotplan-watch/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .context("failed to build HTTP client for webhook delivery")?;

    let (mut watcher, initial_events) =
        PlanWatcher::new(resolved_source.clone(), args.on, &args.mentions, args.emit_existing)?;

    eprintln!(
        ">. dotplan watch: monitoring {} (poll {}ms, on={:?}{})",
        resolved_source.display(),
        poll_interval.as_millis(),
        args.on,
        if args.mentions.is_empty() {
            String::new()
        } else {
            format!(", mention={}", args.mentions.join(","))
        }
    );

    for ev in initial_events {
        dispatch_event(&ev, emit_stdout_json, args.webhook.as_deref(), args.exec.as_deref(), &http_client).await;
    }

    let mut ticker = tokio::time::interval(poll_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Consume the immediate first tick so we wait one interval before polling again.
    ticker.tick().await;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                eprintln!(">. dotplan watch: stopped.");
                break;
            }
            _ = ticker.tick() => {
                match watcher.poll() {
                    Ok(events) => {
                        for ev in events {
                            dispatch_event(
                                &ev,
                                emit_stdout_json,
                                args.webhook.as_deref(),
                                args.exec.as_deref(),
                                &http_client,
                            ).await;
                        }
                    }
                    Err(err) => {
                        eprintln!("dotplan watch warning: {err:#}");
                    }
                }
            }
        }
    }

    Ok(())
}

async fn dispatch_event(
    event: &WatchEvent,
    emit_stdout_json: bool,
    webhook: Option<&str>,
    exec_cmd: Option<&str>,
    http_client: &reqwest::Client,
) {
    let json_line = match serde_json::to_string(event) {
        Ok(j) => j,
        Err(err) => {
            eprintln!("dotplan watch: failed to serialize event: {err}");
            return;
        }
    };

    if emit_stdout_json {
        println!("{json_line}");
    }

    if let Some(url) = webhook {
        match http_client
            .post(url)
            .header("Content-Type", "application/json")
            .body(json_line.clone())
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {}
            Ok(resp) => {
                eprintln!(
                    "dotplan watch: webhook {} returned HTTP {}",
                    url,
                    resp.status()
                );
            }
            Err(err) => {
                eprintln!("dotplan watch: webhook {} failed: {err}", url);
            }
        }
    }

    if let Some(cmd_str) = exec_cmd {
        if let Err(err) = run_exec_hook(cmd_str, event, &json_line) {
            eprintln!("dotplan watch: --exec failed: {err:#}");
        }
    }
}

pub fn run_exec_hook(cmd_str: &str, event: &WatchEvent, json_line: &str) -> Result<()> {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd_str]);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", cmd_str]);
        c
    };

    cmd.stdin(Stdio::piped())
        .env("DOTPLAN_EVENT_FILE", &event.file)
        .env("DOTPLAN_EVENT_KIND", &event.kind)
        .env("DOTPLAN_EVENT_TEXT", &event.text)
        .env("DOTPLAN_EVENT_OPEN_COUNT", event.open_count.to_string());

    if let Some(ref actor) = event.actor {
        cmd.env("DOTPLAN_EVENT_ACTOR", actor);
    }
    if let Some(ref date) = event.date {
        cmd.env("DOTPLAN_EVENT_DATE", date);
    }
    if let Some(ref project) = event.project {
        cmd.env("DOTPLAN_EVENT_PROJECT", project);
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn command `{cmd_str}`"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{json_line}");
    }
    let status = child.wait().context("failed waiting for --exec command")?;
    if !status.success() {
        return Err(anyhow!("command exited with {status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::write_file_atomic;
    use tempfile::tempdir;

    #[test]
    fn watches_single_file_diffs_and_filters_by_kind_and_mention() {
        let dir = tempdir().unwrap();
        let plan_path = dir.path().join("plan.txt");
        write_file_atomic(
            &plan_path,
            "Login: justin\nProject: Bench\nUpdated: 2026-12-26\n\nPlan:\n[2026-12-26]\n* Initial setup\n",
        )
        .unwrap();

        let (mut watcher, initial) = PlanWatcher::new(
            plan_path.clone(),
            WatchFilterKind::Todo,
            &["@claude".to_string()],
            false,
        )
        .unwrap();
        assert!(initial.is_empty());

        // Add a note for @grok and a done item — @claude watcher stays asleep!
        write_file_atomic(
            &plan_path,
            "Login: justin\nProject: Bench\nUpdated: 2026-12-26\n\nPlan:\n[2026-12-26]\n* Initial setup\n* @claude already shipped\n- @grok check latency\n",
        )
        .unwrap();
        assert!(watcher.poll().unwrap().is_empty());

        // Now drop an open `- ` task addressed to @claude — wakes cleanly!
        write_file_atomic(
            &plan_path,
            "Login: justin\nProject: Bench\nUpdated: 2026-12-26\n\nPlan:\n[2026-12-26]\n* Initial setup\n* @claude already shipped\n- @grok check latency\n- @claude audit Blue patch harness\n",
        )
        .unwrap();
        let events = watcher.poll().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "todo");
        assert_eq!(events[0].actor.as_deref(), Some("justin"));
        assert_eq!(events[0].text, "@claude audit Blue patch harness");
        assert_eq!(events[0].open_count, 2);

        // Polling again with no file change emits nothing.
        assert!(watcher.poll().unwrap().is_empty());
    }

    #[test]
    fn watches_multi_agent_plans_directory_and_detects_new_agent_files() {
        let dir = tempdir().unwrap();
        let plans_dir = dir.path().join(".plans");
        fs::create_dir_all(&plans_dir).unwrap();
        write_file_atomic(
            &plans_dir.join("justin.txt"),
            "Login: justin\nProject: Swarm\nUpdated: 2026-12-26\n\nPlan:\n[2026-12-26]\n* Started hub\n",
        )
        .unwrap();

        let (mut watcher, initial) =
            PlanWatcher::new(plans_dir.clone(), WatchFilterKind::Any, &[], false).unwrap();
        assert!(initial.is_empty());

        // A new agent drops its own file `claude.txt` into `.plans/`!
        write_file_atomic(
            &plans_dir.join("claude.txt"),
            "Login: claude\nProject: Swarm\nUpdated: 2026-12-26\n\nPlan:\n[2026-12-26]\n+ Fixed SSRF harness timeout\n",
        )
        .unwrap();

        let events = watcher.poll().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].actor.as_deref(), Some("claude"));
        assert_eq!(events[0].kind, "fix");
        assert_eq!(events[0].text, "Fixed SSRF harness timeout");
    }

    #[cfg(not(windows))]
    #[test]
    fn exec_hook_passes_json_stdin_and_env_vars() {
        let dir = tempdir().unwrap();
        let out_file = dir.path().join("hook_out.txt");
        let ev = WatchEvent {
            timestamp: "2026-12-26T14:00:00Z".to_string(),
            event: "entry_added".to_string(),
            file: "/tmp/plan.txt".to_string(),
            actor: Some("justin".to_string()),
            kind: "todo".to_string(),
            date: Some("2026-12-26".to_string()),
            project: Some("Workbench".to_string()),
            text: "@claude test hook".to_string(),
            open_count: 1,
        };
        let json_line = serde_json::to_string(&ev).unwrap();
        let cmd = format!(
            "printf '%s|%s|' \"$DOTPLAN_EVENT_KIND\" \"$DOTPLAN_EVENT_TEXT\" > \"{}\" && cat >> \"{}\"",
            out_file.display(),
            out_file.display()
        );
        run_exec_hook(&cmd, &ev, &json_line).unwrap();

        let captured = fs::read_to_string(&out_file).unwrap();
        assert!(captured.starts_with("todo|@claude test hook|"));
        assert!(captured.contains("\"actor\":\"justin\""));
    }
}
