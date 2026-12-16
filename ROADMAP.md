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

## `v0.2.0` — CLI Ergonomics, Multi-Project & Server Polish

- [x] **No-`$HOME` Support for `dotplan serve`:** Avoid requiring `$HOME`/config lookup when `--source` is explicit (clean compatibility with `systemd` `DynamicUser=yes` and minimal containers).
- [x] **Automatic Entry Sorting (`*` → `+` → `-`):** Stably sort each modified date/project block so completed tasks sit on top, fixes (`+`) next, and unfinished (`-`) items at the bottom.
- [x] **Multi-Project Workflows & Project Renaming:** Support multiple `# <Project>` subsections inside one `plan.txt`, interactive `dotplan project` switching/creation/renaming, `--rename` / `--from` / `--list` flags, and `-P`/`--project` entry targeting.
- [ ] **Post-Quantum SSH Key Exchange:** Upgrade `russh` (`0.54+`) to advertise `mlkem768x25519-sha256` and silence OpenSSH's post-quantum KEX warning on modern clients.
- [ ] **Conditional HTTP Polling:** Support `ETag` and `If-Modified-Since` headers in the background poller to minimize bandwidth on frequent polls.
- [ ] **Startup Fingerprint Logging:** Log the SHA256 Ed25519 host-key fingerprint on `dotplan serve` startup so operators can publish it on their site.
- [ ] **In-TUI Search & Help:** Add `/` incremental search inside the interactive SSH TUI and a `?` keybinding overlay.

---

## `v0.3.0+` — Multi-User & Distribution

- [ ] **Multi-User `.plans/` Mode:** Allow `--source` to point at a `.plans/` directory (or index manifest) so teams and small studios can host `ssh alice@plan.example.com`, `ssh bob@plan.example.com`, and a merged team/studio view from a single binary.
- [ ] **Package Managers & Containers:**
  - Publish to `crates.io` (`cargo install dotplan`).
  - Homebrew formula/tap (`brew install dotplan`).
  - Automated multi-arch container images on GHCR (`ghcr.io/<owner>/dotplan`).
- [ ] **Community Stats & Opt-In `.plan` Directory (`dotplan.sh`):**
  - **Privacy-respecting install counts:** Pull public GitHub Release asset download counts (plus future `crates.io` / Homebrew stats) to show total installs on `dotplan.sh` with zero phone-home telemetry in the binary.
  - **Opt-in live `.plan` directory ("finger ring"):** Let anyone hosting a public `dotplan serve` server list their `ssh` address + `plan.txt` URL (e.g. via a simple JSON PR) to showcase active builders and live server count on `dotplan.sh`.
- [ ] **CLI Quality-of-Life:**
  - `dotplan status` — compact one-screen summary of current project, last update date, and open `- ` count.
  - `dotplan log --days <n>` — filter recent date blocks for weekly standups or changelogs.
  - Optional RSS/Atom feed generator from `plan.txt` sections so readers can subscribe in feed readers alongside `ssh`.
