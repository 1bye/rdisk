//! Scope and cooperative budgets for the first cleanup pass.

use crate::Options;
use rdisk_model::{CleanAction, Tier};
use rdisk_rules::{Detector, Rule, Staleness};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) const PASS: Duration = Duration::from_secs(7);
pub(super) const ITEM: Duration = Duration::from_millis(500);
pub(super) const CHILDREN: usize = 512;
pub(super) const ENTRIES: usize = 4096;

pub(super) fn eligible(rule: &Rule) -> bool {
    rule.action == CleanAction::Trash
        && (matches!(rule.detector, Detector::Project { .. })
            || (rule.tier == Tier::Safe && rule.staleness == Staleness::None))
}

pub(super) fn roots(options: &Options, device: u64) -> Vec<(PathBuf, Option<usize>)> {
    if !options.home.starts_with(&options.root) {
        return vec![(options.root.clone(), Some(2))];
    }

    let mut roots = vec![(options.home.clone(), Some(0))];
    let developer = [
        "developer",
        "projects",
        "code",
        "src",
        "github",
        "workspace",
        "workspaces",
    ];
    let documents = options.home.join("Documents");
    for directory in [&options.home, &documents] {
        if !fs::symlink_metadata(directory)
            .is_ok_and(|m| m.is_dir() && crate::identity(&m).device == device)
        {
            continue;
        }
        roots.extend(
            fs::read_dir(directory)
                .into_iter()
                .flatten()
                .take(ENTRIES)
                .filter_map(Result::ok)
                .filter(|entry| {
                    developer
                        .iter()
                        .any(|name| entry.file_name().eq_ignore_ascii_case(name))
                })
                .map(|entry| (entry.path(), Some(2))),
        );
    }
    roots
}

pub(super) fn worktree(path: &Path) -> bool {
    match fs::symlink_metadata(path.join(".git")) {
        Ok(metadata) => !metadata.is_dir(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}
