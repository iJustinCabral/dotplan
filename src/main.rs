mod card;
mod completions;
mod config;
mod git;
mod mcp;
mod plan;
mod server;
mod tui_editor;
mod watch;

use anyhow::{anyhow, Context, Result};
use card::{render_plan_card_png, resolve_card_date, CardOptions, CardTheme};
use chrono::{Duration as ChronoDuration, Local};
use clap::{Args, Parser, Subcommand};
use completions::{render_completion_script, ShellKind};
use config::{
    absolutize, default_config_path, default_plan_path, discover_local_config, expand_tilde,
    write_file_atomic, Config, PlanLock, UndoSnapshot, DEFAULT_COMMIT_PREFIX,
};
use dialoguer::{Input, MultiSelect, Select};
use plan::{
    active_project, add_entry_for_project, amend_entry, build_context_brief, carry_todos_to_today,
    filter_log_sections, list_projects, parse_document, parse_open_todos, remove_entry_at_line,
    rename_project, render_context_brief, render_log_text, render_rss_feed, resolve_or_add_fix,
    resolve_todo_at_line, scaffold_plan, update_project, EntryKind,
};
use serde::Serialize;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

#[derive(Debug, Parser)]
#[command(
    name = "dotplan",
    version,
    about = "Low-friction CLI and read-only SSH server for Carmack-style plain-text .plan files",
    propagate_version = true
)]
struct Cli {
    /// Path to config file (defaults to ~/.config/dotplan/config.toml)
    #[arg(long, global = true, env = "DOTPLAN_CONFIG")]
    config: Option<PathBuf>,

    /// Override path to plan.txt (also used by `dotplan init`)
    #[arg(long, global = true, env = "DOTPLAN_PLAN_PATH")]
    plan_path: Option<PathBuf>,

    /// Subcommand to run (omit in an interactive terminal to open the daily .plan TUI studio)
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Initialize ~/.config/dotplan/config.toml and optionally scaffold plan.txt
    Init(InitArgs),

    /// Append a completed item (* ) under today's date
    #[command(alias = "d")]
    Done(EntryArgs),

    /// Append an open / broken / next-up item (- ) under today's date
    #[command(alias = "t")]
    Todo(EntryArgs),

    /// Resolve an open item (+ ) in place, or log a standalone fix
    #[command(alias = "f")]
    Fix(FixArgs),

    /// Append a Carmack-style prose reflection note under today's date
    #[command(alias = "n")]
    Note(EntryArgs),

    /// Replace the text of the most recently written entry (preserving its prefix)
    Amend(AmendArgs),

    /// Restore plan.txt to its exact state before the last dotplan write (run again to redo)
    Undo,

    /// Carry older unfinished (- ) items forward into today's date block
    Carry(CarryArgs),

    /// Remove an obsolete open (- ) item from plan.txt
    Drop(DropArgs),

    /// Switch, create, list, or rename projects (interactive picker if no args)
    #[command(alias = "p")]
    Project(ProjectArgs),

    /// Open plan.txt in $EDITOR (fallback: vi)
    Edit,

    /// Print a compact summary of the active project, last update, and open `- ` items
    #[command(alias = "s")]
    Status(StatusArgs),

    /// Print a token-efficient session handoff brief (for fresh AI agents or daily catch-up)
    #[command(alias = "ctx")]
    Context(ContextArgs),

    /// Filter recent date blocks (useful for weekly standups and changelogs)
    #[command(alias = "l")]
    Log(LogArgs),

    /// Export plan.txt date sections as an RSS 2.0 XML feed
    Rss(RssArgs),

    /// Export a 16:9 CRT recap card PNG from plan.txt (great for X & Discord)
    Card(CardArgs),

    /// Inspect recent Git commits and promote selected milestones into plan.txt
    #[command(name = "from-git")]
    FromGit(FromGitArgs),

    /// Print plan.txt verbatim (or structured JSON with --json)
    Show(ShowArgs),

    /// Stage, commit, and push plan.txt via system git
    Push(PushArgs),

    /// Check config, plan.txt health, status_file, and git remote readiness
    Doctor(DoctorArgs),

    /// Generate shell completion scripts (with dynamic project completion)
    Completions(CompletionsArgs),

    /// Run built-in local Model Context Protocol (MCP) server over stdio
    Mcp,

    /// Watch plan.txt or a .plans/ folder for new entries and trigger webhooks, commands, or NDJSON
    Watch(watch::WatchArgs),

    /// Start the read-only SSH server serving plan.txt
    Serve(server::ServeArgs),
}

#[derive(Debug, Default, Args)]
struct InitArgs {
    /// Optional path to a 1-line status file updated by `dotplan project`
    #[arg(long)]
    status_file: Option<PathBuf>,

    /// Default commit message prefix for `dotplan push`
    #[arg(long)]
    commit_prefix: Option<String>,

    /// Login username used when scaffolding a new plan.txt
    #[arg(long)]
    login: Option<String>,

    /// Display name used when scaffolding a new plan.txt
    #[arg(long)]
    name: Option<String>,

    /// Initial project name used when scaffolding a new plan.txt
    #[arg(long)]
    project: Option<String>,

    /// Run non-interactively, accepting defaults for omitted fields
    #[arg(long, short = 'y')]
    yes: bool,
}

#[derive(Debug, Args)]
struct EntryArgs {
    /// Entry message text (pass `-` to read from stdin)
    message: String,

