//! Covers: every table detector, project markers, and transcript classification.
//! Real: rule catalog and isolated fixture trees. Doubles: none. Requires: none.

use rdisk_rules::{Detector, Staleness};
use std::{fs, path::Path};

#[test]
fn every_detector_matches_its_fixture_and_rejects_unrelated_data() {
    for rule in rdisk_rules::catalog() {
        let tree = tempfile::tempdir().expect("fixture root");
        let (relative, siblings, is_dir) = match rule.detector {
            Detector::Project { markers, outputs } => {
                let marker = markers[0].replace('*', "Fixture");
                fs::create_dir_all(tree.path().join("project")).expect("project directory");
                fs::write(tree.path().join("project").join(&marker), "source")
                    .expect("project marker");
                (Path::new("project").join(outputs[0]), vec![marker], true)
            }
            Detector::Exact(path) => (path.into(), Vec::new(), true),
            Detector::Children { parent, suffixes } => (
                Path::new(parent).join(format!(
                    "fixture{}",
                    suffixes.first().copied().unwrap_or("")
                )),
                Vec::new(),
                false,
            ),
        };
        let path = tree.path().join(&relative);
        fs::create_dir_all(path.parent().expect("fixture parent")).expect("fixture ancestry");
        if is_dir {
            fs::create_dir(&path).expect("candidate directory");
        } else {
            fs::write(&path, "data").expect("candidate file");
        }
        assert!(
            rule.matches(&relative, &siblings, is_dir),
            "rule {} missed {}",
            rule.id,
            path.display()
        );
        assert!(
            !rule.matches(Path::new("unrelated/my-source"), &[], false),
            "rule {} captured unrelated data",
            rule.id
        );
        if matches!(rule.detector, Detector::Project { .. }) {
            assert!(
                !rule.matches(&relative, &[], true),
                "{} accepted output without a marker",
                rule.id
            );
            assert_eq!(rule.staleness, Staleness::Project);
        }
        assert!(
            rule.source.starts_with("https://"),
            "{} needs a primary source",
            rule.id
        );
    }
}

#[test]
fn transcripts_are_history_and_credentials_never_match() {
    assert_eq!(
        rdisk_rules::transcript(Path::new(".codex/sessions/2024/01/rollout.jsonl")),
        Some("codex-transcript")
    );
    assert_eq!(
        rdisk_rules::transcript(Path::new(".claude/projects/proj/session.jsonl")),
        Some("claude-transcript")
    );
    for path in [
        ".codex/auth.json",
        ".claude/settings.json",
        ".terraform.tfstate",
        "Documents/history.jsonl",
    ] {
        assert!(
            rdisk_rules::transcript(Path::new(path)).is_none(),
            "sensitive path {path}"
        );
        assert!(
            !rdisk_rules::catalog()
                .iter()
                .any(|r| r.matches(Path::new(path), &[], false)),
            "sensitive path {path}"
        );
    }
}
