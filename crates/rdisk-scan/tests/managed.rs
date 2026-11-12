//! Covers: real clean/dirty Git worktrees, toolchain pin parsing, and subprocess ownership.
//! Real: Git on temporary repositories and bounded child processes. Doubles: none.
//! Requires: Git and a POSIX shell; no user home is read.

use rdisk_scan::{Cancellation, managed};
use std::{fs, path::Path, process::Command, time::Duration};

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("git fixture");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn only_clean_merged_worktrees_are_detected() {
    let tree = tempfile::tempdir().expect("fixture");
    let root = tree.path().join("repo");
    let worktree = tree.path().join("linked");
    fs::create_dir(&root).expect("repository");
    git(&root, &["init", "-b", "main"]);
    git(&root, &["config", "user.name", "Fixture"]);
    git(&root, &["config", "user.email", "fixture@example.invalid"]);
    fs::write(root.join("Cargo.toml"), "[workspace]\n").expect("source");
    fs::write(root.join(".gitignore"), ".env\n").expect("ignored-file policy");
    git(&root, &["add", "."]);
    git(
        &root,
        &["-c", "commit.gpgsign=false", "commit", "-m", "fixture"],
    );
    git(
        &root,
        &[
            "worktree",
            "add",
            "-b",
            "merged",
            worktree.to_str().expect("worktree path"),
        ],
    );
    let found = managed::worktree(&worktree, &Cancellation::default())
        .expect("worktree detector")
        .expect("merged candidate");
    assert_eq!(found.rule, "worktree");
    fs::write(worktree.join(".env"), "private local config").expect("ignored fixture");
    assert!(
        managed::worktree(&worktree, &Cancellation::default())
            .expect("ignored-file detector")
            .is_none()
    );
    fs::remove_file(worktree.join(".env")).expect("remove ignored fixture");
    fs::write(worktree.join("untracked.txt"), "keep me").expect("dirty source");
    assert!(
        managed::worktree(&worktree, &Cancellation::default())
            .expect("dirty detector")
            .is_none()
    );
    assert!(
        managed::worktree(&root, &Cancellation::default())
            .expect("main repository")
            .is_none()
    );
    assert!(!rdisk_rules::worktree_eligible(false, true, true));
    assert!(!rdisk_rules::worktree_eligible(true, false, false));
}

#[test]
fn malformed_toolchain_pins_protect_every_toolchain() {
    let tree = tempfile::tempdir().expect("fixture");
    let pin = tree.path().join("rust-toolchain.toml");
    fs::write(&pin, "[toolchain]\nchannel = 'nightly-2026-01-01'\n").expect("toolchain pin");
    assert_eq!(managed::toolchain_pin(&pin), "nightly-2026-01-01");
    fs::write(&pin, "[toolchain]\nchannel = ???\n").expect("malformed pin");
    assert_eq!(managed::toolchain_pin(&pin), "*");
}

#[test]
fn subprocess_timeout_and_cancellation_reap_the_worker() {
    let cancel = Cancellation::default();
    let error = rdisk_scan::command_output(
        Command::new("sh").args(["-c", "sleep 30"]),
        &cancel,
        Duration::from_millis(20),
    )
    .expect_err("deadline must stop child");
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    cancel.cancel();
    let error = rdisk_scan::command_output(
        Command::new("sh").args(["-c", "sleep 30"]),
        &cancel,
        Duration::from_secs(1),
    )
    .expect_err("cancellation must stop child");
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
}
