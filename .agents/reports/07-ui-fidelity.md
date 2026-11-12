# Layout A fix-up — 2026-11-12

The workspace is flat under `crates/`, the source assets are in root `assets/`,
and every crate inherits Rust 1.95. Package names and the seven application
commands are unchanged. `apps/` is gone. Rake remains a sibling path dependency.

The restructure passed `./scripts/check.sh` and `./scripts/bundle.sh --debug`
before visual changes began. The first commit establishes the repository baseline
because this branch had no commits. Subsequent commits separate navigation/theme,
cells/project rows, plan review, shutdown, and final visual corrections.

Rake confines packaging inputs to the app crate. `build.rs` therefore copies the
root icon and staged agents into ignored `crates/rdisk/.bundle-assets/`; these are
generated packaging inputs, not a second source asset tree. Scripts, manifest
paths, embedded fonts/icons, upload discovery, and the ignore rules were updated.

## Visual evidence

Native captures use `screencapture -x -o -l WINDOW_ID` at 1720×1120 pixels for the
860×560-point window. Native automation raised/activated the fixture window;
macOS `open -a` restored it when hidden. No screenshot was composited or retouched.

| State | Capture | What was checked |
| --- | --- | --- |
| Scanning | [scanning.png](screenshots/scanning.png) | Title status and Cancel; incoming categories; no footer |
| Ready | [ready.png](screenshots/ready.png) | Expanded Developer; RS/JS/SW/GIT; real ages; grouped folder chips; SSH host |
| Plan | [plan-sheet.png](screenshots/plan-sheet.png) | Sheet above both panes; three tier totals; Cancel/Confirm; permanent-tool warning |
| Exact paths | [plan-paths.png](screenshots/plan-paths.png) | Expanded Rebuild paths; scrollable content; footer controls within the sheet |
| Cleaned | [cleaned.png](screenshots/cleaned.png) | Named disk; title summary/Undo; green freed-space legend; neutral recoverable Trash; inline in-use reason |
| Positive freed-space sample | [cleaned-tools.png](screenshots/cleaned-tools.png) | Earlier fixture pass exercising the green bar with a positive observed tool delta |

The positive-delta sample predates the final named-disk CLI title correction and
monospace skipped-path correction; `cleaned.png` is the final cleaned presentation.
Recorded fixture counts and quit timings are in [evidence.json](screenshots/evidence.json).

## Measurement review

| Area | Result |
| --- | --- |
| Frame | 216-point sidebar, 52-point top rows, 16-point pane edges; no bottom status bar |
| Title | Disk name, status, Cancel during scanning or Rescan idle, and Clean; cleaned summary and Undo stay here |
| Cell bar | Full-width 30-point strip; growing cells, 2-point internal gaps, 4 extra points between categories, radius 4; integer GB scale computed from width |
| Legend | 8-point chips, radius 3; chosen/total sizes in Geist Mono 11.5; explicit `each cell = N GB` |
| Category rows | 36 points; 15-point colored checkbox, 26-point icon, 13.5-point medium name and 12-point catalog description, empty chip column, tracked 10-point tier, mono 12.5-point size, vector disclosure |
| Item rows | 28 points on inset; checkbox in category-icon column; 22-point icon; white-bordered, colored 7-point badges; grouped folder chip; actual age/Merged note; mono size |
| Icons | Check, mixed dash, disclosure, plus, and sidebar controls are vector paths; status dots are drawn circles |
| Sidebar | Local first, then SSH; machine icons/status dots; 26-point drive icons with colored medium pills; medium-colored 4-point tracks; selected-card border/shadow; dashed add action |
| Sheet | Safe/Rebuild/Review groups and totals; exact paths expand; scroll is inside the sheet; background mutations disabled; Tab/Shift+Tab contained, Escape dismisses, focus returns to Clean; AccessKit modal semantics |
| Colors/type | View colors use `Theme`; Geist 400/500 and Geist Mono for sizes/paths; 600 only for 7-point badges |

The width algorithm is tested with narrow containers and terabyte totals. Grouping
tests prove that all exact item IDs, paths, and bytes remain available even when
multiple outputs share one project row. Selection and clean plans still operate
on those original items; grouping does not broaden cleanup authority.

