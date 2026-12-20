//! Covers: agent CLI plan/clean/undo across processes and single-use plan ids.
//! Real: rdisk binary, scanner, session, Trash journal, temporary trees. Doubles: none.
//! Requires: Unix. Every fixture uses a temporary home; real user data is never touched.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn rdisk() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rdisk"))
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let tree = tempfile::tempdir().expect("fixture");
    fs::create_dir_all(tree.path().join("home/.npm/_cacache")).expect("cache directory");
    fs::write(tree.path().join("home/.npm/_cacache/data"), "rebuildable").expect("cache data");
    let home = fs::canonicalize(tree.path().join("home")).expect("home");
    (tree, home)
}

/// Builds `rdisk <command> --state S --trash T --home H <rest...>`.
fn args(tree: &tempfile::TempDir, home: &Path, command: &str, rest: Vec<String>) -> Vec<String> {
    let mut args = vec![
        command.to_owned(),
        "--state".into(),
        tree.path().join("state").display().to_string(),
        "--trash".into(),
        tree.path().join("trash").display().to_string(),
        "--home".into(),
        home.display().to_string(),
    ];
    args.extend(rest);
    args
}

fn run(args: Vec<String>) -> std::process::Output {
    rdisk().args(args).output().expect("run rdisk")
}

fn plan(tree: &tempfile::TempDir, home: &Path) -> rdisk_model::CleanPlan {
    let output = run(args(
        tree,
        home,
        "plan",
        vec!["--root".into(), home.display().to_string(), "--json".into()],
    ));
    assert!(
        output.status.success(),
        "plan failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("plan JSON")
}

fn clean(tree: &tempfile::TempDir, home: &Path, plan_id: &str) -> std::process::Output {
    run(args(
        tree,
        home,
        "clean",
        vec!["--plan".into(), plan_id.to_owned(), "--json".into()],
    ))
}

#[test]
fn plan_clean_and_undo_roundtrip_across_processes() {
    let (tree, home) = fixture();
    let cache = home.join(".npm/_cacache");

    let plan = plan(&tree, &home);
    assert!(!plan.id.is_empty());
    assert!(
        plan.items.iter().any(|item| item.path == cache),
        "fixture cache must be eligible: {plan:?}"
    );
    assert!(cache.join("data").is_file(), "planning is read-only");

    let output = clean(&tree, &home, &plan.id);
    assert!(
        output.status.success(),
        "clean failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: rdisk_model::CleanReport =
        serde_json::from_slice(&output.stdout).expect("clean JSON");
    assert!(report.completed.contains(&cache), "{report:?}");
    assert!(report.undo_available);
    assert!(!cache.exists(), "clean must move the cache to Trash");

    let output = run(args(&tree, &home, "undo", vec!["--json".into()]));
    assert!(
        output.status.success(),
        "undo failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: rdisk_model::CleanReport =
        serde_json::from_slice(&output.stdout).expect("undo JSON");
    assert!(report.restored);
    assert!(report.completed.contains(&cache), "{report:?}");
    assert!(cache.join("data").is_file(), "undo must restore the cache");
}

#[test]
fn unknown_and_consumed_plan_ids_are_rejected() {
    let (tree, home) = fixture();

    let output = clean(&tree, &home, "forged-id");
    assert!(!output.status.success(), "unknown plan id must fail");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("unknown plan id"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let plan = plan(&tree, &home);

    let output = clean(&tree, &home, &plan.id);
    assert!(
        output.status.success(),
        "first clean failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = clean(&tree, &home, &plan.id);
    assert!(
        !output.status.success(),
        "a consumed plan id must be single use"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("unknown plan id"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
