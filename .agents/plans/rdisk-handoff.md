# Approved implementation decisions

- Uniform project threshold: 30 days.
- Agent uploads to SSH hosts are allowed.
- All workspace crates use Rust 1.95.

# Handoff: build rdisk, a disk cleaner, on Rake

You are implementing a macOS-first disk cleaner app called **rdisk** in its own repository at
`~/Documents/GitHub/rdisk`, which is already prepared (AGENTS.md, workflow, scripts). Rake is a
path dependency at `../rake`; do not add rdisk to the Rake workspace. It is a proof app for Rake: it must exercise Rake's GPUI views, managed async work,
commands for agents, and packaging, and it must be genuinely good at cleaning a developer's Mac.

Before writing code, read:

- `AGENTS.md`, `.agents/workflow/rust/AGENTS.md`, `architecture.md`, `testing.md`, `stacks.md`
- `examples/files` and `examples/notes` for how a Rake app is laid out (`#[rake::app]`,
  `rake::view!` behind `experimental-view`, `rake-build` in `build.rs`, bundle metadata)
- `crates/rake-ui` for existing theme and view helpers you should reuse

Visual reference (if you can open it): https://claude.ai/artifact/WHLjjaibMgsYa99NTAhsjE, artboard
"A · Title bar holds the action". The spec below is complete without it.

## Product in one paragraph