## Fixture and behavior verification

`python3 scripts/ui-fixture.py` creates isolated local and remote homes and launches
the bundled app. Its fake SSH executable starts the real headless agent locally.
No real SSH host is contacted. The fixture creates Rust, JavaScript, and Swift
outputs, a real merged Git worktree, old Codex history, app/package caches, logs,
and an installer. A held log descriptor exercises the in-use guard.

The fake transport multiplies displayed byte values by 100,000 to exercise
multi-GB cells without allocating that data. Paths, plan IDs, eligibility,
filesystem operations, and Undo are handled by the real agent. The screenshot
GB values are fixture presentation data, not reclaimed capacity on this Mac.

- Both Review items stayed unselected and unchanged.
- Explicitly selecting the generated merged worktree produced an exact ten-path
  plan with its permanent tool action identified. Execution through `clean.run`
  completed nine items and skipped the held log as in use.
- Eight Trash paths were restored with Undo; payloads were checked byte-for-byte.
  Git worktree removal is permanent and was recreated through Git between fixture
  runs. No user project was touched.
- UI entry/paste/Enter connected the fake host. Category expansion, mixed selection,
  project grouping, sheet group expansion, Tab/Shift+Tab/Escape, and title Undo
  were exercised on the native app.
- The harness initially omitted `/usr/sbin` from PATH. The cleaner rejected every
  item because `lsof` was unavailable, demonstrating its fail-closed behavior.
  The fixture PATH was corrected and cleanup rerun successfully.
- Idle quit took 0.094 seconds. With a deliberately delayed remote scan operation
  still `Running`, `quit --jobs wait` exited in 0.158 seconds. Final idle quit
  took 0.098 seconds. A view-owned runtime watch cancels scans as soon as quit is
  pending, before Rake waits for finite work; confirmed cleanup can finish safely.
- The owned fixture homes were removed after the app exited and Undo was checked.

Final `./scripts/check.sh` passes formatting, compilation, Clippy with warnings
denied, 30 tests, and documentation. `./scripts/bundle.sh --debug` passes. Four
target agents are staged for macOS ARM/Intel and Linux ARM/x86_64 musl.

## Remaining differences and verification limits

1. **Original artboard unavailable.** The supplied Claude artifact URL could not
   be retrieved. Screenshot review used the written Layout A measurements and
   fidelity checklist; a side-by-side or pixel comparison against the original
   artboard could not be performed. The captures above make that review possible
   when the source image is available.
2. **Disk capacity line placement.** At 216 points, the complete free/capacity
   line does not fit beside the 26-point icon at the required font size. It spans
   the card below the icon/name/usage row. Both sizes remain Geist Mono 11 and the
   full line is visible. Values use the shared formatter, including `.0` decimals.
3. **Truthful cleaned space.** Trash moves retain allocated space. The final run
   observed zero net free-space increase during the tool operation, so the final
   green segment has zero width; the green legend remains. An earlier positive
   measurement is captured separately. The app never labels Trash bytes as freed.
4. **Remote icons.** The fake SSH host uses the documented category-icon fallback;
   NSWorkspace resolves real file icons only for local paths. Badge sizes/colors
   remain the same.
5. **Long descriptions and paths.** Category descriptions and folder chips clip
   with ellipsis to preserve aligned risk/size columns. Hover reveals full folder
   paths/recovery information. Plan paths and skipped reasons wrap.
6. **Native capture decoration.** Some captures show macOS's purple screen-control
   indicator over the traffic-light area. It is OS automation decoration, not
   application UI. Hidden-window captures were retried and image dimensions checked.
7. **Accessibility/platform coverage.** Keyboard focus and native control semantics
   were checked, but full VoiceOver, enlarged text, high contrast, real SSH networks,
   physical external disks, and real Full Disk Access grants were not exercised.
   The app remains light-theme first; the SSH field remains ASCII-oriented.

The earlier [verification report](verification.md) records the original implementation
run. This report supersedes its old workspace paths, Rust-version split, cell cap,
and pre-fix UI observations.
