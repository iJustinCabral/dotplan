# `dotplan` Roadmap

Living roadmap for upcoming releases, ideas, and open-source milestones.

## Design Guardrails (What We Will Not Build)

- **No database, ever.** Plain-text `plan.txt` in Git remains the sole source of truth (`cat plan.txt` must always tell the whole story).
- **No user accounts, likes, comments, or proprietary SaaS.** Discovery belongs in open static files (`/directory.json` Finger Ring) and standard RSS.
- **No unfiltered AI spam.** Agent integrations make logging effortless while keeping human review and Carmack-style signal-to-noise intact.

---

## Shipped (`v0.1.0`)

- **Local CLI:** `init`, `done`, `todo`, `fix` (interactive picker + in-place `- ` replacement), `project` (with optional 1-line `status_file`), `edit`, `show [--json]`, and `push` via system `git`.
- **Agent-First Ergonomics:** Non-TTY detection with fast-fail usage errors, deterministic flags, clean `stdout`/`stderr` separation, and `AGENTS.md`.
- **Read-Only SSH Server (`dotplan serve`):** Single binary serving HTTP(S) or local `plan.txt` with background polling, auto-generated `0600` Ed25519 host key, idle timeout, and max concurrent connection limits.
- **Smart TTY Detection:** Raw `plan.txt` for `ssh -T` pipes/scripts and a minimal scrollable `ratatui` TUI for interactive sessions.
- **Deployment & CI:** GitHub Actions CI + multi-platform release builds (Linux `x86_64`/`aarch64`, macOS `aarch64`/`x86_64`), hardened `systemd` unit (`deploy/dotplan.service`), and `Dockerfile`.

---

## Shipped (`v0.2.0`)

- **No-`$HOME` Support for `dotplan serve`:** Avoid requiring `$HOME`/config lookup when `--source` is explicit (`systemd` `DynamicUser=yes` and minimal containers).
- **Automatic Entry Sorting (`*` → `+` → `-`):** Stably sort each modified date/project block so completed tasks sit on top, fixes (`+`) next, and unfinished (`-`) items at the bottom.
- **Multi-Project Workflows & Project Renaming:** Support multiple `# <Project>` subsections inside one `plan.txt`, interactive `dotplan project` switching/creation/renaming, `--rename` / `--from` / `--list` flags, and `-P`/`--project` entry targeting.
- **Conditional HTTP Polling:** Support `ETag` and `If-Modified-Since` (`304 Not Modified`) in the background poller.
- **Startup Fingerprint Logging:** Log the `SHA256:...` Ed25519 host-key fingerprint on `dotplan serve` startup.
- **In-TUI Search & Help:** `/` incremental search with `n`/`N` match jumping and a `?` keybinding overlay inside the interactive SSH TUI.
- **`dotplan status [--json]`:** Compact one-screen summary of the active project, last update date, and open `- ` items.

---

## Shipped (`v0.3.0`)

- **Post-Quantum SSH Key Exchange:** Upgraded to `russh 0.66` with pure-Rust `kex-mlkem` (`mlkem768x25519-sha256`), eliminating OpenSSH's post-quantum KEX warning with zero C/CMake dependencies.
- **Multi-User `.plans/` Mode:** Point `--source` at a local `.plans/` directory of `<user>.txt` files or a JSON manifest URL to serve `ssh alice@host`, `ssh bob@host`, and a chronological merged team view (`ssh team@host`) from one binary.
- **CLI Standup & Feed Commands:** Added `dotplan log --days <n> [--project] [--json]` and `dotplan rss --link <url> [--output <path>]` for RSS 2.0 XML export.
- **Automated Release Pipeline:** Single `git tag vX.Y.Z` automatically publishes GitHub Releases (4 targets + SHA256s), updates `iJustinCabral/homebrew-tap`, publishes to `crates.io`, and dispatches release notifications to `dotplan-site`.
- **Website & Community (`dotplan.sh`):** 1980s CRT & ASCII landing site with 3-phosphor switcher, one-line `install.sh`, `/llms.txt` agent onboarding, live GitHub download/star telemetry, and opt-in Finger Ring (`/directory.json`).

---

## Shipped (`v0.4.0` – `v0.4.1`) — Daily Mastery + Local AI + Zero-VPS Hub