    /// Write this entry under a specific project instead of the active Project: header
    #[arg(short = 'P', long)]
    project: Option<String>,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct AmendArgs {
    /// Replacement text for the last written entry (pass `-` to read from stdin)
    message: String,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct CarryArgs {
    /// Carry all older open `- ` items non-interactively
    #[arg(long)]
    all: bool,

    /// Filter carried items by project name
    #[arg(short = 'P', long)]
    project: Option<String>,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct DropArgs {
    /// Text matching an open `- ` item to remove (omit to choose interactively)
    message: Option<String>,

    /// Restrict match/picker to a specific project
    #[arg(short = 'P', long)]
    project: Option<String>,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct DoctorArgs {
    /// Output diagnostic checks as structured JSON
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct CompletionsArgs {
    /// Target shell (zsh, bash, or fish)
    shell: ShellKind,
}

#[derive(Debug, Args)]
struct FixArgs {
    /// Resolved item text (omit to choose interactively from open `- ` items)
    message: Option<String>,

    /// Target a specific project when matching/logging the fix
    #[arg(short = 'P', long)]
    project: Option<String>,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct ProjectArgs {
    /// Project name to switch to or create (omit to choose interactively)
    name: Option<String>,

    /// Rename an existing project title to this new name
    #[arg(long)]
    rename: Option<String>,

    /// Existing project title to rename (defaults to the active project; used with --rename)
    #[arg(long)]
    from: Option<String>,

    /// List all known projects in plan.txt
    #[arg(long)]
    list: bool,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct StatusArgs {
    /// Output structured JSON summary
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct ContextArgs {
    /// Include recent log entries & decisions from the last N days
    #[arg(long, short = 'd', default_value_t = 7)]
    days: u32,

    /// Optional project filter
    #[arg(long, short = 'P')]
    project: Option<String>,

    /// Output structured JSON instead of a Markdown handoff brief
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct LogArgs {
    /// Include entries from the last N days (inclusive of today)
    #[arg(long, short = 'd', default_value_t = 7)]
    days: u32,

    /// Optional project filter
    #[arg(long, short = 'P')]
    project: Option<String>,

    /// Output filtered sections as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct RssArgs {
    /// Public URL for the feed channel (e.g. https://example.com/plan.txt)
    #[arg(long)]
    link: String,

    /// Optional feed title (defaults to "<Name> — .plan")
    #[arg(long)]
    title: Option<String>,

    /// Maximum number of recent date sections to include
    #[arg(long, default_value_t = 20)]
    limit: usize,

    /// Optional output file path (prints XML to stdout if omitted)
    #[arg(long, short = 'o')]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct CardArgs {
    /// Target date section YYYY-MM-DD (defaults to latest date block in plan.txt)
    #[arg(long)]
    date: Option<String>,

    /// Optional project filter
    #[arg(short = 'P', long)]
    project: Option<String>,

    /// CRT phosphor color theme (green, amber, or ice; defaults to config card_theme or green)
    #[arg(long, value_enum)]
    theme: Option<CardTheme>,

    /// Footer SSH handle / URL stamp (e.g. "ssh justin@plan.bytescience.org")
    #[arg(long)]
    handle: Option<String>,

    /// Disable subtle CRT scanlines inside the terminal glass
    #[arg(long)]
    no_crt: bool,

    /// Output PNG file path (defaults to ./dotplan-<date>.png)
    #[arg(short = 'o', long)]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct FromGitArgs {
    /// Filter commits since a git date spec (e.g. "today", "24 hours ago", "2026-12-20")
    #[arg(long)]
    since: Option<String>,

    /// Maximum number of recent commits to inspect
    #[arg(long, default_value_t = 12)]
    limit: usize,

    /// Git repository directory to inspect (defaults to current working directory)
    #[arg(long)]
    repo: Option<PathBuf>,

    /// Target a specific project subsection in plan.txt
    #[arg(short = 'P', long)]
    project: Option<String>,

    /// Log imported commits as `+ ` fixes instead of `* ` completed items
    #[arg(long)]
    fix: bool,

    /// Non-interactively import all listed commits
    #[arg(long)]
    all: bool,

    /// Print candidate commits as JSON without modifying plan.txt
    #[arg(long)]
    json: bool,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct ShowArgs {
    /// Output structured JSON instead of raw plan.txt
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct PushArgs {
    /// Optional custom commit message (defaults to "<commit_prefix> update YYYY-MM-DD")
    #[arg(short = 'm', long)]
    message: Option<String>,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let plan_override = cli.plan_path.as_deref().map(expand_tilde);

    match cli.command {
        None => {
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                return Err(anyhow!(
                    "stdin/stdout is not a TTY; pass an explicit subcommand (e.g. `dotplan status`, `dotplan done \"<msg>\"`, or `dotplan --help`)"
                ));
            }
            let config_path = resolve_config_path(cli.config.as_deref())?;
            if plan_override.is_none() && !config_path.exists() {
                println!(">. dotplan — first-time setup");
                println!("Press Enter to accept defaults (this creates your config & starter plan.txt):\n");
                cmd_init(&config_path, None, InitArgs::default())?;
                println!();
            }
            let cfg = load_effective_config(&config_path, plan_override)?;
            tui_editor::run_daily_tui(&config_path, cfg)
        }
        Some(Commands::Serve(args)) => cmd_serve(cli.config.as_deref(), plan_override, args),
        Some(Commands::Watch(args)) => cmd_watch(cli.config.as_deref(), plan_override, args),
        Some(Commands::Completions(args)) => {
            print!("{}", render_completion_script(args.shell));
            Ok(())
        }
        Some(cmd) => {
            let config_path = resolve_config_path(cli.config.as_deref())?;
            match cmd {
                Commands::Init(args) => cmd_init(&config_path, plan_override, args),
                Commands::Done(args) => cmd_add_entry(
                    &config_path,
                    plan_override,
                    EntryKind::Done,
                    &args.message,
                    args.project.as_deref(),
                    args.push,
                ),
                Commands::Todo(args) => cmd_add_entry(
                    &config_path,
                    plan_override,
                    EntryKind::Todo,
                    &args.message,
                    args.project.as_deref(),
                    args.push,
                ),
                Commands::Note(args) => cmd_add_entry(
                    &config_path,
                    plan_override,
                    EntryKind::Note,
                    &args.message,
                    args.project.as_deref(),
                    args.push,
                ),
                Commands::Fix(args) => cmd_fix(&config_path, plan_override, args),
                Commands::Amend(args) => cmd_amend(&config_path, plan_override, args),
                Commands::Undo => cmd_undo(&config_path, plan_override),
                Commands::Carry(args) => cmd_carry(&config_path, plan_override, args),
                Commands::Drop(args) => cmd_drop(&config_path, plan_override, args),
                Commands::Project(args) => cmd_project(&config_path, plan_override, args),
                Commands::Edit => cmd_edit(&config_path, plan_override),
                Commands::Status(args) => cmd_status(&config_path, plan_override, args),
                Commands::Context(args) => cmd_context(&config_path, plan_override, args),
                Commands::Log(args) => cmd_log(&config_path, plan_override, args),
                Commands::Rss(args) => cmd_rss(&config_path, plan_override, args),
                Commands::Card(args) => cmd_card(&config_path, plan_override, args),
                Commands::FromGit(args) => cmd_from_git(&config_path, plan_override, args),
                Commands::Show(args) => cmd_show(&config_path, plan_override, args),
                Commands::Push(args) => {
                    cmd_push(&config_path, plan_override, args.message.as_deref())
                }
                Commands::Doctor(args) => cmd_doctor(&config_path, plan_override, args),
                Commands::Mcp => mcp::run_mcp(&config_path, plan_override),
                Commands::Serve(_) | Commands::Watch(_) | Commands::Completions(_) => unreachable!(),
            }
        }
    }
}

fn resolve_config_path(explicit: Option<&Path>) -> Result<PathBuf> {
    match explicit {
        Some(path) => Ok(expand_tilde(path)),
        None => {
            if let Some(local) = discover_local_config() {
                Ok(local)
            } else {
                default_config_path()
            }
        }
    }
}

fn resolve_message_input(raw: &str) -> Result<String> {
    let text = if raw == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .context("failed to read entry message from stdin")?;
        buf
    } else {
        raw.to_string()
    };
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return Err(anyhow!("entry message cannot be empty"));
    }
    Ok(trimmed)
}

fn load_effective_config(config_path: &Path, plan_override: Option<PathBuf>) -> Result<Config> {
    match Config::load(config_path) {
        Ok(mut cfg) => {
            if let Some(plan_path) = plan_override {
                cfg.plan_path = plan_path;
            }
            Ok(cfg)
        }
        Err(err) => {
            if let Some(plan_path) = plan_override {
                Ok(Config {
                    plan_path,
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

fn today_iso() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

fn cmd_init(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: InitArgs,
) -> Result<()> {
    let existing = Config::load(config_path).ok();
    let has_flags = args.yes
        || plan_override.is_some()
        || args.status_file.is_some()
        || args.commit_prefix.is_some()
        || args.login.is_some()
        || args.name.is_some()
        || args.project.is_some();

    let is_tty = io::stdin().is_terminal();
    let non_interactive = has_flags || !is_tty;

    if !is_tty && !args.yes && plan_override.is_none() {
        return Err(anyhow!(
            "stdin is not a TTY; run non-interactively with flags, e.g.:\n  dotplan init --plan-path /path/to/plan.txt --login <user> --name \"<Name>\" --yes"
        ));
    }

    let plan_path = if let Some(path) = plan_override {
        absolutize(&path)?
    } else if non_interactive {
        let fallback = existing
            .as_ref()
            .map(|c| c.plan_path.clone())
            .unwrap_or_else(default_plan_path);
        absolutize(&fallback)?
    } else {
        let default_str = existing
            .as_ref()
            .map(|c| c.plan_path.display().to_string())
            .unwrap_or_else(|| default_plan_path().display().to_string());
        let entered: String = Input::new()
            .with_prompt("Where should plan.txt live?")
            .default(default_str)
            .interact_text()
            .context("failed to read plan_path")?;
        absolutize(Path::new(entered.trim()))?
    };

    let status_file = if let Some(path) = args.status_file {
        Some(absolutize(&path)?)
    } else if non_interactive {
        existing.as_ref().and_then(|c| c.status_file.clone())
    } else {
        let default_str = existing
            .as_ref()
            .and_then(|c| c.status_file.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let entered: String = Input::new()
            .with_prompt("Optional 1-line status file path (leave blank to skip)")
            .default(default_str)
            .allow_empty(true)
            .interact_text()
            .context("failed to read status_file")?;
        let trimmed = entered.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(absolutize(Path::new(trimmed))?)
        }
    };

    let commit_prefix = if let Some(prefix) = args.commit_prefix {
        prefix
    } else if non_interactive {
        existing
            .as_ref()
            .map(|c| c.commit_prefix.clone())
            .unwrap_or_else(|| DEFAULT_COMMIT_PREFIX.to_string())
    } else {
        let default_prefix = existing
            .as_ref()
            .map(|c| c.commit_prefix.clone())
            .unwrap_or_else(|| DEFAULT_COMMIT_PREFIX.to_string());
        Input::new()
            .with_prompt("Git commit message prefix")
            .default(default_prefix)
            .interact_text()
            .context("failed to read commit_prefix")?
    };

    let cfg = Config {
        plan_path: plan_path.clone(),
        status_file,
        commit_prefix,
        card_handle: existing.as_ref().and_then(|c| c.card_handle.clone()),
        card_theme: existing.as_ref().and_then(|c| c.card_theme.clone()),
    };
    cfg.save(config_path)?;
    println!("Wrote config to {}", config_path.display());

    if !plan_path.exists() {
        let default_login = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "user".to_string());

        let (login, name, project) = if non_interactive {
            (
                args.login.unwrap_or(default_login),
                args.name.unwrap_or_default(),
                args.project,
            )
        } else {
            let login: String = Input::new()
                .with_prompt("Login username for plan.txt header")
                .default(default_login)
                .interact_text()
                .context("failed to read login")?;
            let name: String = Input::new()
                .with_prompt("Display name for plan.txt header (optional)")
                .allow_empty(true)
                .interact_text()
                .context("failed to read name")?;
            let project: String = Input::new()
                .with_prompt("Initial project name (optional)")
                .allow_empty(true)
                .interact_text()
                .context("failed to read project")?;
            let project = if project.trim().is_empty() {
                None
            } else {
                Some(project)
            };
            (login, name, project)
        };

        if let Some(parent) = plan_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create directory {}", parent.display())
                })?;
            }
        }

        let starter = scaffold_plan(&login, &name, project.as_deref(), &today_iso());
        write_file_atomic(&plan_path, &starter)
            .with_context(|| format!("failed to write starter plan at {}", plan_path.display()))?;
        println!("Your .plan file lives at: {}", plan_path.display());
    } else {
        println!("Using existing .plan file: {}", plan_path.display());
    }

    Ok(())
}

fn read_plan(plan_path: &Path) -> Result<String> {
    fs::read_to_string(plan_path).with_context(|| {
        format!(
            "failed to read plan file at {} (run `dotplan init` to create one)",
            plan_path.display()
        )
    })
}

fn write_plan_with_undo(
    config_path: &Path,
    plan_path: &Path,
    previous: &str,
    content: &str,
    last_entry_line: Option<String>,
) -> Result<()> {
    let snapshot = UndoSnapshot {
        plan_path: plan_path.to_path_buf(),
        previous_content: previous.to_string(),
        last_entry_line,
    };
    let _ = snapshot.save(config_path);
    write_file_atomic(plan_path, content)
        .with_context(|| format!("failed to write plan file at {}", plan_path.display()))
}

fn write_status_file(cfg: &Config, project_name: &str) -> Result<()> {
    if let Some(status_path) = &cfg.status_file {
        write_file_atomic(status_path, &format!("NOW: {}\n", project_name)).with_context(|| {
            format!("failed to write status file at {}", status_path.display())
        })?;
    }
    Ok(())
}

fn cmd_add_entry(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    kind: EntryKind,
    message: &str,
    target_project: Option<&str>,
    push: bool,
) -> Result<()> {
    let trimmed = resolve_message_input(message)?;

    let cfg = load_effective_config(config_path, plan_override)?;
    let _lock = PlanLock::acquire(&cfg.plan_path)?;
    let existing = read_plan(&cfg.plan_path)?;
    let today = today_iso();
    let updated = add_entry_for_project(&existing, kind, &trimmed, &today, target_project);
    let entry_line = format!("{}{}", kind.prefix(), trimmed);
    write_plan_with_undo(
        config_path,
        &cfg.plan_path,
        &existing,
        &updated,
        Some(entry_line.clone()),
    )?;
    drop(_lock);

    println!("{entry_line}");

    if push {
        let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
        println!("Pushed ({})", res.commit_message);
    }

    Ok(())
}

fn cmd_amend(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: AmendArgs,
) -> Result<()> {
    let trimmed = resolve_message_input(&args.message)?;
    let cfg = load_effective_config(config_path, plan_override)?;
    let _lock = PlanLock::acquire(&cfg.plan_path)?;
    let existing = read_plan(&cfg.plan_path)?;
    let today = today_iso();

    let target_line = UndoSnapshot::load(config_path)
        .filter(|snap| snap.plan_path == cfg.plan_path)
        .and_then(|snap| snap.last_entry_line);

    let (updated, new_line) =
        amend_entry(&existing, target_line.as_deref(), &trimmed, &today)
            .map_err(|msg| anyhow!(msg))?;

    write_plan_with_undo(
        config_path,
        &cfg.plan_path,
        &existing,
        &updated,
        Some(new_line.clone()),
    )?;
    drop(_lock);

    println!("{new_line}");

    if args.push {
        let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
        println!("Pushed ({})", res.commit_message);
    }

    Ok(())
}

fn cmd_undo(config_path: &Path, plan_override: Option<PathBuf>) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let snapshot = UndoSnapshot::load(config_path).ok_or_else(|| {
        anyhow!("no undo snapshot found (nothing written by dotplan yet)")
    })?;

    if snapshot.plan_path != cfg.plan_path {
        return Err(anyhow!(
            "last undo snapshot belongs to {}, not {}",
            snapshot.plan_path.display(),
            cfg.plan_path.display()
        ));
    }

    let _lock = PlanLock::acquire(&cfg.plan_path)?;
    let current = read_plan(&cfg.plan_path)?;
    write_plan_with_undo(
        config_path,
        &cfg.plan_path,
        &current,
        &snapshot.previous_content,
        None,
    )?;
    drop(_lock);
    println!("Restored {} to previous state", cfg.plan_path.display());
    Ok(())
}

fn cmd_carry(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: CarryArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let existing = read_plan(&cfg.plan_path)?;
    let today = today_iso();

    let mut older: Vec<_> = parse_open_todos(&existing)
        .into_iter()
        .filter(|item| item.date.as_deref().is_some_and(|d| d < today.as_str()))
        .collect();

    if let Some(proj_filter) = args
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        older.retain(|item| {
            item.project
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(proj_filter))
        });
    }

    if older.is_empty() {
        println!("(no older open `- ` items to carry forward)");
        return Ok(());
    }

    let selected_indices: Vec<usize> = if args.all {
        older.iter().map(|i| i.line_index).collect()
    } else if !io::stdin().is_terminal() {
        return Err(anyhow!(
            "stdin is not a TTY; pass `--all` to carry all older open items non-interactively: `dotplan carry --all`"
        ));
    } else {
        let labels: Vec<String> = older
            .iter()
            .map(|item| match (&item.date, &item.project) {
                (Some(date), Some(proj)) => format!("[{} · {}] {}", date, proj, item.text),
                (Some(date), None) => format!("[{}] {}", date, item.text),
                (None, Some(proj)) => format!("[{}] {}", proj, item.text),
                (None, None) => item.text.clone(),
            })
            .collect();
        let defaults = vec![true; labels.len()];
        let chosen = MultiSelect::new()
            .with_prompt("Select older open `- ` items to carry into today (Space to toggle, Enter to confirm)")
            .items(&labels)
            .defaults(&defaults)
            .interact()
            .context("failed to read carry selection")?;

        if chosen.is_empty() {
            println!("No items carried.");
            return Ok(());
        }
        chosen.into_iter().map(|idx| older[idx].line_index).collect()
    };

    let count = selected_indices.len();
    let updated = carry_todos_to_today(&existing, &selected_indices, &today);
    write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
    println!(
        "Carried {} open item{} into [{}]",
        count,
        if count == 1 { "" } else { "s" },
        today
    );

    if args.push {
        let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
        println!("Pushed ({})", res.commit_message);
    }

    Ok(())
}

fn cmd_drop(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: DropArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let existing = read_plan(&cfg.plan_path)?;
    let today = today_iso();

    let mut open = parse_open_todos(&existing);
    if let Some(proj_filter) = args
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        open.retain(|item| {
            item.project
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(proj_filter))
        });
    }

    if open.is_empty() {
        return Err(anyhow!("no open `- ` items found in {}", cfg.plan_path.display()));
    }

    let chosen = if let Some(query) = args.message {
        let needle = query.trim();
        if needle.is_empty() {
            return Err(anyhow!("drop match text cannot be empty"));
        }
        let needle_lower = needle.to_ascii_lowercase();
        let exact: Vec<_> = open
            .iter()
            .filter(|i| i.text.eq_ignore_ascii_case(needle))
            .collect();
        if exact.len() == 1 {
            exact[0].clone()
        } else {
            let partial: Vec<_> = open
                .iter()
                .filter(|i| i.text.to_ascii_lowercase().contains(&needle_lower))
                .collect();
            match partial.len() {
                0 => return Err(anyhow!("no open `- ` item matched `{needle}`")),
                1 => partial[0].clone(),
                n => {
                    let preview: Vec<String> = partial
                        .iter()
                        .take(5)
                        .map(|i| format!("  - {}", i.text))
                        .collect();
                    return Err(anyhow!(
                        "{n} open items matched `{needle}`; be more specific:\n{}",
                        preview.join("\n")
                    ));
                }
            }
        }
    } else if !io::stdin().is_terminal() {
        return Err(anyhow!(
            "stdin is not a TTY; pass match text explicitly: `dotplan drop \"<text>\"`"
        ));
    } else {
        let labels: Vec<String> = open
            .iter()
            .map(|item| match (&item.date, &item.project) {
                (Some(date), Some(proj)) => format!("[{} · {}] {}", date, proj, item.text),
                (Some(date), None) => format!("[{}] {}", date, item.text),
                (None, Some(proj)) => format!("[{}] {}", proj, item.text),
                (None, None) => item.text.clone(),
            })
            .collect();
        let selection = Select::new()
            .with_prompt("Select open `- ` item to drop")
            .items(&labels)
            .default(0)
            .interact()
            .context("failed to read drop selection")?;
        open[selection].clone()
    };

    let updated = remove_entry_at_line(&existing, chosen.line_index, &today);
    write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
    println!("Dropped: - {}", chosen.text);

    if args.push {
        let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
        println!("Pushed ({})", res.commit_message);
    }

    Ok(())
}

fn cmd_fix(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: FixArgs,
) -> Result<()> {
    if let Some(message) = args.message {
        let trimmed = message.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("entry message cannot be empty"));
        }

        let cfg = load_effective_config(config_path, plan_override)?;
        let existing = read_plan(&cfg.plan_path)?;
        let today = today_iso();
        let updated = resolve_or_add_fix(&existing, trimmed, &today, args.project.as_deref());
        let entry_line = format!("+ {}", trimmed);
        write_plan_with_undo(
            config_path,
            &cfg.plan_path,
            &existing,
            &updated,
            Some(entry_line.clone()),
        )?;
        println!("{entry_line}");

        if args.push {
            let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
            println!("Pushed ({})", res.commit_message);
        }
        return Ok(());
    }

    if !io::stdin().is_terminal() {
        return Err(anyhow!(
            "stdin is not a TTY; pass a message explicitly: `dotplan fix \"<message>\"`"
        ));
    }

    let cfg = load_effective_config(config_path, plan_override)?;
    let existing = read_plan(&cfg.plan_path)?;
    let mut open = parse_open_todos(&existing);

    if let Some(proj_filter) = args.project.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        open.retain(|item| {
            item.project
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(proj_filter))
        });
    }

