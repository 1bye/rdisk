//! Covers: bounded display, real allocation, cache refresh and cancellation.
//! Real: map walker, temporary filesystem and revisioned cache. Doubles: none.
//! Requires: Unix. macOS uses APFS bulk enumeration when available.

use super::*;
use std::sync::{Mutex, atomic::Ordering::Relaxed};

fn snapshots(options: &Options, token: &Cancellation) -> Vec<MapSnapshot> {
    let snapshots = Mutex::new(Vec::new());
    map(options, token, |event| match event {
        MapEvent::Snapshot(snapshot) => snapshots.lock().expect("snapshots").push(snapshot),
        MapEvent::Warning(warning) => panic!("unexpected warning: {warning:?}"),
        MapEvent::Cancelled => {}
    })
    .expect("map fixture");
    snapshots.into_inner().expect("snapshots")
}

#[test]
fn keeps_the_largest_forty_and_sums_omitted_entries() {
    let dir = tempfile::tempdir().expect("fixture");
    let mut omitted = 0;
    for index in 1..=50 {
        let path = dir.path().join(format!("file-{index:02}"));
        fs::write(&path, vec![1; 4096 * index]).expect("fixture file");
        if index <= 10 {
            omitted += fs::metadata(path).expect("allocation").blocks() * 512;
        }
    }
    let options = Options::new(dir.path().into(), dir.path().into());
    let results = snapshots(&options, &Cancellation::default());
    let tree = &results.last().expect("map").tree;
    assert_eq!(tree.files, 50);
    assert_eq!(tree.children.len(), 41);
    assert_eq!(tree.children[0].name, "file-50");
    assert_eq!(tree.children[39].name, "file-11");
    let more = &tree.children[40];
    assert_eq!(more.kind, MapKind::More(10));
    assert_eq!(more.name, "10 more");
    assert_eq!(more.files, 10);
    assert_eq!(more.bytes, Bytes(omitted));
}

#[test]
fn measures_below_the_display_depth_and_ignores_symbolic_links() {
    let dir = tempfile::tempdir().expect("fixture");
    let nested = dir.path().join("a/b/c/d/e/f/g/h");
    fs::create_dir_all(&nested).expect("deep fixture");
    let file = nested.join("file");
    fs::write(&file, [1; 8192]).expect("fixture allocation");
    fs::hard_link(&file, dir.path().join("hardlink")).expect("hardlink to deep file");
    std::os::unix::fs::symlink(&nested, dir.path().join("symlink")).expect("directory symlink");
    let options = Options::new(dir.path().into(), dir.path().into());
    let results = snapshots(&options, &Cancellation::default());
    let tree = &results.last().expect("map").tree;
    assert_eq!(tree.files, 1);
    assert!(!tree.children.iter().any(|child| child.name == "symlink"));
    let mut branch = tree;
    for name in ["a", "b", "c", "d", "e", "f"] {
        branch = branch
            .children
            .iter()
            .find(|child| child.name == name)
            .expect("visible branch");
    }
    assert!(
        branch.children.is_empty(),
        "depth six is the display boundary"
    );
    let link = tree
        .children
        .iter()
        .find(|child| child.name == "hardlink")
        .expect("visible link");
    assert_eq!(branch.files + link.files, 1);
    assert!(tree.bytes.0 >= fs::metadata(file).expect("real file").blocks() * 512);
}

