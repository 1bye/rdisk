# Parallel Deep Scan sizing

On macOS APFS, Deep Scan can split a wide directory tree across its existing Rayon workers. The split is limited to the first two directory levels, using batches of up to 128 children. Only one batch at a time can use workers across a single scan. Other candidates size their subtrees in their existing worker. The scanner merges hardlink observations before calculating reclaimable bytes, so a shared inode contributes once when every link is inside the candidate.

## Scoped benchmarks

Each row reports the median of three runs per build on the Apple Silicon development Mac. The baseline was the bundled release agent from `de8f860`. It and the prototype took turns running first. Each timed run started a fresh release agent with empty rdisk state and normal operating-system caches. The measurements cover read-only Deep Scan requests.

| Scope | APFS entries visited | Baseline sizing | Parallel sizing | Baseline Ready | Parallel Ready |
| --- | ---: | ---: | ---: | ---: | ---: |
| Bun cache | 360,821 | 9.97 s | 4.16 s | 10.06 s | 4.25 s |
| Project containing large `node_modules` | 576,504 | 7.94 s | 4.52 s | 8.12 s | 4.70 s |

Sizing is the elapsed time of the matched Bun cache or `node_modules` candidate. Ready covers the entire scoped scan. Both builds returned the same complete result digest in all six runs per scope. The Bun scope returned one item totaling 6,450,315,264 allocated bytes. The project scope returned 130 items totaling 6,968,020,992 allocated bytes. The APFS entry counts stayed identical in each scope.

An earlier series with unrestricted splitting also ran three pairs per scope. Median Bun sizing moved from 8.00 s to 3.37 s, and median `node_modules` sizing moved from 8.10 s to 4.05 s. Those runs returned the same inventories as the final series.

## Full system disk

The first prototype could split several candidates at once. Its first full-disk pair ran baseline first and reached Ready in 91.71 s for the baseline and 54.40 s for the prototype. That difference coincided with aggregate discovery spans dropping from 426.56 to 81.69 seconds across all workers. The second pair ran the prototype first, with much closer discovery times. The baseline reached Ready in 55.89 s and the prototype in 58.47 s. In both pairs the Bun candidate took longer during the prototype's full-disk scan. This prompted the one-batch limit.

| One pair with the final build first | Baseline | Parallel with one-batch limit |
| --- | ---: | ---: |
| First sized item | 0.514 s | 0.409 s |
| Time to Ready | 67.25 s | 54.33 s |
| Bun candidate sizing | 23.48 s | 18.92 s |
| `node_modules` candidate sizing | 15.27 s | 11.94 s |
| Inventory items | 2,726 | 2,726 |
| Scan warnings | 219 | 216 |

The final pair returned identical item IDs and matched 2,719 item records field for field. Six records changed in allocated bytes and one changed in filesystem identity. Discovery spans also varied between builds. The live full-disk result is one observed 19% reduction in time to Ready. The scoped runs and stable fixture provide the controlled comparisons.

## Verification

Both builds returned the same complete inventory and selected all 49 items in the dry-run plan on the Quick Scan verification fixture. Each plan totaled 57,966,592 allocated bytes. The dedicated APFS regression compares the serial, parallel, and portable counters, including hardlinks shared across jobs, hardlinks with names outside the candidate, and symlinks. It also checks sizing when another batch holds the split permit.

When live validation blocks a cleanup plan, the desktop shows the affected path in the error banner. **Deep Scan** retries the same disk. The cleaner tests cover stale source activity, stale directory identity, invalidating an earlier plan token, and approval after rescanning. The GPUI test exercises the retry button after a failed request.

`./scripts/check.sh` passed formatting, compilation, Clippy, 75 tests, and documentation. All four bundled release agents built, and `dist/0/rdisk.app` passed `codesign --verify --deep --strict`.

## Reproduction

Raw summaries and the comparison harness are in `target/parallel-size-verification/`. The harness uses `scripts/profile-scan.py` with inventory capture for the fixture and the later full-disk pairs.
