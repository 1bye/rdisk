# rdisk scan optimization — 2026-11-13

Implemented faster discovery/accounting and connection-owned incremental scanning for local and SSH sessions. The desktop checks for changes every two seconds and retains existing rows while a refresh runs. The project inactivity policy remains 30 days. No desktop UI was launched.

## Final production-scope measurements

These are three consecutive scans in one agent session. Engine time includes watch setup, discovery, accounting, index commit, cache write, and streamed-event backpressure. Ready time also includes transport and the final result payload. The scope is the app’s selected volume boundary, home subtree, and OS temporary area; this is not a privileged walk of every system directory.

| Host | Full reconciliation | Repeat scans | Ready times | Final items |
| --- | ---: | --- | --- | ---: |
| Mac | 68.549s | 8.094s, 4.270s | 68.587s, 8.120s, 4.295s | 2579 |
| devbox | 15.939s | 13.816s, 13.431s | 18.383s, 16.438s, 16.279s | 6875 |

The earlier instrumented Mac baseline was 107.730s. The earlier SSH run stopped after 180s with 3,282 sized items; a separate pre-optimization run also failed to finish within 600s. **Do not interpret those as a causal speedup ratio:** OS metadata caches warmed, files changed, Docker availability varied, and the build-artifact cleanup changed disk contents. Controlled fixtures, result digests, and operation counts provide the stronger evidence for individual changes.

## Every measured stage

Comma-separated times are individual runs, not averages. “Capped” means incomplete. All raw per-host traces remain in the workspace and are Git-ignored; this report and summary contain aggregates.

| Stage | Change | Mac system | devbox system |
| --- | --- | --- | --- |
| 00-baseline | Instrumented baseline; no algorithm changes. | 107.730s | capped 180s (3282 sized) |
| 01-age-pass | Reject recent trees immediately; fuse age and allocation passes for old trees. | 94.024s | capped 180s (4448 sized) |
| 02-size-accounting | Sum single-link files directly; retain inode bookkeeping only for shared links. | 93.898s | — |
| 03-discovery | Filter unrelated regular files before full metadata queries. | 104.240s | capped 180s (5486 sized) |
| 04-activity | Share source-directory observations and Git commit reads within each scan. | 125.727s | capped 180s (5373 sized) |
| 05-index | First connection-owned native-watch/index prototype; later runs exposed invalidation problems. | 120.612s, 145.811s | 367.228s, 48.566s |
| 06-watch-diagnostics | Separate watcher coverage/loss from scan work; prototype lost its index during event storms. | 99.592s, 101.211s | — |
| 07-reconciliation | Coalesce large dirty sets and avoid immediately expiring long scans. | 96.202s, 13.080s | 43.916s, 46.389s |
| 08-watch-probe | Diagnostic cancellation after 8s confirmed the host inotify limit; not a throughput result. | — | capped 8s (2374 sized) |
| 09-partial-watch | Initial partial registration still lost events; retained here as a failed experiment. | — | 51.879s, 49.643s |
| 10-native-scopes | Register smaller Linux scopes, preserving only complete coverage. | — | 42.725s, 37.240s |
| 11-worktrees | Check branch eligibility before an expensive worktree status walk. | 132.923s, 40.894s | 17.925s, 18.183s |
| 12-final | Replace quadratic snapshot assignment with ancestor lookup; instrument index/cache writes. | 136.488s, 134.669s, 109.292s | 18.898s, 17.593s, 16.757s |
| 13-clean-host | Remove our temporary SSH corpus before measuring the actual production scan scope. | — | 23.388s, 20.391s, 16.623s |
| 14-ordered | Use ordered overlap/invalidation lookup and fast bounded event collection. | 101.322s, 13.939s, 8.702s | 23.803s, 24.345s, 21.659s |
| 15-idle | Exclude owned cache/probe writes; demonstrate the cache-loop regression and fix. | 132.074s, 42.672s, 26.860s | 15.957s, 13.983s, 13.063s |
| 16-production | Final binaries: cache-loop fix, explicit-cancel behavior, no concurrent builds or fixture generation. | 68.549s, 8.094s, 4.270s | 15.939s, 13.816s, 13.431s |

