//! Live tool evidence for worktrees, toolchains, simulators, and Docker.

use crate::profile::{Profile, WorktreePhase};
use crate::{Cancellation, Options, command_output};
use rayon::prelude::*;
use rdisk_model::{Bytes, Category, CleanAction, DockerStorage, DockerUsage, Item, Tool};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

fn text(command: &mut Command, cancel: &Cancellation) -> io::Result<String> {
    let output = command_output(command, cancel, Duration::from_secs(4))?;
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

fn git(
    path: &Path,
    args: &[&str],
    cancel: &Cancellation,
    profile: &Profile,
    phase: WorktreePhase,
) -> io::Result<String> {
    if cancel.is_cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
    }
    let _span = profile.span(phase as usize, path);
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
        docker_usage: Vec::new(),
    })
}

type RepositoryMerges = [OnceLock<Option<BTreeSet<String>>>; 2];

/// Shared ref results for a single scan.
#[derive(Default)]
pub(crate) struct WorktreeMerges(Mutex<BTreeMap<PathBuf, Arc<RepositoryMerges>>>);

/// Verifies a linked worktree is clean and its branch is merged into a surviving base or gone.
///
/// # Errors
/// Returns Git failures. Main worktrees, dirty trees, and unmerged branches return None.
pub fn worktree(path: &Path, cancel: &Cancellation) -> io::Result<Option<Item>> {
    worktree_profiled(path, cancel, &Profile::new(false), None)
}

pub(crate) fn worktree_profiled(
    path: &Path,
    cancel: &Cancellation,
    profile: &Profile,
    merges: Option<&WorktreeMerges>,
) -> io::Result<Option<Item>> {
    if !fs::symlink_metadata(path.join(".git")).is_ok_and(|m| m.is_file()) {
        return Ok(None);
    }
    let head = git(
        path,
        &["symbolic-ref", "--quiet", "HEAD"],
        cancel,
        profile,
        WorktreePhase::Head,
    )?;
    let head = head.trim();
    let Some(branch) = head.strip_prefix("refs/heads/") else {
        return Ok(None);
    };
    let common = git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        cancel,
        profile,
        WorktreePhase::CommonDir,
    )?;
    let common = PathBuf::from(common.trim());
    let main = common
        .parent()
        .ok_or_else(|| io::Error::other("worktree common directory missing"))?;
    if main == path {
        return Ok(None);
    }
    let repository = merges.and_then(|merges| {
        let mut repositories = merges.0.lock().ok()?;
        Some(Arc::clone(repositories.entry(common).or_default()))
    });
    let bases = ["refs/heads/main", "refs/heads/master"];
    let merged = bases.iter().enumerate().any(|(index, base)| {
        let query = || {
            git(
                path,
                &["branch", "--merged", base, "--format=%(refname)"],
                cancel,
                profile,
                WorktreePhase::MergedBranches,
            )
        };
        if let Some(repository) = &repository {
            let mut queried = false;
            let result = repository[index].get_or_init(|| {
                queried = true;
                query()
                    .ok()
                    .map(|branches| branches.lines().map(str::to_owned).collect())
            });
            if let Some(branches) = result {
                if !queried {
                    profile.entries(11, 1);
                }
                return branches.contains(head);
            }
            // A failed probe leaves subsequent worktrees free to make their own query.
            if queried {
                return false;
            }
        }
        query().is_ok_and(|branches| branches.lines().any(|branch| branch == head))
    });
    let deleted = !merged
        && git(
            path,
            &["for-each-ref", "--format=%(upstream:track)", head],
            cancel,
            profile,
            WorktreePhase::Upstream,
        )
        .is_ok_and(|upstream| upstream.trim() == "[gone]");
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
        profile,
        WorktreePhase::Status,
    )?;
    if !status.trim().is_empty() {
        return Ok(None);
    }
    let bytes = {
        let _span = profile.span(WorktreePhase::Size as usize, path);
        crate::measure(path, cancel)?
    };
    let mut found = item(
        path.into(),
        "worktree",
        format!("Worktree · {branch}"),
        Tool::Worktree,
        bytes,
    )?;
    let _span = profile.span(WorktreePhase::Activity as usize, path);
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
    simulator_devices(options, cancel, None, None, None, &|_, _| {})
}

