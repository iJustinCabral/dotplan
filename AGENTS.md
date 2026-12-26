# `AGENTS.md` — Deterministic Runbook for AI Coding Agents

This file gives coding agents exact, non-interactive commands to build, configure, use, and deploy `dotplan` without hanging on TTY prompts.

## Guarantees

- **No TTY hangs:** Interactive subcommands (bare `dotplan`, `init` without flags, `fix` without a message, `edit`) detect non-TTY stdin/stdout and exit non-zero immediately with the exact non-interactive flags required.
- **Clean streams:** Structured data and `plan.txt` content go to `stdout`; diagnostics and errors go to `stderr`.
- **Zero hardcoded defaults:** All paths, usernames, and URLs come from `~/.config/dotplan/config.toml`, CLI flags, or environment variables (`DOTPLAN_CONFIG`, `DOTPLAN_PLAN_PATH`).

## 1. Build & Verify

```bash
cargo build --release
cargo test
cargo clippy -- -D warnings
```

The single binary is output at `target/release/dotplan`.

## 2. Configure Non-Interactively

```bash
dotplan init \
  --plan-path /absolute/path/to/plan.txt \
  --login <username> \
  --name "<Display Name>" \
  --project "<Current Project>" \
  --yes
```

Optional flags:
- `--status-file /absolute/path/to/status.txt` — updated with `NOW: <project>` on `dotplan project`.
- `--commit-prefix "plan:"` — commit message prefix for `dotplan push`.
- `--config /custom/path/config.toml` — write config to a custom path.

If `--plan-path` does not exist yet, `dotplan init` creates parent directories and scaffolds a valid starter `plan.txt`. If it already exists, `dotplan init` leaves it untouched.

## 3. Authoring Commands (Agent-Safe)

Always pass explicit arguments so no command prompts interactively:

```bash
dotplan done "<completed item>"          # alias: d
dotplan todo "<open item>"               # alias: t
dotplan fix "<resolved item>"            # alias: f
dotplan note "<prose reflection>"        # alias: n
dotplan amend "<corrected text>"
dotplan undo
dotplan carry --all [--project "<name>"]
dotplan drop "<matching open text>" [--project "<name>"]
dotplan project "<project name>"         # alias: p
dotplan project --rename "<new title>" [--from "<old title>"]
dotplan project --list
dotplan status [--json]                  # alias: s
dotplan context [--days 7] [--project "<name>"] [--json]  # alias: ctx (1-call agent handoff brief)
dotplan log --days 7 [--project "<name>"] [--json]  # alias: l
dotplan rss --link "https://example.com/plan.txt" [--output ./public/plan.xml]
dotplan card [--date YYYY-MM-DD] [--theme green|amber|ice] [--handle "ssh user@host"] [--output ./recap.png]
dotplan from-git [--since "24 hours ago"] [--all | --json] [--project "<name>"] [--fix] [-p]
dotplan doctor [--json]
dotplan completions <zsh|bash|fish>
dotplan mcp                              # stdio JSON-RPC 2.0 MCP server
dotplan watch [--source ./plan.txt|.plans/] [--on todo|any] [--mention @claude] [--webhook <url>] [--exec "<cmd>"] [--json]
dotplan show --json
dotplan push
```

Optional entry flags:
- `-P` / `--project "<name>"` on `done`, `todo`, or `fix` targets a specific project subsection without switching the active `Project:` header.
- `-p` / `--push` on `done`, `todo`, `fix`, or `project` immediately stages, commits, and pushes `plan.txt` in its containing git repository.

Entries in each modified block are automatically sorted stably as `* ` (done) → `+ ` (fix) → `- ` (todo).

To inspect open `- ` items programmatically before resolving one:

```bash
dotplan show --json
```

## 4. Run the Read-Only SSH Server

```bash
dotplan serve \
  --listen 0.0.0.0:2222 \
  --source https://example.com/plan.txt \
  --poll-secs 60 \
  --host-key ./dotplan_host_key \
  --idle-timeout-secs 300 \
  --max-connections 64
```

Verify raw non-interactive output:

```bash
ssh -T -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -p 2222 127.0.0.1
```

## 5. Architecture Map

- `src/main.rs` — `clap` CLI definition and command dispatch (bare `dotplan` opens the interactive daily TUI in a TTY).
- `src/tui_editor.rs` — Local `ratatui` interactive daily `.plan` studio (`d`/`t`/`f`/`n`, `Space`, `*`/`+`/`-`, `J`/`K` reorder, `F`/`Z` fold, `1`/`o`/`T` filter, `/` search, `z` zen/stream mode, live auto-reload, `e`, `x`, `u`, `c`, `p`, `P` push).
- `src/config.rs` — `~/.config/dotplan/config.toml` & upward `.dotplan.toml` resolution, loading, saving, and undo snapshots.
- `src/plan.rs` — Plain-text `plan.txt` parser, lossless editor, filter helpers, JSON/RSS model, and unit tests.
- `src/card.rs` — Pure-Rust 16:9 (`1200×675`) CRT PNG recap card generator (`ab_glyph` + `png`, embedded SIL-OFL IBM Plex Mono).
- `src/git.rs` — Thin wrapper around system `git` (`add`, `commit`, `push`, `from-git` log inspection, and `doctor` health inspection).
- `src/completions.rs` — Dynamic shell completion scripts (`zsh`, `bash`, `fish`).
- `src/mcp.rs` — Built-in zero-dependency stdio MCP server (`dotplan mcp`, including `plan_context` + `dotplan_briefing`).
- `src/watch.rs` — Cross-platform `dotplan watch` event differ for single `plan.txt` or `.plans/` multi-agent folders (`--mention`, `--on`, `--webhook`, `--exec`, NDJSON).
- `src/server/mod.rs` — `russh` read-only PQ-SSH server, solo & multi-user `.plans/` `PlanStore`, background poller, connection limits.
- `src/server/tui.rs` — `ratatui` interactive scrollable viewer with `/` search, `a`/`o`/`p` filters, and `Tab` multi-user view switching.
