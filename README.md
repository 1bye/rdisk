# rdisk

**The disk-cleaning CLI for AI agents.** One command sees the whole machine — or an SSH host — and produces a reviewed cleanup plan; an agent can then execute only that plan. No arbitrary paths, Trash plus undo by default.

```sh
rdisk scan --json          # inventory: what's using space, in JSON
rdisk plan --json          # turn the scan into an exact, reviewed plan
rdisk clean --plan <id>    # execute only that plan — nothing else
rdisk undo                 # put it all back
```

rdisk finds developer build output, package caches, app caches, logs, old agent transcripts, installers, models, and temporary files. It is built with [Rake](https://github.com/rake-rs/rake) (Rust 1.98+, macOS 13+ desktop target) and ships as a desktop app, a read-only CLI, and a headless SSH agent that shares the same rules, selection, and plan execution.

## Install

```sh
# Homebrew (recommended)
brew install 1bye/rdisk/rdisk

# Prebuilt release binary (macOS arm64 / x86_64)
curl -L https://github.com/1bye/rdisk/releases/latest/download/rdisk-aarch64-apple-darwin.tar.gz | tar -xz
sudo install -m 755 rdisk/rdisk /usr/local/bin/rdisk

# From source (Rust 1.98+)
cargo install --git https://github.com/1bye/rdisk rdisk
# or build the workspace checkout:
cargo build --release && ./target/release/rdisk
```

The headless `rdisk-agent` binary used for SSH hosts is built for macOS and statically linked Linux musl and is attached to each release; `rdisk` uploads it automatically when needed.

## Quickstart (30 seconds)

```sh
rdisk scan --json > scan.json     # see what is using disk space
rdisk plan --json                 # review the proposed plan (safe by default)
rdisk clean --plan <plan-id>      # move the planned items to Trash
rdisk undo                        # restore everything, any time
```

Safe caches start selected. Review items — transcripts, models, archives, backups, downloads — start unselected. The default action moves matched data to the OS Trash and keeps an undo journal that survives restart. Moving to Trash does **not** free disk space until it is emptied.

## Use it from Claude Code / Codex / any agent

rdisk is designed to be driven by an agent. The CLI speaks JSON end to end, so an agent can scan, plan, review, execute, and undo without parsing prose:

```sh
# 1. Scan — inventory of recoverable space, machine-readable
rdisk scan --json

# 2. Plan — a single-use plan ID plus the exact paths and actions
rdisk plan --json

# 3. Clean — execute only that plan; caller-supplied paths are rejected
rdisk clean --plan <plan-id>

# 4. Undo — restore every moved item, refusing to overwrite recreated output
rdisk undo
```

Remote hosts are supported through the desktop app's **Add disk or SSH host** and the headless `rdisk-agent --serve` protocol (see [SSH hosts and uploads](#ssh-hosts-and-uploads)); an `--ssh` flag for the CLI is planned.

## Safety model

- **Plans, not paths.** `clean` accepts only a plan ID issued by `plan`. A client cannot supply arbitrary paths, and an old or consumed plan ID is refused.
- **Trash by default.** The default action moves files to the OS Trash with a persistent journal; `undo` restores them and refuses to clobber recreated output.
- **Fail closed.** Open paths are skipped; an unavailable in-use check blocks the item. Symlinks are not followed, mounted subtrees are rejected during sizing, and names outside the rules can never reach `clean`.
- **Nothing runs undeclared.** uv/pnpm use their supported cache cleaners; git worktrees, toolchains, simulators, and Docker use their own tools. These operations cannot be undone and are labeled as such in the plan.
- **Read-only where it matters.** Docker storage, simulator runtimes, and remote inventories are reported read-only and excluded from the cleanup total.

## Benchmarks

Placeholder — fill in measured numbers before launch.

| Scenario | Disk | Before | After | Time |
| --- | --- | --- | --- | --- |
| Fresh macOS dev machine | 1 TB | _TBD_ | _TBD_ | _TBD_ |
| Heavy agent-transcript home | 2 TB | _TBD_ | _TBD_ | _TBD_ |
| SSH host (Linux, Docker-heavy) | 500 GB | _TBD_ | _TBD_ | _TBD_ |

## Desktop app

Choose a disk and press **Scan** for quick results, or **Deep Scan** for the full inventory. Expand a category to change its selection. **Clean** shows which items can be cleaned and lists each skipped path with its reason. **Confirm Clean** executes the eligible part of the plan once. Changes to selection or a new scan invalidate the plan.

- Safe caches start selected. Project output starts selected only after 30 days without source/commit activity. Build-folder timestamps do not establish staleness.
- Review items—including transcripts, models, archives, backups, downloads, and editor workspace history—always start unselected.
- Startup lists disks without scanning. **Scan** checks known recoverable caches and nearby developer projects, with cooperative time and traversal limits. **Deep Scan** includes deferred large items, wider discovery, and managed tools. On the system disk it covers the home and user temporary directory. An external disk is scanned within its mount boundary.
- On macOS, rdisk asks for Full Disk Access at each regular launch. Choose **Open Settings** to grant access or **Continue** to use the app. Scans that skip protected folders still show an inline access message.
- Local Docker storage appears under Developer with engine-reported usage and active counts. Installed simulator devices and backing runtime images are read-only entries excluded from the cleanup total.
- Hardlinks with references outside a match count as zero reclaimable bytes. Sizes use allocated blocks; APFS clones/compression and Docker estimates can differ from eventual reclaimed capacity.

## Read-only CLI

Always pass a root explicitly:

```sh
rdisk scan --root "$HOME" --home "$HOME"
rdisk scan --root /path/to/fixture --home /path/to/fixture --stream
rdisk volumes
```

`scan` prints JSON on stdout and timing on stderr. Use `--stale-days N` for an explicit threshold. The standalone read-only CLI skips live tool probes; the desktop and default-home agent session enable them. Tests and verification use temporary fixture homes exclusively.

## Agent commands

The Rake command layer exposes argument/result JSON Schemas for:

| Command | Arguments | Result |
| --- | --- | --- |
| `volumes.list` | `{}` | Mounted volumes |
| `scan.start` | `{volume: absolute_path, mode?: "quick" or "deep"}` | Live scan results, deep by default |
| `scan.results` | `{}` | Current items |
| `selection.set` | `{ids: [...], on: boolean}` | Accepted selection |
| `clean.plan` | `{}` | Eligible paths, actions, bytes, skipped paths, and a single-use ID |
| `clean.run` | `{plan_id: issued_id}` | Completed/skipped paths and Undo availability |
| `clean.undo` | `{}` | Restored paths and conflicts |

The GUI and commands share one authoritative session. A client cannot execute caller-provided paths or reuse an old plan ID. Rake control is enabled with its `ControlConfig::FromEnvironment`; use the Rake CLI's command schema and call interface.

The headless agent speaks one JSON object per line, with a Hello/version handshake and streamed Scan events. Requests are bounded to 1 MiB and responses to 16 MiB per frame; response frames have a 30-second deadline. Each request ends in Ready or Error. Requests are sequential; Cancel may interrupt an active scan.

```sh
cargo run -p rdisk-agent -- --serve
```

Protocol types live in `rdisk-model`. For an isolated session, pass `--home`, `--state`, and `--trash` paths. The app also accepts `RDISK_HOME` for an isolated native fixture launch; custom homes disable real-user tool probes and OS temporary-directory discovery.

## SSH hosts and uploads

Use **Add disk or SSH host** to open the connection dialog, enter an SSH alias or `user@host`, then press **Connect**. Cancel, Escape, or clicking outside closes the dialog. System `ssh` honors your config, agent, and ControlMaster. Batch mode requires the host key and authentication to work already.

A matching preinstalled agent is used first. With the approved upload policy, a missing/outdated agent is uploaded atomically to `~/.local/share/rdisk/bin/rdisk-agent`. OS/architecture detection selects the binary; unsupported targets fail with a build instruction. Remote scans and cleans use the same selection, exact-plan review, and confirmation UI. Cancel terminates SSH; reconnect to continue.

Build upload binaries:

```sh
./scripts/build-agents.sh aarch64-apple-darwin x86_64-apple-darwin
./scripts/build-agents.sh aarch64-unknown-linux-musl x86_64-unknown-linux-musl
```

Install the matching Rust target standard libraries first (`rustup target add TARGET`). Linux builds use Rust's bundled LLD and musl, with no external C toolchain. Binaries are staged under `crates/rdisk/assets/agents/` and bundled as resources. Generated binaries are ignored by Git.

Map uses protocol 5. Rebuild the bundled agents before packaging a desktop build.
Open a disk, select **Map**, then choose **Map this disk**. The first map measures
allocated space on one filesystem. **Refresh** shows the last saved tree while it
checks for changes.

## Packaging

```sh
./scripts/bundle.sh
open dist/0/rdisk.app
```

This runs Rake's bundle tooling, includes the app icon and staged agents, and writes to `dist/`. The bundle icon and agent resources live in `crates/rdisk/assets/`; the agent build script writes binaries directly there. `build.rs` only validates metadata and writes generated outputs under `OUT_DIR`, so Blaze can keep its source tree read-only. Shared UI fonts and icons remain in root `assets/`. The local bundle uses ad-hoc signing. Developer ID signing and notarization require your own release credentials and are not part of a local build.

Use the optimized bundle or `cargo run --release` for normal use. `cargo run` and
`./scripts/bundle.sh --debug` retain debug information and unoptimized UI layout
code for development. The item list renders only its viewport; native file icons
are rasterized to 44×44 PNGs and share a bounded 512-item cache.

## Workspace

| Crate | Owner |
| --- | --- |
| `rdisk-model` | Serde/schema domain and wire types; no IO |
| `rdisk-rules` | Pure catalog, tiers, recovery hints, tool eligibility policies |
| `rdisk-scan` | Parallel discovery, source age, bounded tool probes, sizing/cache |
| `rdisk-volumes` | Mounted-volume capacity and medium metadata |
| `rdisk-clean` | Single-use plans, open-file guard, Trash journal, Undo |
| `rdisk-remote` | Owned SSH transport, target negotiation, upload/cancel |
| `rdisk-agent` | Headless session and JSON stdin/stdout binary |
| `rdisk-ui` | Rake views receiving state and emitting intents; no filesystem IO |
| `rdisk` | Rake-managed workers, command schemas, CLI, platform icons, bundle |

Only the last two crates depend on Rake/GPUI. Each milestone is recorded in `.agents/reports/`. The approved handoff is saved in `.agents/plans/rdisk-handoff.md`.

Layout A follows the local HTML reference: a compact title/Clean row, a width-fitting
cell strip, grouped project outputs, and a modal plan sheet. Operation status remains
visible during scans and cleanup. Native captures and fidelity limits are recorded in
[.agents/reports/09-exact-layout.md](.agents/reports/09-exact-layout.md).
After building the bundle and agent, `python3 scripts/ui-fixture.py` launches a
disposable visual fixture; enter `fixture-host` in its SSH field. Its fake transport
scales displayed sizes for visual testing and never contacts a network host.

Static Kubai icons are vendored from `kubai-icons-static@0.7.0` under that package's MIT license. Geist and Geist Mono are vendored under the SIL Open Font License. Licenses are beside the assets; runtime rendering makes no asset network requests.

## Development

```sh
cargo run --release        # launch the desktop app
./scripts/check.sh         # fmt, check, clippy, tests, docs
./scripts/workflow.sh --dry-run   # preview reinstalling the recorded workflow selection
```

Rake SDK alpha.5 and its build helper are pinned to published crates; an adjacent Rake checkout is not needed. All workspace crates require Rust 1.98 to match Rake; `rust-toolchain.toml` selects the matching compiler.

Live development with hot reload:

```sh
RUSTUP_TOOLCHAIN=1.98.0 ~/.cargo/bin/rake dev --package rdisk --bin rdisk --live --preview
```

Use the Rust CLI's explicit path because macOS also ships Ruby's `rake`.
Blaze keeps its default sandbox on. No `devtools` feature workaround or sandbox
exception is needed.

## Workflow

The Rust CLI profile, rustfmt configuration, Cargo lint rules, and all 17 bundled
workflow skills are installed. The complete workflow source snapshot, including
all original scripts, configs, skill resources, and spacing tooling, is in
`.workflow/`. Its origin is recorded in `.workflow/SOURCE.json`.

Reapply managed guidance and skills from that snapshot with Bun:

```sh
./scripts/workflow.sh --dry-run
./scripts/workflow.sh
```

The six skills outside the installer's registry are copied directly from
`.workflow/skills/`: component-craft, design-md, restructure, ui-evolution-video,
ui-teardown, and walkthrough. Refresh these copies manually when updating the
snapshot. The installer tracks the other 11 skills and Rust guidance in
`.agents/workflow/install.json`.

The full upstream maintenance commands remain available by running them inside
`.workflow/`; commands requiring JavaScript dependencies first need `bun install
--frozen-lockfile` there. Optional video, UI, and Dylint tools retain their own
prerequisites.