pub(crate) fn simulator_inventory(
    options: &Options,
    cancel: &Cancellation,
    profile: &crate::profile::Profile,
    previous: Option<&crate::index::Observations>,
    filesystem_done: &AtomicBool,
    warn: impl Fn(&Path, io::Error) + Sync,
) -> Vec<Item> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let base = options.home.join("Library/Developer/CoreSimulator");
    let system = Path::new("/Library/Developer/CoreSimulator");
    let assets = Path::new("/System/Library/AssetsV2");
    let mut found = match simulator_devices(
        options,
        cancel,
        Some(profile),
        previous,
        Some(filesystem_done),
        &warn,
    ) {
        Ok(items) => items,
        Err(_) if cancel.is_cancelled() => return Vec::new(),
        Err(error) => {
            warn(&base, error);
            Vec::new()
        }
    };
    if cancel.is_cancelled()
        || ![base.as_path(), system]
            .iter()
            .any(|path| path.starts_with(&options.root) && path.is_dir())
    {
        return found;
    }
    let runtimes = text(
        Command::new("xcrun").args(["simctl", "runtime", "list", "-j"]),
        cancel,
    )
    .and_then(|output| {
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&output)
            .map_err(io::Error::from)
    });
    match runtimes {
        Ok(runtimes) => {
            for runtime in runtimes.values() {
                let Some(path) = runtime.get("path").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let path = Path::new(path);
                if !path.starts_with(&options.root)
                    || !(path.starts_with(&base)
                        || path.starts_with(system)
                        || path.strip_prefix(assets).ok().is_some_and(|relative| {
                            relative.components().next().is_some_and(|component| {
                                component.as_os_str().to_str().is_some_and(|name| {
                                    name.starts_with("com_apple_MobileAsset_")
                                        && name.ends_with("SimulatorRuntime")
                                })
                            })
                        }))
                    || path.extension().is_none_or(|ext| ext != "dmg")
                    || !crate::safe_ancestry(&options.root, path)
                {
                    continue;
                }
                let name = runtime
                    .get("runtimeIdentifier")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|id| id.split('.').next_back())
                    .unwrap_or("Simulator");
                let result = (|| {
                    if !fs::symlink_metadata(path)?.is_file() {
                        return Err(io::Error::other("simulator runtime image is not a file"));
                    }
                    inspect_item(
                        path.to_owned(),
                        "simulator-runtime",
                        format!("{name} runtime"),
                        crate::walk::measure_profiled(path, cancel, profile, None)?,
                    )
                })();
                match result {
                    Ok(item) => found.push(item),
                    Err(error) => warn(path, error),
                }
            }
        }
        Err(error) if !cancel.is_cancelled() => warn(&base, error),
        Err(_) => {}
    }
    found
}

fn inspect_item(path: PathBuf, rule: &str, name: String, bytes: Bytes) -> io::Result<Item> {
    let metadata = fs::symlink_metadata(&path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::other("managed inventory path is a symlink"));
    }
    Ok(Item {
        id: format!("{rule}:{}", path.display()),
        rule: rule.into(),
        path,
        name,
        category: Category::Developer,
        tier: rdisk_model::Tier::Review,
        bytes,
        activity: None,
        stale: false,
        regenerate: String::new(),
        action: CleanAction::Inspect,
        identity: crate::identity(&metadata),
        docker_usage: Vec::new(),
    })
}

