# Scrolling performance — 2026-11-12

The fixes address the three causes established in the read-only investigation:
eager row construction/layout, retained full-resolution native TIFFs, and running
an unoptimized development bundle. Cleaning rules and authorization are unchanged.

## Changes

- `DiskView` now uses GPUI's variable-height virtual list. A cached projection
  groups the original item indices when snapshots or category expansion change;
  wheel redraws construct only viewport rows plus 56 points of overdraw.
- Row keys and focus handles survive snapshot updates. The top visible key and
  offset anchor selection updates. Host/root changes reset the scroll position.
  Category headers, Undo/permission banners, empty content, and skipped reports
  remain in the same list. Item/category dimensions and plan-sheet styling stay
  unchanged. The list exposes set positions and supports arrows, Page Up/Down,
  Home and End.
- GPUI at the pinned revision discards unmeasured height hints on initial layout
  and width changes. A deferred width check restores 28-point estimates after
  those layouts. It never measures every row. A regression test caught this:
  deep navigation initially stopped around row 18, then passed with this handling.
- Only rendered local rows request native icons. The application rasterizes each
  `NSWorkspace` image directly to a single 44×44 RGBA PNG (22 points at 2×), inside
  an autorelease pool. It never requests `TIFFRepresentation`.
- The view owns a FIFO cache capped at 512 item IDs and 32 KiB per encoded icon.
  Identical payloads share an `Arc`; failed lookups are negatively cached. Snapshot
  pruning and eviction remove GPUI image assets once their final cached alias is
  gone. Remote and inaccessible paths use the existing category fallback.
- Icon requests bypass backend snapshot cloning and managed scan/clean work.
  README launch/packaging examples now select optimized builds. Debug builds remain
  available for development.

## Regression checks

`./scripts/check.sh` passes formatting, all-target/all-feature compilation,
Clippy with warnings denied, 34 tests, and documentation. The final complete run includes the expanded resize/Home/End regression.

The new GPUI component test uses 5,000 synthetic projects in an 860×560 window,
real Rake elements/text/layout, GPUI TestPlatform, and bundled fonts. It verifies
fewer than 64 constructed rows at the top and around row 4,000, dispatches a real
wheel event, preserves the top key/focus handle across selection changes, resizes
to 740×420, and dispatches End/Home through the focused list. The native AppKit
test decodes the resulting PNG and verifies 44×44 dimensions and a payload under
32 KiB. Cache tests cover 5,000 inserts, sharing, rejection, and asset eviction
only after the last alias disappears. All inputs are generated fixtures.

## Measurement method and limits

The previous native process contained 2,673 live items (2,661 cached; 1,244 grouped
Developer rows). Its sampled redraw work was almost entirely CPU tree/layout:
619 of 1,187 draw samples in request-layout/tree preparation and 567 in Taffy.
The process footprint was 34.4 GiB, peak 68.3 GiB, with 34.3 GiB swapped in its main
malloc zone. Heap inspection found 986 separate 64 MiB blocks; sampled allocation
headers were TIFFs. A native folder-icon probe produced 36,927,784 encoded bytes.
Raw original evidence remains in the temporary directory recorded by
`/tmp/rdisk-scroll-profile-path`.

The before/after layout comparison uses an isolated copy of the committed UI
(`1b6e548`) and the updated UI, the same 1,250 generated items, fonts, window,
pinned Rake/GPUI and debug build. Each run warms two draws, then dispatches wheel
input, drains the test executor and forces a draw for 20 cycles. Each cycle can
include multiple redraws. Both copies have the same test-only counter in the
item-row constructor. Scratch sources and the comparison harness remain under
the path in `/tmp/rdisk-scroll-compare-path`.

The median CPU scroll cycle was **4,765.928 ms before** and **39.657 ms after**
(about 120× lower). The old UI built 3,750 item elements per cycle (all 1,250 items
three times); the new UI built 48–50. Logs: [before](scroll-performance/layout-baseline.txt),
[after](scroll-performance/layout-current.txt),
[chart](scroll-performance/comparison.html). The comparison harness is retained as
[prepare-comparison.py](scroll-performance/prepare-comparison.py); run it from the
repository root, then follow its header commands. An earlier 5,000-row timing run
was stopped because the baseline was excessively slow; no timings from that
incomplete run are reported. The completed 1,250-row baseline had one brief
read-only debugger attach during a cycle; the median is reported.

These headless timings measure CPU event/layout work, not presentation FPS or GPU
time. The native fixture has a different data set from the original real-home
investigation, so its memory footprint is a resource check rather than a matched
before/after benchmark. Tests do not scan or clean the real home. Full VoiceOver,
high contrast, enlarged text, live SSH hosts and physical external disks remain
outside this focused verification.

## Optimized native verification

`./scripts/bundle.sh` passes with Cargo's `release [optimized]` profile and writes
`dist/0/rdisk.app`. The final rebuild includes the mixed-height End correction;
its build metadata is saved in [bundle.json](scroll-performance/bundle.json).

A disposable local home contained 1,500 generated Rust projects plus the normal
small visual fixture. The app reported 1,511 items, scanned in 0.85 seconds on
the initial launch and 0.65 seconds on the final launch. Native wheel automation
scrolled three pages, then 48 more individual pages, moving the visible range
from project 37 to project 680. Small native folder icons remained visible.
Changing project 683's selection preserved the viewport. The final build was
checked with Home, Page Down, Down and End; the last Installers header is fully
visible in [end.png](scroll-performance/end.png). Review categories remained
unselected. No cleanup operation was requested.

`vmmap -summary` reported an 80.2M footprint before the traversal, 80.9M afterward,
and an 88.0M peak. The post-traversal heap's total non-object allocations were
14,636,980 bytes, versus the original process's hundreds of individual 64 MiB
blocks. Raw [initial memory](scroll-performance/memory-initial.txt),
[scrolled memory](scroll-performance/memory-scrolled.txt),
[heap](scroll-performance/heap-scrolled.txt), and structured
[evidence](scroll-performance/evidence.json) are retained. The fixture app exited
and its generated homes were removed. The optimized bundle remains available.
