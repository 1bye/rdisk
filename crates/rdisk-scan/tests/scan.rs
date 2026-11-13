//! Covers: streaming, source staleness, shared links, symlink boundaries, cache and cancellation.
//! Real: scanner and temporary filesystems. Doubles: injected clock. Requires: Unix.

use rdisk_model::{Bytes, ScanEvent, Tier};
use rdisk_scan::{Cancellation, DAY, Options};
use std::{
    fs::{self, File, FileTimes},
    os::unix::fs::symlink,
    path::Path,
    sync::Mutex,
    time::{Duration, UNIX_EPOCH},
};

fn write(path: &Path) {
    fs::create_dir_all(path.parent().expect("parent")).expect("fixture directory");
    fs::write(path, vec![b'x'; 8192]).expect("fixture file");
}
fn old(path: &Path, time: u64) {
    File::options()
        .write(true)
        .open(path)
        .expect("timestamp fixture")
        .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(time)))
        .expect("timestamp");
}

#[test]
fn streams_exclusive_owners_and_uses_source_age_not_build_age() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = fs::canonicalize(tree.path()).expect("canonical root");
    write(&home.join("repo/Cargo.toml"));
    old(&home.join("repo/Cargo.toml"), 1_000);
    write(&home.join("repo/target/debug/output"));
    write(&home.join("repo/src/main.rs"));
    old(&home.join("repo/src/main.rs"), 1_000);
    write(&home.join("Library/Caches/uv/archive/data"));
    write(&home.join("Library/Caches/Other/data"));
    write(&home.join(".codex/sessions/2020/rollout.jsonl"));
    old(&home.join(".codex/sessions/2020/rollout.jsonl"), 1_000);
    let outside = tempfile::tempdir().expect("outside");
    write(&outside.path().join("private.txt"));
    symlink(outside.path(), home.join("repo/target/escape")).expect("escape symlink");
    let mut options = Options::new(home.clone(), home.clone());
    options.now = 1_000 + 31 * DAY;
    let events = Mutex::new(Vec::new());
    let items = rdisk_scan::scan(&options, &Cancellation::default(), |event| {
        events.lock().expect("events").push(event)
    })
    .expect("scan");
    let target = items
        .iter()
        .find(|i| i.rule == "rust")
        .expect("target detected");
    assert!(
        target.stale && target.preselected(),
        "fresh output must not make old source active"
    );
    assert_eq!(
        items
            .iter()
            .filter(|i| i.path == home.join("Library/Caches/uv"))
            .count(),
        1,
        "uv has one owner"
    );
    let history = items
        .iter()
        .find(|i| i.rule == "codex-transcript")
        .expect("old history");
    assert_eq!(history.tier, Tier::Review);
    assert!(!history.preselected());
    assert!(outside.path().join("private.txt").exists());
    for (index, item) in items.iter().enumerate() {
        for other in &items[index + 1..] {
            assert!(
                !item.path.starts_with(&other.path) && !other.path.starts_with(&item.path),
                "overlap: {} and {}",
                item.path.display(),
                other.path.display()
            );
        }
    }
    let events = events.into_inner().expect("events");
    assert!(matches!(events.first(), Some(ScanEvent::Started { .. })));
    assert!(matches!(events.last(), Some(ScanEvent::Finished { .. })));
    assert!(events.iter().any(|e| matches!(e, ScanEvent::Found(_))));
    old(&home.join("repo/src/main.rs"), options.now);
    let items = rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("rescan");
    assert!(
        !items
            .iter()
            .find(|i| i.rule == "rust")
            .expect("target")
            .preselected(),
        "active source must keep output"
    );
}

#[test]
fn announces_project_before_reading_source_activity() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path();
    let source = home.join("repo/src/main.rs");
    write(&home.join("repo/Cargo.toml"));
    write(&home.join("repo/target/debug/output"));
    write(&source);
    old(&home.join("repo/Cargo.toml"), 1_000);
    old(&source, 1_000);
    let mut options = Options::new(home.into(), home.into());
    options.now = 1_000 + 31 * DAY;
    let events = Mutex::new(Vec::new());

    let items = rdisk_scan::scan(&options, &Cancellation::default(), |event| {
        if let ScanEvent::Found(item) = &event {
            assert_eq!(item.activity, None, "activity must be pending at discovery");
            assert_eq!(item.bytes, Bytes(0));
            assert!(!item.stale && !item.preselected());
            // A source edit after discovery must be observed by the deferred check.
            old(&source, options.now);
        }
        events.lock().expect("events").push(event);
    })
    .expect("scan");

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].activity, Some(options.now));
    assert!(
        !items[0].preselected(),
        "active source must keep its output"
    );
    let events = events.into_inner().expect("events");
    let found = events
        .iter()
        .position(|e| matches!(e, ScanEvent::Found(_)))
        .expect("Found");
    let sized = events
        .iter()
        .position(|e| matches!(e, ScanEvent::Sized(_)))
        .expect("Sized");
    assert!(found < sized);
    assert!(matches!(&events[sized], ScanEvent::Sized(item) if item == &items[0]));
}

#[test]
fn cancellation_after_project_discovery_discards_the_provisional_match() {
    let tree = tempfile::tempdir().expect("fixture");
    write(&tree.path().join("repo/Cargo.toml"));
    write(&tree.path().join("repo/target/debug/output"));
    let options = Options::new(tree.path().into(), tree.path().into());
    let cancellation = Cancellation::default();
    let events = Mutex::new(Vec::new());

    let items = rdisk_scan::scan(&options, &cancellation, |event| {
        if matches!(event, ScanEvent::Found(_)) {
            cancellation.cancel();
        }
        events.lock().expect("events").push(event);
    })
    .expect("cancelled scan");

    assert!(items.is_empty());
    let events = events.into_inner().expect("events");
    assert!(events.iter().any(|e| matches!(e, ScanEvent::Found(_))));
    assert!(!events.iter().any(|e| matches!(e, ScanEvent::Sized(_))));
    assert!(matches!(events.last(), Some(ScanEvent::Cancelled)));
}

