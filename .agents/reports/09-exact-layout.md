# Exact Layout A source remake

Date: 2026-11-12. Canonical source:
`~/Documents/GitHub/rake/output/rdisk-layout-a/index.html`.

## Result

DiskView follows the actual HTML geometry and supplied SVG artwork instead of the
earlier written specification. The sidebar is 216px, the title row 52px, the cell
bar starts at y=52, and the first category starts at approximately y=145. Both row
types share 24/30/flexible/104/64/70/22 tracks; category rows are 37px including the
border and item rows 28px. Expanded groups have 4px vertical padding. Capacity
text stays beside the drive icon, with compact GB/TB labels. Developer and Agents
start expanded; groups sort by descending size. The Ready header follows the
title/Clean artboard; selecting its disk again requests a rescan.

The view keeps the existing state-in/intents-out API, exact item identifiers,
selection and plan contracts, virtual list, bounded native icon cache, busy/error
states, permission guidance and Undo controls. Data and cleanup authority remain
in the existing model/backend. No session/project counts were fabricated to match
mock content. Adaptive cells retain exact byte values in items and tooltips.

## Current Rake baseline

The user approved using current Rake and Rust 1.98. `rust-toolchain.toml` pins
1.98.0; workspace manifests, AGENTS.md and README agree. The path dependency aliases
package `rake-app` as `rake`; the bundle script uses package `rake-app-cli` when it
needs to build the CLI. Cargo.lock now resolves the current GPUI and ICU graph.

The UI adapts the GPUI pre 0.3.11 color, clipboard modifier and scroll-event APIs.
This GPUI version has no letter-spacing API. The design's font families, sizes,
weights, tabular numbers and 1.35 line height are retained, but exact CSS tracking
is a remaining difference. Native window chrome and font rasterization also
vary from the browser. Pixel-identical output across these surfaces is not claimed.

## Verification

- `./scripts/check.sh` passes: formatting, locked workspace compilation, Clippy
  with warnings denied, 37 tests and docs with warnings denied. Re-run after the
  final size-rounding correction (1.25 GB displays as the source's 1.3 GB).
- The six UI tests include actual GPUI layout, 5,000-row bounded rendering, wheel
  dispatch, stable anchors, resize/End, icon-cache eviction, grouping identifiers,
  adaptive cells and compact space labels.
- `./scripts/build-agents.sh` builds all four supported targets on Rust 1.98:
  aarch64/x86_64 macOS and aarch64/x86_64 Linux musl. Linux binaries are static.
- `./scripts/bundle.sh` produces the optimized `dist/0/rdisk.app`. All staged
  agents match source artifacts; bundled Linux SHA-256 values and macOS build
  UUIDs match. macOS resources are re-signed during bundling, so whole-file hashes
  differ. Nested agent signatures and the app's deep strict verification pass.
- A temporary consumer rendered the production DiskView with the reference's
  window size, totals, disk inventory, default expansion and supplied item icons
  using the current Rake libraries. It performs no scan or cleanup and has been
  removed after capture. Sidebar collapse still clears native window controls.
- The optimized app was launched using `scripts/ui-fixture.py`. Native UI checks
  covered local Ready, fake-SSH paste/connect, delayed remote Scanning, Ready,
  selection changes, exact plan paths, disabled background controls during review,
  and Escape dismissal. No fixture cleanup was executed for this visual check.
- The normal optimized app was reopened after shutting down the fixture. Native
  validation used disposable homes; no real-home benchmark or cleanup was run.

## Evidence

Under `.teardown/rdisk-comparison/`:

- `reference-layout-a.png`: canonical HTML at 860×560 CSS pixels.
- `updated-app-rust198.jpg`: matched current-Rake native view at 1720×1120 (2×).
- `collapsed-rust198.jpg`: titlebar clearance with the sidebar hidden.
- `bundle-scanning-rust198.jpg`, `bundle-ready-rust198.jpg`,
  `bundle-plan-rust198.jpg`: actual optimized backend fixture states.
- `updated-comparison.html`: equal-scale reference/current-Rake overlay.

Age notes and category descriptions reflect the app's model rather than the
mock's invented aggregate counts. Complete VoiceOver, contrast/enlarged-text,
physical SSH/external disks, and cleaned/Undo visual checks were not re-run after
this remake. Existing cleanup integration tests pass; earlier visual checks are
recorded in prior reports.

Earlier streaming-scan changes and the collapsed-titlebar fix were preserved.
No commit or upstream Rake source change was made. Obsolete Rust 1.95 dependency
and incremental caches were removed to recover disk space after the 1.98 build;
source files and the current build were retained.
