# Simulator inventory overlap

macOS Deep Scan starts simulator inventory on one worker in the existing scan pool alongside filesystem discovery. When discovery finishes, any remaining simulator devices can use the rest of the pool for sizing. The scanner publishes simulator items after filesystem discovery has reserved its paths. Quick Scan disables external probes.

The release-agent baseline was `5ccb592`. Both builds recorded the filesystem pass and simulator phase with the same profiling instrumentation. Each run started a new headless agent with eight workers and empty rdisk state. macOS filesystem caches and background processes operated normally. The scope comparisons used alternating run order.

## Benchmark steps

| Change | Scope and samples per build | Baseline Ready | Changed Ready |
| --- | --- | ---: | ---: |
| Start simulator work early on one worker | Fixed fixture, three | 859 ms | 714 ms |
| Start simulator work early on one worker | Live simulator directory, one | 6.83 s | 19.30 s |
| Use the pool for remaining devices after discovery | Fixed fixture, three | 945 ms | 736 ms |
| Use the pool for remaining devices after discovery | Live simulator directory, three | 5.85 s | 6.09 s |

The table uses medians for three-sample comparisons. The baseline was rerun in each series. The fixed fixture includes 3,900 workspace directories, 12 simulator devices, one runtime image, and a mock `xcrun` that adds 300 ms to each invocation. The baseline and final build produced identical complete inventories of 92 items, including 13 simulator records. Each dry-run plan contained one item totaling 8,192 allocated bytes.

The first prototype also completed two full-disk pairs. Time to Ready moved from 70.26 to 57.78 s and from 68.71 to 51.72 s. Its simulator pass itself took 38.25 and 34.48 s. The simulator-directory run showed how that longer pass affects a scan with little filesystem work. The final scheduler restored parallel device sizing after discovery. All three final simulator-directory pairs found the same 30 simulator IDs. Two pairs each had one changed allocated-byte value on the live filesystem.

## Final full-disk runs

| Pair and run order | Baseline Ready | Final Ready | Difference |
| --- | ---: | ---: | ---: |
| 1, baseline first | 65.94 s | 57.75 s | −8.19 s |
| 2, baseline first | 56.50 s | 80.10 s | +23.60 s |
| 3, final first | 51.33 s | 50.99 s | −0.35 s |
| Median per build | 56.50 s | 57.75 s | +1.25 s |

The baseline simulator phase started after discovery and lasted 6.41–6.86 s. The final simulator phase started within 0.5 s and finished before discovery in every run. Filesystem pass durations varied from 44.35 to 79.14 s across the six runs. Pair 1's baseline also overlapped a short release-agent build. The final scheduler removed the measured simulator wait after discovery. The full-disk samples show mixed end-to-end latency.

Every full-disk run returned 2,804 items. Each pair found the same 33 simulator IDs, with 31–32 matching allocated-byte values per pair on the active filesystem.

## Verification

The managed-tool regression waits for a blocked `simctl` process while the ordinary scanner emits a sized result. It cancels the scan and checks that the process is reaped and the partial inventory excludes simulator results. The test also exercises live refresh when nested simulator storage grows.

`./scripts/check.sh` passed formatting, compilation, Clippy, 75 tests, and documentation. The agent also passed compile checks for x86-64 macOS and ARM64 Linux musl.

Raw profile JSON, inventories, the benchmark harness, and release agents are in `target/simulator-overlap/`. The harness uses the repository's `scripts/profile-scan.py`.
