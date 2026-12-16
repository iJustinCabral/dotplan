mod config;
mod git;
mod plan;
mod server;

use anyhow::{anyhow, Context, Result};
use chrono::Local;
use clap::{Args, Parser, Subcommand};
use config::{absolutize, default_config_path, expand_tilde, Config, DEFAULT_COMMIT_PREFIX};
use dialoguer::{Input, Select};
use plan::{
    add_entry, parse_document, parse_open_todos, resolve_or_add_fix, resolve_todo_at_line,
    scaffold_plan, update_project, EntryKind,
};
use std::fs;
use std::io::{self, IsTerminal, Write};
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

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Initialize ~/.config/dotplan/config.toml and optionally scaffold plan.txt
    Init(InitArgs),

    /// Append a completed item (* ) under today's date
    Done(EntryArgs),

    /// Append an open / broken / next-up item (- ) under today's date
    Todo(EntryArgs),

    /// Append a resolved item (+ ) under today's date (interactive picker if message omitted)
    Fix(FixArgs),

    /// Update the active Project: header (and optional status_file)
    Project(ProjectArgs),

    /// Open plan.txt in $EDITOR (fallback: vi)
    Edit,

    /// Print plan.txt verbatim (or structured JSON with --json)
    Show(ShowArgs),

    /// Stage, commit, and push plan.txt via system git
    Push(PushArgs),

    /// Start the read-only SSH server serving plan.txt
    Serve(server::ServeArgs),
}

#[derive(Debug, Args)]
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
    /// Entry message text
    message: String,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct FixArgs {
    /// Resolved item text (omit to choose interactively from open `- ` items)
    message: Option<String>,

    /// Immediately commit and push plan.txt via git
    #[arg(short = 'p', long)]
    push: bool,
}

#[derive(Debug, Args)]
struct ProjectArgs {
    /// Active project name
    name: String,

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
        Commands::Serve(args) => cmd_serve(cli.config.as_deref(), plan_override, args),
        cmd => {
            let config_path = resolve_config_path(cli.config.as_deref())?;
            match cmd {
                Commands::Init(args) => cmd_init(&config_path, plan_override, args),
                Commands::Done(args) => cmd_add_entry(
                    &config_path,
                    plan_override,
                    EntryKind::Done,
                    &args.message,
                    args.push,
                ),
                Commands::Todo(args) => cmd_add_entry(
                    &config_path,
                    plan_override,
                    EntryKind::Todo,
                    &args.message,
                    args.push,
                ),
                Commands::Fix(args) => cmd_fix(&config_path, plan_override, args),
                Commands::Project(args) => cmd_project(&config_path, plan_override, args),
                Commands::Edit => cmd_edit(&config_path, plan_override),
                Commands::Show(args) => cmd_show(&config_path, plan_override, args),
                Commands::Push(args) => {
                    cmd_push(&config_path, plan_override, args.message.as_deref())
                }
                Commands::Serve(_) => unreachable!(),
            }
        }
    }
}

fn resolve_config_path(explicit: Option<&Path>) -> Result<PathBuf> {
    match explicit {
        Some(path) => Ok(expand_tilde(path)),
        None => default_config_path(),
    }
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
            .unwrap_or_else(|| PathBuf::from("plan.txt"));
        absolutize(&fallback)?
    } else {
        let default_str = existing
            .as_ref()
            .map(|c| c.plan_path.display().to_string())
            .unwrap_or_else(|| "./plan.txt".to_string());
        let entered: String = Input::new()
            .with_prompt("Path to plan.txt")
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
        fs::write(&plan_path, starter)
            .with_context(|| format!("failed to write starter plan at {}", plan_path.display()))?;
        println!("Scaffolded starter plan at {}", plan_path.display());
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

fn write_plan(plan_path: &Path, content: &str) -> Result<()> {
    fs::write(plan_path, content)
        .with_context(|| format!("failed to write plan file at {}", plan_path.display()))
}

fn cmd_add_entry(
    config_path: &Path,
    plan_override: Option<PathBuf>,
    kind: EntryKind,
    message: &str,
    push: bool,
) -> Result<()> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("entry message cannot be empty"));
    }

    let cfg = load_effective_config(config_path, plan_override)?;
    let existing = read_plan(&cfg.plan_path)?;
    let today = today_iso();
    let updated = add_entry(&existing, kind, trimmed, &today);
    write_plan(&cfg.plan_path, &updated)?;

    println!("{}{}", kind.prefix(), trimmed);

    if push {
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
        let updated = resolve_or_add_fix(&existing, trimmed, &today);
        write_plan(&cfg.plan_path, &updated)?;
        println!("+ {}", trimmed);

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
    let open = parse_open_todos(&existing);

    if open.is_empty() {
        return Err(anyhow!(
            "no open `- ` items found in {}; pass a message explicitly: `dotplan fix \"<message>\"`",
            cfg.plan_path.display()
        ));
    }

    let labels: Vec<String> = open
        .iter()
        .map(|item| match &item.date {
            Some(date) => format!("[{}] {}", date, item.text),
            None => item.text.clone(),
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
    write_plan(&cfg.plan_path, &updated)?;
    println!("+ {}", final_msg);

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
    let trimmed = args.name.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("project name cannot be empty"));
    }

    let cfg = load_effective_config(config_path, plan_override)?;
    let existing = read_plan(&cfg.plan_path)?;
    let today = today_iso();
    let updated = update_project(&existing, trimmed, &today);
    write_plan(&cfg.plan_path, &updated)?;

    println!("Project: {}", trimmed);

    if let Some(status_path) = &cfg.status_file {
        if let Some(parent) = status_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!(
                        "failed to create directory for status_file {}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(status_path, format!("NOW: {}\n", trimmed)).with_context(|| {
            format!("failed to write status file at {}", status_path.display())
        })?;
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
        return Err(anyhow!("editor `{}` exited with status {}", editor_raw, status));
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

fn cmd_serve(
    explicit_config: Option<&Path>,
    plan_override: Option<PathBuf>,
    mut args: server::ServeArgs,
) -> Result<()> {
    if args.source.is_none() {
        let config_path = resolve_config_path(explicit_config).context(
            "no --source provided and could not resolve config path",
        )?;
        let cfg = load_effective_config(&config_path, plan_override).context(
            "no --source provided and could not load plan_path from config",
        )?;
        args.source = Some(cfg.plan_path.to_string_lossy().into_owned());
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to initialize tokio runtime")?;
    rt.block_on(server::run_server(args))
}
