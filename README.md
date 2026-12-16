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

Or install via Cargo (`crates.io`):

```bash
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

### Daily Authoring

```bash
# Log completed work (* )
dotplan done "Flashed firmware and verified UART output"

# Log an open / broken / next-up item (- )
dotplan todo "Measure power draw under peak load"

# Resolve an item (+ ) in place, or run interactively to pick from open `- ` items:
dotplan fix "Fixed I2C pull-up resistor value"
dotplan fix

# Switch, create, or rename projects interactively (or pass explicit flags)
dotplan project
dotplan project "Bench Computer v2"
dotplan project --rename "Bench Computer v2 (Pi 5)"
dotplan project --list

# Target a specific project for a single entry without switching the active header
dotplan done "Shipped v0.2 sorting" --project dotplan -p

# Open plan.txt in $EDITOR (fallback: vi)
dotplan edit

# Quick summary of active project, last update, and open `- ` items
dotplan status
dotplan status --json

# Filter recent date blocks (weekly standups / changelogs)
dotplan log --days 7
dotplan log --days 14 --project dotplan --json

# Export an RSS 2.0 XML feed from plan.txt
dotplan rss --link https://example.com/plan.txt --output ./public/plan.xml

# Print plan.txt (or structured JSON for scripts/agents)
dotplan show
dotplan show --json

# Commit and push plan.txt via system git
dotplan push
```

Pass `-p` / `--push` to `done`, `todo`, `fix`, or `project` to immediately run `dotplan push` after updating the file:

```bash
dotplan done "Shipped v0.1 release" --push
```

### Global Overrides

Every CLI command accepts `--config <path>` (or `DOTPLAN_CONFIG`) and `--plan-path <path>` (or `DOTPLAN_PLAN_PATH`) to override `~/.config/dotplan/config.toml`.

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

# Interactive scrollable TUI (j/k, ↑/↓, PgUp/PgDn, g/G, / search, n/N, ? help, r, q)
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

See [ROADMAP.md](ROADMAP.md) for upcoming releases and planned features (docs site, one-liner agent installer & `/llms.txt`, post-quantum SSH KEX, and multi-user `.plans/` mode).

## License

MIT