On launch rdisk scans the selected disk, then shows one window: a sidebar of machines and their
disks, and a main pane with the disk name, one **Clean** button, a cell bar showing what was found
per category, and an expandable list of categories and their items with checkboxes. The user ticks
or unticks, presses Clean, everything goes to the Trash (or the tool's own cleaner), and Undo is
offered. Remote machines are reached over SSH and look exactly like local ones.

## Workspace layout

Put every crate at `crates/<crate-name>/` in the rdisk repository root (for example
`crates/rdisk-scan`), with the root `Cargo.toml` as the workspace. Do not nest them under
`apps/`. Assets go in `assets/` at the repository root. Keep each crate small
with one owner of its domain. Only `rdisk-ui` and `rdisk` depend on Rake/GPUI.

| Crate | Kind | Owns |
|---|---|---|
| `rdisk-model` | lib | Domain types only, no IO: `Machine`, `Volume` (kind SSD/HDD/network, capacity, free), `Category`, `Item`, `Tier` (Safe / Rebuild / Review), `Bytes` newtype, `Selection`, `CleanPlan`, `ScanEvent`. Serde for everything that crosses a process. |
| `rdisk-rules` | lib | The rule catalog: how each kind of cleanable thing is detected, its tier, staleness signal, "how to get it back" text and clean action. Data-driven table plus small matchers. Pure; testable against fixture trees. |
| `rdisk-scan` | lib | Fast filesystem walk. Phase 1 probes known paths from the rules (sub-second). Phase 2 walks `$HOME` in parallel, stops descending once a rule matches, sizes matched subtrees in the background, dedupes hardlinks by `(dev, inode)`, and streams `ScanEvent`s. Caches the last result so relaunch is instant. |
| `rdisk-volumes` | lib | Enumerate mounted volumes with capacity, free space, SSD vs HDD (DiskArbitration / IOKit on macOS, `/sys/block/*/queue/rotational` on Linux), and removable/external flags. |
| `rdisk-clean` | lib | Execute a `CleanPlan`: move to Trash by default, or run the tool's own cleaner (`brew cleanup`, `docker system prune`, `xcrun simctl delete unavailable`, `cargo`/`npm` cache commands). In-use guard (skip paths held by running processes). Undo journal. Dry-run mode that returns the exact plan without touching disk. |
| `rdisk-remote` | lib | Run scans and cleans on another machine over SSH. Shell out to the system `ssh` (honours `~/.ssh/config`, agent, ControlMaster) and speak newline-delimited JSON of `rdisk-model` types to `rdisk-agent` on the remote side. Handles connect, upload/version check of the agent, streaming, cancel. |
| `rdisk-agent` | bin | Headless binary that runs `rdisk-scan`, `rdisk-volumes` and `rdisk-clean` and talks JSON over stdin/stdout. Built for macOS and Linux (static musl for Linux). |
| `rdisk-ui` | lib | All Rake/GPUI views: sidebar, title row, cell bar, category list with expandable rows, scanning and cleaned states. No filesystem access; takes state and emits intents. |
| `rdisk` | bin | `#[rake::app]` entry point. Wires services, owns app state, runs scans as Rake-managed tasks, and exposes agent commands. Bundle metadata, icon, Full Disk Access prompt. |

If two crates turn out to be trivially small, merging them is fine; record why in the PR.

## What to detect (`rdisk-rules`)

Paths below are a starting point. Verify each one on a real machine and in each tool's docs before
encoding it; versions move them.

**Per-project build output**, found by a marker file in the parent directory. Tier: Rebuild.
Staleness comes from the project's last git commit or newest source mtime, never from the build
folder's own mtime. Preselect only when stale (default: no commit in 30 days).

- `package.json`: `node_modules`, `.next`, `.nuxt`, `.turbo`, `.svelte-kit`, `.parcel-cache`, `dist`
- `Cargo.toml`: `target/` (detect a shared `CARGO_TARGET_DIR` and count it once)
- `pyproject.toml` / `requirements.txt`: `.venv`, `__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `.tox`
- `Package.swift` / `*.xcodeproj`: `.build`, `build/`, `Pods/`
- `build.gradle` / `pom.xml`: `build/`, `.gradle/`, `target/`
- Others: `.zig-cache`, Elixir `_build` + `deps`, `.dart_tool`, `.terraform`
- Git worktrees whose branch is merged or deleted and that have nothing to commit

**Global toolchain caches.** Tier: Safe. Selected by default.

- npm `_cacache`, pnpm store (hardlinked into `node_modules`, so report real reclaimable bytes), Yarn, Bun
- Cargo `registry` and `git`, unused rustup toolchains (Rebuild)
- pip, uv, poetry, conda pkgs; Go module and build caches; Gradle caches; Maven `~/.m2`
- Xcode DerivedData (Rebuild), Archives (Review), iOS DeviceSupport, unavailable simulators
- Homebrew cache, CocoaPods cache, Docker images/build cache (via `docker`), Playwright/Puppeteer browsers

**AI tools.**

- Claude Code and Codex: debug logs, shell snapshots, caches = Safe. Session transcripts older than
  30 days = Review (they are history, not cache). Never preselect Review.
- Cursor / VS Code / Windsurf / Zed: `Cache`, `CachedData` = Safe; `workspaceStorage` = Review
- Local models (`~/.ollama/models`, `~/.cache/huggingface`, LM Studio) = Review

**System.** App caches in `~/Library/Caches` and Electron app caches = Safe; `~/Library/Logs` and
crash reports = Safe; Trash (needs Full Disk Access) = Safe; `.dmg`/`.pkg` in Downloads, iOS
backups and old downloads = Review; temp files untouched for 3 days = Safe.

Rules of the catalog:

- One owner per byte. "Large files" and "by age" are views over items, never extra categories.
- Each rule carries: id, category, tier, detector, staleness signal, regenerate hint (shown in UI),
  clean action (trash or tool command).
- Skip anything a running process holds open (dev server, Docker, Xcode, open apps). Surface it as
  "skipped, in use" instead of failing.

## Categories shown in the UI

| Category | Color | Kubai icon | Examples |
|---|---|---|---|
| Developer | `#7C5CFA` | `file-code` | project build output, DerivedData, worktrees |
| Package caches | `#FF6B3D` | `cube` | npm, pnpm, cargo, pip, Homebrew |
| Agent sessions | `#12B886` | `sparkles` | Claude Code, Codex, Cursor history |
| App caches | `#3B82F6` | `layers` | browsers, Slack, Spotify |
| Logs | `#F5B700` | `file` | app logs, crash reports |
| Installers | `#F0509A` | `download` | `.dmg`, `.pkg` in Downloads |
| Temporary files | `#22B8CF` | `hourglass` | `$TMPDIR` |

Icons come from Kubai Icons (https://icons.kubai.design). Check its license, then vendor the static
SVGs (`kubai-icons-static`, or the color API) into `assets/`; do not fetch at runtime.
Item rows use the real app or file icon from the OS (`NSWorkspace.icon(forFile:)` on macOS); fall
back to the category icon.

## UI spec (`rdisk-ui`)

Compact macOS app. Default window 860 x 560, resizable. Light theme first; keep colors as theme
tokens so dark mode can follow.

- **Type:** Geist for text, Geist Mono for every size and path. Base 13 px. Use weights 400 and 500
  only (600 is reserved for 7 px badges). No bold.
- **Spacing:** 8 px grid. 16 px from every window edge, 8 px between icon and text.
- **Sidebar (216 px, `#F6F6F8`, 1 px right border `#ECECEF`):**
  - Top row 52 px: traffic lights on the left, a show/hide sidebar button on the right.
  - Disks are grouped by machine. Each group heading has an icon, the name and a status on the
    right: laptop icon, "This Mac", green "Local" dot; or server icon, host name, "SSH" dot.
  - Each disk row shows: a drive icon with a 7 px SSD/HDD badge, the name (13 px, 500), a 4 px
    used/free bar, and "x GB free of y" (11.5 px, sizes in mono).
  - The selected disk is a white card with a 1 px `#E2E2E7` border and a faint shadow.
  - The sidebar shows no "to clean" numbers; those belong to the main pane.
  - At the bottom, a dashed "Add disk or SSH host" button.
- **Title row (52 px):** the disk name (15 px, 500) on the left. The only accent-colored button,
  "Clean 46.6 GB" (`#6D4ED8`, 30 px tall, radius 8), on the right. Nothing else.
- **Cell bar:** one 30 px progress bar made of 1 GB cells: rounded rectangles (radius 4) with a 2 px
  gap and 4 px extra gap between categories, in category order. A solid cell will be cleaned; a 20%
  tint of the same color is kept. Below it, one wrapping legend line per category: color chip,
  short name, and "chosen/total" in mono. It updates live as the selection changes.
- **Category list:**
  - Rows are 36 px with a 1 px `#F0F0F2` divider. Grid: checkbox (15 px box filled with the category
    color; a dash when partly selected), icon 26 px, name (13.5 px, 500) plus description (12 px
    grey), a folder-chip column, the risk label (10 px uppercase tracked, ink Safe `#0B7A59`,
    Rebuild `#B4410B`, Review `#5B3FD6`), size in mono, and a chevron on the far right.
  - Expanded items are 28 px rows on `#FBFBFC`. Each shows a checkbox, the real icon with a language
    badge (RS, SW, JS, GIT...), the project name, a mono chip naming exactly what is deleted
    (`node_modules · .next`), a note ("Stale 2 y" in orange, "Active today" in grey) and the size.
- **States:**
  - Scanning: rows stream in, sizes count up, and the bar fills.
  - Ready: as above.
  - Cleaning: progress per category.
  - Cleaned: amount freed, skipped items with the reason, Undo.
- **Full Disk Access:** when it is missing, show an inline row with an "Allow" button that opens
  System Settings. Never block the rest of the app.

### Fidelity rules (the first attempt missed these)

Layout A is the source of truth. Match it measurement for measurement and compare a screenshot
of the running app with the mockup before calling the UI done.

- No footer or status bar. Status, Rescan, Cancel and Undo live in the title row or inline in the
  list, never in a bottom bar.
- The cell bar fills the full width as one bar: cells grow to fill (`flex: 1`), not fixed 8 px
  with horizontal scrolling. If there are more GB than fit, one cell stands for more than 1 GB.
- Category rows show the description text from the rules, not "N items" plus "N folders".
- Draw checkmarks, dashes, chevrons and the sidebar toggle as vector icons, not text glyphs.
- Disk usage bars use the disk-kind color (SSD violet, HDD grey); badges are colored pills with
  white text.
- Item notes give staleness in real units ("Stale 2 y", "Active today"), and the chip lists every
  folder that will be deleted (`node_modules · .next`), not only the last path component.
- Language badges on item icons are colored pills (RS orange, JS amber, SW orange, GIT violet).
- The clean plan is reviewed in a sheet over the window, not as a raw list of paths in the page.
- Use theme tokens for every color; no inline hex values in views.

## Agent commands (`rdisk`)

Expose Rake commands with argument and result schemas so the CLI and agents can drive the app:
`volumes.list`, `scan.start {volume}`, `scan.results`, `selection.set {ids, on}`,
`clean.plan` (dry run, returns exact paths and bytes), `clean.run {plan_id}`, `clean.undo`. A
`clean.run` from the CLI must require the plan id from a prior `clean.plan`.

## Safety rules (non-negotiable)

- Default action is move to Trash. Permanent delete only through a tool's own cleaner or an
  explicit setting.
- Never follow symlinks out of a matched folder. Never touch anything outside rule matches.
- Review tier is never preselected and never cleaned by "Smart Clean".
- Tests run only against temp directories built by the test. No test may scan or clean the real
  home directory.
- Remote cleaning shows the same plan and confirmation as local.

## Milestones

1. `rdisk-model`, `rdisk-rules` with fixture-tree tests for every detector.
2. `rdisk-scan` and `rdisk-volumes`: a CLI subcommand that prints a JSON scan of a temp tree and of
   `$HOME`, with timing. Target: a typical developer home in under 10 s, with first results in
   under 1 s.
3. `rdisk-clean` with dry run, Trash, in-use skip and undo, tested on temp trees.
4. `rdisk-ui` and the `rdisk` app with live scanning, selection and clean against the local disk.
5. `rdisk-agent` and `rdisk-remote`: add an SSH host, scan and clean it.
6. Packaging through Rake's bundle tooling, an icon, and Full Disk Access onboarding.

Each milestone ends with formatting, clippy and tests passing for the touched crates (use the
commands in `.agents/workflow/rust`), plus a short report in `.agents/reports/`.

## Open questions to raise with the user, not decide alone

- Staleness threshold defaults per project type.
- Whether remote hosts may receive an uploaded `rdisk-agent` binary or must have it preinstalled.