## Controlled evidence

- The fixed inventory fixture contains 250 candidates and 74,547,200 allocated bytes, including hardlinks. Every recorded completed version preserved its per-host item digest. The Mac baseline took 221ms; shared source/Git reads reached about 61–63ms, and indexed repeats reached about 18–38ms on the two hosts. These are warm-metadata fixture measurements, not cold-disk throughput.
- The original HDD age pass visited 1,334,144 entries during its 180-second window. The fused/early-reject version visited about 5,000. Accepted old trees retain conservative allocated-block/hardlink accounting.
- Single-link accounting did not demonstrate a wall-time improvement: the Mac full run stayed about 94s. It avoids maintaining an inode-map entry for every ordinary file.
- Discovery filtering preserved filename-based manifests, toolchain pins, transcripts and installer matches; the regression fixture with 1,000 unrelated documents requires fewer than 10 explicit metadata queries.
- Worktree probes previously began with status for all 207 devbox worktrees. After reordering, only one full status was necessary. Worktree worker-time fell from about 185s to 9.8s in the recorded warm runs. Every eligible worktree still receives a complete dirty/untracked/ignored check.
- The 7,000-item overlap reservation accumulated about 5.6 worker-seconds before ordered lookup. Final overlap figures are included in the phase table below. Dirty-prefix lookup uses the same ordered-set approach.
- A cache-inside-home idle regression failed before filtering owned writes and passed afterward. Cache temporary files and bounded subprocess spool directories no longer feed the background refresh loop.

## Live-change fixture

A separate isolated 100-project Git fixture exercises real native watchers, a cache inside the watched home, and Git spools inside the watched temporary area. It verifies source edits, byte growth, rename, removal, new projects, fresh dry-run selection, and an idle observation window after probes. The SSH harness runs on devbox itself, so these numbers exclude SSH round trips. The desktop polling interval can add up to two seconds before it notices a change.

| Event | Mac request | Mac event→result | devbox request | devbox event→result |
| --- | ---: | ---: | ---: | ---: |
| initial | 59.09ms | — | 46.53ms | — |
| idle | 0.26ms | — | 0.15ms | — |
| nested-source | 22.65ms | 47.84ms | 16.82ms | 16.88ms |
| output-growth | 19.44ms | 44.58ms | 15.92ms | 16.00ms |
| rename | 19.27ms | 41.49ms | 39.06ms | 39.12ms |
| delete | 6.06ms | 6.09ms | 39.36ms | 39.41ms |
| new-project | 21.71ms | 21.73ms | 41.06ms | 41.08ms |
| fresh-dry-run | 1480.69ms | — | 1037.80ms | — |
| idle-after-dry-run | 0.23ms | — | 0.13ms | — |

## Final phase breakdown

Worker-seconds are elapsed intervals accumulated across concurrent workers, including I/O and lock waits. They are not CPU seconds or percentages of total wall time. Watch setup, index commit and cache write are serial phases. This table uses each host’s last repeat.

| Phase | Mac worker seconds | devbox worker seconds |
| --- | ---: | ---: |
| age_walk | 0.0169 | 0.0217 |
| cache_write | 0.0040 | 0.0109 |
| classification | 0.8715 | 1.2622 |
| discovery_io | 25.1688 | 13.7882 |
| docker | 0.2456 | 0.6055 |
| git_log | 0.0143 | 0.7436 |
| index_commit | 0.0791 | 0.0347 |
| overlap | 0.0199 | 0.0859 |
| simulators | 0.2032 | 0.0000 |
| size_walk | 0.6705 | 46.5860 |
| source_walk | 0.0705 | 3.5914 |
| toolchains | 0.0000 | 0.0000 |
| watch_setup | 0.0003 | 0.0039 |
| worktree | 0.8450 | 9.9327 |

## Worker experiment and FFF decision

| Workers | Mac fixture median | devbox fixture median |
| ---: | ---: | ---: |
| 1 | 164ms | 102ms |
| 2 | 82ms | 63ms |
| 4 | 64ms | 58ms |
| 8 | 55ms | 64ms |

