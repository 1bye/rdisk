//! Covers: exact dry runs, single-use plans, in-use skips, durable undo and race boundaries.
//! Real: scanner, cleaner, anchored renames, temporary trees. Doubles: open-file inventory.
//! Requires: Unix.

use rdisk_clean::{Cleaner, InUse};
use rdisk_model::{CleanAction, Selection};
use rdisk_scan::{Cancellation, Options};
use std::{fs, os::unix::fs::symlink};

fn fixture() -> (tempfile::TempDir, Options, Vec<rdisk_model::Item>, Cleaner) {
    let tree = tempfile::tempdir().expect("fixture");
    let root = fs::canonicalize(tree.path()).expect("canonical");
    fs::create_dir_all(root.join("home/.npm/_cacache")).expect("cache");
    fs::write(root.join("home/.npm/_cacache/data"), "rebuildable").expect("cache data");
    let options = Options::new(root.join("home"), root.join("home"));
    let items = rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("scan");
    let cleaner =
        Cleaner::new(root.join("state/journal.json"), root.join("trash")).expect("cleaner");
    (tree, options, items, cleaner)
}

#[test]
fn explicitly_selected_inventory_cannot_be_planned() {
    let (_tree, options, mut items, mut cleaner) = fixture();
    let id = items[0].id.clone();
    items[0].action = CleanAction::Inspect;
    let selection = Selection([id].into());
    let error = cleaner
        .plan(&options, &items, &selection)
        .expect_err("read-only");
    assert!(error.to_string().contains("read-only"));
    assert!(items[0].path.exists());
}

#[test]
fn nested_source_edits_block_stale_selection_at_plan_and_execution() {
    use std::time::{Duration, UNIX_EPOCH};
    let tree = tempfile::tempdir().expect("fixture");
    let home = fs::canonicalize(tree.path()).expect("home");
    let project = home.join("repo");
    fs::create_dir_all(project.join("src/nested")).expect("source");
    fs::create_dir_all(project.join("target")).expect("output");
    let manifest = project.join("Cargo.toml");
    let source = project.join("src/nested/main.rs");
    fs::write(&manifest, "[package]").expect("manifest");
    fs::write(&source, "old").expect("source");
    fs::write(project.join("target/binary"), "output").expect("output");
    let stamp = |path: &std::path::Path, time| {
        fs::File::open(path)
            .expect("file")
            .set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(time)))
            .expect("timestamp");
    };
    stamp(&manifest, 1000);
    stamp(&source, 1000);
    let mut options = Options::new(home.clone(), home.clone());
    options.now = 1000 + 31 * rdisk_scan::DAY;
    let items = rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("scan");
    assert!(items[0].preselected());
    let mut cleaner =
        Cleaner::new(home.join("state/journal.json"), home.join("trash")).expect("cleaner");
    let selection = Selection::automatic(&items);
    stamp(&source, options.now);
    assert_eq!(
        rdisk_scan::identity(&fs::metadata(&items[0].path).expect("metadata")),
        items[0].identity
    );
    let error = cleaner
        .plan(&options, &items, &selection)
        .expect_err("project became active")
        .to_string();
    assert!(error.contains("Path is no longer stale. Scan again."));
    assert!(error.contains(items[0].path.to_str().expect("fixture path")));
    stamp(&source, 1000);
    let plan = cleaner
        .plan(&options, &items, &selection)
        .expect("old plan");
    stamp(&source, options.now);
    let report = cleaner
        .run(&plan.id, &options, &InUse::Paths(vec![]), |_| {})
        .expect("report");
    assert_eq!(report.skipped.len(), 1);
    assert!(project.join("target/binary").exists());
}

#[test]
fn a_changed_path_is_reported_and_requires_a_new_plan() {
    let (_tree, options, items, mut cleaner) = fixture();
    let selection = Selection::automatic(&items);
    let old = cleaner
        .plan(&options, &items, &selection)
        .expect("initial plan");
    let path = &items[0].path;
    fs::write(path.join("new"), [1; 8192]).expect("changed cache");
    let error = cleaner
        .plan(&options, &items, &selection)
        .expect_err("changed path");
    assert!(
        error
            .to_string()
            .contains(path.to_str().expect("fixture path"))
    );
    assert!(error.to_string().contains("Scan again"));
    assert!(
        cleaner
            .run(&old.id, &options, &InUse::Paths(vec![]), |_| {})
            .is_err()
    );
    let refreshed = rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("rescan");
    let plan = cleaner
        .plan(&options, &refreshed, &Selection::automatic(&refreshed))
        .expect("new plan");
    assert_ne!(plan.id, old.id);
    assert_eq!(&plan.items[0].path, path);
}

