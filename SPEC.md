# `plan.txt` Format Specification (v1.0)

`dotplan` stores all state in a single UTF-8 plain-text file (`plan.txt`). This specification defines the frozen v1.0 grammar and backward-compatibility guarantees for parsers, editors, MCP servers, and SSH viewers.

## 1. Compatibility Guarantee

- Any `plan.txt` conforming to this v1.0 specification will parse identically across all `1.x` releases of `dotplan`.
- Lossless editing: `dotplan` MUST preserve hand-written headers, older date sections, line endings (`\n` or `\r\n`), and indented prose continuations outside modified blocks.
- Zero sidecar database: `cat plan.txt` MUST remain human-readable without any external tool.

## 2. File Structure

A `plan.txt` file consists of two regions separated by a `Plan:` line:

```text
Login: alice                           Name: Alice
Project: Bench Computer v2
Updated: 2026-12-26

Plan:
[2026-12-26]
# Bench Computer v2
* Wired 16GB Pi 5 carrier board to 5V/5A rail
+ Fixed I2C pull-up bounce on rev2 PCB
- Measure peak draw under continuous inference
Keeping the surface cache flat in L1 beat every clever tree layout I tried.
```

### 2.1 Header Region (above `Plan:`)

All header keys are matched case-insensitively and are optional:

- `Login: <username>` — optionally followed on the same line by `Name: <Display Name>` (classic UNIX `finger` layout) or on a separate `Name:` line.
- `Project: <title>` — active project name.
- `Updated: YYYY-MM-DD` — ISO-8601 date of last update.

### 2.2 `Plan:` Marker

A line whose trimmed text equals `Plan:` (case-insensitive) begins the chronological log body.

### 2.3 Date Sections

- Format: `[YYYY-MM-DD]` on its own line (10-char ISO-8601 date inside square brackets).
- Ordering: newest date block at the top directly under `Plan:`, separated from older date blocks by a single blank line.

### 2.4 Project Subsections

- Format: `# <Project Title>` on its own line inside a date block.
- Entries following `# <Project Title>` belong to that project until the next `# ` header or next `[YYYY-MM-DD]` date header.
- Entries without a `# ` header inherit the file's top-level `Project:` header when queried or filtered.

### 2.5 Entries & Canonical Sort Order

Within each date/project block, entries use three ASCII prefixes plus unprefixed prose notes:

| Prefix | Kind | Meaning | Sort Rank |
| :--- | :--- | :--- | :--- |
| `* ` | `done` | Completed / shipped milestone | 0 (top) |
| `+ ` | `fix` | Resolved open item / bug fix | 1 (middle) |
| `- ` | `todo` | Open task / known issue / next up | 2 (bottom) |
| *(none)* | `note` | Unprefixed Carmack-style prose reflection | 3 (after bullets) |

- When `dotplan` modifies a block, entries in that block are sorted **stably** by rank (`* ` → `+ ` → `- ` → prose notes), preserving relative order within each group.
- Indented lines (leading space or tab) immediately following an entry are treated as continuation lines belonging to that entry.

## 3. Multi-User & Multi-Agent Layouts

### 3.1 `.plans/` Directory

A directory containing `<handle>.txt` (or `<handle>.plan`) files, each conforming to Section 2. The filename stem serves as the SSH username / agent actor (`claude.txt` → `claude`).

### 3.2 Finger Ring Manifest (`directory.json`)

A JSON array of objects served over HTTP(S):

```json
[
  {
    "handle": "alice",
    "plan_url": "https://example.com/plan.txt"
  }
]
```

- `handle`: `1..=32` ASCII alphanumeric, `-`, or `_` characters (excluding reserved names `team`, `all`, `ring`).
- `plan_url`: `http://` or `https://` URL returning a UTF-8 `plan.txt` (default 512 KB cap per file).

## 4. Concurrency & Atomicity

Writers MUST serialize read-modify-write sequences using a sibling advisory lockfile (`.<filename>.lock`) and replace `plan.txt` atomically via a sibling temp file + `sync_all()` + rename.