The separate 90-second HDD samples sized 92 items at one worker, 6,006 at four, and 6,658 at eight. Traversal order and warming differ, so they do not establish a universal disk-specific optimum. Retained the existing maximum of eight workers; `--scan-threads 1..64` supports explicit tuning.

Evaluated FFF 0.11.0’s native Python wheel on the generated Mac corpus, with content indexing, mmap warmup, and watching disabled. Default indexing returned 3,301 of 21,451 files and zero generated-output files (about 38–42ms to index; warm glob about 0.17–0.22ms). A copied fixture with an ignore whitelist still returned only 9,350 files. Those times are **not equivalent to rdisk scanning**: FFF does not perform rdisk rule checks or allocated-block/hardlink accounting. Its non-Git inventory also excludes cache/dependency directories by design. Kept the native rdisk inventory; no FFF production dependency was added. [Pinned FFF exclusions](https://github.com/dmtrKovalenko/fff/blob/95fd777c2529fc7b4d7572dabff64cc07268f2c5/crates/fff-core/src/ignore.rs), [file record fields](https://github.com/dmtrKovalenko/fff/blob/95fd777c2529fc7b4d7572dabff64cc07268f2c5/crates/fff-core/src/types.rs).

## Runtime boundaries and remaining limits

- Each local/SSH connection owns its watcher and index. Persisted JSON is display-only after restart. No resident remote daemon or kernel setting was installed.
- Native events invalidate changed scopes. Watch errors, event loss, changed inputs, cancellation, clock changes, and five-minute reconciliation discard or bypass reuse. Explicit cancellation disables automatic refresh until another explicit scan.
- devbox has a 65,536 inotify-watch limit shared with other programs. Linux registration retains only complete scopes and fresh-scans uncovered folders. Unobserved nested changes there may wait for reconciliation. This prevents a claim of instantaneous, complete realtime coverage of the entire SSH host.
- A new SSH session pays native registration cost before first results. Large result payloads and SSH transport also add seconds beyond engine time. Permission-denied and special-file paths remain excluded with warnings.
- Cleanup plans and execution independently recheck identity, rules and fresh age eligibility. A source edit can remove stale preselection even when the output directory identity did not change. Mount, special-file, symlink and hardlink guards remain in force.
- Live inventories changed during this session. Temporary fixture corpora were removed before the final production pass. The fixed Mac corpus remains under ignored `target/scan-fixture` for reproducibility. A disk-full build required `cargo clean --profile dev` (10.6GiB of generated artifacts); checks then used no debug symbols. No Clean/Undo request was sent to a real host.

## Verification and reproduction

Passed `./scripts/check.sh` with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0`: formatting, workspace/all-target/all-feature compilation, Clippy with warnings denied, tests and docs. Built release agents for Apple ARM64/Intel and Linux ARM64/x86-64 musl. No desktop UI was launched.

The JSON protocol is revision 2 to negotiate Refresh support. Profiling stays on stderr: `RDISK_PROFILE` contains timings/counters; `RDISK_INDEX` records reuse and watcher state. Binary SHA-256 values identify the archived stage executables. A working-tree source hash taken at run time does not establish the source of an older archived binary.

```sh
./scripts/build-agents.sh aarch64-apple-darwin x86_64-unknown-linux-musl
python3 .agents/reports/scan-optimization/tools/profile-stage.py repeat --runs 3
python3 .agents/reports/scan-optimization/tools/profile-stage.py repeat --host devbox --runs 3 --ssh-hostname YOUR_REACHABLE_HOSTNAME
python3 scripts/profile-events.py assets/agents/aarch64-apple-darwin/rdisk-agent
```

`scripts/profile-scan.py` also accepts an arbitrary agent/SSH command after `--`, an optional `--root`, timeout, run count and output directory. `tools/seed-fixture.py NEW_EMPTY_DIRECTORY` recreates the inventory fixture. Raw reports include successful and unsuccessful experiments; see `summary.json` for sanitized comparisons.
