# rdisk clarity audit (Clean, Map, windows)

Each item: what confuses, why, proposed fix. Ordered by how often a user hits it.

## Clean view

1. **Before the first scan the screen is a list of "0.0 B" categories.** It looks broken, not "not scanned yet". Fix: one empty state with a single primary **Scan** button and the disk's free space; hide categories until results exist.
2. **Category dots (filled / half / empty) are unexplained.** Users can't tell the dot is a select-all toggle or that half means "some". Fix: real checkboxes on category rows (same component as items), with the row itself selecting the category view.
3. **Two click targets per item row.** Clicking the checkbox selects; clicking the row expands. Nothing signals expandable rows. Fix: a disclosure chevron on the right, and the row click toggles selection; or keep row = expand but show the chevron.
4. **"Deep Scan" after a Quick Scan is ambiguous.** Nothing says what Quick missed. Fix: a one-line notice above the list after Quick Scan: "Quick scan checked common locations. Deep scan finds everything (takes longer)." with the action inline.
5. **Dot matrix doesn't connect to the list.** Bright dots = selected, but there is no link to which category. Fix: hovering a category highlights its dots; hovering dots shows the category tooltip.
6. **Scanning has no sense of progress.** No percentage, numbers jump. Fix: show items found and current folder (exists), plus elapsed time; keep values calm (already eased).
7. **Disabled Clean button gives no reason.** Fix: tooltip "Select items to clean" when nothing is selected.

## Map

8. **"Map this disk" hides cost and gives no estimate.** Fix: show estimated time from last map or file count, and that later maps update in seconds.
9. **Tree and treemap both navigate, plus breadcrumb and Back.** Four ways to move, unclear which is primary. Fix: treemap + breadcrumb are primary; tree becomes a collapsible side list (or only shows the focused folder's children).
10. **Small tiles are anonymous.** Hover is the only way to identify them. Fix: label the top N tiles by size regardless of state; show a "smaller items" aggregate.
11. **"Show N items →" silently switches tabs and filters Clean.** Fix: in Clean, show a visible filter chip "In ~/Developer · Clear".
12. **"Refresh" vs automatic updates is unclear.** Fix: show "Updated 2 min ago · Refresh".

## Windows and menus

13. **Add-host Cancel during connection keeps connecting in the background.** Surprising. Fix: label it **Hide** while connecting, or make it actually cancel (SSH layer change).
14. **Disk menu only switches disks.** Deep Scan / Map / Remove host live elsewhere. Fix: menu holds disk actions (Switch disk, Deep scan, Map, Reveal in Finder) with separators.
15. **Review window: Trash group collapsed hides what moves.** Fix: show the first 3 paths with "+N more".
16. **No confirmation after actions** (host removed, host added, clean finished on another screen). Fix: a small bottom toast with Undo where possible.

## Next step

Design the fixes for 1–5, 9–11 and 14 in Arego (Clean empty state, category checkboxes, row disclosure, Quick-scan notice, Map layout, filter chip, disk menu) before coding.
