//! Single-device disk measurements and bounded display snapshots.

mod cache;
#[cfg(target_os = "macos")]
mod history;
mod measurement;

use crate::{Cancellation, Options, worker_pool};
use measurement::Walker;
use rdisk_model::{Bytes, MapEvent, MapKind, MapNode, MapSnapshot};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const DEPTH: usize = 6;
const WIDTH: usize = 40;
const DATA: &str = "/System/Volumes/Data";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub inode: u64,
    pub modified: i64,
    pub modified_ns: i64,
    pub changed: i64,
    pub changed_ns: i64,
}

pub(crate) struct Entry {
    pub name: OsString,
    pub device: u64,
    pub stamp: Stamp,
    pub kind: MapKind,
    pub bytes: u64,
    pub links: u64,
}

impl Entry {
    fn portable(name: OsString, metadata: &fs::Metadata) -> Option<Self> {
        let kind = if metadata.is_dir() {
            MapKind::Directory
        } else if metadata.is_file() {
            MapKind::File
        } else {
            return None;
        };
        Some(Self {
            name,
            kind,
            device: metadata.dev(),
            stamp: Stamp {
                inode: metadata.ino(),
                modified: metadata.mtime(),
                modified_ns: metadata.mtime_nsec(),
                changed: metadata.ctime(),
                changed_ns: metadata.ctime_nsec(),
            },
            bytes: metadata.blocks().saturating_mul(512),
            links: metadata.nlink(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Cursor {
    volume: String,
    id: u64,
}

#[derive(Default)]
struct Changes {
    direct: bool,
    recursive: bool,
    children: BTreeMap<OsString, Self>,
}

impl Changes {
    fn mark(&mut self, relative: &Path, recursive: bool) {
        let mut change = self;
        for part in relative.components() {
            change = change
                .children
                .entry(part.as_os_str().to_owned())
                .or_default();
        }
        change.direct = true;
        change.recursive |= recursive;
    }

    fn is_empty(&self) -> bool {
        !self.direct && self.children.is_empty()
    }
}

fn cancelled(token: &Cancellation) -> io::Result<()> {
    if token.is_cancelled() {
        Err(io::Error::new(io::ErrorKind::Interrupted, "map cancelled"))
    } else {
        Ok(())
    }
}

fn basename(path: &Path) -> OsString {
    path.file_name().unwrap_or(path.as_os_str()).to_owned()
}

fn excluded(path: &Path) -> bool {
    cfg!(target_os = "macos") && path.ends_with("Library/Developer/CoreSimulator")
}

fn protected(path: &Path) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let relative = path
        .strip_prefix(DATA)
        .or_else(|_| path.strip_prefix("/"))
        .unwrap_or(path);
    let mut components = relative.components().map(|part| part.as_os_str());
    if components.next() != Some(std::ffi::OsStr::new("Users")) || components.next().is_none() {
        return false;
    }
    let first = components.next().and_then(|name| name.to_str());
    let second = components.next().and_then(|name| name.to_str());
    match (first, second) {
        (Some("Desktop" | "Documents" | "Downloads" | ".Trash"), None) => true,
        (
            Some("Library"),
            Some("Containers" | "Group Containers" | "Mobile Documents" | "CloudStorage"),
        ) => components.next().is_none(),
        (Some("Pictures"), Some(name)) => {
            name.ends_with(".photoslibrary") && components.next().is_none()
        }
        _ => false,
    }
}

/// Measures allocated space on the selected filesystem and emits bounded tree snapshots.
///
/// Uses the scan options' root, cache location and worker limit. Completed trees
/// are saved independently for each root.
///
/// # Errors
/// Returns root admission, worker setup, or traversal errors. Cancellation emits
/// MapEvent::Cancelled and leaves the previous completed cache in place.
pub fn map(
    options: &Options,
    cancellation: &Cancellation,
    emit: impl Fn(MapEvent) + Sync,
) -> io::Result<()> {
    match run(options, cancellation, &emit) {
        Err(error) if cancellation.is_cancelled() && error.kind() == io::ErrorKind::Interrupted => {
            emit(MapEvent::Cancelled);
            Ok(())
        }
        result => result,
    }
}

fn run(
    options: &Options,
    cancellation: &Cancellation,
    emit: &(dyn Fn(MapEvent) + Sync),
) -> io::Result<()> {
    cancelled(cancellation)?;
    if options.workers.is_some_and(|n| !(1..=64).contains(&n)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "map workers must be between 1 and 64",
        ));
    }
    if !fs::symlink_metadata(&options.root)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "map root must be a directory",
        ));
    }
    let root = fs::canonicalize(&options.root)?;
    let root = if cfg!(target_os = "macos") && root == Path::new("/") && Path::new(DATA).is_dir() {
        PathBuf::from(DATA)
    } else {
        root
    };
    if root.to_str().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "map root must be UTF-8",
        ));
    }
    let metadata = fs::symlink_metadata(&root)?;
    let entry = Entry::portable(basename(&root), &metadata)
        .filter(|entry| entry.kind == MapKind::Directory)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "map root must be a directory")
        })?;
    let used = used_space(&root)?;
    let path = options.cache.as_ref().map(|path| cache::path(path, &root));
    let birth = metadata.created().ok();
    let old = path
        .as_deref()
        .and_then(|path| cache::open(path).ok())
        .filter(|(header, _, _)| {
            header.root == root
                && header.device == entry.device
                && header.stamp.inode == entry.stamp.inode
                && header.birth == birth
        });
    let snapshot = |tree: MapNode, cached, complete| {
        emit(MapEvent::Snapshot(MapSnapshot {
            root: root.clone(),
            measured: tree.bytes,
            tree,
            used,
            complete,
            cached,
        }));
    };

    #[cfg(target_os = "macos")]
    let (cursor, changes) = {
        let read_history = || {
            history::read(
                &root,
                entry.device,
                old.as_ref()
                    .and_then(|(header, _, _)| header.cursor.as_ref()),
                path.as_deref().and_then(Path::parent),
                cancellation,
            )
        };
        if let Some((_, tree, _)) = &old {
            // History can be replayed while the caller receives the cached display.
            std::thread::scope(|scope| {
                let replay = std::thread::Builder::new().spawn_scoped(scope, read_history);
                snapshot(tree.clone(), true, false);
                replay.map_or_else(
                    |_| read_history(),
                    |worker| worker.join().expect("map history worker panicked"),
                )
            })
        } else {
            read_history()
        }
    };
    #[cfg(not(target_os = "macos"))]
    let (cursor, changes): (Option<Cursor>, Option<Changes>) = {
        if let Some((_, tree, _)) = &old {
            snapshot(tree.clone(), true, false);
        }
        (None, None)
    };
    cancelled(cancellation)?;

    if changes.as_ref().is_some_and(Changes::is_empty)
        && old
            .as_ref()
            .is_some_and(|(header, _, _)| header.stamp == entry.stamp)
    {
        let (header, tree, _) = old.expect("validated map cache");
        for warning in header.warnings {
            emit(MapEvent::Warning(warning));
        }
        snapshot(tree, false, true);
        return Ok(());
    }

    let mut previous =
        old.and_then(|(_, _, mut reader)| cache::load(&mut reader, cancellation).ok());

    let walker = Walker::new(
        &root,
        entry.device,
        used,
        path.as_deref().and_then(Path::parent),
        cancellation,
        emit,
    );
    let pool = worker_pool(options.workers)?;
    let mut directory =
        pool.install(|| walker.refresh(&entry, previous.take(), changes.as_ref()))?;
    cancelled(cancellation)?;
    directory.summarize(&mut Default::default(), cancellation)?;
    let tree = directory.display(DEPTH);
    let warnings = walker.report_cached_warnings(&directory);
    cancelled(cancellation)?;
    if let Some(path) = &path {
        let header = cache::Header {
            root: root.clone(),
            device: entry.device,
            stamp: entry.stamp,
            birth,
            cursor,
            warnings,
        };
        if let Err(error) = cache::save(path, &header, &tree, &directory, cancellation) {
            cancelled(cancellation)?;
            walker.warn(path, format!("Cannot save disk map cache: {error}"));
        }
    }
    snapshot(tree, false, true);
    Ok(())
}

