//! Live tool evidence for worktrees, toolchains, unavailable simulators, and Docker.

use crate::{Cancellation, Options, command_output};
use rdisk_model::{Bytes, Category, CleanAction, Item, Tool};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

fn text(command: &mut Command, cancel: &Cancellation) -> io::Result<String> {
    let output = command_output(command, cancel, Duration::from_secs(4))?;
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

fn git(path: &Path, args: &[&str], cancel: &Cancellation) -> io::Result<String> {
    text(
        Command::new("git")
            .args([
                "--no-pager",
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "-C",
            ])
            .arg(path)
            .args(args),
        cancel,
    )
}

fn item(
    path: PathBuf,
    rule_id: &str,
    name: String,
    action: Tool,
    bytes: Bytes,
) -> io::Result<Item> {
    let rule = rdisk_rules::MANAGED
        .iter()
        .find(|r| r.id == rule_id)
        .ok_or_else(|| io::Error::other("unknown managed rule"))?;
    let metadata = fs::symlink_metadata(&path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::other("managed resource is a symlink"));
    }
    Ok(Item {
        id: format!("{rule_id}:{}", path.display()),
        rule: rule_id.into(),
        path,
        name,
        category: Category::Developer,
        tier: rule.tier,
        bytes,
        activity: None,
        stale: false,
        regenerate: rule.regenerate.into(),
        action: CleanAction::Tool(action),
        identity: crate::identity(&metadata),
    })
}

/// Verifies a linked worktree is clean and its branch is merged into a surviving base or gone.
///
/// # Errors
/// Returns Git failures. Main worktrees, dirty trees, and unmerged branches return None.
pub fn worktree(path: &Path, cancel: &Cancellation) -> io::Result<Option<Item>> {
    worktree_profiled(path, cancel, &crate::profile::Profile::new(false))
}

pub(crate) fn worktree_profiled(
    path: &Path,
    cancel: &Cancellation,
    profile: &crate::profile::Profile,
) -> io::Result<Option<Item>> {
    if !fs::symlink_metadata(path.join(".git")).is_ok_and(|m| m.is_file()) {
        return Ok(None);
    }
    let branch = git(
        path,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        cancel,
    )?;
    let branch = branch.trim();
    let common = git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        cancel,
    )?;
    let common = PathBuf::from(common.trim());
    let main = common
        .parent()
        .ok_or_else(|| io::Error::other("worktree common directory missing"))?;
    if main == path {
        return Ok(None);
    }
    let merged = ["main", "master"].iter().any(|base| {
        git(
            path,
            &["branch", "--merged", base, "--format=%(refname:short)"],
            cancel,
        )
        .is_ok_and(|branches| branches.lines().any(|b| b.trim() == branch))
    });
    let upstream = git(
        path,
        &[
            "for-each-ref",
            "--format=%(upstream:track)",
            &format!("refs/heads/{branch}"),
        ],
        cancel,
    )
    .unwrap_or_default();
    let deleted = upstream.trim() == "[gone]";
    // Branch eligibility is cheap and independent of filesystem cleanliness.
    // Never walk an entire active worktree just to establish it cannot be removed.
    if !rdisk_rules::worktree_eligible(true, merged, deleted) {
        return Ok(None);
    }
    profile.entries(8, 1);
    let status = git(
        path,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored=matching",
        ],
        cancel,
    )?;
    if !status.trim().is_empty() {
        return Ok(None);
    }
    let bytes = crate::measure(path, cancel)?;
    let mut found = item(
        path.into(),
        "worktree",
        format!("Worktree · {branch}"),
        Tool::Worktree,
        bytes,
    )?;
    found.activity = crate::project_activity(path, cancel)?;
    Ok(Some(found))
}

