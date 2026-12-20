# rdisk motion plan

Goal: every state change in the app moves with one consistent motion language, taken from the transitions.dev skill (`.agents/skills/transitions-dev/`), implemented with the animation primitives built into Rake's GPUI fork (`gpui-pre` 0.3.11). No new dependencies.

## 1. Engine facts (checked in `gpui-pre-0.3.11/src`)

- `AnimationExt::with_animation(id, Animation, |el, t| el)` and `with_animations` (chains). `Animation::new(Duration).with_easing(f).repeat()`; easing output may overshoot.
- `with_spring(id, SpringAnimation::new(SpringConfig::new(stiffness, damping, mass)), ...)`: keeps position and velocity when the target changes. Use it for things that move between positions (tab pill, focus ring, selection highlights).
- Both respect `App::reduce_motion()`: oneshot animations render their end state, repeating ones their start state.
- Element styles available: `opacity`, margins/offsets, sizes, colors, borders, shadows. Not available on divs: blur, scale, rotate (SVG-only via `Transformation`). Rule: where a recipe uses blur, use opacity alone. Where it uses scale, use a small vertical offset (4–8 px) plus opacity.
- GPUI drops an element the moment it stops rendering. Exit animations need a retained "closing" state that keeps the element rendered for the close duration, then removes it (the equivalent of the skill's `.is-closing` + `setTimeout` cleanup).
- `gpui-ce-motion` targets a different GPUI and cannot be used.

## 2. Motion tokens (new module `crates/rdisk-ui/src/motion.rs`)

Mirror `_root.css` from the skill so every animation reads named tokens, never raw numbers:

| Token | Value | Used for |
|---|---|---|
| `STAGGER` | 40 ms | per-row stagger |
| `MICRO` | 80 ms | tooltip delay, shake segment |
| `QUICK` | 150 ms | modal/dropdown close, text swap, tooltip in |
| `FAST` | 250 ms | modal/dropdown open, tabs, icon swap, page slide, accordion |
| `MEDIUM` | 350 ms | panel close, checkbox draw |
| `SLOW` | 400 ms | panel open, skeleton/content reveal |
| `VERY_SLOW` | 500 ms | success check, text reveal, emphasis |
| `smooth_out()` | cubic-bezier(0.22, 1, 0.36, 1) | open/close, slides, resize, position |
| `in_out()` | ease-in-out | text/icon swap, reveal |
| `bounce()` | cubic-bezier(0.34, 1.36, 0.64, 1) | badge/check pop |
| distances | 4 / 6 / 8 / 12 px | text swap / shake / slide / reveal |

Provide `fn cubic_bezier(x1, y1, x2, y2) -> impl Fn(f32) -> f32` (Newton–Raphson on x, like CSS) with unit tests against known points. Provide small helpers so call sites stay short, e.g. `fade_in(el, id, token)`, `rise_in(el, id, distance, token)`, `stagger(index)`.

## 3. Surface map (skill recipe → rdisk surface)

| # | rdisk surface (file) | Recipe | Notes |
|---|---|---|---|
| 1 | Home ↔ disk screen (`view.rs` render, `navigation.rs`) | 08 page side-by-side | 250 ms, 8 px slide, opacity; forward slides left, Back slides right |
| 2 | Clean ↔ Map tabs (`disk_header` in `view.rs`) | 16 tabs sliding | spring the raised pill between tabs; first paint without animation |
| 3 | Disk menu (`navigation.rs::disk_menu`) | 05 menu dropdown | open 250 ms from the trigger, close 150 ms with retained closing state |
| 4 | Add SSH host window (`host_dialog`) | 06 modal | open 250 ms, close 150 ms; backdrop fades; keep focus trap working during animation |
| 5 | Connection steps (`host_dialog` steps) | 04 text swap + 10 success check + 21 accordion | step label text swap 150 ms; spinner→check uses icon swap; steps block grows in height (accordion) when it first appears |
| 6 | Connection error (`host_dialog`) | 12 error state shake | shake the field 6 px, amber note fades/rises in |
| 7 | Suggested hosts list | 18 texts reveal | 40 ms stagger, 12 px rise, 500 ms; only on dialog open, not on every keystroke |
| 8 | Review clean plan sheet (`plan_sheet`) | 06 modal | same as 4; group disclosure uses 21 accordion |
| 9 | Item row expand in Clean (`render_row` / `item`) | 21 accordion | height + opacity of the folder breakdown; chevron/actions fade |
| 10 | Category selection in Clean list | 01 card resize / spring | spring the raised background between categories |
| 11 | Checkboxes (`checkbox`) | 25 checkbox check | 150 ms box fill, check stroke draw 350 ms |
| 12 | Numbers: "Clean 46.2 GB", "to clean", free space, freed | 36 number subtle change | 455 ms, quiet; scan streaming must stay calm |
| 13 | Dot matrix (`matrix.rs`) | 31 matrix loader + 36 subtle change | while scanning, ease band boundaries instead of jumping; existing scan head keeps moving |
| 14 | Scanning / mapping status text | 15 shimmer text | linear 2000 ms shimmer on "Scanning…", "Mapping N%" |
| 15 | Cleanup complete (`report_row`) | 10 success check + 18 texts reveal | freed/trash rows stagger in; green check pops |
| 16 | Skipped rows / attention rows | 18 texts reveal | stagger 40 ms |
| 17 | Map drill in/out (`view/map.rs`) | 08 page side-by-side | treemap content slides by drill direction; breadcrumb uses 04 text swap |
| 18 | Map focus ring + tree selection | spring | focus outline springs between tiles; tree row highlight springs |
| 19 | Tooltips (`tooltip()` in `view.rs`) | 17 tooltip | 80 ms delay, 150 ms in, 50 ms out |
| 20 | Home disk rows + round button hover | 24 learn-more hover (subtle) | 2 px arrow nudge on hover, background fade 150 ms |
| 21 | Existing spinner (`glyph.rs::spinner`) | linear | keep; must stop when `reduce_motion` is on (render static arc) |
| 22 | Remove host / host added on Home | 21 accordion + 18 reveal | new host group grows in; removed group collapses out |

Skip recipes with no fitting surface (tilt, like, avatar group, plus morph, toggle, streaming text, toast).

## 4. Rules

- Every duration and easing comes from `motion.rs`. No literal `Duration::from_millis` in views.
- Open uses smooth-out at FAST/SLOW; close uses QUICK/MEDIUM. Exits always run (retained closing state), and re-opening mid-close restarts from the resting pre-open state.
- Animate inner pieces, not whole screens, when a recipe says so (rows, not the list container).
- Stable element ids for animations (`format!("…-{key}")`), so streaming state updates don't restart them. A scan update must never replay entrance animations of rows that already exist.
- Reduce motion: check that `App::reduce_motion()` follows macOS "Reduce motion" (System Settings → Accessibility → Display). If gpui-pre does not wire it, set it at startup in `crates/rdisk/src/desktop.rs` from `NSWorkspace.accessibilityDisplayShouldReduceMotion` (or the defaults key) and document it. Custom canvas animations (spinner, matrix) must check it too.
- Performance: no continuous `request_animation_frame` when nothing moves. The virtualized lists (`gpui::list`) must keep their current scroll performance; don't wrap the list itself in animations.
- Keep keyboard focus, focus traps and accessibility roles unchanged.

## 5. Order of work (each step ends with `./scripts/check.sh` green)

1. `motion.rs` tokens, `cubic_bezier`, helpers, unit tests; reduce-motion wiring.
2. Modals: add-host window (4–7) and review sheet (8), with retained close.
3. Navigation: page slide Home ↔ disk (1), tabs pill (2), disk menu dropdown (3).
4. Clean view: accordion rows (9), category spring (10), checkboxes (11), numbers (12), shimmer status (14), matrix easing (13).
5. Cleanup complete (15, 16) and Home rows/hover/host add-remove (20, 22).
6. Map (17, 18) and tooltips (19).
7. Final pass: replace any remaining literal durations, verify reduce motion end-to-end.

## 6. Verification

- `./scripts/check.sh` passes after every step. Existing UI tests in `crates/rdisk-ui/src/view_tests.rs` click fixed coordinates; run them with reduce motion on (or advance animations to their end) so layout is final when they click. Add tests for: closing state keeps a modal rendered until its close duration, then removes it; reduce motion renders end states immediately; scan updates don't restart row entrance animations.
- Manual: `cargo run`, then open/close the add-host window, connect to a host, switch Clean/Map, open the disk menu, expand rows, run a scan and a cleanup, drill into the map. Turn on macOS Reduce motion and repeat once.

## Revision: purposeful motion

The first pass animated too much and for too long; the app read as busy and sluggish. New rule: motion only where it explains a change of state or place. Click-triggered motion starts in the same frame and finishes within ~150–200 ms; nothing delays the next click.

Removed decorative motion:

- Home disk-row arrow nudge on hover (and the `home_hover` tracking that fed it).
- Status-text shimmer. A small spinner marks ongoing work instead; the text is static.
- Staggered reveals on suggested hosts and on report/skipped/completed rows — they render at once (the suggestion group gets one shared 120 ms fade on dialog open).
- Number drift/fade on "Clean N GB" and the category "x of y" header — they update instantly.
- Checkbox pop and category-row / tree-focus pill springs — the pill and the check appear instantly (the check keeps a 100 ms fade).
- Overshoot easing (`bounce`) and all stagger/pop/drift helpers are gone.

Kept, retimed (token → duration → easing):

- Modals (add host, review plan): `OPEN` 180 ms fade + 6 px rise `smooth_out`; close `QUICK` 120 ms opacity only; scrim `FAST` 150 ms fade in / `QUICK` out. While closing, surfaces drop `occlude`, handlers, and focus routing so clicks pass through.
- Disk menu: `enter_top` `FAST` 150 ms; `leave_top` `SNAP` 100 ms opacity only; same closing pass-through.
- Clean/Map tab pill: spring, critically damped (`SpringConfig::new(900., 60., 1.)`, ζ = 1, settles < 200 ms).
- Page change Home ↔ disk: `enter_x` `OPEN` 180 ms, 8 px horizontal + opacity (`left` is a relative offset — no layout shift).
- Accordions (item details, plan groups, host add/remove, connect steps): `grow`/`shrink` `GROW` 160 ms `smooth_out`; retained closing states last `GROW`.
- Map drill: `enter_x` `OPEN` 180 ms, 8 px by direction; breadcrumb entries keep the `QUICK` slide.
- Connection steps: spinner → check is a `FAST` 150 ms fade; labels keep `swap_in` `QUICK`; the error shake is two ±6 px sweeps, ~200 ms total (`SHAKE` = 66 ms per leg).
- Checkbox fill: `fade_in` `SNAP` 100 ms.
- Dot-matrix band easing: unchanged mechanism, `BAND` = 32 ms per step, six steps settle ~200 ms after the last update.

Tokens now: `MICRO` 80, `SNAP` 100, `QUICK` 120, `FAST` 150, `GROW` 160, `OPEN` 180, `SHAKE` 66 (per leg), `BAND` 32 (per step), `SPIN` 900; distances `PX_4`/`PX_6`/`PX_8`; easings `smooth_out`, `in_out`, `spring` (critical).

Stability rules are unchanged and still required: every animation id is keyed by the content it animates (row key, location, value), so streaming updates and re-renders never replay entrances, and hover/focus changes never animate unrelated elements. Reduce-motion still snaps all of the above to end states.