- [x] **Short Verb Aliases:** `d` (`done`), `t` (`todo`), `f` (`fix`), `n` (`note`), `p` (`project`), `s` (`status`), `l` (`log`) for sub-second daily logging.
- [x] **Prose Notes & Stdin Piping:** `dotplan note "<text>"` for Carmack-style reflections, plus `-` message input from stdin on `done`, `todo`, and `note`.
- [x] **Instant Typo Recovery:** `dotplan amend "<new text>"` (replaces last written entry in place) and `dotplan undo` (restores previous `plan.txt` state from a clean out-of-repo snapshot).
- [x] **Open Item Carryover & Cleanup:** `dotplan carry [--all]` to pull older unfinished `- ` items forward into today's block, and `dotplan drop ["<match>"]` to retire obsolete `- ` items.
- [x] **Repo-Local Discovery & Diagnostics:** Upward `.dotplan.toml` discovery from `cwd`, plus `dotplan doctor [--json]` to verify config, `plan.txt` health, `status_file`, and Git remote readiness.
- [x] **Dynamic Shell Completions:** `dotplan completions <zsh|bash|fish>` with live `-P`/`--project` tab-completion from `plan.txt`.
- [x] **Built-In Local MCP Server (`dotplan mcp`):** Zero-dependency Model Context Protocol server over `stdio` JSON-RPC 2.0 so Claude Code, Claude Desktop, Gemini CLI, Cursor, and Antigravity can natively read, update, and push your `.plan`.
- [x] **Interactive SSH TUI Filters & Team Switching:** `a` (`[ALL]`), `o` (`[OPEN]` `- ` items only), `p` (cycle `# Project`), plus `Tab` / `←` `→` in multi-user `.plans/` mode to switch seamlessly between `@team` and individual members without disconnecting.
- [x] **`cargo-binstall` Metadata:** Zero-compile binary installs via `cargo binstall dotplan`.
- [x] **Zero-VPS Finger Ring Hub Support (`v0.4.1`):** `dotplan serve` natively polls `directory.json` arrays (`[{ "handle", "plan_url" }]`) with `ETag 304` caching, 512 KB per-plan caps, handle/URL validation, and `ssh ring@plan.dotplan.sh` community feed alias.

---

## Shipped (`v0.5.0`) — Interactive Daily `.plan` Studio

- [x] **Bare `dotplan` Interactive Daily TUI (`src/tui_editor.rs`):** Typing `dotplan` in a TTY opens your live `plan.txt` studio with zero quotes or flags (`d`/`t`/`f`/`n` add, `Space` instant resolve, `*`/`+`/`-` direct symbol flip & auto-sort, `e` inline edit, `x` drop, `u` undo/redo, `c` carry, `p`/`Tab` project switch, `P` git push, `?` help; non-TTY fast-fails cleanly for agents).

---

## Shipped (`v0.6.0`) — Streamer & Org-Mode TUI + Zero-Friction First Run

- [x] **Live Auto-Reload on Disk Change:** Poll `plan.txt` mtime (~500ms) inside bare `dotplan` so updates made by an AI agent via `dotplan mcp` (or another terminal) appear live on screen automatically without pressing `r`.
- [x] **Org-Mode Date Folding (`F` / `Z` / `Shift+Tab`):** Collapse/expand older `[YYYY-MM-DD]` blocks so today stays front and center while full history remains one keystroke away.
- [x] **Local TUI Filters & Search:** `/` incremental search (`]`/`[` jump) plus `1` (`[ALL]`), `2`/`o` (`[OPEN]` `- ` only), and `3`/`T` (`[TODAY]` only) filter modes inside bare `dotplan`.
- [x] **Entry Reordering (`J` / `K`):** Nudge items up or down within their `*` / `+` / `-` priority group to prioritize what's next live on stream.
- [x] **Zen / Stream Mode (`z`):** Hide the noisy keybinding footer and render a clean minimal stream badge (`>. dotplan.sh`) ideal for pinning `dotplan` in OBS / screen shares.
- [x] **Zero-Friction First-Run Onboarding:** Running bare `dotplan` with no config in a TTY launches an interactive 10-second setup (`plan.txt` path, login/name, first project) and opens straight into the daily TUI (non-TTY still fast-fails cleanly for agents).

---

## Shipped (`v0.7.0`) — Shareable Recap Cards, Windows & Git Import

- [x] **Shareable `.plan` Recap Cards (`dotplan card` + TUI `C`):** Pure-Rust, zero-browser 16:9 (`1200×675`) PNG terminal card generator (`--theme green|amber|ice`, `--date`, `--project`, `--handle`, `--no-crt`, `-o`) stamped with `>. dotplan.sh` and your SSH handle for 1-click sharing on X and Discord.
- [x] **Windows Release Targets:** Prebuilt `x86_64-pc-windows-msvc` `.zip` archives + SHA256s in GitHub Releases and `cargo-binstall` metadata.
- [x] **`dotplan from-git [--since ...]`:** Inspect recent Git commits (skipping merge & `plan:` auto-commits) and promote selected milestones into `* ` / `+ ` entries in `plan.txt` interactively or via `--all` / `--json`.

---

## Shipped (`v0.8.0`) — Agent Memory Handoff, Atomic Writes & Windows Native Polish