/// Finds unused installed toolchains while protecting active/default/override and project pins.
///
/// # Errors
/// Returns rustup failures; uncertain or malformed project references protect all toolchains.
pub fn toolchains(
    options: &Options,
    pins: &BTreeSet<String>,
    cancel: &Cancellation,
) -> io::Result<Vec<Item>> {
    let directory = options.home.join(".rustup/toolchains");
    if !directory.is_dir() || pins.contains("*") {
        return Ok(Vec::new());
    }
    let installed = text(
        Command::new("rustup")
            .env("RUSTUP_HOME", options.home.join(".rustup"))
            .args(["toolchain", "list"]),
        cancel,
    )?;
    let overrides = text(
        Command::new("rustup")
            .env("RUSTUP_HOME", options.home.join(".rustup"))
            .args(["override", "list"]),
        cancel,
    )?;
    let mut protected = pins.clone();
    for line in installed
        .lines()
        .filter(|l| l.contains("active") || l.contains("default"))
    {
        if let Some(name) = line.split_whitespace().next() {
            protected.insert(name.into());
        }
    }
    for line in overrides.lines() {
        if let Some(name) = line.split_whitespace().last() {
            protected.insert(name.into());
        }
    }
    if let Some(name) = std::env::var_os("RUSTUP_TOOLCHAIN") {
        protected.insert(name.to_string_lossy().into_owned());
    }
    let mut found = Vec::new();
    for line in installed.lines() {
        let Some(name) = line.split_whitespace().next() else {
            continue;
        };
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
            || protected
                .iter()
                .any(|p| name == p || name.starts_with(&format!("{p}-")))
        {
            continue;
        }
        let path = directory.join(name);
        if !path.starts_with(&options.root) || !crate::safe_ancestry(&options.root, &path) {
            continue;
        }
        found.push(item(
            path.clone(),
            "rustup-unused",
            name.into(),
            Tool::Rustup(name.into()),
            crate::measure(&path, cancel)?,
        )?);
    }
    Ok(found)
}

/// Extracts a project toolchain pin; malformed files protect all installed toolchains.
pub fn toolchain_pin(path: &Path) -> String {
    let Ok(source) = fs::read_to_string(path) else {
        return "*".into();
    };
    if path.extension().is_some_and(|e| e == "toml") {
        return source
            .parse::<toml::Value>()
            .ok()
            .and_then(|v| {
                v.get("toolchain")?
                    .get("channel")?
                    .as_str()
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "*".into());
    }
    let source = source.trim();
    if source.is_empty() || source.lines().count() != 1 {
        "*".into()
    } else {
        source.into()
    }
}

/// Returns unavailable, shut-down simulators, addressed by exact UUID.
///
/// # Errors
/// Returns simctl or malformed JSON errors. Missing simulator storage returns no items.
pub fn simulators(options: &Options, cancel: &Cancellation) -> io::Result<Vec<Item>> {
    let root = options.home.join("Library/Developer/CoreSimulator/Devices");
    if !cfg!(target_os = "macos") || !root.is_dir() {
        return Ok(Vec::new());
    }
    let output = text(
        Command::new("xcrun")
            .args(["simctl", "--set"])
            .arg(&root)
            .args(["list", "devices", "--json"]),
        cancel,
    )?;
    let json: serde_json::Value = serde_json::from_str(&output)?;
    let mut found = Vec::new();
    if let Some(devices) = json.get("devices").and_then(serde_json::Value::as_object) {
        for device in devices
            .values()
            .filter_map(serde_json::Value::as_array)
            .flatten()
        {
            if device
                .get("isAvailable")
                .and_then(serde_json::Value::as_bool)
                != Some(false)
                || device.get("state").and_then(serde_json::Value::as_str) != Some("Shutdown")
            {
                continue;
            }
            let Some(id) = device.get("udid").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if id.len() != 36 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
                continue;
            }
            let path = root.join(id);
            if !path.starts_with(&options.root) || !crate::safe_ancestry(&options.root, &path) {
                continue;
            }
            found.push(item(
                path.clone(),
                "simulator-unavailable",
                device
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(id)
                    .into(),
                Tool::Simulators(id.into()),
                crate::measure(&path, cancel)?,
            )?);
        }
    }
    Ok(found)
}

