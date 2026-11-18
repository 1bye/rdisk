# APFS discovery and Docker inventory benchmarks

Release `rdisk-agent` builds on the Apple M1 Max test host. All times include scan events through `Ready`. Fixture trials alternate build order and start a new agent for each scan. The filesystem cache stays in its normal operating state. Worker times are additive across threads.

## APFS discovery

The fixture contains 60 Rust projects, 34,767 discovery candidates previously requiring a metadata call, and 58,667 total discovered entries, including 20,000 unrelated flat files. Variants returned the same 60 items and 245,760 allocated bytes. Full result digests matched within each paired experiment.

| Paired experiment | Before | After |
| --- | ---: | ---: |
| Batch metadata only, median scan | 1,169.23 ms | 1,169.17 ms |
| Batch metadata and candidate filtering, median scan | 2,248.88 ms | 1,848.93 ms |
| Combined change, median first sized result | 152.10 ms | 157.45 ms |
| Combined change, median discovery I/O worker time | 3,961.94 ms | 3,275.81 ms |
| Combined change, median classification worker time | 439.82 ms | 64.26 ms |
| Combined change, per-entry discovery metadata calls | 34,767 | 0 |

There were 12 pairs per experiment. Each uses its own baseline because background load changed. Batching alone removed the per-entry metadata calls and left the median completion time essentially flat. With earlier filtering of ordinary files and unlikely project outputs, the unconditional bulk variant reduced median completion time by 17.8% on the fixture.

On the system disk, the unconditional bulk variant finished in 165.87 seconds, up from 105.77 seconds for the original build. Additive discovery I/O rose from 323.08 to 607.99 worker-seconds. The workload included about 3.4 million entries and many small directories. The shipping path therefore batches metadata only when a directory contains at least 16 subdirectories and those make up at least half its entries.

| Final selective path, 12 paired fixture runs | Existing | Selective bulk and filtering |
| --- | ---: | ---: |
| Median scan to ready | 10,792.85 ms | 9,613.25 ms |
| Median first sized result | 1,045.89 ms | 863.16 ms |
| Median discovery I/O worker time | 17,079.05 ms | 13,782.11 ms |
| Median classification worker time | 2,224.52 ms | 423.27 ms |
| Per-entry discovery metadata calls | 34,767 | 30,907 |

The final fixture comparison ran with heavier background CPU and I/O load. Its paired baseline reflects those conditions. Median completion improved by 10.9%. The selective pass batched 3,860 entries and preserved all rows and identities.

### System disk and isolated subtree

The final full-system sample reached its 180-second cutoff during workspace compilation and other host activity. At cancellation it had emitted 3,775 sized rows and used 267 worker-seconds on Git worktree probes alone. The original complete sample used 56 worker-seconds on worktree probes. These captures do not establish a full-system speedup.

One additional pair admitted the same macOS Application Support subtree for both builds, with external tool probes disabled. Each discovered 1,054,214 entries and produced the same full digest, with 69 rows, 1,994,711,040 allocated bytes, and 11 warnings.

| Native APFS subtree, one run per build | Existing | Selective bulk and filtering |
| --- | ---: | ---: |
| Scan to ready | 45.94 s | 28.30 s |
| Discovery I/O worker time | 192.41 s | 124.67 s |
| Per-entry discovery metadata calls | 103,418 | 74,525 |
| Bulk discovery entries | 0 | 31,218 |

APFS discovery uses the existing bulk syscall wrapper. Returned metadata is checked against the portable identity in a native test. Directory errors, mount points, and firmlinks use portable discovery, preserving its warnings and volume boundaries. [Darwin bulk attribute ABI](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/getattrlistbulk.2)

## Read-only Docker storage

The release agents used the same selective discovery code. The fixture CLI emitted four rows in the format used by `docker system df` and both builds read the same local-context result. Docker Desktop's daemon was offline during verification.

| Median, 12 fresh-agent pairs | Existing cleanup row | Cleanup row with storage breakdown |
| --- | ---: | ---: |
| Scan request to ready | 243.23 ms | 172.56 ms |
| Docker probe worker time | 146.01 ms | 112.39 ms |
| Cleanup estimate | 5.5 GB | 5.5 GB |
| Engine-reported storage categories exposed | 0 | 4 |

Both versions invoke context inspection and the same `docker system df` command on the macOS path. The timing ranges overlap under system load. The figures measure the cost of the complete fixture probe and do not establish a Docker speedup. The wire output listed 25.15 GB of images, 307 MB of container writable layers, 80.1 GB of local volumes, and 6.9 GB of build cache. Usage remains separate from selected cleanup bytes. When the existing cleanup estimate reaches zero, the row remains available for inspection. [Docker CLI output fields](https://github.com/docker/cli/blob/master/docs/reference/commandline/system_df.md)

## Verification

`./scripts/check.sh` passed, including the APFS identity test, Docker detector and revalidation test, and the Docker list-row layout test. The agent also passed a compile check for `aarch64-unknown-linux-musl`.

## Benchmark inputs and logs

The ignored `target/discovery-docker-bench/` directory holds the release binaries, generated fixtures, per-run JSON, and the `compare.py` harness. `system-path.txt` records the scratch directory containing the native logs. The paired fixture commands were:

```sh
python3 target/discovery-docker-bench/compare.py wide before hybrid-offline
python3 target/discovery-docker-bench/compare.py docker hybrid-base-offline hybrid-offline
```