    if open.is_empty() {
        return Err(anyhow!(
            "no open `- ` items found in {}; pass a message explicitly: `dotplan fix \"<message>\"`",
            cfg.plan_path.display()
        ));
    }

    let labels: Vec<String> = open
        .iter()
        .map(|item| match (&item.date, &item.project) {
            (Some(date), Some(proj)) => format!("[{} · {}] {}", date, proj, item.text),
            (Some(date), None) => format!("[{}] {}", date, item.text),
            (None, Some(proj)) => format!("[{}] {}", proj, item.text),
            (None, None) => item.text.clone(),
        })
        .collect();

    let selection = Select::new()
        .with_prompt("Select open item to resolve")
        .items(&labels)
        .default(0)
        .interact()
        .context("failed to read selection")?;

    let note: String = Input::new()
        .with_prompt("Optional resolution note (leave blank for none)")
        .allow_empty(true)
        .interact_text()
        .context("failed to read resolution note")?;

    let chosen = &open[selection].text;
    let final_msg = if note.trim().is_empty() {
        chosen.clone()
    } else {
        format!("{} — {}", chosen, note.trim())
    };

    let today = today_iso();
    let updated = resolve_todo_at_line(&existing, open[selection].line_index, &final_msg, &today);
    let entry_line = format!("+ {}", final_msg);
    write_plan_with_undo(
        config_path,
        &cfg.plan_path,
        &existing,
        &updated,
        Some(entry_line.clone()),
    )?;
    println!("{entry_line}");