#[test]
fn dry_run_is_exact_and_trash_moves_can_be_undone_after_restart() {
    let (tree, options, items, mut cleaner) = fixture();
    let path = items[0].path.clone();
    let plan = cleaner
        .plan(&options, &items, &Selection::automatic(&items))
        .expect("plan");
    assert!(path.exists(), "planning is read-only");
    assert_eq!(plan.items[0].path, path);
    assert!(
        !tree.path().join("trash").exists(),
        "dry run must not create Trash"
    );
    assert!(
        cleaner
            .run("arbitrary-token", &options, &InUse::Paths(vec![]), |_| {})
            .is_err()
    );
    let report = cleaner
        .run(&plan.id, &options, &InUse::Paths(vec![]), |_| {})
        .expect("clean");
    assert!(report.skipped.is_empty(), "{report:?}");
    assert!(!path.exists());
    assert!(report.undo_available);
    assert_eq!(report.freed.0, 0, "Trash is not freed space");
    assert!(
        cleaner
            .run(&plan.id, &options, &InUse::Paths(vec![]), |_| {})
            .is_err(),
        "token must be single use"
    );
    drop(cleaner);
    let mut cleaner = Cleaner::new(
        tree.path().join("state/journal.json"),
        tree.path().join("trash"),
    )
    .expect("reopen journal");
    assert!(
        cleaner.undo_available(),
        "saved Undo must be discoverable before another clean"
    );
    let undo = cleaner.undo().expect("undo");
    assert!(undo.skipped.is_empty(), "{undo:?}");
    assert_eq!(
        fs::read_to_string(path.join("data")).expect("restored data"),
        "rebuildable"
    );
}

#[test]
fn in_use_and_unavailable_guards_leave_files_untouched() {
    let (_tree, options, items, mut cleaner) = fixture();
    for guard in [
        InUse::Paths(vec![items[0].path.join("data")]),
        InUse::Unavailable("lsof missing".into()),
    ] {
        let plan = cleaner
            .plan(&options, &items, &Selection::automatic(&items))
            .expect("plan");
        let report = cleaner
            .run(&plan.id, &options, &guard, |_| {})
            .expect("guard report");
        assert!(items[0].path.exists());
        assert_eq!(report.skipped.len(), 1);
    }
}

#[test]
fn changed_ancestry_and_forged_rule_paths_are_rejected() {
    let (_tree, options, items, mut cleaner) = fixture();
    let mut forged = items.clone();
    forged[0].path = options.home.join("Documents");
    fs::create_dir(&forged[0].path).expect("documents");
    forged[0].identity = rdisk_scan::identity(&fs::metadata(&forged[0].path).expect("metadata"));
    assert!(
        cleaner
            .plan(&options, &forged, &Selection::automatic(&forged))
            .is_err(),
        "arbitrary paths cannot become cleanable"
    );
    let plan = cleaner
        .plan(&options, &items, &Selection::automatic(&items))
        .expect("plan");
    fs::rename(options.home.join(".npm"), options.home.join("saved-npm"))
        .expect("replace ancestry");
    symlink(options.home.join("saved-npm"), options.home.join(".npm")).expect("symlink");
    let report = cleaner
        .run(&plan.id, &options, &InUse::Paths(vec![]), |_| {})
        .expect("report");
    assert_eq!(report.skipped.len(), 1);
    assert!(options.home.join("saved-npm/_cacache/data").exists());
}

#[test]
fn undo_never_overwrites_recreated_output() {
    let (_tree, options, items, mut cleaner) = fixture();
    let path = &items[0].path;
    let plan = cleaner
        .plan(&options, &items, &Selection::automatic(&items))
        .expect("plan");
    cleaner
        .run(&plan.id, &options, &InUse::Paths(vec![]), |_| {})
        .expect("clean");
    fs::create_dir(path).expect("recreated output");
    fs::write(path.join("new"), "keep").expect("new data");
    let report = cleaner.undo().expect("undo report");
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(
        fs::read_to_string(path.join("new")).expect("new content"),
        "keep"
    );
    assert!(report.undo_available);
}

