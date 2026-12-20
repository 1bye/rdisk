# Scan presentation update performance

Implemented the three requested rdisk changes without changing the scanner,
Rake SDK, Cargo profiles, cleanup rules, or selection policy.

- Found/sized/cached/warning events update authoritative state immediately, but
  their UI notification is batched behind a 100 ms deadline. Separate bounded
  urgent notifications flush the latest state immediately for scan start/end,
  cancellation, errors and user actions. Lifecycle events do not discard an
  in-flight batch. Closing the backend wakes and ends the listener.
- Backend mutations report whether they changed observable state. Ready, repeated
  results/items/errors, unchanged selection and undo availability, and empty
  refreshes no longer publish redundant notifications.
- The view checks row membership and current size/name ordering before grouping
  and sorting. Nonstructural updates retain the list, focus handles, height
  measurements and scroll offset. Structural changes splice only the differing
  row range and preserve the visible anchor when it remains present.

## Matched component measurement

Command, on Rust 1.98 with the existing unoptimized test profile:

```sh
cargo +1.98.0 test -p rdisk-ui streamed_snapshots_preserve_rows -- --nocapture
```

The fixture applies 100 snapshots of 5,000 items in GPUI's TestPlatform. Each
snapshot clones the state, changes the status and increments every item's size
without changing the sort order. Timing includes state cloning and set_state;
it excludes initial window construction and drawing. Before the implementation,
the fixture took 3.085766291 s. Afterward it took 0.337225750 s (9.15× faster,
89.1% less elapsed time). These are single matched observations, not benchmark
medians. A subsequent all-feature test observation was 0.344541375 s.

The regression asserts that these 100 updates perform no additional row rebuilds.
It also checks that size-driven reorderings, grouped additions, removals and host
switches still update row indices/order correctly, preserve retained focus and
scroll anchors, and reset the viewport on a host switch.

Backend tests feed and poll 1,000 streaming changes before advancing an injected
batch deadline: none publish before the deadline, then one notification exposes
the latest state. Terminal events and a selection change interrupt a pending
batch without advancing that deadline. Repeated no-op responses and 100 empty
refreshes leave both notification queues empty. The test clock replaces only
the deadline; state, channels and the local agent session are real.

## Verification and limits

`./scripts/check.sh` passed: formatting, all-target/all-feature compilation,
Clippy with warnings denied, workspace tests and docs with warnings denied.
The existing real GPUI wheel/deep-scroll/resize test also passed.

No before/after native scrolling FPS or release-build GPU measurement is claimed.
The previously observed Rake inspection/rendering overhead remains outside these
three changes. Aggregate caching and cheap scalar backend reads were not added.
Existing unrelated working-tree changes were preserved; nothing was committed.