    if args.push {
        let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
        println!("Pushed ({})", res.commit_message);
    }

    Ok(())
}

fn cmd_project(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: ProjectArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let existing = read_plan(&cfg.plan_path)?;
    let today = today_iso();

    if args.list {
        let projects = list_projects(&existing);
        let active = active_project(&existing);
        if projects.is_empty() {
            println!("(no projects defined)");
        } else {
            for proj in projects {
                let is_active = active
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&proj));
                if is_active {
                    println!("* {}", proj);
                } else {
                    println!("  {}", proj);
                }
            }
        }
        return Ok(());
    }

    if let Some(new_title) = args.rename {
        let new_trimmed = new_title.trim();
        if new_trimmed.is_empty() {
            return Err(anyhow!("new project title cannot be empty"));
        }

        let old_title = match args.from {
            Some(from) if !from.trim().is_empty() => from.trim().to_string(),
            _ => active_project(&existing).ok_or_else(|| {
                anyhow!("no active Project: header found; pass --from \"<old title>\" explicitly")
            })?,
        };

        let (updated, active_changed) = rename_project(&existing, &old_title, new_trimmed, &today);
        write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
        if active_changed {
            write_status_file(&cfg, new_trimmed)?;
        }
        println!("Renamed project: {} -> {}", old_title, new_trimmed);

        if args.push {
            let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
            println!("Pushed ({})", res.commit_message);
        }
        return Ok(());
    }

    if let Some(name) = args.name {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("project name cannot be empty"));
        }

        let updated = update_project(&existing, trimmed, &today);
        write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
        write_status_file(&cfg, trimmed)?;
        println!("Project: {}", trimmed);

        if args.push {
            let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
            println!("Pushed ({})", res.commit_message);
        }
        return Ok(());
    }

    // Interactive picker when `dotplan project` is called with no arguments.
    if !io::stdin().is_terminal() {
        return Err(anyhow!(
            "stdin is not a TTY; pass explicit arguments:\n  dotplan project \"<name>\"\n  dotplan project --rename \"<new>\" [--from \"<old>\"]\n  dotplan project --list"
        ));
    }

    let projects = list_projects(&existing);
    let active = active_project(&existing);

    let mut items: Vec<String> = projects
        .iter()
        .map(|p| {
            let is_active = active
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(p));
            if is_active {
                format!("{} (active)", p)
            } else {
                p.clone()
            }
        })
        .collect();

    let new_idx = items.len();
    items.push("+ New project...".to_string());

    let rename_idx = if !projects.is_empty() {
        let idx = items.len();
        items.push("Rename a project...".to_string());
        Some(idx)
    } else {
        None
    };

    let selection = Select::new()
        .with_prompt("Select active project (or create / rename)")
        .items(&items)
        .default(0)
        .interact()
        .context("failed to read project selection")?;

    if selection == new_idx {
        let entered: String = Input::new()
            .with_prompt("New project title")
            .interact_text()
            .context("failed to read new project title")?;
        let trimmed = entered.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("project name cannot be empty"));
        }
        let updated = update_project(&existing, trimmed, &today);
        write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
        write_status_file(&cfg, trimmed)?;
        println!("Project: {}", trimmed);
    } else if rename_idx == Some(selection) {
        let target_idx = if projects.len() == 1 {
            0
        } else {
            Select::new()
                .with_prompt("Select project to rename")
                .items(&projects)
                .default(0)
                .interact()
                .context("failed to read project to rename")?
        };
        let old_title = &projects[target_idx];
        let entered: String = Input::new()
            .with_prompt(format!("New title for '{}'", old_title))
            .default(old_title.clone())
            .interact_text()
            .context("failed to read new project title")?;
        let new_trimmed = entered.trim();
        if new_trimmed.is_empty() {
            return Err(anyhow!("new project title cannot be empty"));
        }
        let (updated, active_changed) = rename_project(&existing, old_title, new_trimmed, &today);
        write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
        if active_changed {
            write_status_file(&cfg, new_trimmed)?;
        }
        println!("Renamed project: {} -> {}", old_title, new_trimmed);
    } else {
        let chosen = &projects[selection];
        let updated = update_project(&existing, chosen, &today);
        write_plan_with_undo(config_path, &cfg.plan_path, &existing, &updated, None)?;
        write_status_file(&cfg, chosen)?;
        println!("Project: {}", chosen);
    }

    if args.push {
        let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
        println!("Pushed ({})", res.commit_message);
    }

    Ok(())
}

