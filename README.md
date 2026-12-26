# `dotplan`

A single-binary, zero-C-dependency Rust CLI and read-only SSH server for Carmack-style plain-text `.plan` files.

**Website & docs:** [dotplan.sh](https://dotplan.sh) · **Agent runbook:** [dotplan.sh/llms.txt](https://dotplan.sh/llms.txt)

- **Plain text is the source of truth:** No database, no hidden sidecars. Hand-editing `plan.txt` always works.
- **Low-friction local authoring:** Append completed (`*`), open (`-`), and resolved (`+`) entries, switch active projects, and push updates via `git` in one command.
- **Built-in read-only SSH server:** Serve `plan.txt` over SSH—raw plain text for `ssh -T` pipes/scripts, or a minimal scrollable `ratatui` TUI for interactive terminals.
- **Agent-friendly:** Every command supports deterministic non-interactive flags, clean `stdout`/`stderr` separation, `--json` output, and never hangs on a TTY prompt.

## Install

Homebrew (macOS & Linux):

```bash
brew install iJustinCabral/tap/dotplan
```

One-liner shell script (Linux x86_64/ARM64 & macOS, verifies SHA256):

```bash
curl -fsSL https://dotplan.sh/install.sh | sh
```

Or install via Cargo (`crates.io`) or `cargo-binstall` (zero-compile prebuilt binary):

```bash
cargo binstall dotplan
# or compile from source:
cargo install dotplan
```

## Quick Start

Initialize your configuration (`~/.config/dotplan/config.toml`) and scaffold a starter `plan.txt` if one doesn't exist:

```bash
dotplan init \
  --plan-path /path/to/your-site/public/plan.txt \
  --login alice \
  --name "Alice" \
  --project "Hardware Build v1" \
  --yes
```

Or run `dotplan init` interactively without flags.

### Interactive Daily TUI Studio (Just Type `dotplan`)

Run bare **`dotplan`** in any terminal to open your live interactive `.plan` studio — no quotes or flags to memorize:

```bash
dotplan
```

- `j` / `k` (or `↑` / `↓`): move between entries · `J` / `K`: reorder within `*` / `+` / `-` group
- `d` / `t` / `f` / `n`: add `*` done, `-` todo, `+` fix (or resolve `-` with note), or prose note
- `Space`: instantly resolve `-` → `+` (or reopen) and auto-sort in place
- `*` / `+` / `-`: directly flip the selected entry's symbol & auto-sort
- `e` / `Enter`: edit the selected line in place · `x`: drop · `u`: undo/redo · `c`: carry older `-` to today
- `1` / `o` / `T`: filter `[ALL]` / `[OPEN]` / `[TODAY]` · `/` search (`]` / `[` next/prev)
- `F` / `Z` (`Shift+Tab`): Org-mode fold current date or fold all older dates · `z`: Zen / Stream mode
- `p` / `Tab`: interactive project picker modal (`j`/`k` + `Enter`, `n` new) or 1-keystroke cycle · `C`: export 16:9 PNG card · `P`: `git commit` + `push` · `?`: help · `q`: quit
- **Live auto-reload:** External updates (such as an AI agent logging via `dotplan mcp`) appear on screen automatically every ~500ms.
- **First-run ready:** Running bare `dotplan` on a fresh machine walks through a quick 10-second setup and opens straight into the TUI.

### Daily Authoring (Fast CLI One-Liners)

Short single-letter aliases are built in for fast muscle memory: `d` (`done`), `t` (`todo`), `f` (`fix`), `n` (`note`), `p` (`project`), `s` (`status`), and `l` (`log`). Pass `-` as the message to pipe from stdin.

```bash
# Log completed work (* )
dotplan done "Flashed firmware and verified UART output"
dotplan d "Shipped v0.4" -p

# Log an open / broken / next-up item (- )
dotplan todo "Measure power draw under peak load"

# Resolve an item (+ ) in place, or run interactively to pick from open `- ` items:
dotplan fix "Fixed I2C pull-up resistor value"
dotplan fix

# Log a Carmack-style prose reflection note (no bullet prefix)
dotplan note "Moving to ring-buffered DMA cut interrupt jitter in half."

# Instant typo recovery & undo (run undo twice to redo)
dotplan amend "Flashed firmware and verified 115200-baud UART output"
dotplan undo

# Pull older unfinished (- ) items forward into today, or drop obsolete ones
dotplan carry            # interactive multi-select (or `dotplan carry --all`)
dotplan drop             # interactive picker (or `dotplan drop "<match>"`)

# Switch, create, or rename projects interactively (or pass explicit flags)
dotplan project
dotplan project "Bench Computer v2"
dotplan project --rename "Bench Computer v2 (Pi 5)"
dotplan project --list

# Target a specific project for a single entry without switching the active header
dotplan done "Shipped v0.4 ergonomics" --project dotplan -p

# Open plan.txt in $EDITOR (fallback: vi)
dotplan edit

# Quick summary, 1-call agent handoff brief, standup log, RSS 2.0, 16:9 PNG card, Git import, and diagnostics
dotplan status [--json]
dotplan context [--days 7] [--project dotplan] [--json]
dotplan log --days 7 [--project dotplan] [--json]
dotplan rss --link https://example.com/plan.txt --output ./public/plan.xml
dotplan card [--theme green|amber|ice] [--handle "ssh you@plan.dotplan.sh"] [-o recap.png]
dotplan from-git [--since "24 hours ago"] [--all | --json] [-p]
dotplan doctor [--json]

# Print plan.txt (or structured JSON for scripts/agents)
dotplan show [--json]

# Commit and push plan.txt via system git
dotplan push
```

### Shell Completions (with Dynamic Project Names)

```bash
# zsh (~/.zshrc)
eval "$(dotplan completions zsh)"

# bash (~/.bashrc)
eval "$(dotplan completions bash)"

# fish
dotplan completions fish | source
```

### Built-In Local MCP Server (`dotplan mcp`)

`dotplan` ships a zero-dependency **Model Context Protocol (MCP)** server over `stdio` so Claude Code, Claude Desktop, Gemini CLI, Cursor, Windsurf, or Antigravity can natively read, update, and push your `.plan`:

```json
{
  "mcpServers": {
    "dotplan": {
      "command": "dotplan",
      "args": ["mcp"]
    }
  }
}
```

Exposed MCP tools: `plan_context` (1-call session handoff brief), `plan_status`, `plan_show`, `plan_log`, `plan_done`, `plan_todo`, `plan_fix`, `plan_note`, `plan_project`, `plan_push`. Exposed resources: `dotplan://plan.txt`, `dotplan://status`, `dotplan://context`. Exposed prompt: `dotplan_briefing`.

### Event-Driven Multi-Agent Loops (`dotplan watch`)

Point multiple agents (Claude, Gemini, Codex, Grok, Antigravity) at one `plan.txt` or a shared `.plans/` folder (`justin.txt`, `claude.txt`, `grok.txt`). Use `dotplan watch` to wake an agent via webhook or local command **only** when a matching entry lands:

```bash
# Wake a local bot webhook whenever a new `- ` todo mentions @claude
dotplan watch --source ./.plans/ --on todo --mention @claude --webhook http://127.0.0.1:8787/hook

# Or execute a local command (receives JSON on stdin + DOTPLAN_EVENT_* env vars)
dotplan watch --on todo --mention @codex --exec 'echo "Task: $DOTPLAN_EVENT_TEXT"'
```

### Global Overrides & Repo-Local `.dotplan.toml`

Every CLI command checks `--config <path>` (`DOTPLAN_CONFIG`), then walks upward from your current directory for a repo-local `.dotplan.toml`, then falls back to `~/.config/dotplan/config.toml`. You can also override `plan.txt` directly with `--plan-path <path>` (`DOTPLAN_PLAN_PATH`).

## Plain-Text Format (`plan.txt`)

```text
Login: alice                           Name: Alice
Project: Bench Computer v2
Updated: 2026-12-15

Plan:
[2026-12-15]
* Completed item
- Open / broken / next-up item
+ Resolved item
```

- `Login:` and `Name:` header lines are preserved verbatim.
- `Updated: YYYY-MM-DD` is automatically bumped to today's local date on every write.
- Entries are grouped under `[YYYY-MM-DD]` headers ordered newest-first directly below `Plan:`, automatically sorted within each block as `* ` (completed), `+ ` (resolved), then `- ` (open).
- When using multiple projects in one `plan.txt`, entries are grouped cleanly under `# <Project Name>` subsections within each date block.

## Configuration (`~/.config/dotplan/config.toml`)

```toml
# Path to the local plan.txt inside your website/git repo
plan_path = "/path/to/your-site/public/plan.txt"

# Optional: path to a 1-line status file (e.g. OBS stream overlay or widget)
# Updated automatically with "NOW: <project>" whenever `dotplan project` runs
status_file = "/path/to/obs/status.txt"

# Default commit message prefix for `dotplan push`
commit_prefix = "plan:"
```

## Read-Only SSH Server (`dotplan serve`)

Serve any HTTP(S) `plan.txt` URL or local file over SSH:

```bash
dotplan serve \
  --listen 0.0.0.0:2222 \
  --source https://example.com/plan.txt \
  --poll-secs 60 \
  --host-key ./dotplan_host_key
```

If `--source` is omitted, `dotplan serve` uses `plan_path` from your config file.

### Connecting

```bash
# Raw plain text (non-interactive / piped)
ssh -T -p 2222 localhost

# Interactive scrollable TUI (j/k, ↑/↓, PgUp/PgDn, g/G, a/o/p filters, Tab team view, / search, n/N, ? help, r, q)
ssh -p 2222 localhost
```

### Multi-User `.plans/` Mode

Point `--source` at a directory of `<user>.txt` files (or a JSON manifest URL mapping handles to `.txt` URLs):

```bash
dotplan serve --listen 0.0.0.0:22 --source /var/www/.plans/
```

- `ssh alice@plan.example.com` serves `alice.txt`.
- `ssh team@plan.example.com` (or any unmatched username) serves a chronological **merged team view** across all members (override with `--default-user <handle>`).

### Server Options

| Flag | Default | Description |
| --- | --- | --- |
| `--listen <addr>` | `0.0.0.0:2222` | Bind address and port |
| `--source <url-or-path>` | `config.plan_path` | HTTP(S) URL, local `plan.txt`, `.plans/` dir, or `.json` manifest URL |
| `--default-user <handle>` | *(merged team view)* | Default member handle in multi-user mode |
| `--poll-secs <secs>` | `60` | Background refresh interval in seconds |
| `--host-key <path>` | `./dotplan_host_key` | Path to Ed25519 host key (auto-generated with `0600` if absent) |
| `--idle-timeout-secs <secs>` | `300` | Per-connection idle timeout |
| `--max-connections <n>` | `64` | Maximum concurrent SSH connections |

### Deploying on a VPS (`systemd`)

Download the pre-built Linux binary from GitHub Releases to `/usr/local/bin/dotplan`, install [`deploy/dotplan.service`](deploy/dotplan.service), edit `--source` (and `--listen`), and enable it:

```bash
sudo cp deploy/dotplan.service /etc/systemd/system/dotplan.service
sudo systemctl daemon-reload
sudo systemctl enable --now dotplan
sudo journalctl -u dotplan -f
```

The service runs unprivileged (`DynamicUser=yes`), stores its Ed25519 host key persistently in `/var/lib/dotplan/host_key`, caps memory at 64 MB, and grants `CAP_NET_BIND_SERVICE` so it can bind port `22` without running as `root` (move admin `sshd` to another port first if using port `22`).

### Deploying with Docker

```bash
docker build -t dotplan .
docker run -d --name dotplan \
  -p 2222:2222 \
  -v dotplan_data:/var/lib/dotplan \
  dotplan --listen 0.0.0.0:2222 --source https://example.com/plan.txt --host-key /var/lib/dotplan/host_key
```

## Roadmap

See [ROADMAP.md](ROADMAP.md) for shipped releases and upcoming `v0.5.0` / `v1.0.0` milestones.

## License

MIT