#[test]
fn counts_hardlinks_once_and_excludes_links_retained_outside_a_match() {
    let tree = tempfile::tempdir().expect("fixture");
    let root = tree.path();
    write(&root.join("cache/a"));
    fs::hard_link(root.join("cache/a"), root.join("cache/b")).expect("internal hardlink");
    let bytes =
        rdisk_scan::measure(&root.join("cache"), &Cancellation::default()).expect("measure");
    assert!(bytes.0 >= 8192, "allocated file blocks must be counted");
    fs::hard_link(root.join("cache/a"), root.join("outside")).expect("external hardlink");
    assert_eq!(
        rdisk_scan::measure(&root.join("cache"), &Cancellation::default()).expect("measure"),
        Bytes(0)
    );
}

#[test]
fn symlinked_known_path_and_cancelled_scan_cannot_authorize_items() {
    let tree = tempfile::tempdir().expect("fixture");
    let outside = tempfile::tempdir().expect("outside");
    write(&outside.path().join("_cacache/data"));
    symlink(outside.path(), tree.path().join(".npm")).expect("linked npm root");
    let options = Options::new(tree.path().into(), tree.path().into());
    assert!(
        rdisk_scan::scan(&options, &Cancellation::default(), |_| {})
            .expect("scan")
            .is_empty()
    );
    let cancel = Cancellation::default();
    cancel.cancel();
    let events = Mutex::new(Vec::new());
    assert!(
        rdisk_scan::scan(&options, &cancel, |e| events
            .lock()
            .expect("events")
            .push(e))
        .expect("cancelled scan")
        .is_empty()
    );
    assert!(matches!(
        events.lock().expect("events").last(),
        Some(ScanEvent::Cancelled)
    ));
}

#[test]
fn cached_snapshot_is_display_only_and_replaced_by_live_results() {
    let tree = tempfile::tempdir().expect("fixture");
    let state = tempfile::tempdir().expect("state");
    write(&tree.path().join(".npm/_cacache/data"));
    let mut options = Options::new(tree.path().into(), tree.path().into());
    options.cache = Some(state.path().join("cache.json"));
    let initial =
        rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("initial scan");
    assert_eq!(initial.len(), 1);
    fs::remove_dir_all(tree.path().join(".npm/_cacache")).expect("remove fixture cache");
    let events = Mutex::new(Vec::new());
    let current = rdisk_scan::scan(&options, &Cancellation::default(), |e| {
        events.lock().expect("events").push(e)
    })
    .expect("rescan");
    assert!(current.is_empty());
    assert!(
        matches!(events.lock().expect("events").first(),Some(ScanEvent::Cached(items)) if items.len()==1)
    );
}

#[test]
fn old_temporary_files_are_kept_when_recently_accessed() {
    let tree = tempfile::tempdir().expect("fixture");
    let temporary = tree.path().join("tmp");
    write(&temporary.join("old"));
    write(&temporary.join("recently-read"));
    let now = 1_000 + 4 * DAY;
    for name in ["old", "recently-read"] {
        File::options()
            .write(true)
            .open(temporary.join(name))
            .expect("file")
            .set_times(
                FileTimes::new()
                    .set_modified(UNIX_EPOCH + Duration::from_secs(1_000))
                    .set_accessed(
                        UNIX_EPOCH + Duration::from_secs(if name == "old" { 1_000 } else { now }),
                    ),
            )
            .expect("timestamps");
    }
    let mut options = Options::new(tree.path().into(), tree.path().into());
    options.now = now;
    options.temporary = Some(temporary);
    let items = rdisk_scan::scan(&options, &Cancellation::default(), |_| {}).expect("scan");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "old");
}

#[test]
fn a_directory_named_like_a_manifest_is_not_a_project_marker() {
    let tree = tempfile::tempdir().expect("fixture");
    fs::create_dir(tree.path().join("Cargo.toml")).expect("false marker directory");
    write(&tree.path().join("target/user-data"));
    let options = Options::new(tree.path().into(), tree.path().into());
    assert!(
        rdisk_scan::scan(&options, &Cancellation::default(), |_| {})
            .expect("scan")
            .is_empty()
    );
}

#[test]
#[cfg(target_os = "linux")]
fn non_utf8_names_are_kept_without_breaking_json_streams() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let tree = tempfile::tempdir().expect("fixture");
    let downloads = tree.path().join("Downloads");
    fs::create_dir(&downloads).expect("downloads");
    let path = downloads.join(OsString::from_vec(vec![b'f', 0x80]));
    write(&path);
    old(&path, 1_000);
    let mut options = Options::new(tree.path().into(), tree.path().into());
    options.now = 1_000 + 31 * DAY;
    let items = rdisk_scan::scan(&options, &Cancellation::default(), |event| {
        serde_json::to_string(&event).expect("every streamed event must serialize");
    })
    .expect("scan");
    assert!(items.is_empty());
    assert!(path.exists());
}

#[test]
fn invalid_worker_limits_return_an_error_instead_of_panicking() {
    let tree = tempfile::tempdir().expect("fixture");
    for workers in [0, 65] {
        let mut options = Options::new(tree.path().into(), tree.path().into());
        options.workers = Some(workers);
        let error = rdisk_scan::scan(&options, &Cancellation::default(), |_| {})
            .expect_err("invalid worker count");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}