fn cmd_edit(config_path: &Path, plan_override: Option<PathBuf>) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(anyhow!(
            "`dotplan edit` requires an interactive TTY; use `dotplan done/todo/fix/project` or edit the file directly"
        ));
    }

    let cfg = load_effective_config(config_path, plan_override)?;
    let editor_raw = std::env::var("EDITOR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("VISUAL")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "vi".to_string());

    let mut parts = editor_raw.split_whitespace();
    let bin = parts.next().unwrap_or("vi");
    let extra_args: Vec<&str> = parts.collect();

    let status = Command::new(bin)
        .args(&extra_args)
        .arg(&cfg.plan_path)
        .status()
        .with_context(|| format!("failed to launch editor `{}`", editor_raw))?;

    if !status.success() {
        return Err(anyhow!(
            "editor `{}` exited with status {}",
            editor_raw,
            status
        ));
    }

    Ok(())
}

#[derive(Debug, Serialize)]
struct StatusTodoJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    text: String,
}

#[derive(Debug, Serialize)]
struct StatusJson {
    project: Option<String>,
    projects: Vec<String>,
    updated: Option<String>,
    open_count: usize,
    open_todos: Vec<StatusTodoJson>,
}

fn cmd_status(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: StatusArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let content = read_plan(&cfg.plan_path)?;
    let doc = parse_document(&content);
    let open = parse_open_todos(&content);

    if args.json {
        let payload = StatusJson {
            project: doc.project,
            projects: doc.projects,
            updated: doc.updated,
            open_count: open.len(),
            open_todos: open
                .into_iter()
                .map(|t| StatusTodoJson {
                    date: t.date,
                    project: t.project,
                    text: t.text,
                })
                .collect(),
        };
        let json = serde_json::to_string_pretty(&payload)
            .context("failed to serialize status to JSON")?;
        println!("{json}");
        return Ok(());
    }

    println!(
        "Project: {}",
        doc.project.as_deref().unwrap_or("(none)")
    );
    if doc.projects.len() > 1 {
        println!("Projects: {}", doc.projects.join(", "));
    }
    println!(
        "Updated: {}",
        doc.updated.as_deref().unwrap_or("(unknown)")
    );
    println!("Open (- ): {}", open.len());
    for item in &open {
        match (&item.date, &item.project) {
            (Some(date), Some(proj)) => println!("  [{} · {}] {}", date, proj, item.text),
            (Some(date), None) => println!("  [{}] {}", date, item.text),
            (None, Some(proj)) => println!("  [{}] {}", proj, item.text),
            (None, None) => println!("  {}", item.text),
        }
    }

    Ok(())
}

