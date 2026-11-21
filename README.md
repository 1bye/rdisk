# rdisk

A macOS-first disk cleaner built with [Rake](../rake). It finds developer build output, package caches, app caches, logs, old agent transcripts, installers, models, and temporary files. The desktop app and headless SSH agent share the same rules, selection, and plan execution.

```sh
cargo run --release
./scripts/check.sh
```

Rake SDK alpha.5 and its build helper are pinned to published crates; an adjacent Rake checkout is not needed. All workspace crates require Rust 1.98 to match Rake; `rust-toolchain.toml` selects the matching compiler. macOS 13+ is the desktop target. The agent builds for macOS and statically linked Linux musl.

## Live development

Install Rust Rake CLI alpha.6 (Blaze rake.3) or newer, then run:

```sh
RUSTUP_TOOLCHAIN=1.98.0 ~/.cargo/bin/rake dev --package rdisk --bin rdisk --live --preview
```

Use the Rust CLI's explicit path because macOS also ships Ruby's `rake`.
Blaze keeps its default sandbox on. No `devtools` feature workaround or sandbox
exception is needed. The bundle icon is tracked in the app crate; agents can be
rebuilt with `./scripts/build-agents.sh` before packaging.

## Cleaning

Choose a disk and press **Scan** for quick results, or **Deep Scan** for the full inventory. Expand a category to change its selection. **Clean** shows which items can be cleaned and lists each skipped path with its reason. **Confirm Clean** executes the eligible part of the plan once. Paths blocked during execution appear in the cleanup report. Changes to selection or a new scan invalidate the plan.

- Safe caches start selected. Project output starts selected only after 30 days without source/commit activity. Build-folder timestamps do not establish staleness.
- Review items—including transcripts, models, archives, backups, downloads, and editor workspace history—always start unselected.
- The default action moves matched data to the OS Trash. Undo survives restart and refuses to overwrite recreated output. Moving to Trash does **not** free disk space until it is emptied.
- uv and pnpm use their supported cache cleaners. Git worktrees, unused toolchains, unavailable simulators, and Docker use their own tools. These operations cannot be undone and are identified in the plan.
- Installed simulator devices and backing runtime images appear under Developer. Read-only entries show allocated storage and are excluded from the cleanup total.
- Local Docker storage appears under Developer with engine-reported usage and active counts for images, containers, local volumes, and build cache. The breakdown is read-only and independent of the cleanup estimate.
- Open paths are skipped. An unavailable in-use check fails closed. The open-file inventory is a snapshot; another process can open a file afterward. Symlinks are not followed, mounted subtrees are rejected during sizing, and names outside rules cannot be supplied to `clean.run`.
- Hardlinks with references outside a match count as zero reclaimable bytes. Sizes use allocated blocks; APFS clones/compression and Docker estimates can differ from eventual reclaimed capacity.
- Protected folders produce an inline Full Disk Access message. **Open Settings** opens System Settings; scanning the remaining folders continues.

Startup lists disks without scanning. **Scan** checks known recoverable caches and nearby developer projects, with cooperative time and traversal limits. Its results contain only completed measurements and can be used for cleanup immediately. **Deep Scan** includes deferred large items, wider discovery, and managed tools. On the system disk it covers the home and user temporary directory. An external disk is scanned within its mount boundary. Live refresh follows a completed Deep Scan. Opening a disk or stopping a scan returns to idle. Cached snapshots are for display only and never authorize a clean.

## Read-only CLI

Always pass a root explicitly:

```sh
cargo run -- scan --root "$HOME" --home "$HOME"
cargo run -- scan --root /path/to/fixture --home /path/to/fixture --stream
cargo run -- volumes
```

`scan` prints JSON on stdout and timing on stderr. Use `--stale-days N` for an explicit threshold. The standalone read-only CLI skips live tool probes; the desktop and default-home agent session enable them. Tests and verification use temporary fixture homes exclusively.

## Agent commands

Rake exposes argument/result JSON Schemas for:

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

Map uses protocol 5. Rebuild the bundled agents before packaging a desktop build.
Open a disk, select **Map**, then choose **Map this disk**. The first map measures
allocated space on one filesystem. **Refresh** shows the last saved tree while it
checks for changes.

Build upload binaries:

```sh
./scripts/build-agents.sh aarch64-apple-darwin x86_64-apple-darwin
./scripts/build-agents.sh aarch64-unknown-linux-musl x86_64-unknown-linux-musl
```

Install the matching Rust target standard libraries first (`rustup target add TARGET`). Linux builds use Rust's bundled LLD and musl, with no external C toolchain. Binaries are staged under `crates/rdisk/assets/agents/` and bundled as resources. Generated binaries are ignored by Git.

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
