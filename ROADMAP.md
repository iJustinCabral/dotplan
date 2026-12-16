# `dotplan` Roadmap

Living roadmap for upcoming releases, ideas, and open-source milestones.

## Shipped (`v0.1.0`)

- **Local CLI:** `init`, `done`, `todo`, `fix` (interactive picker + in-place `- ` replacement), `project` (with optional 1-line `status_file`), `edit`, `show [--json]`, and `push` via system `git`.
- **Agent-First Ergonomics:** Non-TTY detection with fast-fail usage errors, deterministic flags, clean `stdout`/`stderr` separation, and `AGENTS.md`.
- **Read-Only SSH Server (`dotplan serve`):** Single binary serving HTTP(S) or local `plan.txt` with background polling, auto-generated `0600` Ed25519 host key, idle timeout, and max concurrent connection limits.
- **Smart TTY Detection:** Raw `plan.txt` for `ssh -T` pipes/scripts and a minimal scrollable `ratatui` TUI for interactive sessions.
- **Deployment & CI:** GitHub Actions CI + multi-platform release builds (Linux `x86_64`/`aarch64`, macOS `aarch64`/`x86_64`), hardened `systemd` unit (`deploy/dotplan.service`), and `Dockerfile`.

---

## Open-Source Website & Agent Onboarding (`dotplan.sh`)

- [x] **Standalone Docs & Landing Site:** Minimal, fast static Astro site ([dotplan-site](https://github.com/iJustinCabral/dotplan-site)) explaining the Carmack `.plan` philosophy, featuring a live `ssh` demo command, side-by-side workflow preview, and 5-minute quickstart.
- [x] **One-Liner Installer (`install.sh`):** Cross-platform shell installer (`curl -fsSL https://dotplan.sh/install.sh | sh`) that detects OS/arch, verifies the SHA256 checksum from GitHub Releases, and installs `dotplan` into `~/.local/bin`.
- [x] **Agent-Ready `/llms.txt`:** Deterministic `https://dotplan.sh/llms.txt` plus a copy-pasteable 1-line prompt so any coding agent can install, configure, and deploy `dotplan` end-to-end.

---

## Shipped (`v0.2.0`)

- [x] **No-`$HOME` Support for `dotplan serve`:** Avoid requiring `$HOME`/config lookup when `--source` is explicit (clean compatibility with `systemd` `DynamicUser=yes` and minimal containers).
- [x] **Automatic Entry Sorting (`*` → `+` → `-`):** Stably sort each modified date/project block so completed tasks sit on top, fixes (`+`) next, and unfinished (`-`) items at the bottom.
- [x] **Multi-Project Workflows & Project Renaming:** Support multiple `# <Project>` subsections inside one `plan.txt`, interactive `dotplan project` switching/creation/renaming, `--rename` / `--from` / `--list` flags, and `-P`/`--project` entry targeting.
- [x] **Conditional HTTP Polling:** Support `ETag` and `If-Modified-Since` (`304 Not Modified`) in the background poller to minimize bandwidth on frequent polls.
- [x] **Startup Fingerprint Logging:** Log the `SHA256:...` Ed25519 host-key fingerprint on `dotplan serve` startup so operators can verify/publish it directly from logs.
- [x] **In-TUI Search & Help:** `/` incremental search with `n`/`N` match jumping and a `?` keybinding overlay inside the interactive SSH TUI.
- [x] **`dotplan status [--json]`:** Compact one-screen summary of the active project, last update date, and open `- ` items.

---

## Shipped (`v0.3.0`)

- [x] **Post-Quantum SSH Key Exchange:** Upgraded to `russh 0.66` with pure-Rust `kex-mlkem` (`mlkem768x25519-sha256`), eliminating OpenSSH's post-quantum KEX warning with zero C/CMake dependencies.
- [x] **Multi-User `.plans/` Mode:** Point `--source` at a local `.plans/` directory of `<user>.txt` files or a JSON manifest URL to serve `ssh alice@host`, `ssh bob@host`, and a chronological merged team view (`ssh team@host`) from one binary.
- [x] **CLI Standup & Feed Commands:** Added `dotplan log --days <n> [--project] [--json]` and `dotplan rss --link <url> [--output <path>]` for RSS 2.0 XML export.
- [x] **Automated Release Pipeline:** Single `git tag vX.Y.Z` automatically publishes GitHub Releases (4 targets + SHA256s), updates `iJustinCabral/homebrew-tap`, publishes to `crates.io`, and dispatches release notifications to `dotplan-site`.

---

## Up Next (`v0.4.0+`) — Ecosystem & Scale

- [ ] **Package Managers & Containers:**
  - [x] Homebrew tap (`brew install iJustinCabral/tap/dotplan` via [homebrew-tap](https://github.com/iJustinCabral/homebrew-tap), auto-updated from `release.yml`).
  - [ ] Submit to `homebrew-core` for plain `brew install dotplan` (eligible once repo crosses 75+ GitHub stars / ~30 days old).
  - [x] Publish to `crates.io` (`cargo install dotplan`, live at [crates.io/crates/dotplan](https://crates.io/crates/dotplan) + auto-published from `release.yml`).
  - [ ] Automated multi-arch container images on GHCR (`ghcr.io/<owner>/dotplan`).
- [x] **Community Stats & Opt-In `.plan` Directory (`dotplan.sh`):**
  - **Privacy-respecting install counts:** Pulls public GitHub Release `.tar.gz` download counts and stars into the `dotplan.sh` telemetry strip (build-time + cached client refresh) with zero phone-home telemetry in the binary.
  - **Opt-in live `.plan` directory ("finger ring"):** Backed by `public/directory.json` on `dotplan.sh` (also served at `https://dotplan.sh/directory.json`) with one-click PR onboarding for builders running `dotplan serve`.
- [x] **Release → Website Sync Automation (`dotplan` → `dotplan-site`):**
  - Dispatches `dotplan-release` from `release.yml` + local agent skill (`sync-dotplan-site`) and Playwright preview screenshot script in `dotplan-site` to open reviewable PRs with desktop/mobile screenshots on every release.