fn cmd_log(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: LogArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let content = read_plan(&cfg.plan_path)?;

    let days_back = i64::from(args.days.max(1) - 1);
    let since_date = (Local::now().date_naive() - ChronoDuration::days(days_back))
        .format("%Y-%m-%d")
        .to_string();

    let sections = filter_log_sections(&content, &since_date, args.project.as_deref());

    if args.json {
        let json = serde_json::to_string_pretty(&sections)
            .context("failed to serialize log sections to JSON")?;
        println!("{json}");
    } else if sections.is_empty() {
        println!("(no entries since {})", since_date);
    } else {
        let rendered = render_log_text(&sections);
        print!("{rendered}");
    }

    Ok(())
}

fn cmd_rss(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: RssArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let content = read_plan(&cfg.plan_path)?;
    let xml = render_rss_feed(&content, &args.link, args.title.as_deref(), args.limit);

    if let Some(out_path) = args.output {
        let expanded = expand_tilde(&out_path);
        if let Some(parent) = expanded.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create directory {}", parent.display())
                })?;
            }
        }
        write_file_atomic(&expanded, &xml)
            .with_context(|| format!("failed to write RSS feed to {}", expanded.display()))?;
        println!("Wrote RSS feed to {}", expanded.display());
    } else {
        print!("{xml}");
    }

    Ok(())
}

