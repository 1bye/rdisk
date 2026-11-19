# rdisk release verification

The Apple Silicon release bundle is at `dist/0/rdisk.app`. It was built from the scanner at `3b04432` and the desktop changes for manual scanning, batched updates, the SSH dialog, and the published Rake SDK dependency. The machine was an Apple M1 Max. All timings are wall clock unless the table says worker time.

## System-disk scan

The release agent started with an empty state directory and one-minute host load of 2.54. The same process then scanned twice more with its watcher and inventory intact. The filesystem cache stayed in its normal operating state. The scope was the home and user temporary area on the selected system volume.

| Run | First sized result | Cached rows visible | Scan request to Ready | Items |
| --- | ---: | ---: | ---: | ---: |
| Fresh | 0.295 s | | 83.430 s | 2,717 |
| Repeat 1 | 0.388 s | 0.024 s | 5.819 s | 2,717 |
| Repeat 2 | 0.109 s | 0.020 s | 4.955 s | 2,717 |

All three scans produced 215 warnings. The filesystem was active, so item metadata differed across runs. The two repeats used incremental scans with 17,159 cached branches. The historical target of a typical developer home ready in under 10 seconds remains open for the first scan.

| Fresh scan phase | Accumulated worker time |
| --- | ---: |
| Discovery I/O | 373.79 s |
| Allocated-size walks | 246.40 s |
| Managed worktree probes | 15.09 s |
| Source timestamp walks | 14.63 s |
| Simulator inventory | 6.31 s |

The slowest discovery intervals were concentrated in app and group containers, and the largest sizing intervals included the Bun cache and large dependency directories. Next, benchmark pruning or deferring broad discovery inside app containers while keeping explicit detector coverage. The seconds above accumulate concurrent intervals and include waiting on I/O.

## Live integrations

The regular release app started idle. Local and mounted-volume checks used disposable Rust projects and required the cleanup plan to contain precisely the matching output folder. Each check confirmed the item disappeared and Undo restored its original bytes.

| Action | Local fixture, eight-run median | Separate mounted APFS disk image |
| --- | ---: | ---: |
| Create and mount image | | 1.270 s |
| Launch to control endpoint | 0.271 s | 0.279 s |
| Scan request | 0.055 s | 0.0526 s |
| Clean plan | 0.056 s | 0.059 s |
| Clean | 0.383 s | 0.393 s |
| Undo | 0.056 s | 0.056 s |

The timings include local command dispatch and status polling. The single disk-image trial exercised Trash and Undo across filesystem devices and the image was detached after verification. A physical external drive was unavailable.

Docker Desktop's server became reachable in 5.82 seconds. The release agent returned images, containers, local volumes, and build cache from the running engine. Three scans scoped to the Docker storage directory reached Ready in 0.309 s, 0.227 s, and 0.232 s. The usage breakdown and cleanup estimate were present on the same item. The Docker requests were read-only.

The native SSH dialog opened within 0.539 s including accessibility observation. The desktop's `rdisk-remote` transport was then exercised through a standalone harness against the configured Tailscale alias of devbox. A local wrapper forwarded real SSH and relocated the installed agent, state, and Trash to one disposable remote directory. The host received the exact x86-64 Linux agent from the app bundle. The native dialog and transport were verified separately because automated entry through the dialog did not reach a connected state.

| Real SSH to devbox | Elapsed |
| --- | ---: |
| Connect, upload, and handshake | 3.989 s |
| List volumes | 0.013 s |
| Scan disposable project | 0.013 s |
| Select output | 0.095 s |
| Plan | 0.098 s |
| Clean | 0.391 s |
| Undo | 0.146 s |

The remote plan named exactly one fixture output, and Undo restored its original bytes. The disposable install and fixture were removed afterward. The Mac's protected Mail directory also triggered the Full Disk Access banner. The read-only request took 0.278 s and **Open Settings** brought System Settings forward in 0.243 s. Granting Full Disk Access remains unverified.

## Desktop behavior and scrolling

The native app opened idle and successfully completed two manual scans of a disposable project. Accessibility observation took 0.440 s for the first click through the visible result and 0.418 s after opening the disk again. The native **Stop** action returned the active system scan to idle and cleared its rows.

A startup regression showed that delayed disk discovery could overwrite an explicit scan's root and Ready status. Startup now applies its default disk only while no disk has been selected. Eight alternating fresh launches per build each requested a disposable scan immediately after the control endpoint appeared, then attempted to select, plan, Clean, and Undo. The original completed three of eight trials and the fixed bundle completed eight of eight. Median scan-command latency was 0.218 s on the original build and 0.055 s on the fixed build. The deterministic backend regression also failed before the change and passed afterward.

Native frame timings below use the release profile with the shipped Rake SDK pin and its opt-in inspection feature. These were captured before changing the startup disk-selection ordering. The recorder received 240 wheel inputs over four seconds per run. The steady workload used a 5,000-row fixture, and the active sample used the real system scan. Recorded draws and dirty-to-draw latency are SDK measurements. Display refresh and GPU presentation were outside this measurement.

| Native scrolling workload | Draws | Median draw | P95 draw | Worst draw | Draws at or above 16 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| 5,000-row fixture, three runs pooled | 360 | 16.209 ms | 16.753 ms | 17.436 ms | 219 |
| Scroll during a system scan, one run | 120 | 13.202 ms | 13.956 ms | 14.781 ms | 0 |

P95 dirty-to-draw latency was about 34 ms in both workloads. The active capture had a different list and scroll range, so it gives no causal comparison against the steady fixture. The stock SDK still exceeds the steady 16 ms draw target when inspection is enabled.

## Build and package

`./scripts/check.sh` passed in 18.99 seconds using the existing build cache. It ran formatting, compilation, Clippy, 71 tests, and documentation.

| Release build | Elapsed |
| --- | ---: |
| macOS ARM64 agent | 6.19 s |
| macOS Intel agent | 5.25 s |
| Linux ARM64 musl agent | 5.15 s |
| Linux x86-64 musl agent | 4.92 s |
| macOS ARM64 app bundle, initial build | 149.86 s |
| macOS ARM64 app bundle, rebuild after startup fix | 13.07 s |
| Release diagnostic build with native inspection | 134.78 s |
| Strict final bundle signature verification | 0.02 s |

The app bundle contains all four agent architectures. The production build uses Rake SDK `0.1.0-alpha.5` and Rake CLI `0.1.0-alpha.6`. The bundle passed `codesign --verify --deep --strict` with its local ad-hoc signature. Developer ID signing and notarization require the distribution team and credentials for this project.

Raw measurements and temporary verification harnesses are in the ignored `target/release-verification/` directory.
