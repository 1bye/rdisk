# rdisk scroll performance handoff

Technical snapshot: **2026-11-14, 13:20 UTC**. Runtime status rechecked:
**2026-11-14, 15:16 UTC**. Repository: `~/Documents/GitHub/rdisk`.

## Current outcome

We demonstrated native draw times below 16 ms using **release optimization plus
an isolated Rake SDK inspection-cache fix**, with inspection still enabled.
During the actual home scan, 258 recorded draws measured **7.529 ms P95 and
8.387 ms worst**. Across the five patched release runs, 1,319 draws stayed below
16 ms. The fast experimental app was left running for review and has since
exited cleanly with status 0. Its temporary executable remains available.

**This is not integrated into the normal `rake dev --live --preview` workflow.**
The production dependency pins are unchanged. The SDK fix exists as a patch and
in an isolated temporary workspace. The installed live compiler cannot build
with LLVM optimization because its binary lacks the LLVM feature.

No commits, pushes, package publications, registry-source edits, or sibling Rake
source edits were made in this scroll investigation. Real-home cleaning was never
invoked. Existing unrelated working-tree changes were preserved.

## User intent and project constraints

- The app belongs in this **rdisk repository**, depending on Rake.
- Rust **1.98**, edition 2024; current Rake baseline, not the older 1.95 baseline.
- Project outputs use **30 days** for every project type.
- SSH agent upload is allowed; `devbox` was authorized for earlier SSH benchmarks.
  No new devbox measurements were performed in this scroll investigation.
- The UI should preserve the HTML design at
  `~/Documents/GitHub/rake/output/rdisk-layout-a/index.html`.
- The user confirmed the lag is in the **native rdisk window**, not merely the
  browser preview.
- The user explicitly authorized implementing these three rdisk changes:
  1. Batch scan presentation updates every 100 ms, with immediate terminal events.
  2. Suppress notifications for unchanged state.
  3. Preserve list bookkeeping when row membership/order is unchanged.
- After those changes, scrolling still lagged; the user then asked whether native
  draw cost could be brought below 16 ms. The measurements below answer that.
- Keep inspection, keyboard behavior, accessibility, and cleanup safeguards intact.
  Do not obtain an artificial performance result by disabling them.

Read `AGENTS.md`, `.agents/workflow/rust/AGENTS.md` and applicable task guides
before changing code. Run `./scripts/check.sh` for rdisk verification. The sibling
Rake repository has its own instructions, including Rake formatting/linting.

## Environment and prior history

Verified versions:

| Component | Current value |
| --- | --- |
| Rust | `rustc 1.98.0 (88d9e12ae 2026-08-18)` |
| Installed CLI | `~/.cargo/bin/rake`, version `0.1.0-alpha.6` |
| rdisk SDK dependency | `rake-app = "=0.1.0-alpha.5"`, imported as `rake` |
| Build helper | `rake-build = "=0.1.0-alpha.4"` |
| Installed live engine | `~/.rake/blaze/0.20261030.1-rake.3/blaze-engine` |

Use the absolute Rust CLI path: a bare `rake` can resolve to macOS's Ruby Rake.
The CLI alpha.6 installation predated the scroll work; its version was rechecked.

Existing committed milestones, which were not recreated or amended here:

- `cb8f371 perf(scan): add incremental live scanning`
- `007cc06 fix(ui): match Layout A on current Rake`
- `32c99aa perf(ui): bound scrolling and icon memory`

The virtual list, visible-row icon loading, 44×44 native icon rasterization, and
bounded 512-entry icon cache from earlier work remain present. The regression was
not explained by simply losing those fixes.

## Working-tree ownership: important before committing

The checkout already contained uncommitted dependency/resource/workflow changes
when this investigation began. **Do not stage the entire tree as though all of it
belongs to this performance change.** In particular, `backend.rs` contains both
pre-existing resource-discovery changes and the new performance changes.

