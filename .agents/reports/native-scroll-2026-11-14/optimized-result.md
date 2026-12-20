# Verified native draw cost below 16 ms

The optimized native build with the isolated SDK cache patch met the draw-time
target with inspection enabled. This is a successful experiment, not an SDK pin
update or a fix installed into the existing `--live` session.

## Measurements

All runs used Rust 1.98, the release profile, `rake/devtools`, native GPUI wheel
events requested at 60 Hz, and the SDK's native frame recorder. There was no
process sampler or browser in these measurements. Frames were exported every
eight input events to stay below the control transport's 1 MiB reply limit.
Sequence validation found no duplicate or missing recorded frames in the exports.

| Workload | Draws | Median draw | P95 draw | Worst draw | Draws ≥16 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Published SDK, 5,000-row fixture | 184 | 16.320 ms | 17.059 ms | 17.473 ms | 127 |
| Patched SDK, fixture run 1 | 240 | 6.325 ms | 7.345 ms | 8.061 ms | 0 |
| Patched SDK, fixture run 2 | 240 | 6.297 ms | 7.344 ms | 8.134 ms | 0 |
| Patched SDK, fixture run 3 | 240 | 6.587 ms | 7.377 ms | 8.101 ms | 0 |
| Patched SDK, newly exposed fixture rows | 341 | 6.077 ms | 7.019 ms | 7.801 ms | 0 |
| Patched SDK, actual home scan running | 258 | 6.730 ms | 7.529 ms | 8.387 ms | 0 |

The patched runs recorded 1,319 draws with none at or above 16 ms. The three
warmed fixture runs each delivered 240 recorded draws during the four-second,
240-input sequence. New-row icon updates and live scan publications can cause
additional draws; their counts are not an independent display-refresh measurement.

The actual-home run's Rake `load` task was Running both before and after the
measurement. Its dirty-to-draw latency was 12.683 ms median, 15.165 ms P95 and
15.813 ms worst. Across the other runs, one dirty-to-draw sample was 16.033 ms;
the draw itself stayed below budget. GPUI draw cost and dirty-to-draw latency
are distinct from physical input-to-display latency and GPU presentation time,
which were not measured.

## Fixture and setup

The controlled fixture contains 5,000 Rust projects, each with a Cargo manifest,
one source file and one target artifact. Source timestamps are 90 days old. The
scanner's persisted inventory was checked to contain exactly 5,000 items and the
initial load completed before scrolling. `RDISK_HOME` confines that app's scanner
to its isolated home and disables real-user tool probes and temporary discovery.
Each warmed run first traverses and returns through the same 120-step scroll
range. The new-row run skips warmup and continues into previously unseen rows.
The latter has cold row icons/inspection entries, not a cold process or filesystem.

The comparison is between the published alpha.5 SDK and the same SDK plus
`rake-app-alpha.5-virtual-list-cache.patch`, with the rdisk source and release
settings unchanged. It uses the same fixture and viewport, but consists of
separate process runs on an active workstation. It is not a statistical claim
that every future frame on every workload will stay below 16 ms.

Original release build:

```sh
cargo +1.98.0 build --release -p rdisk --features rake/devtools --locked -j 3
```

The patched build used the copied workspace under `/tmp/rdisk-scroll-sdk-check`
and a command-line Cargo patch to that copy's `rake-app` directory. No registry
source or project dependency pin was edited. The published SDK binary was
restored to `target/release/rdisk` after the experiment. The tested patched binary
is `/tmp/rdisk-release-cache-fixed`; it was launched against the actual home for
the final run and left running for review. The original live session remains
running separately. All isolated fixture apps were stopped. No real-home clean
operation was invoked.

`benchmark.py` is the standard-library-only measurement driver. It reads the
local Rake discovery manifest, dispatches only native scrolling/frame-recording
requests, and saves frame timings plus percentile summaries. Example:

```sh
python3 benchmark.py --control /tmp/rdisk-scroll-fast-real-control \
  --out /tmp/rdisk-scroll-fast-real-analysis --seconds 4
```

Raw draw arrays, exact percentiles and per-run metadata are in
`optimized-timings.json`. Original detailed node timing captures remain under
`/tmp/rdisk-scroll-*.frames.json`.

## Applying the result

The demonstrated route is an optimized native build plus the SDK cache fix.
Normal deployment needs a Rake SDK release containing the patch, followed by
an rdisk dependency-pin update. The installed live engine still rejects LLVM
optimization because it was built without LLVM support; sub-16 ms performance
in that `--live` configuration has not been demonstrated. The previous report
contains the exact compiler rejection and the SDK regression-test evidence.
