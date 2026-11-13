//! Covers: optional phase diagnostics and validated scan-worker configuration.
//! Real: agent process, scanner, JSON protocol and temporary filesystem. Doubles: none.
//! Requires: Unix.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

fn run_profile(home: &std::path::Path) -> (usize, serde_json::Value) {
    let tree = tempfile::tempdir().expect("isolated agent state");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rdisk-agent"))
        .args(["--serve", "--profile", "--scan-threads", "2", "--home"])
        .arg(home)
        .arg("--state")
        .arg(tree.path().join("state"))
        .arg("--trash")
        .arg(tree.path().join("trash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("agent");
    let mut input = child.stdin.take().expect("input");
    let mut output = BufReader::new(child.stdout.take().expect("output"));
    writeln!(
        input,
        "{}",
        serde_json::json!({"command":"scan","args":{"root":home,"stale_days":30}})
    )
    .expect("request");
    let mut sized = 0;
    loop {
        let mut line = String::new();
        assert_ne!(
            output.read_line(&mut line).expect("response"),
            0,
            "agent closed before Ready"
        );
        let response: serde_json::Value = serde_json::from_str(&line).expect("protocol JSON");
        assert_ne!(response["response"], "error");
        if response["data"]["event"] == "sized" {
            sized += 1;
        }
        if response["response"] == "ready" {
            break;
        }
    }
    drop(input);
    let result = child.wait_with_output().expect("exit");
    assert!(result.status.success());
    let diagnostics = String::from_utf8(result.stderr).expect("UTF-8 diagnostics");
    let line = diagnostics
        .lines()
        .find_map(|line| line.strip_prefix("RDISK_PROFILE "))
        .expect("phase profile");
    let profile: serde_json::Value = serde_json::from_str(line).expect("profile JSON");
    (sized, profile)
}

#[test]
fn phase_diagnostics_stay_off_the_json_protocol() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path().join("home");
    fs::create_dir_all(home.join("repo/target")).expect("output directory");
    fs::write(home.join("repo/Cargo.toml"), "[package]").expect("manifest");
    fs::write(home.join("repo/target/file"), b"output").expect("output");
    let (sized, profile) = run_profile(&home);
    assert_eq!(sized, 1);
    assert_eq!(profile["status"], "finished");
    assert_eq!(profile["phases"]["size_walk"]["calls"], 1);
    assert!(profile["entries"]["size"].as_u64().expect("size entries") >= 2);
    assert!(
        profile["phases"]["discovery_io"]["calls"]
            .as_u64()
            .expect("discovery calls")
            > 0
    );
}

#[test]
fn unrelated_files_do_not_require_discovery_metadata_queries() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path().join("home");
    fs::create_dir_all(home.join("documents")).expect("documents");
    for index in 0..1000 {
        fs::write(home.join("documents").join(format!("{index}.txt")), b"data").expect("document");
    }
    let (sized, profile) = run_profile(&home);
    assert_eq!(sized, 0);
    assert!(
        profile["entries"]["discovery_metadata"]
            .as_u64()
            .expect("metadata count")
            < 10,
        "ordinary documents must be filtered by directory entry type and location"
    );
}

#[test]
fn recent_downloads_abort_age_checks_before_walking_children() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path().join("home");
    let recent = home.join("Downloads/recent");
    fs::create_dir_all(&recent).expect("downloads");
    for index in 0..1000 {
        let path = recent.join(index.to_string());
        fs::write(&path, b"old").expect("file");
        fs::File::open(path)
            .expect("file")
            .set_times(
                fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000)),
            )
            .expect("old timestamp");
    }
    let (sized, profile) = run_profile(&home);
    assert_eq!(sized, 0);
    assert_eq!(
        profile["entries"]["age"], profile["phases"]["age_walk"]["calls"],
        "each age check must stop at its recent root"
    );
}
