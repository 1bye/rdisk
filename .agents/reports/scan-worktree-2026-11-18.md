# Git worktree scan benchmarks

The release `rdisk-agent` was benchmarked without the desktop UI on the Apple M1 Max host using Git 2.52.0. The baseline included the new instrumentation. The first optimization skipped upstream tracking when the branch had already merged. The second reused each successful `main` or `master` merge list across linked worktrees of the same repository for one scan. The final code resolves full branch references so it can share branch results even when a tag has the same name. [Git worktree reference layout](https://git-scm.com/docs/git-worktree#_refs)

Each worktree still checks its own HEAD and working-tree status. An unsuccessful shared probe falls back to independent queries. Cleanup rebuilds the eligibility evidence directly from Git, including after the scan has finished.

## Controlled fixture

The fixture contains 48 linked worktrees in four repositories. One repository has a `main` branch, one has `master`, one has both with different tips, and one uses `trunk`. It includes merged, active unmerged, upstream-gone, and ignored-file cases. Each build runs six times in alternating order with a fresh agent and isolated scan state. Filesystem caches remain in their normal operating state.

| Median of six runs per build | Baseline | Skip redundant upstream | Reuse merge lists |
| --- | ---: | ---: | ---: |
| Time to Ready | 980.47 ms | 771.47 ms | 866.00 ms |
| Total worktree probe worker time | 7,130.11 ms | 5,618.12 ms | 6,403.56 ms |
| HEAD commands and worker time | 48 / 1,157.03 ms | 48 / 1,043.96 ms | 48 / 1,383.38 ms |
| Common-directory commands and worker time | 48 / 1,187.32 ms | 48 / 1,046.01 ms | 48 / 1,264.45 ms |
| Merge-list commands and worker time | 84 / 1,922.83 ms | 84 / 1,805.39 ms | 44 / 1,222.00 ms |
| Upstream commands and worker time | 48 / 1,040.84 ms | 24 / 497.10 ms | 24 / 636.50 ms |
| Status commands and worker time | 32 / 923.88 ms | 32 / 670.01 ms | 32 / 897.48 ms |
| Size measurements and worker time | 26 / 4.45 ms | 26 / 4.23 ms | 26 / 4.61 ms |
| Activity measurements and worker time | 26 / 603.25 ms | 26 / 565.19 ms | 26 / 693.95 ms |
| Shared merge lists used | 0 | 0 | 40 |

Merge-list queries were the most expensive baseline phase. Skipping redundant upstream checks cut those calls in half. Reuse eliminated 40 of 84 merge-list commands, leaving merge-list worker time 32% below the preceding build. Activity timings include Git commit lookup and the source timestamp walk.

The final build reduced median time to Ready by 11.7% compared with the baseline. It was faster than the upstream-only build in four of six individual rounds. The upstream-only build had the lower median across all six runs, and both builds had wide timing ranges under load. An earlier round with the initial cache build measured medians of 1,481 ms, 1,362 ms, and 1,306 ms across the same three stages.

All 18 final runs returned the same 26 items, 319,488 allocated bytes, and full result digest `f6107d2113d8f60db1f5c2028729ffd2efde0dce716828d5d7ed8c6e5da46b12`.

## Full-system samples

The full-system samples ran with substantial background load. The one-minute load averages at launch were 539.20, 504.93, and 421.95. The baseline and initial cache build finished within the 150-second cutoff.

| One live run per build | Baseline | Initial cache build | Final build |
| --- | ---: | ---: | ---: |
| Time to Ready | 140.80 s | 77.28 s | 150 s cutoff |
| First sized result | 0.620 s | 0.542 s | 1.057 s |
| Sized items | 4,747 | 4,748 | 4,722 at cutoff |
| Warnings | 369 | 360 | 424 at cutoff |
| Managed worktree probes | 208 | 208 | 208 |
| HEAD commands | 208 | 208 | 208 |
| Common-directory commands | 174 | 174 | 174 |
| Merge-list commands | 338 | 183 | 183 |
| Upstream commands | 174 | 161 | 161 |
| Status commands | 13 | 13 | 13 |
| Worktree items sized | 6 | 6 | 6 |
| Shared merge lists used | 0 | 155 | 155 |
| Merge-list worker time | 43.50 s | 6.33 s | 12.50 s |
| Total worktree probe worker time | 114.04 s | 24.48 s | 85.22 s |

The 155 cache hits account for the exact drop in merge-list commands while the detector sized six worktrees in each run. The final build reached the cutoff after recording the same number of worktree probes as the other builds. Filesystem results and background load varied, so these samples leave full-system completion speed unconfirmed. The fixture is the controlled timing and result comparison.

Docker Desktop's daemon was offline during the checks, so live Docker storage reporting remains unverified.

## Verification

`./scripts/check.sh` passed formatting, compilation, Clippy, 70 tests, and documentation. The agent also passed a compile check for `aarch64-unknown-linux-musl`.

The regression test checks that two linked worktrees share a merge result while each runs its own status command. It checks that cleanup rejects a candidate when the base branch moves, even with a same-named tag at the prior tip.

## Reproduction

The ignored `target/worktree-bench/` directory contains the release binaries, generated fixture, per-run JSON, and timing harness. Its `native-path.txt` points to the temporary directory with full-system results.

```sh
python3 target/worktree-bench/compare.py final baseline skip-upstream shared-refs
```

Each run drives the release agent with `scripts/profile-scan.py`. The existing `worktree` timing includes the new subphases. Worker durations add up across threads and can exceed the time to Ready.
