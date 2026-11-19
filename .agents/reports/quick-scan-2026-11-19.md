# Quick Scan verification

The desktop **Scan** button now runs Quick Scan. **Deep Scan** is available from the same disk and retains the previous coverage and live refresh. The Quick pass is an independent transaction, so its verified results can be selected and planned as soon as it ends. The headless `scan` request and desktop `scan.start` command still default to Deep. Protocol 4 adds `quick_scan` for SSH agents.

Quick Scan checks cataloged recoverable caches and nearby developer projects. It limits directory enumeration and uses cooperative budgets of seven seconds for the pass and 500 ms for each candidate's age and size checks. A filesystem call already in progress can outlast its budget. The pass defers oversized trees, broad app-container discovery, linked worktree descendants, and tool-managed cleanup. It publishes completed measurements and drops candidates whose identity changed during the pass. Plan and execution still perform their own live validation.

## Controlled fixture

The fixture used an isolated directory outside any Git checkout. It contained 46 stale Rust projects distributed between common development roots and deferred roots, three safe cache candidates, a hardlink to a file outside the cache, and a symlink. Each measured trial started a fresh release agent with empty rdisk state and normal operating-system cache behavior. The previous Deep build and new Quick pass ran in alternating order.

| Scope | Trials | P95 to a nonempty plan | Plan items | Plan bytes |
| --- | ---: | ---: | ---: | ---: |
| Previous Deep Scan | 20 | 0.078 s | 49 | 57,966,592 |
| Quick Scan | 20 | 0.060 s | 31 | 32,800,768 |

Quick returned 56.6% of the full plan bytes on this fixture. A Deep Scan with the new build matched the previous full inventory digest, plan item count, and allocated byte total. The fixture isolates coverage and behavior. Its small directories fit both modes comfortably into the latency target.

## System disk

Twenty consecutive Quick Scans each started a new bundled release agent with empty state. The filesystem and its operating-system caches stayed in normal use. The profiler sent the dry-run Plan request immediately after Ready, so plan latency includes the scan and live validation.

| Quick Scan metric | Median | P95 | Slowest |
| --- | ---: | ---: | ---: |
| First sized result | 0.010 s | 0.045 s | 0.110 s |
| Ready | 2.941 s | 3.244 s | 3.399 s |
| First valid plan | 3.879 s | 4.377 s | 4.536 s |

All 20 plans contained eligible items and reached the 10-second goal. The median plan contained 278 items and 20.21 GB of estimated reclaimable space. Plan sizes ranged from 5.34 GB to 21.82 GB as candidate availability and timing varied.

One Deep Scan on the live disk returned 2,719 items in 51.35 seconds. Its dry run rejected a path that changed during the scan, so there is no comparable valid-plan time or byte-coverage ratio for that run.

## Verification

`./scripts/check.sh` passed formatting, compilation, Clippy, 73 tests, and documentation. The session tests cover exact Quick plans, deferred scope recovery in Deep, invalidation of prior plan tokens, and a cache changing after sizing. All four release agents were rebuilt, and the macOS bundle passed strict ad-hoc signature verification.

The GPUI input test verified that the two toolbar buttons dispatch distinct scan modes. On a disposable fixture, the native Rake command endpoint returned one Quick result and a nonempty plan in 0.17 s combined. Deep returned both fixture items, including the deferred project under an app container. Direct desktop automation could inspect the release toolbar, and the command and component tests exercised the actions.

The profiling script supports `--mode quick --plan`. Use one agent run per process and a unique empty `--state` for an independent first scan. The benchmark sent read-only scan and plan requests. Raw run summaries and the fixture driver are in `target/quick-scan-verification/`.
