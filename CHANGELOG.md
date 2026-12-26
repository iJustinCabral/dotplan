# Changelog

All notable changes to `dotplan` are documented in this file.

## [0.9.1] — 2026-12-26 (1.0 Release Candidate Polish)

- **Interactive Project Picker in TUI (`p`):** Pressing `p` in bare `dotplan` now opens a selectable modal listing all existing projects (with `*` on active) plus `+ New project...` (`n`), eliminating accidental duplicate projects from typos.
- **Cross-Process Multi-Agent File Lock (`PlanLock`):** Serializes concurrent read-modify-write updates across CLI, TUI, and MCP processes via a sibling `.plan.txt.lock` lockfile with stale-lock recovery.
- **Frozen `plan.txt` v1.0 Format Specification:** Added [`SPEC.md`](./SPEC.md) + golden edge-case tests (CRLF preservation, UTF-8 BOM, Unicode/emoji, empty plans).
- **Config Defaults for Recap Cards:** Optional `card_handle` and `card_theme` (`green` | `amber` | `ice`) keys in `config.toml` are applied automatically by `dotplan card` and TUI `C`.
- **Real Compiled-Binary E2E Test Suite (`tests/cli_e2e.rs`):** End-to-end binary verification across CLI commands, PNG card output, RSS, doctor, non-TTY safety, and stdio MCP pipes on Linux, macOS, and Windows CI.
- **Multi-Arch GHCR Docker Images:** Automated `ghcr.io/ijustincabral/dotplan` (`amd64`/`arm64`) publishing on every tagged release.

## [0.9.0] — 2026-12-26

- Added `dotplan watch` (`--source`, `--on`, `--mention`, `--webhook`, `--exec`, `--json`) to monitor `plan.txt` or shared `.plans/` folders and wake agents on matching entries.
- Pinned macOS release runner to `macos-15` for reliable Homebrew tap updates.

## [0.8.0] — 2026-12-25

- Added 1-call agent memory handoff: `dotplan context` (alias `ctx`), MCP `plan_context` tool, `dotplan://context` resource, and `dotplan_briefing` MCP prompt.
- Switched all `plan.txt`, `config.toml`, undo snapshot, and `status.txt` writes to atomic sibling temp-file + `sync_all()` + rename.
- Improved default `plan.txt` location (`Documents\dotplan\plan.txt` on Windows, `~/plan.txt` on macOS/Linux) and embedded multi-resolution `>.` icon (`assets/dotplan.ico`) in `dotplan.exe`.

## [0.7.0] — 2026-12-21

- Added pure-Rust 16:9 (`1200×675`) CRT PNG recap card generator (`dotplan card` + TUI `C` key) with embedded SIL-OFL IBM Plex Mono and `green` / `amber` / `ice` themes.
- Added `dotplan from-git` to inspect recent commits and promote milestones into `plan.txt`.
- Added Windows `x86_64-pc-windows-msvc` `.zip` release builds and `cargo-binstall` metadata.

## [0.6.0] — 2026-12-18

- Streamer & Org-Mode TUI upgrades: 500ms live disk auto-reload, Org-mode date folding (`F` / `Z` / `Shift+Tab`), local filters (`1` / `o` / `T`), `/` incremental search (`]` / `[`), `J`/`K` group reordering, `z` Zen/Stream mode, and zero-friction first-run onboarding on bare `dotplan`.

## [0.5.0] — 2026-12-18

- Bare `dotplan` in an interactive TTY opens a full `ratatui` daily `.plan` TUI studio (`d`/`t`/`f`/`n`, `Space` resolve, `*`/`+`/`-` symbol flip, `e` edit, `x` drop, `u` undo, `c` carry, `p`/`Tab` project switch, `P` push).

## [0.4.0] – [0.4.1] — 2026-12-16

- Short verb aliases (`d`/`t`/`f`/`n`/`p`/`s`/`l`), `note`, stdin `-`, `amend`, `undo`, `carry`, `drop`, upward `.dotplan.toml` discovery, `doctor [--json]`, dynamic shell completions, built-in stdio MCP server (`dotplan mcp`), SSH TUI filters & `Tab` multi-user switching, and `directory.json` Finger Ring hub (`ssh ring@plan.dotplan.sh`).

## [0.3.0] — 2026-12-16

- Post-quantum SSH KEX (`russh 0.66` + `mlkem768x25519-sha256`), multi-user `.plans/` mode, `log` and `rss` export, crates.io + Homebrew automated release pipeline.

## [0.2.0] — 2026-12-16

- Stable `*` → `+` → `-` auto-sorting, multi-project subsections & renaming, `status`, `ETag` 304 HTTP polling, SSH TUI `/` search and `?` help, no-`$HOME` `systemd DynamicUser` support.

## [0.1.0] — 2026-12-15

- Initial release: local CLI (`init`, `done`, `todo`, `fix`, `project`, `edit`, `show`, `push`) and single-binary read-only SSH server (`dotplan serve`) with interactive `ratatui` viewer and `ssh -T` raw mode.