#[test]
fn a_cancelled_reopen_leaves_the_saved_tree_intact() {
    let dir = tempfile::tempdir().expect("fixture");
    let root = dir.path().join("root");
    fs::create_dir(&root).expect("fixture root");
    let mut options = Options::new(root.clone(), root.clone());
    let scan_cache = dir.path().join("state/scan.json");
    options.cache = Some(scan_cache.clone());
    snapshots(&options, &Cancellation::default());
    let saved = cache::path(
        &scan_cache,
        &fs::canonicalize(root).expect("canonical fixture"),
    );
    let original = fs::read(&saved).expect("persisted map");
    let cancellation = Cancellation::default();
    let stopped = std::sync::atomic::AtomicBool::new(false);
    map(&options, &cancellation, |event| match event {
        MapEvent::Snapshot(snapshot) if snapshot.cached => cancellation.cancel(),
        MapEvent::Cancelled => stopped.store(true, Relaxed),
        _ => {}
    })
    .expect("cooperative cancellation");
    assert!(stopped.load(Relaxed));
    assert_eq!(fs::read(saved).expect("persisted map"), original);
}
fn compare_refresh(
    root: &Path,
    previous: measurement::Directory,
    changes: Option<&Changes>,
) -> (measurement::Directory, Vec<PathBuf>) {
    let token = Cancellation::default();
    let walker = |root| {
        Walker::new(
            root,
            fs::metadata(root).expect("root").dev(),
            Bytes(0),
            None,
            &token,
            &|_| {},
        )
    };
    let entry =
        Entry::portable(basename(root), &fs::metadata(root).expect("root")).expect("directory");
    let incremental = walker(root);
    let mut refreshed = incremental
        .refresh(&entry, Some(previous), changes)
        .expect("refresh");
    let mut fresh = walker(root).refresh(&entry, None, None).expect("cold");
    for tree in [&mut refreshed, &mut fresh] {
        tree.summarize(&mut Default::default(), &token)
            .expect("hardlinks");
    }
    assert_eq!(refreshed.display(DEPTH), fresh.display(DEPTH));
    (
        refreshed,
        incremental.visited.into_inner().expect("measurements"),
    )
}

fn persisted(root: &Path, state: &Path) -> measurement::Directory {
    let scan_cache = state.join("scan.json");
    let mut options = Options::new(root.into(), root.into());
    options.cache = Some(scan_cache.clone());
    snapshots(&options, &Cancellation::default());
    let (_, display, mut reader) = cache::open(&cache::path(&scan_cache, root)).expect("header");
    let directory = cache::load(&mut reader, &Cancellation::default()).expect("measurements");
    assert_eq!(display, directory.display(DEPTH));
    directory
}

#[test]
fn refresh_of_collapsed_directories_matches_cold_across_the_ranking_boundary() {
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fs::canonicalize(fixture.path())
        .expect("canonical root")
        .join("root");
    let nested = "a/b/c/d/e/f/g/h";
    fs::create_dir_all(root.join("omitted").join(nested)).expect("collapsed directory");
    for index in 0..WIDTH {
        let branch = root.join(format!("branch-{index:02}"));
        fs::create_dir_all(branch.join(nested)).expect("branch");
        fs::write(branch.join(nested).join("file"), [1; 8192]).expect("allocation");
    }

    let old = persisted(&root, fixture.path());
    assert_eq!(
        old.display(DEPTH).children.last().expect("omitted").kind,
        MapKind::More(1)
    );
    let relative = Path::new("omitted").join(nested);
    let leaf = root.join(&relative);
    let data = leaf.join("data");
    fs::write(&data, [2; 16384]).expect("added");
    let mut changes = Changes::default();
    changes.mark(&relative, false);
    let (refreshed, visited) = compare_refresh(&root, old, Some(&changes));
    assert_eq!(refreshed.display(DEPTH).children[0].name, "omitted");
    assert_eq!(visited, std::slice::from_ref(&leaf));

    fs::write(&data, [3; 32768]).expect("grow in place");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    fs::write(&data, [4; 4096]).expect("shrink");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    assert_eq!(
        refreshed
            .display(DEPTH)
            .children
            .last()
            .expect("omitted")
            .kind,
        MapKind::More(1)
    );

    fs::rename(&data, leaf.join("renamed")).expect("rename file");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    fs::remove_file(leaf.join("renamed")).expect("delete file");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));

    fs::create_dir_all(leaf.join("new/nested")).expect("add directories");
    fs::write(leaf.join("new/nested/file"), [5; 16384]).expect("new allocation");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    fs::rename(leaf.join("new"), leaf.join("moved")).expect("rename directory");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    fs::remove_dir_all(leaf.join("moved")).expect("delete directories");
    compare_refresh(&root, refreshed, Some(&changes));
}