Pre-existing modified/deleted files at the start of this investigation:

```text
.gitignore
AGENTS.md
Cargo.lock
Cargo.toml
README.md
assets/SOURCES.json
assets/agents/README.txt                 deleted
assets/icon.svg                         deleted
crates/rdisk/Cargo.toml
crates/rdisk/build.rs
crates/rdisk/src/backend.rs
scripts/build-agents.sh
scripts/bundle.sh
```

Pre-existing untracked paths included:

```text
.agents/reports/blaze-sandbox-compatibility.md
.agents/reports/scan-benchmark-2026-11-13/
crates/rdisk/assets/
```

Changes introduced by this performance work:

```text
crates/rdisk/src/backend.rs              batching + changed-state notifications
crates/rdisk/src/desktop.rs              batched listener and updated callers
crates/rdisk/src/backend_tests.rs        new regression tests
crates/rdisk-ui/src/presentation.rs      membership/order checks
crates/rdisk-ui/src/view.rs              retained rows and minimal list splices
crates/rdisk-ui/src/view_tests.rs        update/reorder/anchor coverage + timing
.agents/reports/ui-scan-updates-2026-11-14.md
.agents/reports/native-scroll-2026-11-14/
.agents/plans/rdisk-scroll-performance-handoff.md
```

There are no new production Cargo profile settings or dependency patches in the
rdisk manifests. All experimental SDK patching was outside the production checkout.

## 1. Initial diagnosis

The original backend notified on every response, including `Ready` responses that
did not mutate state. The UI listener cloned the full `State` for every delivered
notification and called `DiskView::set_state`, which rebuilt all presentation rows.
The existing bounded channel coalesced pending notifications but did not pace them.

During a late-scan process sample, the main thread's 363 statistical observations
were categorized as follows: 92 in `set_state`, 4 in backend snapshots, 75 in Rake
inspection, 149 in other drawing, 39 idle, and 4 elsewhere. These are sample
shares, not exact wall-clock durations. Early scan samples showed a mostly idle UI
thread while background scan workers consumed multiple CPU cores, so scan CPU
contention alone did not explain the lag.

There was also ongoing two-second refresh polling. Even an empty refresh emitted
`Ready` and published unchanged undo availability, provoking more UI work.

Early native draw recordings were around 190–230 ms. Those diagnostic runs were
not controlled comparative benchmarks. Some included intrusive process sampling,
and live-patched images could not always be symbolicated reliably. Use the later
release measurements for the demonstrated sub-16 ms result.

## 2. Implemented rdisk changes

### Batched scan updates

`crates/rdisk/src/backend.rs` now owns two bounded notification channels in `Events`:

- Deferred scan updates: `Found`, `Sized`, `Cached`, and `Warning`.
- Immediate updates: scan start/end, cancellation, errors, results, and user actions.

Authoritative backend state still updates immediately. `Events::next` waits for a
100 ms batch deadline after the first deferred notification, unless an immediate
notification flushes it sooner. A flush consumes the queued scan signal because
the ensuing snapshot contains its data. Closed channels end the listener.

`desktop.rs` supplies the background executor timer and retains the fused pending
batch future across lifecycle notifications; lifecycle updates cannot discard an
already-consumed deferred event. It then snapshots state once per publication.

### Changed-state notifications

`Backend::update` now accepts a mutation closure returning whether observable
state changed. All callers were updated. Response application checks actual item,
selection, result, volume, status, plan, error and undo-availability changes.
`Ready` and irrelevant responses no longer notify. Empty refreshes stay silent.

This avoids cloning the whole state merely to compare it with an old clone on
every mutation. Existing selection/cleanup semantics were retained.

### Retained presentation rows

`presentation::same_row_membership` checks the fields that affect grouping and
structural rows. Existing item rows are checked against current size/name ordering.
The view skips regrouping/sorting when membership and order remain valid.