fn cmd_show(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: ShowArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let content = read_plan(&cfg.plan_path)?;

    if args.json {
        let doc = parse_document(&content);
        let json = serde_json::to_string_pretty(&doc)
            .context("failed to serialize plan document to JSON")?;
        println!("{json}");
    } else {
        let mut stdout = io::stdout().lock();
        stdout
            .write_all(content.as_bytes())
            .context("failed to write plan to stdout")?;
    }

    Ok(())
}

fn cmd_push(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    custom_message: Option<&str>,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let today = today_iso();
    let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, custom_message)?;
    println!("Pushed ({})", res.commit_message);
    Ok(())
}

#[derive(Debug, Serialize)]
struct DoctorReport {
    ok: bool,
    config_path: String,
    config_loaded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan_path: Option<String>,
    plan_exists: bool,
    has_plan_header: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    projects_count: usize,
    sections_count: usize,
    open_todos_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    status_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    git: Option<git::GitHealth>,
    warnings: Vec<String>,
    errors: Vec<String>,
}

fn cmd_doctor(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: DoctorArgs,
) -> Result<()> {
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    let cfg_res = load_effective_config(config_path, plan_override);
    let config_loaded = Config::load(config_path).is_ok();

    let (
        plan_path_str,
        plan_exists,
        has_plan_header,
        project,
        projects_count,
        sections_count,
        open_todos_count,
        status_file_str,
        git_health,
    ) = match cfg_res {
        Ok(cfg) => {
            if !config_loaded {
                warnings.push(format!(
                    "config not found at {}; using --plan-path override",
                    config_path.display()
                ));
            }
            let plan_str = cfg.plan_path.display().to_string();
            let exists = cfg.plan_path.is_file();
            let mut has_hdr = false;
            let mut active_proj = None;
            let mut proj_cnt = 0;
            let mut sec_cnt = 0;
            let mut open_cnt = 0;

            if exists {
                match fs::read_to_string(&cfg.plan_path) {
                    Ok(content) => {
                        has_hdr = content
                            .lines()
                            .any(|l| l.trim().eq_ignore_ascii_case("plan:"));
                        if !has_hdr {
                            warnings.push("plan.txt is missing a `Plan:` section header".to_string());
                        }
                        let doc = parse_document(&content);
                        let open = parse_open_todos(&content);
                        active_proj = doc.project;
                        proj_cnt = doc.projects.len();
                        sec_cnt = doc.sections.len();
                        open_cnt = open.len();
                    }
                    Err(err) => {
                        errors.push(format!("cannot read {}: {err}", cfg.plan_path.display()));
                    }
                }
            } else {
                errors.push(format!(
                    "plan file does not exist at {} (run `dotplan init`)",
                    cfg.plan_path.display()
                ));
            }

            let status_str = cfg.status_file.as_ref().map(|p| {
                if let Some(parent) = p.parent() {
                    if !parent.as_os_str().is_empty() && !parent.exists() {
                        warnings.push(format!(
                            "status_file parent directory {} does not exist yet",
                            parent.display()
                        ));
                    }
                }
                p.display().to_string()
            });

            let gh = git::inspect_git_repo(&cfg.plan_path);
            if !gh.in_repo {
                warnings.push(
                    gh.detail
                        .clone()
                        .unwrap_or_else(|| "plan.txt is not inside a git repository".to_string()),
                );
            } else if !gh.remote_configured {
                warnings.push(
                    "git repository has no remote configured (`dotplan push` will fail)".to_string(),
                );
            }

            (
                Some(plan_str),
                exists,
                has_hdr,
                active_proj,
                proj_cnt,
                sec_cnt,
                open_cnt,
                status_str,
                Some(gh),
            )
        }
        Err(err) => {
            errors.push(format!("{err:#}"));
            (None, false, false, None, 0, 0, 0, None, None)
        }
    };

    let report = DoctorReport {
        ok: errors.is_empty(),
        config_path: config_path.display().to_string(),
        config_loaded,
        plan_path: plan_path_str,
        plan_exists,
        has_plan_header,
        project,
        projects_count,
        sections_count,
        open_todos_count,
        status_file: status_file_str,
        git: git_health,
        warnings,
        errors,
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "[{}] Config: {}",
            if report.config_loaded { "OK" } else { "WARN" },
            report.config_path
        );
        if let Some(ref p) = report.plan_path {
            println!(
                "[{}] Plan file: {} ({} date sections, {} project{}, {} open `- `)",
                if report.plan_exists && report.has_plan_header {
                    "OK"
                } else if report.plan_exists {
                    "WARN"
                } else {
                    "FAIL"
                },
                p,
                report.sections_count,
                report.projects_count,
                if report.projects_count == 1 { "" } else { "s" },
                report.open_todos_count
            );
        }
        if let Some(ref sf) = report.status_file {
            println!("[OK] Status file: {sf}");
        }
        if let Some(ref gh) = report.git {
            if gh.in_repo {
                let branch = gh.branch.as_deref().unwrap_or("HEAD");
                let remote = if gh.remote_configured {
                    "remote configured"
                } else {
                    "no remote"
                };
                let dirty = if gh.plan_dirty {
                    "uncommitted changes"
                } else {
                    "clean"
                };
                println!(
                    "[{}] Git: branch `{branch}`, {remote}, plan.txt {dirty}",
                    if gh.remote_configured { "OK" } else { "WARN" }
                );
            } else {
                println!("[WARN] Git: not inside a git repository");
            }
        }
        for w in &report.warnings {
            println!("  warn: {w}");
        }
        for e in &report.errors {
            println!("  fail: {e}");
        }
    }

    if !report.ok {
        return Err(anyhow!("doctor detected {} error(s)", report.errors.len()));
    }
    Ok(())
}