#[test]
fn recursive_change_walks_only_its_subtree() {
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fs::canonicalize(fixture.path())
        .expect("canonical root")
        .join("root");
    for branch in ["clean", "dirty"] {
        let path = root.join(branch).join("a/b");
        fs::create_dir_all(&path).expect("branch");
        fs::write(path.join("file"), [1; 4096]).expect("file");
    }

    let old = persisted(&root, fixture.path());
    fs::write(root.join("dirty/a/b/file"), [2; 16384]).expect("edit");
    let mut changes = Changes::default();
    changes.mark(Path::new("dirty"), true);

    let (_, visited) = compare_refresh(&root, old, Some(&changes));
    assert_eq!(
        visited,
        ["dirty", "dirty/a", "dirty/a/b"].map(|path| root.join(path))
    );
}

#[test]
fn hardlink_transitions_refresh_unreported_aliases() {
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fs::canonicalize(fixture.path())
        .expect("canonical root")
        .join("root");
    for name in ["a", "z"] {
        fs::create_dir_all(root.join(name)).expect("directory");
    }
    let original = root.join("a/original");
    let alias = root.join("z/alias");
    fs::write(&original, [1; 8192]).expect("original");
    let old = persisted(&root, fixture.path());
    let mut changes = Changes::default();
    changes.mark(Path::new("z"), false);

    fs::hard_link(&original, &alias).expect("add alias");
    let (refreshed, visited) = compare_refresh(&root, old, Some(&changes));
    assert!(visited.contains(&root.join("a")));
    assert_eq!(refreshed.total.files, 1);

    fs::write(&alias, [2; 16384]).expect("grow via alias");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    assert_eq!(refreshed.total.files, 1);

    fs::remove_file(&alias).expect("remove alias");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    assert_eq!(refreshed.total.files, 1);

    fs::hard_link(&original, &alias).expect("add alias again");
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    fs::remove_dir_all(root.join("a")).expect("remove subtree owning the inode");
    let mut changes = Changes::default();
    changes.mark(Path::new(""), false);
    let (refreshed, _) = compare_refresh(&root, refreshed, Some(&changes));
    assert_eq!(refreshed.total.files, 1);
}

#[test]
fn replacement_root_never_publishes_the_previous_display() {
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fs::canonicalize(fixture.path())
        .expect("canonical root")
        .join("root");
    fs::create_dir(&root).expect("directory");
    fs::write(root.join("old"), [1; 8192]).expect("old file");
    persisted(&root, fixture.path());
    fs::rename(&root, fixture.path().join("old-root")).expect("move to keep inode allocated");
    fs::create_dir(&root).expect("replacement directory");
    fs::write(root.join("new"), [2; 16384]).expect("new file");
    let mut options = Options::new(root.clone(), root);
    options.cache = Some(fixture.path().join("scan.json"));

    let results = snapshots(&options, &Cancellation::default());
    assert!(results.iter().all(|snapshot| !snapshot.cached));
    assert_eq!(
        results.last().expect("completed map").tree.children[0].name,
        "new"
    );
}

#[test]
fn metadata_fallback_prunes_empty_leaves_but_checks_in_place_writes() {
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fs::canonicalize(fixture.path())
        .expect("canonical root")
        .join("root");
    let empty = root.join("empty");
    let dirty = root.join("dirty");
    fs::create_dir_all(&empty).expect("empty directory");
    fs::create_dir(&dirty).expect("directory");
    fs::write(dirty.join("file"), [1; 4096]).expect("file");
    let old = persisted(&root, fixture.path());

    fs::write(dirty.join("file"), [2; 16384]).expect("edit in place");
    let (_, visited) = compare_refresh(&root, old, None);
    assert!(visited.contains(&dirty));
    assert!(!visited.contains(&empty));
}