#[test]
fn a_second_writer_cannot_replace_the_live_undo_journal() {
    let (tree, options, items, mut first) = fixture();
    let plan = first
        .plan(&options, &items, &Selection::automatic(&items))
        .expect("plan");
    first
        .run(&plan.id, &options, &InUse::Paths(vec![]), |_| {})
        .expect("clean");
    let mut second = Cleaner::new(
        tree.path().join("state/journal.json"),
        tree.path().join("trash"),
    )
    .expect("second reader");
    let empty = second
        .plan(&options, &[], &Selection::default())
        .expect("empty dry run");
    assert!(
        second
            .run(&empty.id, &options, &InUse::Paths(vec![]), |_| {})
            .is_err(),
        "journal lock must reject another writer"
    );
    assert!(first.undo().expect("original undo").skipped.is_empty());
    assert!(items[0].path.exists());
}

#[test]
fn maximum_length_names_still_have_reversible_trash_destinations() {
    let (_tree, options, _items, mut cleaner) = fixture();
    let name = "x".repeat(220);
    let path = options.home.join("Library/Caches").join(&name);
    fs::create_dir_all(&path).expect("long cache name");
    fs::write(path.join("data"), "cache").expect("data");
    let items = rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("scan");
    let item = items
        .iter()
        .find(|i| i.name == name)
        .expect("long cache item");
    let plan = cleaner
        .plan(&options, &items, &Selection([item.id.clone()].into()))
        .expect("plan");
    let report = cleaner
        .run(&plan.id, &options, &InUse::Paths(vec![]), |_| {})
        .expect("clean");
    assert!(report.skipped.is_empty(), "{report:?}");
    assert!(!path.exists());
    assert!(cleaner.undo().expect("undo").skipped.is_empty());
    assert!(path.join("data").exists());
}

#[test]
fn project_outputs_on_a_volume_outside_home_can_be_planned_and_restored() {
    let tree = tempfile::tempdir().expect("fixture");
    let top = fs::canonicalize(tree.path()).expect("canonical fixture");
    let home = top.join("home");
    let volume = top.join("external");
    fs::create_dir(&home).expect("home");
    fs::create_dir_all(volume.join("repo/target")).expect("external build output");
    fs::write(volume.join("repo/Cargo.toml"), "[workspace]\n").expect("project marker");
    fs::write(volume.join("repo/target/data"), "rebuildable").expect("output");
    let options = Options::new(volume, home);
    let items =
        rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("external scan");
    assert_eq!(
        items.len(),
        1,
        "external project output must not require a home-relative path"
    );
    let mut cleaner =
        Cleaner::new(top.join("state/journal.json"), top.join("trash")).expect("cleaner");
    let selection = Selection([items[0].id.clone()].into());
    let plan = cleaner
        .plan(&options, &items, &selection)
        .expect("external plan");
    assert_eq!(plan.items[0].path, items[0].path);
    assert!(
        cleaner
            .run(&plan.id, &options, &InUse::Paths(vec![]), |_| {})
            .expect("external clean")
            .skipped
            .is_empty()
    );
    assert!(cleaner.undo().expect("external undo").skipped.is_empty());
    assert!(items[0].path.join("data").exists());
}

#[test]
fn recovery_state_cannot_be_selected_for_cleaning() {
    let (tree, options, _, _) = fixture();
    let directory = options.home.join("Library/Caches/rdisk-state");
    fs::create_dir_all(&directory).expect("state directory");
    fs::write(directory.join("data"), "state").expect("state file");
    let items = rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("scan");
    let item = items
        .iter()
        .find(|item| item.path == directory)
        .expect("cache candidate");
    let mut cleaner =
        Cleaner::new(directory.join("journal.json"), tree.path().join("trash")).expect("cleaner");
    assert!(
        cleaner
            .plan(&options, &items, &Selection([item.id.clone()].into()))
            .is_err(),
        "Undo state must not be moved by its own plan"
    );
    assert!(directory.join("data").exists());
}
