# Remaining native scroll lag

The scan notification/list-bookkeeping changes remain in place. Native scrolling
still incurs expensive Rake inspection work in the current development runtime.

## Reproduction and findings

Native GPUI wheel events were dispatched through Rake's local control transport
at a point inside the list, alternating direction. This uses the native window;
no browser frontend is involved. Draw durations come from the SDK's leased native
GPUI frame recorder. Controller submissions are synchronous, so their count/rate
is not a display FPS measurement.

- Installed `--live --preview` app: 15 recorded draws, median 216.181 ms. This run
  also included a process sample. Symbols in the patched live image could not be
  fully resolved; do not use that sample to assign precise function CPU shares.
- Standard Cargo dev build, same source and `rake/devtools`, no process sampling:
  20 draws, median 109.199 ms.
- Isolated Cargo dev build with the virtual-list inspection-cache fix below,
  no process sampling: 20 draws, median 57.006 ms. The first draw was cold and
  took 132.231 ms; subsequent draws still exceeded the 16.7 ms budget for 60 FPS.

These are separate single runs against real home inventories. Scan state, item
content, scheduler load, and caches were not held identical. They demonstrate a
remaining native cost and support the cache defect diagnosis; they are not a
controlled scrolling-throughput benchmark or proof that the patch restores 60 FPS.
Raw draw durations are retained in `timings.json`.

## Confirmed SDK defect

In published `rake-app = 0.1.0-alpha.5`, `Inspected::request_layout` obtains a
persistent boundary cache using `LayoutHost` and stable parent identity. GPUI's
virtual list requests row layout later, during prepaint. That context has already
been restored, so new row elements receive new inspection caches instead of
reusing their existing caches. Style/provenance metadata then gets rebuilt while
scrolling. The release's fallback `self.cache.get_or_insert_with(Default::default)`
avoids a missing-cache panic but does not preserve the cache between frames.

The isolated patch retains each boundary's child layout context and scopes it,
along with the capture-layout flag, around child prepaint. Virtual row layout can
then resolve the same persistent cache and stable identity. Context is restored
after child prepaint. No inspection, keyboard handling, or accessibility is disabled.

`rake-app-alpha.5-virtual-list-cache.patch` applies to the published alpha.5
crate's source tree; it has not been installed into rdisk or the cargo registry.
The regression fails on unpatched alpha.5 because cache identity changes after
redraw, then passes with the patch. The patched SDK's inspection unit suite passed:
53 passed, 0 failed, 1 existing ignored test. The original metadata/identity test
for virtual-list rows also passes.

## Live compiler limitation

An optimized development build was attempted using
`CARGO_PROFILE_DEV_OPT_LEVEL=2 rake dev --package rdisk --bin rdisk --live --json`.
The installed engine rejected it explicitly:

```text
the profile `dev` has `opt-level = 2`, which blaze builds with LLVM,
and this blaze was built without its `llvm` feature
```

The installed binary is `~/.rake/blaze/0.20261030.1-rake.3/blaze-engine`.
Therefore adding `opt-level = 2` to rdisk would break the current live launch.
No such manifest change was made. An LLVM-enabled engine is required to test
that optimized live-build route; its effect on scroll latency remains unmeasured.

The next fix belongs in Rake's inspection/runtime and its release packaging.
rdisk can then pin a release containing the fix. An optimized non-live build is
another possible route, but release/native scrolling performance was not measured
in this investigation.

## Scope and cleanup

No new rdisk application-source changes were made in this investigation. Its
existing SDK pins and all prior working-tree changes remain intact. The SDK
experiment and copied workspace are under `/tmp/rdisk-scroll-sdk-check`; no sibling
Rake checkout or registry source was modified. Diagnostic apps and the failed
optimized-build supervisor were stopped; the user's original live session was
left running. The regular `target/debug/rdisk` was rebuilt against the original
pinned SDK after the experiment. No real-home cleanup command was invoked.

Evidence outside this report:

- `/tmp/rdisk-scroll-cache-regression-before.log`: failing unpatched regression.
- `/tmp/rdisk-scroll-cache-regression-after.log`: passing inspection suite.
- `/tmp/rdisk-scroll-*.frames.json`: source frame captures.
- `/tmp/rdisk-scroll-profile.py`: native control/recording driver.