fn simulator_devices(
    options: &Options,
    cancel: &Cancellation,
    profile: Option<&crate::profile::Profile>,
    previous: Option<&crate::index::Observations>,
    filesystem_done: Option<&AtomicBool>,
    warn: &(impl Fn(&Path, io::Error) + Sync),
) -> io::Result<Vec<Item>> {
    let root = options.home.join("Library/Developer/CoreSimulator/Devices");
    if !cfg!(target_os = "macos")
        || !root.starts_with(&options.root)
        || !crate::safe_ancestry(&options.root, &root)
        || !root.is_dir()
    {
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
    let devices = json
        .get("devices")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|devices| devices.values())
        .filter_map(serde_json::Value::as_array)
        .flatten();
    let measure = |device: &serde_json::Value| -> Option<io::Result<Item>> {
        if cancel.is_cancelled() {
            return None;
        }
        let unavailable = device
            .get("isAvailable")
            .and_then(serde_json::Value::as_bool)
            == Some(false)
            && device.get("state").and_then(serde_json::Value::as_str) == Some("Shutdown");
        if !unavailable && profile.is_none() {
            return None;
        }
        let id = device.get("udid").and_then(serde_json::Value::as_str)?;
        if id.len() != 36 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return None;
        }
        let path = root.join(id);
        if !path.starts_with(&options.root) || !crate::safe_ancestry(&options.root, &path) {
            return None;
        }
        let result = (|| {
            let metadata = fs::symlink_metadata(&path)?;
            if !metadata.is_dir() {
                return Err(io::Error::other("simulator device is not a directory"));
            }
            let name = device
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(id);
            let bytes = if let Some(profile) = profile {
                if let Some(cached) = previous
                    .and_then(|previous| previous.current_item(&path, crate::identity(&metadata)))
                    .filter(|item| {
                        matches!(
                            item.rule.as_str(),
                            "simulator-device" | "simulator-unavailable"
                        )
                    })
                {
                    profile.entries(7, 1);
                    cached.bytes
                } else {
                    crate::walk::measure_profiled(&path, cancel, profile, None)?
                }
            } else {
                crate::measure(&path, cancel)?
            };
            if unavailable {
                item(
                    path.clone(),
                    "simulator-unavailable",
                    name.into(),
                    Tool::Simulators(id.into()),
                    bytes,
                )
            } else {
                inspect_item(
                    path.clone(),
                    "simulator-device",
                    format!("{name} simulator"),
                    bytes,
                )
            }
        })();
        match result {
            Err(error) if profile.is_some() => {
                warn(&path, error);
                None
            }
            result => Some(result),
        }
    };
    let Some(filesystem_done) = filesystem_done else {
        return devices.filter_map(measure).collect();
    };
    let mut devices = devices;
    let mut items = Vec::new();
    // Use spare workers only after the filesystem walk has finished.
    while !filesystem_done.load(Ordering::Relaxed) {
        let Some(device) = devices.next() else {
            return Ok(items);
        };
        items.extend(measure(device).transpose()?);
    }
    let remaining: io::Result<Vec<_>> = devices.par_bridge().filter_map(measure).collect();
    items.extend(remaining?);
    Ok(items)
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
    let mut breakdown = Vec::new();
    let mut reclaimable = 0u64;
    for line in usage.lines().filter(|line| !line.trim().is_empty()) {
        let row: serde_json::Value = serde_json::from_str(line)?;
        let storage = match row.get("Type").and_then(serde_json::Value::as_str) {
            Some("Images") => DockerStorage::Images,
            Some("Containers") => DockerStorage::Containers,
            Some("Local Volumes") => DockerStorage::LocalVolumes,
            Some("Build Cache") => DockerStorage::BuildCache,
            _ => continue,
        };
        if breakdown
            .iter()
            .any(|detail: &DockerUsage| detail.storage == storage)
        {
            return Err(io::Error::other("duplicate Docker storage category"));
        }
        if matches!(storage, DockerStorage::Images | DockerStorage::BuildCache)
            && let Some(value) = row["Reclaimable"].as_str().and_then(parse_size)
        {
            reclaimable = reclaimable.saturating_add(value.0);
        }
        let count = |field: &str| {
            row[field]
                .as_u64()
                .or_else(|| row[field].as_str()?.parse().ok())
        };
        breakdown.push(DockerUsage {
            storage,
            bytes: row["Size"].as_str().and_then(parse_size),
            total: count("TotalCount"),
            active: count("Active"),
        });
    }
    if breakdown.is_empty() {
        return Ok(Vec::new());
    }
    let mut result = if reclaimable == 0 {
        inspect_item(root, "docker-usage", "Docker disk usage".into(), Bytes(0))?
    } else {
        item(
            root,
            "docker-cache",
            "Docker · unused images and build cache".into(),
            Tool::Docker,
            Bytes(reclaimable),
        )?
    };
    result.docker_usage = breakdown;
    Ok(vec![result])
}