When a rebuild is needed, it reuses focus owners and splices only the differing
range, keeping common prefixes/suffixes. Nonstructural updates preserve existing
height measurements and scroll offsets. Reordering preserves a surviving visible
anchor; switching hosts/root resets the viewport, even when row keys are identical.

There is a test-only row-rebuild counter to assert this performance contract.

### Checks and component timing

`./scripts/check.sh` passed after these changes: formatting, all-target/all-feature
compilation, Clippy with warnings denied, workspace tests, and docs with warnings
denied. The existing real GPUI wheel/deep-scroll/resize test passed.

New regressions cover:

- 1,000 interleaved stream changes remain unpublished until one injected deadline.
- Completion, cancellation, errors and selection actions bypass a pending deadline.
- Duplicate item/results/error responses and 100 empty refreshes remain silent.
- Listener shutdown wakes instead of waiting for the timer.
- 100 updates of 5,000 items avoid additional row rebuilds when ordering is unchanged.
- Actual size-driven reorderings, grouped additions/removals, stable focus/anchors,
  and host-switch reset still work.

The matched GPUI component fixture includes state cloning and `set_state`, but
excludes initial window construction and drawing:

```sh
cargo +1.98.0 test -p rdisk-ui streamed_snapshots_preserve_rows -- --nocapture
```

Before: **3.085766291 s** for 100 snapshots of 5,000 items.
After: **0.337225750 s**, approximately **9.15× faster**.
A later all-feature observation was 0.344541375 s. These are single observations,
not benchmark medians and not scrolling FPS measurements.

Aggregate caching and cheap scalar backend getters—the previously suggested
steps 4–5—were not implemented. Full-state clones for some scalar checks remain.
Do not add that work automatically unless subsequent profiling justifies it.

## 3. Confirmed remaining Rake SDK defect

The user reported that scrolling still lagged after the rdisk changes. Native
scrolling was then driven directly through Rake's local control protocol.

In published `rake-app` alpha.5:

- `Inspected::request_layout` gets persistent caches using `LayoutHost` and stable
  parent identity.
- GPUI virtual lists request row layout later, during **prepaint**, after that
  layout context has been restored.
- The release's fallback creates a new cache for such boundaries. It prevents a
  missing-cache panic but does not retain the cache across scrolling frames.
- Style/provenance metadata consequently gets rebuilt repeatedly.

The prepared SDK patch stores each boundary's child layout context and scopes it,
along with the capture-layout flag, around child prepaint. It restores both after
child prepaint. Virtual row layout can resolve the same cache and identity.
Inspection, keyboard behavior and accessibility remain enabled.

Persistent patch:

[`rake-app-alpha.5-virtual-list-cache.patch`](../reports/native-scroll-2026-11-14/rake-app-alpha.5-virtual-list-cache.patch)

It modifies the published SDK's:

```text
src/inspection/view.rs
src/inspection/view/virtual_lists.rs
```

The new regression `virtual_rows_reuse_the_same_boundary_cache_after_redraw`
intentionally **fails on unpatched alpha.5** because the cache allocation changes,
and passes with the fix. The patched SDK inspection unit suite reported
**53 passed, 0 failed, 1 existing ignored test**. The existing virtual-row metadata
and stable-identity regression also passes.

Important porting detail: the inspected sibling checkout at
`~/Documents/GitHub/rake` declares `rake-app` alpha.3. Its inspection
file differs from published alpha.5, including the fallback and virtual-list test
module. Find the correct release branch/version and port the behavior/test; do not
blindly assume the release-source patch applies to that checkout's current HEAD.
That checkout's source was not edited by this work.

The isolated SDK source is under `/tmp/rdisk-scroll-sdk-check/rake-app`. Its package
is excluded from the copied workspace's members in the final experiment setup;
the SDK was temporarily added as a member to run its unit tests, then the copied
root manifest/lock were reset from rdisk for the final release comparison.

