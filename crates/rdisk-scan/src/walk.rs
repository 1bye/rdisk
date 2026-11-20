//! Metadata-only traversal shared by discovery and cleanup revalidation.

use crate::Cancellation;
use rdisk_model::{Bytes, Identity};
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    ops::ControlFlow,
    os::unix::fs::MetadataExt,
    path::Path,
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    time::UNIX_EPOCH,
};

#[cfg(target_os = "macos")]
pub(crate) mod bulk;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryKind {
    File,
    Directory,
    Other,
}

impl From<fs::FileType> for EntryKind {
    fn from(kind: fs::FileType) -> Self {
        if kind.is_file() {
            Self::File
        } else if kind.is_dir() {
            Self::Directory
        } else {
            Self::Other
        }
    }
}

pub(crate) struct DiscoveryEntry {
    pub name: std::ffi::OsString,
    pub kind: io::Result<EntryKind>,
    pub identity: Option<Identity>,
}

/// Captures Unix identity, including change time rather than output modification time.
pub fn identity(metadata: &fs::Metadata) -> Identity {
    Identity {
        device: metadata.dev(),
        inode: metadata.ino(),
        changed_ns: i128::from(metadata.ctime()) * 1_000_000_000
            + i128::from(metadata.ctime_nsec()),
    }
}

/// Measures allocated file blocks, counting hardlinks only when all links are inside the match.
///
/// Symlinks are never followed. Mounted subtrees and special files are rejected.
/// Shared links outside a match conservatively contribute zero reclaimable bytes.
///
/// # Errors
/// Returns metadata, traversal, cancellation or unexpected-device errors.
pub fn measure(path: &Path, cancellation: &Cancellation) -> io::Result<Bytes> {
    measure_portable(path, cancellation, &crate::profile::Profile::new(false))
}

pub(crate) fn measure_profiled(
    path: &Path,
    cancellation: &Cancellation,
    profile: &crate::profile::Profile,
    split: Option<&Mutex<()>>,
) -> io::Result<Bytes> {
    #[cfg(target_os = "macos")]
    if let Ok(bytes) = bulk::measure(path, cancellation, profile, split) {
        return Ok(bytes);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = split;
    if cancellation.is_cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
    }
    measure_portable(path, cancellation, profile)
}

fn measure_portable(
    path: &Path,
    cancellation: &Cancellation,
    profile: &crate::profile::Profile,
) -> io::Result<Bytes> {
    let _span = profile.span(6, path);
    let mut entries = 0;
    let mut allocation = Allocation::new(fs::symlink_metadata(path)?.dev());
    let result = visit(path, cancellation, &mut |_, metadata| {
        entries += 1;
        allocation.observe(metadata)?;
        Ok(ControlFlow::Continue(()))
    });
    profile.entries(1, entries);
    let _ = result?;
    profile.entries(5, allocation.files.len() as u64);
    Ok(allocation.bytes())
}

struct Allocation {
    device: u64,
    files: HashMap<(u64, u64), (u64, u64, u64)>,
    single_bytes: u64,
}

impl Allocation {
    fn new(device: u64) -> Self {
        Self {
            device,
            files: HashMap::new(),
            single_bytes: 0,
        }
    }

    fn observe(&mut self, metadata: &fs::Metadata) -> io::Result<()> {
        if metadata.dev() != self.device {
            return Err(io::Error::other(
                "matched path contains a mounted filesystem",
            ));
        }
        if metadata.is_file() {
            self.file(
                metadata.ino(),
                metadata.nlink(),
                metadata.blocks().saturating_mul(512),
            );
        } else if !metadata.is_dir() && !metadata.file_type().is_symlink() {
            return Err(io::Error::other("matched path contains a special file"));
        }
        Ok(())
    }

    fn file(&mut self, inode: u64, links: u64, bytes: u64) {
        if links == 1 {
            self.single_bytes = self.single_bytes.saturating_add(bytes);
        } else {
            let entry = self
                .files
                .entry((self.device, inode))
                .or_insert((bytes, links, 0));
            entry.2 += 1;
        }
    }

    fn bytes(self) -> Bytes {
        Bytes(
            self.files
                .into_values()
                .filter(|(_, links, count)| count >= links)
                .fold(self.single_bytes, |n, (bytes, _, _)| {
                    n.saturating_add(bytes)
                }),
        )
    }
}