pub(super) fn is_cache_file(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        name.starts_with(".rdisk-map-cache-")
            || name
                .strip_prefix("map-")
                .and_then(|name| {
                    name.strip_suffix(".json")
                        .or_else(|| name.strip_suffix(".bin"))
                })
                .is_some_and(|key| {
                    key.len() == 16 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
    })
}

fn entries(
    bulk: bool,
    device: u64,
    cancellation: &Cancellation,
    path: &Path,
    warn: impl Fn(&Path, io::Error),
    accept: &mut impl FnMut(Entry) -> io::Result<()>,
) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if bulk {
        return crate::walk::bulk::map_entries(path, device, cancellation, accept);
    }
    let _ = bulk;
    let directory = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)?;
    if directory.metadata()?.dev() != device {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    let stable = {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()))
    };
    #[cfg(target_os = "linux")]
    let listing = if stable.is_dir() {
        stable.as_path()
    } else {
        path
    };
    #[cfg(not(target_os = "linux"))]
    let listing = path;
    for entry in fs::read_dir(listing)? {
        cancelled(cancellation)?;
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn(path, error);
                continue;
            }
        };
        let metadata = match fs::symlink_metadata(entry.path()) {
            Ok(metadata) => metadata,
            Err(error) => {
                warn(&path.join(entry.file_name()), error);
                continue;
            }
        };
        if let Some(entry) = Entry::portable(entry.file_name(), &metadata) {
            accept(entry)?;
        }
    }
    Ok(())
}
#[cfg_attr(target_os = "linux", allow(clippy::unnecessary_cast))]
fn used_space(path: &Path) -> io::Result<Bytes> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut status = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path and writable statvfs storage are valid for the call.
    if unsafe { libc::statvfs(path.as_ptr(), status.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful statvfs initialized the structure.
    let status = unsafe { status.assume_init() };
    Ok(Bytes(
        (status.f_blocks.saturating_sub(status.f_bavail) as u64).saturating_mul(status.f_frsize),
    ))
}

#[cfg(test)]
mod tests;