The successful SDK suite command, with that temporary SDK workspace membership,
was:

```sh
CARGO_TARGET_DIR=~/Documents/GitHub/rdisk/target \
cargo +1.98.0 test -p rake-app \
  --manifest-path /tmp/rdisk-scroll-sdk-check/Cargo.toml \
  --config 'patch.crates-io.rake-app.path="/tmp/rdisk-scroll-sdk-check/rake-app"' \
  --features devtools,view-test-support --lib inspection::
```

The final temporary workspace no longer lists the SDK as a member. Restore
appropriate membership or use an independent SDK workspace before repeating
feature-selected SDK unit tests. Earlier attempts without that setup failed at
Cargo workspace/feature selection, not in the SDK behavior under test.

## 4. Why normal optimized live mode is still blocked

This was attempted without persisting any manifest change:

```sh
CARGO_PROFILE_DEV_OPT_LEVEL=2 ~/.cargo/bin/rake dev \
  --package rdisk --bin rdisk --live --json
```

Installed engine response:

```text
the profile `dev` has `opt-level = 2`, which blaze builds with LLVM,
and this blaze was built without its `llvm` feature
```

The attempted supervisor was stopped. The existing user live session was not
replaced. Adding `opt-level = 2` to rdisk now would break this installed live build.
An LLVM-enabled engine is required to test that route. Optimized LLVM hot patching
and its performance have **not** been validated by this work.

The older diagnostic Cargo dev runs were about 109 ms median without the SDK fix
and 57 ms with it. Those separate real-home runs were not controlled comparisons.
They showed that the cache fix alone in an unoptimized runtime was insufficient.

## 5. Verified optimized native result

A normal release build was compiled with the published SDK and inspection enabled:

```sh
cargo +1.98.0 build --release -p rdisk --features rake/devtools --locked -j 3
```

An isolated copy of the workspace was built with the same release settings plus
the command-line SDK patch:

```sh
CARGO_TARGET_DIR=~/Documents/GitHub/rdisk/target \
cargo +1.98.0 build --release -p rdisk --features rake/devtools \
  --manifest-path /tmp/rdisk-scroll-sdk-check/Cargo.toml \
  --config 'patch.crates-io.rake-app.path="/tmp/rdisk-scroll-sdk-check/rake-app"' \
  -j 3
```

No production manifest or registry source was patched. The first release compile
took about 4 minutes; rebuilding the isolated SDK/application took about 42 seconds.
The original published-SDK release executable was backed up and restored afterward;
its restored SHA-256 was checked against that backup.

### Workloads and measurements

The fixture is `/tmp/rdisk-scroll-5000-home`: 5,000 Rust projects with manifests,
source files aged 90 days, and target artifacts. Its persisted inventory was
checked to contain exactly 5,000 items. It uses the app's **existing** `RDISK_HOME`
support, which disables real-user tool probes and OS temporary discovery. No new
benchmark mode was added to the app.

The driver dispatched native wheel input at 60 Hz. Warm runs first traversed and
returned through a 120-step range. The new-row run skipped warmup and scrolled
into previously unseen rows; it was not a cold process/filesystem test.

| Release workload | Recorded draws | Median | P95 | Worst | Draws ≥16 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Published SDK, 5,000-row fixture | 184 | 16.320 ms | 17.059 ms | 17.473 ms | 127 |
| SDK patch, fixture run 1 | 240 | 6.325 ms | 7.345 ms | 8.061 ms | 0 |
| SDK patch, fixture run 2 | 240 | 6.297 ms | 7.344 ms | 8.134 ms | 0 |
| SDK patch, fixture run 3 | 240 | 6.587 ms | 7.377 ms | 8.101 ms | 0 |
| SDK patch, newly exposed fixture rows | 341 | 6.077 ms | 7.019 ms | 7.801 ms | 0 |
| SDK patch, actual home scan active | 258 | 6.730 ms | 7.529 ms | 8.387 ms | 0 |