fn parse_size(value: &str) -> Option<Bytes> {
    let size = value.split('(').next()?.trim();
    let unit = size.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let scale = match size[unit..].trim() {
        "B" => 1.,
        "kB" | "KB" => 1_000.,
        "MB" => 1_000_000.,
        "GB" => 1_000_000_000.,
        "TB" => 1_000_000_000_000.,
        "PB" => 1_000_000_000_000_000.,
        _ => return None,
    };
    let bytes = size[..unit].parse::<f64>().ok()? * scale;
    (bytes < u64::MAX as f64).then(|| Bytes(bytes.round() as u64))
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
            .any(|candidate| candidate.path == item.path && candidate.action == item.action),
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

    fn run_git(path: &Path, args: &[&str]) {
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
                "-c",
                "tag.gpgSign=false",
            ])
            .args(args)
            .output()
            .expect("git");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn unmerged_worktrees_skip_the_expensive_status_walk() {
        let tree = tempfile::tempdir().expect("fixture");
        let main = tree.path().join("main");
        let linked = tree.path().join("linked");
        fs::create_dir(&main).expect("repository");
        run_git(&main, &["init", "-b", "main"]);
        fs::write(main.join("source"), "base").expect("source");
        run_git(&main, &["add", "."]);
        run_git(&main, &["commit", "-m", "base"]);
        run_git(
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
        run_git(&linked, &["commit", "-am", "feature"]);
        let profile = crate::profile::Profile::new(true);
        assert!(
            worktree_profiled(&linked, &Cancellation::default(), &profile, None)
                .expect("detector")
                .is_none()
        );
        assert_eq!(profile.entry_count(8), 0);
    }

    #[test]
    fn shared_merge_refs_leave_worktree_status_and_clean_validation_live() {
        let tree = tempfile::tempdir().expect("fixture");
        let main = tree.path().join("source");
        let first = tree.path().join("candidate");
        let second = tree.path().join("sibling");
        fs::create_dir(&main).expect("repository");
        run_git(&main, &["init", "-b", "main"]);
        fs::write(main.join("source"), "base").expect("source");
        run_git(&main, &["add", "."]);
        run_git(&main, &["commit", "-m", "base"]);
        fs::write(main.join("source"), "advanced").expect("source update");
        run_git(&main, &["commit", "-am", "advance main"]);
        for (name, path) in [("candidate", &first), ("sibling", &second)] {
            run_git(
                &main,
                &["worktree", "add", "-b", name, path.to_str().unwrap()],
            );
        }
        run_git(&main, &["tag", "candidate"]);
        fs::write(second.join("untracked"), "local work").expect("dirty sibling");

        let cancel = Cancellation::default();
        let profile = Profile::new(true);
        let merges = WorktreeMerges::default();
        let candidate = worktree_profiled(&first, &cancel, &profile, Some(&merges))
            .expect("first scan")
            .expect("merged candidate");
        assert!(
            worktree_profiled(&second, &cancel, &profile, Some(&merges))
                .expect("second scan")
                .is_none()
        );
        assert_eq!(profile.entry_count(11), 1);
        assert_eq!(profile.entry_count(8), 2);

        let options = Options::new(tree.path().to_owned(), tree.path().to_owned());
        validate(&options, &candidate).expect("fresh merge authorizes candidate");
        run_git(&main, &["tag", "main"]);
        run_git(&main, &["update-ref", "refs/heads/main", "HEAD^"]);
        assert!(validate(&options, &candidate).is_err());
        assert!(
            worktree_profiled(&first, &cancel, &profile, Some(&WorktreeMerges::default()))
                .expect("fresh repository snapshot")
                .is_none()
        );
    }
}
