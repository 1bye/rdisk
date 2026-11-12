# Fix-up: restructure rdisk and match the Layout A design

You are working in `~/Documents/GitHub/rdisk`. A first pass built the app, but it put the crates
in the wrong place and the UI does not match the design. Fix both. Keep the working core
behaviour: scan, clean, undo, SSH and the agent commands, and their tests.

Read first: `AGENTS.md`, `.agents/workflow/rust/AGENTS.md`, `.agents/plans/rdisk-handoff.md` (the
original spec, including its "Fidelity rules" section), and `.agents/reports/verification.md`.

## 1. Restructure the workspace

- Move each crate from `apps/rdisk/<name>` to `crates/rdisk-<name>`. The app binary goes to
  `crates/rdisk`, the UI to `crates/rdisk-ui`, and so on. Package names stay the same.
- Move `apps/rdisk/assets` to `assets/` at the repository root. Fix every `include_bytes!`,
  `build.rs` path, the bundle metadata, `scripts/*.sh` and the `.gitignore` entry for the staged
  agents.
- Update the root `Cargo.toml` `members` and `default-members`. Delete `apps/` once it is empty.
- Use one `rust-version` for the whole workspace: 1.95, to match Rake.
- `./scripts/check.sh` and `./scripts/bundle.sh --debug` must pass after the move, before you
  touch the UI.

## 2. Make the UI match Layout A

Layout A is the source of truth, and the spec in `rdisk-handoff.md` gives its measurements.
Change `crates/rdisk-ui/src/view.rs` and the theme so that:

1. **No footer or status bar.**
   - Remove the bottom bar.
   - The title row holds the disk name on the left. On the right go the scan status or progress,
     and Cancel while scanning, Rescan when idle, then the Clean button.
   - "Undo previous clean" becomes a small inline banner at the top of the list.
2. **Cell bar fills the width.** One continuous 30 px bar with no horizontal scrolling.
   - Cells grow to fill the width, with a 2 px gap and radius 4.
   - Add 4 px of extra gap between categories.
   - When the total is larger than the cells that fit, one cell stands for N GB. Compute N from the
     available width, and say it in the legend ("each cell = 2 GB").
   - Legend chips are 8 px with radius 3. Counts read "chosen/total" in Geist Mono 11.5 px.
3. **Category rows** are 36 px, with columns in this order:
   - a 15 px checkbox filled with the category color
   - the 26 px category icon
   - the name (13.5 px, weight 500) and the rule description (12 px grey) on the same line
   - an empty chip column
   - the risk label (10 px, uppercase, letter-spacing 0.07em)
   - the size (Geist Mono 12.5 px)
   - a vector chevron at the far right that rotates when the row is expanded

   Remove "N items" and "N folders".
4. **Item rows** are 28 px on the inset color.
   - The checkbox sits in the icon column.
   - The real file icon is 22 px, with a language badge: a colored pill with white 7 px text and a
     1 px white border, colored RS `#C2410C`, JS `#9A6B00`, SW `#E8590C`, PY `#3B82F6`,
     GIT `#5B3FD6`.
   - Then the item name, then a mono chip listing every folder that will be deleted for that
     project (`node_modules · .next`). Group per project in the model or rules if needed.
   - Then a note with the real age ("Stale 2 y", "Stale 5 mo", "Active today", "Merged"), in
     orange when stale and grey otherwise.
   - Then the size.
5. **Icons, not text glyphs.**
   - Replace ✓ − › ⌄ ◧ ＋ ● with vector icons: an SVG path or Kubai icon, drawn in the theme color.
   - The sidebar toggle is a sidebar icon, right-aligned in the 52 px top row of the sidebar, level
     with the native traffic lights.
6. **Sidebar.**
   - Group headings show the laptop or server icon, the machine name, and a status dot with
     "Local" or "SSH". The dot is green when connected and grey otherwise.
   - Disk rows are cards with padding 4 / 9 / 4 / 4, radius 10, and an icon of 26 px with an
     SSD/HDD pill: SSD `#6D4ED8`, HDD `#6B6F7A`, white text.
   - Under the name goes a 4 px used/free bar in that same color.
   - Under the bar goes "50.7 GB free of 500 GB", with both sizes in Geist Mono 11 px. Use the same
     formatter as everywhere else.
   - The selected disk is a white card with a 1 px `#E2E2E7` border and a faint shadow.
   - "Add disk or SSH host" is a dashed button at the bottom.
7. **Clean plan review** opens as a sheet over the window instead of a list inside the page:
   - grouped by Safe, Rebuild and Review, with a total for each group
   - expandable to the exact paths
   - Cancel and Confirm buttons
   - a line saying that tool cleaners are permanent
8. **Cleaned state** keeps the same layout. The cell bar shows freed space in green. A short
   summary goes in the title row, and an Undo button appears there. Skipped items are listed
   inline with their reasons.
9. **Theme tokens.** Every color comes from the theme in `crates/rdisk-ui`, with no `rgb(0x…)`
   literals in the views. The tokens are surface, sidebar, border, divider, inset, ink, muted,
   accent, the category colors, the tier inks and the badge colors.
10. **Type.** Use Geist for text and Geist Mono for sizes and paths. Base size is 13 px. Use
    weights 400 and 500 only; 600 is allowed only on the 7 px badges.

## 3. Verify visually

- Launch the app against a generated fixture home that shows every state:
  - the Developer category expanded, with Rust, JS and Swift projects and a merged worktree
  - Agent sessions marked Review
  - one SSH host made with the fake transport
- Take screenshots of four states: scanning, ready, plan sheet and cleaned. Capture them with
  `screencapture -l <window id>` after the window is frontmost, or with Rake's own capture tools.
- Compare each screenshot side by side with Layout A. Save them in `.agents/reports/screenshots/`.
- List any remaining differences in `.agents/reports/07-ui-fidelity.md`.
- Check that the app quits within a few seconds. A scan in progress must not block quit.

## Done when

- `crates/` holds every crate and `apps/` is gone.
- `./scripts/check.sh` and `./scripts/bundle.sh --debug` pass.
- The screenshots match Layout A on every point above, or each difference is written down with
  its reason.
- The work is committed on the current branch in small commits, one for the restructure, then one
  per UI area. Do not push.