/// Locates the backing storage of a local Docker daemon; remote contexts are rejected.
///
/// # Errors
/// Returns daemon/context failures or an inaccessible storage root.
pub fn docker(options: &Options, cancel: &Cancellation) -> io::Result<Vec<Item>> {
    if std::env::var_os("DOCKER_HOST").is_some() || std::env::var_os("DOCKER_CONTEXT").is_some() {
        return Ok(Vec::new());
    }
    if !options.home.join(".docker").exists() {
        return Ok(Vec::new());
    }
    let context = text(
        Command::new("docker").args([
            "context",
            "inspect",
            "--format",
            "{{.Endpoints.docker.Host}}",
        ]),
        cancel,
    )?;
    if !context.trim().starts_with("unix://") {
        return Ok(Vec::new());
    }
    let root = if cfg!(target_os = "macos") {
        [
            "Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw",
            "Library/Containers/com.docker.docker/Data/vms/0/Docker.raw",
        ]
        .iter()
        .map(|p| options.home.join(p))
        .find(|p| p.is_file())
    } else {
        Some(PathBuf::from(
            text(
                Command::new("docker").args(["info", "--format", "{{.DockerRootDir}}"]),
                cancel,
            )?
            .trim(),
        ))
    };
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    if !root.starts_with(&options.root) || !crate::safe_ancestry(&options.root, &root) {
        return Ok(Vec::new());
    }
    let usage = text(
        Command::new("docker").args(["system", "df", "--format", "{{json .}}"]),
        cancel,
    )?;
    let mut bytes = 0u64;
    for line in usage.lines() {
        let row: serde_json::Value = serde_json::from_str(line)?;
        if !row
            .get("Type")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|t| t == "Build Cache" || t == "Images")
        {
            continue;
        }
        if let Some(value) = row.get("Reclaimable").and_then(serde_json::Value::as_str) {
            bytes = bytes.saturating_add(parse_size(value));
        }
    }
    if bytes == 0 {
        return Ok(Vec::new());
    }
    Ok(vec![item(
        root,
        "docker-cache",
        "Docker · unused images and build cache".into(),
        Tool::Docker,
        Bytes(bytes),
    )?])
}

fn parse_size(value: &str) -> u64 {
    let number: String = value
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let scale = if value[number.len()..].starts_with("GB") {
        1_000_000_000.
    } else if value[number.len()..].starts_with("MB") {
        1_000_000.
    } else if value[number.len()..].starts_with("kB") {
        1_000.
    } else {
        1.
    };
    (number.parse::<f64>().unwrap_or_default() * scale) as u64
}

/// Re-checks live evidence before a tool-owned plan or operation is accepted.
///
/// # Errors
/// Returns detector failures or evidence that the resource is no longer eligible.
pub fn validate(options: &Options, item: &Item) -> io::Result<()> {
    let cancel = Cancellation::default();
    let valid = match (item.rule.as_str(), &item.action) {
        ("worktree", CleanAction::Tool(Tool::Worktree)) => worktree(&item.path, &cancel)?.is_some(),
        ("rustup-unused", CleanAction::Tool(Tool::Rustup(name))) => {
            let installed = text(
                Command::new("rustup")
                    .env("RUSTUP_HOME", options.home.join(".rustup"))
                    .args(["toolchain", "list"]),
                &cancel,
            )?;
            let overrides = text(
                Command::new("rustup")
                    .env("RUSTUP_HOME", options.home.join(".rustup"))
                    .args(["override", "list"]),
                &cancel,
            )?;
            item.path == options.home.join(".rustup/toolchains").join(name)
                && installed.lines().any(|line| line.trim() == name)
                && !overrides
                    .lines()
                    .any(|line| line.split_whitespace().last() == Some(name))
        }
        ("simulator-unavailable", CleanAction::Tool(Tool::Simulators(_))) => {
            simulators(options, &cancel)?
                .iter()
                .any(|candidate| candidate.path == item.path && candidate.action == item.action)
        }
        ("docker-cache", CleanAction::Tool(Tool::Docker)) => docker(options, &cancel)?
            .iter()
            .any(|candidate| candidate.path == item.path),
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(io::Error::other("managed resource is no longer eligible"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmerged_worktrees_skip_the_expensive_status_walk() {
        let tree = tempfile::tempdir().expect("fixture");
        let main = tree.path().join("main");
        let linked = tree.path().join("linked");
        fs::create_dir(&main).expect("repository");
        let run = |path: &Path, args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(path)
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@localhost",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .expect("git");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        run(&main, &["init", "-b", "main"]);
        fs::write(main.join("source"), "base").expect("source");
        run(&main, &["add", "."]);
        run(&main, &["commit", "-m", "base"]);
        run(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                "feature",
                linked.to_str().expect("path"),
            ],
        );
        fs::write(linked.join("source"), "unmerged").expect("source");
        run(&linked, &["commit", "-am", "feature"]);
        let profile = crate::profile::Profile::new(true);
        assert!(
            worktree_profiled(&linked, &Cancellation::default(), &profile)
                .expect("detector")
                .is_none()
        );
        assert_eq!(profile.entry_count(8), 0);
    }
}
