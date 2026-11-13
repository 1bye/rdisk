//! Covers: native watcher invalidation, branch replay, rename, restart and cancellation.
//! Real: scanner, OS watcher, temporary filesystem. Doubles: injected clock.
//! Requires: Unix native filesystem notifications.

use rdisk_scan::{Cancellation, DAY, Options, Scanner};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant, UNIX_EPOCH},
};

fn old(path: &Path) {
    fs::File::open(path)
        .expect("file")
        .set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1000)))
        .expect("timestamp");
}

fn project(path: &Path) {
    fs::create_dir_all(path.join("src/nested")).expect("source");
    fs::create_dir_all(path.join("target")).expect("output");
    fs::write(path.join("Cargo.toml"), "[package]").expect("manifest");
    fs::write(path.join("src/nested/main.rs"), "old").expect("source");
    fs::write(path.join("target/output"), vec![0; 8192]).expect("output");
    old(&path.join("Cargo.toml"));
    old(&path.join("src/nested/main.rs"));
}

fn await_change(scanner: &Scanner) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !scanner.needs_refresh() {
        assert!(Instant::now() < deadline, "native event did not arrive");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn native_events_refresh_nested_sources_outputs_and_renames() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = fs::canonicalize(tree.path()).expect("home");
    let repo = home.join("a/b/repo");
    project(&repo);
    let mut options = Options::new(home.clone(), home.clone());
    options.now = 1000 + 31 * DAY;
    let mut scanner = Scanner::default();
    let scan = |scanner: &mut Scanner| {
        scanner
            .scan(&options, &Cancellation::default(), |_| {})
            .expect("scan")
    };
    let first = scan(&mut scanner);
    assert!(first[0].preselected());
    assert_eq!(
        scan(&mut scanner),
        first,
        "clean branch replay must preserve every item field"
    );
    fs::write(repo.join("src/nested/main.rs"), "recent").expect("edit");
    await_change(&scanner);
    let active = scan(&mut scanner);
    assert!(
        !active[0].preselected(),
        "nested edits must invalidate source activity"
    );
    assert_eq!(
        active[0].identity, first[0].identity,
        "output root did not change"
    );
    fs::write(repo.join("target/output"), vec![0; 65536]).expect("output edit");
    await_change(&scanner);
    assert!(scan(&mut scanner)[0].bytes.0 > first[0].bytes.0);
    let renamed = home.join("a/b/renamed");
    fs::rename(&repo, &renamed).expect("rename");
    await_change(&scanner);
    let moved = scan(&mut scanner);
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].path, renamed.join("target"));
    fs::remove_dir_all(&renamed).expect("delete fixture");
    await_change(&scanner);
    assert!(scan(&mut scanner).is_empty());
    project(&home.join("a/b/new"));
    await_change(&scanner);
    assert_eq!(
        scan(&mut scanner).len(),
        1,
        "new manifests must be discovered"
    );
    scanner.invalidate();
    assert_eq!(
        scan(&mut scanner),
        scan(&mut Scanner::default()),
        "restart requires full reconciliation"
    );
}

#[test]
fn cancelled_index_and_clock_changes_never_replay_old_eligibility() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = fs::canonicalize(tree.path()).expect("home");
    project(&home.join("a/b/repo"));
    let mut options = Options::new(home.clone(), home);
    options.now = 1000 + 31 * DAY;
    let mut scanner = Scanner::default();
    scanner
        .scan(&options, &Cancellation::default(), |_| {})
        .expect("scan");
    let cancelled = Cancellation::default();
    cancelled.cancel();
    scanner.scan(&options, &cancelled, |_| {}).expect("cancel");
    options.now = 1000;
    let items = scanner
        .scan(&options, &Cancellation::default(), |_| {})
        .expect("scan");
    assert!(!items[0].preselected());
}