/// Reject fresh candidates immediately; older candidates share one age/allocation pass.
pub(crate) fn aged_measure(
    path: &Path,
    cancellation: &Cancellation,
    include_accessed: bool,
    now: u64,
    age: u64,
    profile: &crate::profile::Profile,
) -> io::Result<Option<(u64, Bytes)>> {
    let _span = profile.span(5, path);
    let mut allocation = Allocation::new(fs::symlink_metadata(path)?.dev());
    let mut entries = 0;
    let mut newest = 0;
    let result = visit(path, cancellation, &mut |_, metadata| {
        entries += 1;
        let modified = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let accessed = if include_accessed {
            metadata
                .accessed()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        } else {
            0
        };
        newest = newest.max(modified).max(accessed);
        if now.saturating_sub(newest) < age {
            return Ok(ControlFlow::Break(()));
        }
        allocation.observe(metadata)?;
        Ok(ControlFlow::Continue(()))
    });
    profile.entries(3, entries);
    match result? {
        ControlFlow::Break(()) => Ok(None),
        ControlFlow::Continue(()) => {
            profile.entries(5, allocation.files.len() as u64);
            Ok(Some((newest, allocation.bytes())))
        }
    }
}

fn visit(
    path: &Path,
    cancellation: &Cancellation,
    emit: &mut impl FnMut(&Path, &fs::Metadata) -> io::Result<ControlFlow<()>>,
) -> io::Result<ControlFlow<()>> {
    if cancellation.is_cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
    }
    let metadata = fs::symlink_metadata(path)?;
    if emit(path, &metadata)?.is_break() {
        return Ok(ControlFlow::Break(()));
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            if visit(&entry?.path(), cancellation, emit)?.is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
    }
    Ok(ControlFlow::Continue(()))
}

/// Reads the newest source timestamp and latest Git commit, excluding generated directories.
///
/// Git hooks are not invoked. Unknown source activity leaves rebuild output unselected.
///
/// # Errors
/// Returns source-tree traversal or cancellation errors; unavailable Git is tolerated.
pub fn project_activity(project: &Path, cancellation: &Cancellation) -> io::Result<Option<u64>> {
    ActivityCache::default().project(project, cancellation, &crate::profile::Profile::new(false))
}

type SourceCell = Arc<OnceLock<io::Result<Option<u64>>>>;
type CommitCell = Arc<OnceLock<Option<u64>>>;

/// One scan owns these observations; no proof is reused across independent scans.
#[derive(Default)]
pub(crate) struct ActivityCache {
    sources: Mutex<BTreeMap<std::path::PathBuf, SourceCell>>,
    commits: Mutex<BTreeMap<std::path::PathBuf, CommitCell>>,
    roots: Mutex<BTreeMap<std::path::PathBuf, Option<std::path::PathBuf>>>,
}

