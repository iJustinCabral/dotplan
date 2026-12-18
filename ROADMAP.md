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

## Planned (`v0.6.0`) — Shareable Cards, Git-Native & Remote Agent Loop

- [ ] **Shareable `.plan` Cards (`dotplan card` + `dotplan.sh/card`):** Export today's build log as a crisp 16:9 1980s CRT terminal image (`P1·GREEN` / `P3·AMBER` / `P4·ICE`) stamped with `ssh <handle>@plan.dotplan.sh · dotplan.sh` for 1-click sharing on X, iMessage, and Discord.
- [ ] **`dotplan read <url | @handle | gh:user>`:** Open any remote `plan.txt` URL, Finger Ring `@handle`, or GitHub profile `plan.txt` directly in the local `ratatui` TUI with zero SSH server required.
- [ ] **`dotplan from-git [--since ...]`:** Inspect recent Git commits and promote selected milestones into `* ` / `+ ` entries in `plan.txt` without writing updates twice.
- [ ] **Opt-In Git Hook (`[plan]`):** Lightweight `post-commit` hook that logs commits tagged with `[plan]` automatically.
- [ ] **`dotplan deploy` Config Generator & `fly.toml`:** Generate tailored `systemd`, `docker-compose.yml`, Fly.io (`fly.toml`), and safe Ubuntu `ssh.socket` snippets from CLI flags.
- [ ] **Multi-Arch Container Images on GHCR:** Automated `ghcr.io/<owner>/dotplan` Linux `amd64`/`arm64` images on every tag for 60-second Fly.io / Railway / Docker deploys.
- [ ] **Key-Authenticated SSH Writes (`dotplan serve --authorized-writers`):** Keep anonymous SSH 100% read-only while allowing authorized Ed25519 keys to run `ssh host done "..."` and commit straight to Git.
- [ ] **Stateless Remote MCP / Write Bridge:** Optional edge worker / remote MCP connector (GitHub Contents API + Bearer token) enabling cloud & mobile agents (Gemini App, Grok, ChatGPT, iPhone Shortcuts) to read and update `plan.txt` with zero database.
- [ ] **Official GitHub Action (`dotplan-action`):** Auto-regenerate `plan.xml` (RSS) and optional static HTML archive on every `plan.txt` push.

---

## Planned (`v1.0.0`) — Frozen Spec & Longevity

- [ ] **Frozen `plan.txt` v1.0 Grammar Specification:** Formal backward-compatibility guarantee across all future parsers and editors.
- [ ] **Submit to `homebrew-core`:** Plain `brew install dotplan` (eligible once repo crosses 75+ GitHub stars / ~30 days old).
- [ ] **Multi-Arch Container Images on GHCR:** Automated `ghcr.io/<owner>/dotplan` Linux `amd64`/`arm64` images on every tag.
- [ ] **Windows Release Targets:** Prebuilt `x86_64-pc-windows-msvc` `.zip` archives plus `scoop` / `winget` manifests.