fn cmd_card(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: CardArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let content = fs::read_to_string(&cfg.plan_path).with_context(|| {
        format!(
            "failed to read plan file at {} (run `dotplan init` to create one)",
            cfg.plan_path.display()
        )
    })?;

    let resolved_date =
        resolve_card_date(&content, args.date.as_deref()).unwrap_or_else(today_iso);
    let output_path = args
        .output
        .map(|p| expand_tilde(&p))
        .unwrap_or_else(|| PathBuf::from(format!("dotplan-{resolved_date}.png")));

    let resolved_theme = args
        .theme
        .or_else(|| cfg.card_theme.as_deref().and_then(CardTheme::from_config_str))
        .unwrap_or(CardTheme::Green);
    let opts = CardOptions {
        date: args.date.or(Some(resolved_date)),
        project: args.project,
        theme: resolved_theme,
        handle: args.handle.or(cfg.card_handle),
        crt: !args.no_crt,
    };

    let (rendered_date, count) = render_plan_card_png(&content, &opts, &output_path)?;
    println!(
        "Saved card: {} ([{}], {} {})",
        output_path.display(),
        rendered_date,
        count,
        if count == 1 { "entry" } else { "entries" }
    );
    Ok(())
}

fn cmd_from_git(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: FromGitArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let repo_dir = args
        .repo
        .as_deref()
        .map(expand_tilde)
        .unwrap_or_else(|| PathBuf::from("."));

    let commits = git::recent_commits(
        &repo_dir,
        args.since.as_deref(),
        args.limit,
        Some(&cfg.commit_prefix),
    )?;

    if args.json {
        let json = serde_json::to_string_pretty(&commits)?;
        println!("{json}");
        return Ok(());
    }

    if commits.is_empty() {
        println!("No matching commits found.");
        return Ok(());
    }

    let selected_indices: Vec<usize> = if args.all {
        (0..commits.len()).collect()
    } else if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(anyhow!(
            "stdin/stdout is not a TTY; pass `--all` to import all matching commits or `--json` to inspect them"
        ));
    } else {
        let labels: Vec<String> = commits
            .iter()
            .map(|c| format!("[{}] {}  {}", c.date, c.hash, c.subject))
            .collect();
        MultiSelect::new()
            .with_prompt("Select commits to add to today's .plan (Space to toggle, Enter to confirm)")
            .items(&labels)
            .interact()
            .context("commit selection cancelled")?
    };

    if selected_indices.is_empty() {
        println!("No commits selected.");
        return Ok(());
    }

    let _lock = PlanLock::acquire(&cfg.plan_path)?;
    let content = fs::read_to_string(&cfg.plan_path).with_context(|| {
        format!(
            "failed to read plan file at {} (run `dotplan init` to create one)",
            cfg.plan_path.display()
        )
    })?;

    let today = today_iso();
    let kind = if args.fix {
        EntryKind::Fix
    } else {
        EntryKind::Done
    };

    let existing_today: std::collections::HashSet<String> = parse_document(&content)
        .sections
        .into_iter()
        .filter(|s| s.date == today)
        .flat_map(|s| s.entries)
        .map(|e| e.text.to_lowercase())
        .collect();

    let mut updated = content.clone();
    let mut added = Vec::new();
    // Preserve chronological order (oldest -> newest) when importing multiple commits.
    let mut picked: Vec<&git::GitCommit> = selected_indices
        .iter()
        .map(|&i| &commits[i])
        .collect();
    picked.reverse();

    for c in picked {
        if existing_today.contains(&c.subject.to_lowercase()) {
            continue;
        }
        updated = add_entry_for_project(
            &updated,
            kind,
            &c.subject,
            &today,
            args.project.as_deref(),
        );
        added.push(format!("{}{}", kind.prefix(), c.subject));
    }

    if added.is_empty() {
        println!("All selected commits are already logged under [{today}].");
        return Ok(());
    }

    let snapshot = UndoSnapshot {
        plan_path: cfg.plan_path.clone(),
        previous_content: content,
        last_entry_line: added.last().cloned(),
    };
    let _ = snapshot.save(config_path);

    write_file_atomic(&cfg.plan_path, &updated)
        .with_context(|| format!("failed to write plan file at {}", cfg.plan_path.display()))?;

    for line in &added {
        println!("{line}");
    }

    if args.push {
        let res = git::push_plan(&cfg.plan_path, &cfg.commit_prefix, &today, None)?;
        println!("Pushed ({})", res.commit_message);
    }

    Ok(())
}

fn cmd_context(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    args: ContextArgs,
) -> Result<()> {
    let cfg = load_effective_config(config_path, plan_override)?;
    let content = read_plan(&cfg.plan_path)?;
    let days = args.days.max(1);
    let days_back = i64::from(days - 1);
    let since_date = (Local::now().date_naive() - ChronoDuration::days(days_back))
        .format("%Y-%m-%d")
        .to_string();
    let ctx = build_context_brief(&content, days, &since_date, args.project.as_deref());

    if args.json {
        let json = serde_json::to_string_pretty(&ctx)?;
        println!("{json}");
    } else {
        print!("{}", render_context_brief(&ctx));
        if let Ok(commits) = git::recent_commits(Path::new("."), None, 5, Some(&cfg.commit_prefix)) {
            if !commits.is_empty() {
                println!("\n## Recent Git Commits (cwd)");
                for c in commits {
                    println!("- [{}] {} {}", c.date, c.hash, c.subject);
                }
            }
        }
    }
    Ok(())
}

fn cmd_watch(
    explicit_config: Option<&Path>,
    plan_override: Option<PathBuf>,
    args: watch::WatchArgs,
) -> Result<()> {
    let source = match &args.source {
        Some(p) => expand_tilde(p),
        None => {
            let config_path = resolve_config_path(explicit_config)
                .context("no --source provided and could not resolve config path")?;
            let cfg = load_effective_config(&config_path, plan_override)
                .context("no --source provided and could not load plan_path from config")?;
            cfg.plan_path
        }
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to initialize tokio runtime")?;
    rt.block_on(watch::run_watch(args, source))
}

fn cmd_serve(
    explicit_config: Option<&Path>,
    plan_override: Option<PathBuf>,
    mut args: server::ServeArgs,
) -> Result<()> {
    if args.source.is_none() {
        let config_path = resolve_config_path(explicit_config)
            .context("no --source provided and could not resolve config path")?;
        let cfg = load_effective_config(&config_path, plan_override)
            .context("no --source provided and could not load plan_path from config")?;
        args.source = Some(cfg.plan_path.to_string_lossy().into_owned());
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to initialize tokio runtime")?;
    rt.block_on(server::run_server(args))
}