Total patched result: **1,319 draws, P95 7.388 ms, worst 8.387 ms, none ≥16 ms**.
The three warm fixture runs each recorded 240 draws during four seconds of
240-input scrolling. Icon loads and scan publications can cause additional draws.

For the real-home measurement, the Rake `load` task was **Running before and after**
the capture. Dirty-to-draw latency was 12.683 ms median, 15.165 ms P95 and
15.813 ms worst. One other fixture run had a 16.033 ms dirty-to-draw sample, while
its draw cost remained below budget.

A further one-second driver self-check recorded 83 native draws, P95 7.271 ms
and worst 7.420 ms. It passed enabled-inspection and contiguous-frame-sequence
assertions; it is not pooled into the five full runs above.

A preliminary unoptimized 5,000-row fixture run recorded only three draws in two
seconds while the release build was compiling. It was not used as a controlled
baseline for the release comparison. Its temporary files are named
`/tmp/rdisk-scroll-fixture-debug-baseline.*`.

Interpret these precisely:

- These are native GPUI draw durations with inspection enabled, not a browser
  video stream's FPS and not a physical GPU/input-to-display measurement.
- The optimized measurements used no process sampler.
- The transport has a 1 MiB reply limit. Frames were exported every eight input
  events; exported sequences were checked for gaps/duplicates.
- Results are finite runs on an active workstation, not a guarantee for every
  future frame, workload or machine.
- The result demonstrates **release optimization + SDK fix**, not the existing
  unoptimized `--live` configuration.

## 6. Running apps and temporary artifacts

Historical processes used during measurement. **None of these PIDs is running
as of 15:16 UTC; do not reuse these PIDs without rediscovery.** The experimental
app's completion notification reported exit 0. The original session's exit
status was not observed.

| Purpose | PID | Executable/control |
| --- | ---: | --- |
| Fast experimental native app, actual home | 77428 | `/tmp/rdisk-release-cache-fixed` |
| Its control directory | — | `/tmp/rdisk-scroll-fast-real-control` |
| Original user live app | 13660 | `target/blaze/whole/d9b0d8b5367965a6/rdisk` |
| Original live supervisor | 16603 | `~/.cargo/bin/rake dev --package rdisk --bin rdisk --live --preview` |
| Its control directory | — | `/tmp/rake-dev-7Ck6v0/control` |

During measurement, both apps could scan in the background. The experimental app
used the fast build; the original live session used the unpatched SDK/runtime.
Both sessions have now ended. All isolated fixture apps and the failed
optimized-live supervisor were also stopped. No process was stopped merely by
matching its name.

The experimental executable is a temporary standalone binary, not an installed
bundle or a production release. It embeds resources from the copied workspace;
do not delete that workspace while relying on the experiment's staged resources.
The normal `target/debug/rdisk` and `target/release/rdisk` use the published SDK.

Useful control/reproduction commands:

```sh
RAKE_CONTROL_DIR=/tmp/rdisk-scroll-fast-real-control \
  ~/.cargo/bin/rake instances --json

python3 .agents/reports/native-scroll-2026-11-14/benchmark.py \
  --control /tmp/rdisk-scroll-fast-real-control \
  --out /tmp/rdisk-scroll-repeat --seconds 4

# If intentionally ending the experimental app:
RAKE_CONTROL_DIR=/tmp/rdisk-scroll-fast-real-control \
  ~/.cargo/bin/rake ctl --json quit --jobs cancel
```

The driver reads the local discovery manifest and uses the same versioned Unix
socket protocol as `rake ctl`. It only scrolls and records/queries frame timings.
Use four-second recordings: the recording lease is five seconds. Restart/reset
the app for matched initial scroll positions when comparing different builds.

Additional temporary artifacts, which can disappear on reboot:

```text
/tmp/rdisk-scroll-sdk-check/                 copied workspace + patched SDK
/tmp/rdisk-scroll-5000-home/                 controlled 5,000-project home
/tmp/rdisk-release-cache-fixed              tested fast binary
/tmp/rdisk-release-published-sdk            original release binary backup
/tmp/rdisk-native-scroll-benchmark.py        original native benchmark driver
/tmp/rdisk-scroll-profile.py                earlier diagnostic driver
/tmp/rdisk-fps-diagnosis.md                 original investigation notes
/tmp/rdisk-fps-*.sample.txt                  early CPU samples, some very large
/tmp/rdisk-scroll-*.frames.json              detailed frame/node captures
```

## 7. Persistent evidence index

These files are in the rdisk checkout and should travel with this handoff:

- [rdisk implementation and component profiling](../reports/ui-scan-updates-2026-11-14.md)
- [Earlier native-lag diagnosis](../reports/native-scroll-2026-11-14/README.md)
- [Optimized result and methodology](../reports/native-scroll-2026-11-14/optimized-result.md)
- [SDK source patch and regression](../reports/native-scroll-2026-11-14/rake-app-alpha.5-virtual-list-cache.patch)
- [Native benchmark driver](../reports/native-scroll-2026-11-14/benchmark.py)
- [Exact optimized summaries and raw draw arrays](../reports/native-scroll-2026-11-14/optimized-timings.json)
- [Older diagnostic draw arrays](../reports/native-scroll-2026-11-14/timings.json)
- [Intentional failing unpatched regression log](../reports/native-scroll-2026-11-14/sdk-regression-before.log)
- [Passing patched SDK inspection suite log](../reports/native-scroll-2026-11-14/sdk-inspection-tests-after.log)
- [Actual scan state before capture](../reports/native-scroll-2026-11-14/real-scan-before.json)
- [Actual scan state after capture](../reports/native-scroll-2026-11-14/real-scan-after.json)

The older diagnostic report's statement that release performance was unmeasured
is superseded by `optimized-result.md` and this handoff. Do not treat every older
limitation as the latest state.

Existing reports on the earlier resource/dependency migration and scanner work
were preserved and are not newly implemented work from this phase:

- `.agents/reports/blaze-sandbox-compatibility.md`
- `.agents/reports/scan-benchmark-2026-11-13/`

## 8. Next work for the managing agent

1. **Review and retain the rdisk changes already implemented.** Separate their
   diff from the pre-existing dependency/resource migration before committing.
2. **Port the SDK cache fix and regression into the appropriate Rake release
   branch.** Verify cache reuse, virtual-row metadata/identity, style editing,
   nested roots/overlays and restoration of layout/capture context. Follow that
   repository's formatter/linter and test instructions.
3. **Produce a supported SDK release containing the fix.** No package was
   published by this investigation. Then update rdisk's exact SDK pin and lockfile.
4. **Address the live compiler packaging/optimization route.** Provide an
   LLVM-enabled engine and verify that optimized `--live` compilation and hot
   patching actually work. The current engine explicitly rejects this route.
5. **Validate the final supported combination.** Run rdisk's `./scripts/check.sh`,
   then reproduce native scrolling with inspection enabled on the fixture and
   during an actual scan. Record P95/worst draw cost and dirty-to-draw latency.
   Check body edits/hot updates preserve state if promising the optimized live
   workflow; this has not been demonstrated here.
6. **Decide how to expose the fast build to the user.** The experimental binary
   proves the route but is not a durable installation. Prefer a proper release
   or supported optimized development setup over modifying the Cargo registry,
   disabling inspection, or leaving an undocumented temporary dependency patch.

Do not claim the old live session is fixed merely because the separate release
experiment is fast. Do not silently add profile settings that the installed
engine cannot build. The remaining integration work is in the SDK/runtime and
release pipeline, rather than another speculative change to rdisk's layout.