- [x] **1-Call Session Handoff (`dotplan context` + MCP `plan_context` + `dotplan://context` + `dotplan_briefing` prompt):** Token-efficient briefing returning active project, all open `- ` todos, recent Carmack `note` architectural decisions, and last `N` days of log so any fresh AI agent catches up in 1 call.
- [x] **Atomic File Writes Everywhere:** `write_file_atomic` (sibling temp file + `sync_all()` + atomic rename) across all CLI, TUI, and MCP writes so concurrent agents and live workbench panels can never half-write or corrupt `plan.txt`.
- [x] **Intuitive Default `.plan` Location:** `dotplan init` & first-run bare `dotplan` default to `Documents\dotplan\plan.txt` on Windows (and `~/plan.txt` on macOS/Linux) and print the exact path clearly.
- [x] **Native Windows `.exe` Icon & Metadata:** Embedded multi-resolution obsidian/P1-green `>.` icon (`assets/dotplan.ico`) and version/product metadata in `dotplan.exe` via `build.rs` + `winresource`.

---

## Shipped (`v0.9.0`) — Event-Driven Multi-Agent Watch (`dotplan watch`)

- [x] **`dotplan watch` (Multi-Agent Wakeup & Event Stream):** Poll a single `plan.txt` or a shared `.plans/` folder (`justin.txt`, `claude.txt`, `grok.txt`) and emit exact structured JSON diffs whenever new `*` / `+` / `-` / `note` entries arrive.
- [x] **Targeted `@mention` Routing (`--mention @claude`):** Filter events by `@tag` and entry kind (`--on todo|done|fix|note|any`) so each agent only wakes on notes meant for it and stays asleep otherwise.
- [x] **Composable Triggers (`--webhook <url>`, `--exec "<cmd>"`, `--json`):** POST JSON payloads to local/remote webhooks, invoke local commands with `DOTPLAN_EVENT_*` env vars + JSON on stdin, or stream NDJSON to stdout.
- [x] **Cross-Platform CI Hardening:** Pin `macos-15` in `release.yml` for reliable macOS + Homebrew tap updates alongside Linux and Windows.
- [x] **Website Positioning Sync (`dotplan.sh`):** Spotlight `dotplan` as a zero-DB, Git-backed Notion replacement for shared multi-agent memory (`plan_context`, atomic writes, `.plans/`, `dotplan watch`) with a live `2026 Multi-Agent` archive example.

---

## Shipped (`v0.9.1`) — 1.0 Release Candidate Polish & Hardening

- [x] **Interactive TUI Project Picker Modal (`p`):** Select existing projects with `j`/`k` + `Enter` (or press `n` / `+ New project...`) so switching projects never creates accidental typo duplicates.
- [x] **Cross-Process Multi-Agent File Lock (`PlanLock`):** Sibling `.plan.txt.lock` lockfile with stale-lock recovery serializing concurrent CLI, TUI, and MCP read-modify-write cycles losslessly.
- [x] **Frozen `plan.txt` v1.0 Grammar Specification (`SPEC.md`) + Golden Edge-Case Tests:** Formal compatibility contract plus CRLF, UTF-8 BOM, Unicode/emoji, and empty-file coverage.
- [x] **Real Compiled-Binary E2E Test Suite (`tests/cli_e2e.rs`) + Cross-OS CI:** Spawns the compiled `dotplan` binary across CLI, PNG card, RSS, doctor, non-TTY fast-fail, and stdio MCP pipes on Linux, macOS, and Windows.
- [x] **`config.toml` Card Defaults (`card_handle`, `card_theme`), `CHANGELOG.md` & GHCR Multi-Arch Docker Images:** Automated `ghcr.io/ijustincabral/dotplan` (`amd64`/`arm64`) publishing on every tagged release.

---

## Planned (`v1.0.0`) — Official 1.0 Cut & Ecosystem

- [ ] **Dogfood `v0.9.1` live on stream & multi-machine workbench**, fix any tiny paper-cuts, and tag `v1.0.0`.
- [ ] **Submit to `homebrew-core`:** Plain `brew install dotplan` (eligible once repo crosses 75+ GitHub stars / ~30 days old).

---

## Backlog (Post-1.0 Ideas)

- [ ] **`dotplan read <url | @handle | gh:user>`:** Open any remote `plan.txt` URL or Finger Ring `@handle` directly in the local TUI without SSH.
- [ ] **Opt-In Git Hook (`[plan]`):** Lightweight `post-commit` hook that logs commits tagged with `[plan]` automatically.
- [ ] **Key-Authenticated SSH Writes (`dotplan serve --authorized-writers`):** Keep anonymous SSH read-only while allowing authorized Ed25519 keys to run `ssh host done "..."`.
- [ ] **Stateless Remote MCP / Write Bridge:** Optional edge worker (GitHub Contents API) enabling mobile/cloud agents to read and update `plan.txt` with zero database.
- [ ] **Official GitHub Action (`dotplan-action`):** Auto-regenerate `plan.xml` (RSS) on every `plan.txt` push.
