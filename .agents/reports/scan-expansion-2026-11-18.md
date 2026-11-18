# Scanner benchmark · November 18, 2026

Release `rdisk-agent` builds with Rust 1.98 on an Apple M1 Max, 32 GB RAM, macOS 26.6.2. The headless profiler measures scan request to `Ready`. Paired fixture runs alternate build order, start a fresh agent, and use the same APFS data. The filesystem cache was left in its normal operating state. Phase worker times can overlap.

## Bulk APFS allocation

The fixture has 24 Rust projects, 129,600 regular output files, internal and external hardlinks, sparse files, and 32,000 unrelated discovery files. Each build ran 12 times.

| Metric | Portable walker | Bulk APFS walker |
| --- | ---: | ---: |
| Median request to first sized result | 88.85 ms | 63.25 ms |
| Median request to ready | 359.84 ms | 147.19 ms |
| Median total sizing worker time | 1,743.00 ms | 485.56 ms |
| Median discovery I/O worker time | 103.44 ms | 129.99 ms |
| Median Git log worker time | 34.96 ms | 32.08 ms |
| Median watch setup | 7.36 ms | 8.10 ms |
| Final rows | 24 | 24 |
| Allocated bytes | 631,504,896 | 631,504,896 |

Median completion was 2.44× faster. Ready times ranged from 234 to 3,693 ms for portable and 121 to 366 ms for bulk. Each run on both builds returned the same full result digest. The bulk run recorded 129,960 entries in the new `bulk_size` counter. The direct APFS test compares sparse files, internal and external hardlinks, and a symlink with the portable walker. Unavailable or invalid bulk metadata falls back to the portable walker. Cleanup revalidation still uses portable metadata. [Darwin bulk attribute ABI](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/getattrlistbulk.2)

## Simulator inventory

A separate fixture mocks `xcrun simctl` with one unavailable device, 11 available devices including a booted one, and three sparse backing images. Each build ran 12 times.

| Metric | Unavailable devices | Expanded inventory |
| --- | ---: | ---: |
| Median request to ready | 33.10 ms | 50.66 ms |
| Median simulator probe worker time | 16.77 ms | 41.20 ms |
| Inventory rows | 1 | 15 |
| Observed allocated bytes | 4,096,000 | 49,164,288 |

The additional 14 rows contribute no selectable cleanup bytes. The existing exact-UUID cleanup remains available for the unavailable, shut-down device. Runtime sizing uses the registered image file and ignores the mounted runtime bundle. The fixture tests reject an image outside simulator storage and ensure project detection cannot offer simulator internals for cleanup. The cleaner separately rejects a forged selection that includes a read-only item.

Protocol 3 carries the read-only action. Rebuild the packaged agents when shipping the desktop build.

## Parallel simulator sizing and reuse

The first expanded system scan spent 31.03 seconds in the simulator provider. Device directories now size in the existing scan pool. An incremental scan reuses a device size when a healthy watch covered the directory continuously, its identity is unchanged, and no pending event overlaps it. Availability is still queried from Xcode on each scan. The simulator fixture grows a nested file and compares the refreshed inventory with a fresh scan.

| Installed devices only | Serial sizing | Parallel sizing |
| --- | ---: | ---: |
| Successful scan to ready | 31.67 s | 5.38 s |
| Simulator provider time | 31.62 s | 5.35 s |
| Devices listed | 26 | 26 |

The first serial attempt returned two Xcode tool warnings and zero rows, so it was excluded from the comparison. The successful attempts measured about 51.4 GB of allocated storage with a 12 KiB difference while the system was active. The next parallel scan completed in 2.19 s and reused 24 sizes. The narrower root excludes runtime images stored outside the device set.

In a small 12-device mock fixture, the serial and parallel variants had similar timing under concurrent workspace compilation (121 and 124 ms median to ready, 12 paired trials). The native device scope exposed the benefit of parallelizing the larger walks.

## Scoped live refresh

Ten paired runs used native filesystem notifications. The event fixture has 100 Git-backed Rust projects and 32,000 unrelated files. Request time starts when the profiler sends the successful refresh request. Event-to-result time includes the profiler's 20 ms polling interval.

| Mutation | Median request, before → after | Median event to result, before → after |
| --- | ---: | ---: |
| Nested source edit | 27.80 → 24.83 ms | 55.80 → 50.39 ms |
| Build output growth | 25.22 → 19.82 ms | 50.28 → 44.19 ms |
| Project rename | 32.49 → 20.56 ms | 56.47 → 42.82 ms |
| Project deletion | 20.86 → 5.34 ms | 26.18 → 6.38 ms |
| New project | 30.78 → 19.46 ms | 30.81 → 20.78 ms |
| Fresh cleanup dry run | 1,516.95 → 1,475.19 ms | |

The median incremental pass enumerated 112 discovery entries, down from 32,274. The first scan remains a full discovery pass, with medians of 55.82 ms before and 54.36 ms after. A watched shallow subtree can now be replayed as a unit, and its deeper checkpoints remain available for later edits. Warnings, uncovered scopes, watch loss, and periodic reconciliation still trigger fresh traversal where required. The regression tests compare incremental inventories with fresh scans. A simulated watch loss exercised full reconciliation. Watch-loss latency was outside the measurements.

## System-disk samples

One headless run per build against the same Mac's normal system-disk scope, with the filesystem and other applications active. These samples include the scanner profiler. The original run was cancelled at the 150-second measurement limit.

| Build | First sized result | Request to ready | Rows | Warnings | Simulator provider |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original | 0.52 s | Over 150 s | Incomplete | 349 by cutoff | Unreached |
| Bulk sizing | 0.57 s | 94.06 s | 4,568 | 370 | 0.30 s |
| Expanded inventory with serial device sizing | 1.45 s | 128.15 s | 4,597 | 364 | 31.03 s |
| Final with parallel device sizing | 0.63 s | 124.05 s | 4,608 | 378 | 6.12 s |

The parallel provider shortened the simulator phase by about 25 seconds in these samples. Overall time also depends on work elsewhere in the scanner. In the final sample, discovery and sizing each used about 400 worker-seconds. Counts and bytes changed across the samples. The controlled APFS fixture establishes result parity and the speed ratio for bulk sizing.

The workspace check script passed. Scanner tests and Clippy also passed after the simulator optimization. Protocol 3 agents were rebuilt for macOS and Linux on arm64 and x86-64. The native profiling runs only requested inventory. SSH transport was outside the benchmarks.

## Reproduce the fixture measurements

```sh
python3 target/scan-expansion-bench/compare.py baseline bulk
python3 target/scan-expansion-bench/sim-bench.py
python3 target/scan-expansion-bench/sim-bench.py scoped parallel
python3 scripts/profile-events.py target/scan-expansion-bench/simulators-agent --discovery-dirs 160
python3 scripts/profile-events.py target/scan-expansion-bench/scoped-agent --discovery-dirs 160
```

The ignored `target/scan-expansion-bench/` directory contains the staged executables, comparison harnesses, and per-run JSON. The first three commands reuse local generated fixtures. The event profiler creates and removes a new disposable home for each run. `system-path.txt` records the scratch directory for the native samples.