impl ActivityCache {
    pub fn project(
        &self,
        project: &Path,
        cancellation: &Cancellation,
        profile: &crate::profile::Profile,
    ) -> io::Result<Option<u64>> {
        let source = self.source(project, cancellation, profile)?;
        let commit = self.git_root(project).and_then(|root| {
            let cell = self
                .commits
                .lock()
                .ok()
                .map(|mut commits| Arc::clone(commits.entry(root.clone()).or_default()))?;
            *cell.get_or_init(|| {
                let _span = profile.span(4, &root);
                crate::command_output(
                    Command::new("git")
                        .args([
                            "--no-pager",
                            "--no-optional-locks",
                            "-c",
                            "core.fsmonitor=false",
                            "-C",
                        ])
                        .arg(&root)
                        .args(["log", "-1", "--format=%ct"]),
                    cancellation,
                    std::time::Duration::from_secs(4),
                )
                .ok()
                .and_then(|output| {
                    String::from_utf8_lossy(&output.stdout)
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
            })
        });
        Ok(source.into_iter().chain(commit).max())
    }

    fn git_root(&self, project: &Path) -> Option<std::path::PathBuf> {
        let mut visited = Vec::new();
        let mut found = None;
        for path in project.ancestors() {
            if let Some(cached) = self
                .roots
                .lock()
                .ok()
                .and_then(|roots| roots.get(path).cloned())
            {
                found = cached;
                break;
            }
            visited.push(path.to_owned());
            if path.join(".git").exists() {
                found = Some(path.to_owned());
                break;
            }
        }
        if let Ok(mut roots) = self.roots.lock() {
            for path in visited {
                roots.insert(path, found.clone());
            }
        }
        found
    }

    fn source(
        &self,
        directory: &Path,
        cancellation: &Cancellation,
        profile: &crate::profile::Profile,
    ) -> io::Result<Option<u64>> {
        if cancellation.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
        }
        let cell = {
            let mut sources = self
                .sources
                .lock()
                .map_err(|_| io::Error::other("source observations poisoned"))?;
            Arc::clone(sources.entry(directory.into()).or_default())
        };
        match cell.get_or_init(|| {
            let mut newest: Option<u64> = None;
            let mut children = Vec::new();
            {
                let _span = profile.span(3, directory);
                let mut visited = 0;
                let result = (|| -> io::Result<()> {
                    for entry in fs::read_dir(directory)? {
                        if cancellation.is_cancelled() {
                            return Err(io::Error::new(
                                io::ErrorKind::Interrupted,
                                "scan cancelled",
                            ));
                        }
                        let entry = entry?;
                        let path = entry.path();
                        let metadata = fs::symlink_metadata(&path)?;
                        visited += 1;
                        if metadata.file_type().is_symlink() {
                            continue;
                        }
                        if metadata.is_dir() {
                            if !generated(&entry.file_name().to_string_lossy()) {
                                children.push(path);
                            }
                        } else if metadata.is_file() {
                            let time = metadata
                                .modified()?
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs();
                            newest = Some(newest.unwrap_or_default().max(time));
                        }
                    }
                    Ok(())
                })();
                profile.entries(2, visited);
                result?;
            }
            for child in children {
                if let Some(time) = self.source(&child, cancellation, profile)? {
                    newest = Some(newest.unwrap_or_default().max(time));
                }
            }
            Ok(newest)
        }) {
            Ok(newest) => Ok(*newest),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        }
    }
}

fn generated(name: &str) -> bool {
    let generated = [
        ".git",
        "node_modules",
        "target",
        ".next",
        ".nuxt",
        ".turbo",
        ".svelte-kit",
        ".parcel-cache",
        "dist",
        ".venv",
        "__pycache__",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
        ".tox",
        ".build",
        "build",
        "Pods",
        ".gradle",
        ".zig-cache",
        "zig-cache",
        "zig-out",
        "_build",
        "deps",
        ".dart_tool",
        ".terraform",
    ];
    generated.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::File,
        time::{Duration, SystemTime},
    };

    fn timestamp(path: &Path, value: u64) {
        File::open(path)
            .expect("fixture file")
            .set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(value)))
            .expect("fixture timestamp");
    }

    #[test]
    fn fresh_directory_rejects_without_visiting_its_old_children() {
        let tree = tempfile::tempdir().expect("fixture");
        for n in 0..100 {
            let path = tree.path().join(n.to_string());
            fs::write(&path, b"old").expect("fixture file");
            timestamp(&path, 1000);
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        let profile = crate::profile::Profile::new(true);
        assert!(
            aged_measure(
                tree.path(),
                &Cancellation::default(),
                false,
                now,
                30 * crate::DAY,
                &profile
            )
            .expect("age scan")
            .is_none()
        );
        assert_eq!(
            profile.entry_count(3),
            1,
            "recent root must make child traversal unnecessary"
        );
    }

    #[test]
    fn old_tree_gets_age_and_conservative_hardlink_bytes_in_one_pass() {
        let tree = tempfile::tempdir().expect("fixture");
        let root = tree.path().join("old");
        fs::create_dir(&root).expect("old directory");
        let file = root.join("a");
        fs::write(&file, vec![0; 8192]).expect("file");
        fs::hard_link(&file, root.join("b")).expect("inside link");
        fs::hard_link(&file, tree.path().join("outside")).expect("outside link");
        timestamp(&file, 1000);
        timestamp(&root, 1000);
        let profile = crate::profile::Profile::new(true);
        let (activity, bytes) = aged_measure(
            &root,
            &Cancellation::default(),
            false,
            1000 + 30 * crate::DAY,
            30 * crate::DAY,
            &profile,
        )
        .expect("age scan")
        .expect("old tree");
        assert_eq!(activity, 1000);
        assert_eq!(bytes, Bytes(0));
        assert_eq!(profile.entry_count(3), 3);
        assert_eq!(profile.entry_count(1), 0);
    }
}
