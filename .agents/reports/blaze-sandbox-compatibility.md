# rdisk sandboxed Blaze build and preview — 2026-11-14

## Fix

The original build script wrote staged resources into the read-only source package.
Bundle icon and agent resources now have one canonical location under
`crates/rdisk/assets/`. The app manifest references them directly. The agent build
script stages explicitly requested binaries there, and backend discovery uses the
same location. Shared UI fonts/icons remain under the workspace's root assets.
The tracked icon and agent README retain their original bytes. Generated agent
binaries remain ignored by Git.

`build.rs` only calls `rake_build::build()`; its generated outputs use OUT_DIR.
No source-copy helper, pre-staging workaround or sandbox exemption remains.
Existing obsolete ignored `.bundle-assets` files are unused and were left alone.
The original assets/SOURCES.json already has an unrelated `icons/cube.svg` hash
mismatch; that file/hash pair was not changed. The moved icon checksum matches.

The SDK is pinned to published rake-app alpha.5 and rake-build to alpha.4,
replacing the older sibling-checkout dependencies and removing the Git Blaze
fixture dependency. Packaging uses the installed Rust CLI, with the existing
RDISK_RAKE_CLI override, instead of building a sibling Rake checkout.
The original Rake checkout, installed engine and toolchain were not changed.

The existing `live` app feature is preserved. No `devtools` manifest workaround,
`unsandboxed-build-scripts` entry, native fallback or BLAZE_SANDBOX override was added.
Runtime acceptance used CLI alpha.6 and its pinned Blaze rake.3
(commit a873824d5e9f661f1dca2b6bf889cd1867aa8eb3).

## Checks

`./scripts/check.sh` passed on Rust 1.98: formatting, workspace all-target/all-feature
compilation and Clippy, all 54 tests, and documentation with warnings denied.
Focused Rake format/lint and shell syntax checks also passed.

The sandboxed Blaze app build succeeded in 148.09 s with a first-use standard-library
compile; build scripts/proc macros completed in 4.69 s. Neither the invalid manifest
fixture error nor the source-write denial appeared. The successful build log had
no reported macro panic or refusal.

## Real --live --preview acceptance

Command:

```sh
RUSTUP_TOOLCHAIN=1.98.0 ~/.cargo/bin/rake dev --package rdisk --bin rdisk --live --preview
```

The automated run additionally used --no-open --port 0 --json. Headless Chrome ran
the real preview frontend, video decoder and native capture. The initial and final
screenshots show the native rdisk UI, fonts/icons and virtual-list rows.

- Native preview input hid the sidebar.
- A temporary view! text edit changed the clean button's displayed label.
- A temporary helper-body edit changed size labels.
- Both edits updated the inspected tree and video pixels, kept PID 70860 and
  retained the hidden sidebar state. Neither invoked a clean action.
- Test edits were reverted byte for byte and the normal labels returned live.
- Preview input reopened the sidebar afterward.
- There were no browser page errors or capture errors.

Single observed save-to-preview checks were 3.109 s for text and 5.493 s for the
helper, including polling/capture/screenshot overhead during a live home scan.
These are smoke checks, not benchmark medians or native scanout timings.
A field-change/checkpointed restart was not tested in this task.

The test supervisor/app and browser were stopped. Reusable build caches were
retained. Existing live-feature/lockfile edits and the unrelated scan-benchmark
report were preserved; nothing was committed or pushed.

Raw logs, starting-file backups, test summary, browser driver and screenshots:
`~/Documents/Codex/2026-11-14/rdisk-sandbox-fix/`.
