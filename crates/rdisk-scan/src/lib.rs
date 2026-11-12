//! Parallel, cancellable discovery and conservative allocated-byte accounting.

pub mod managed;
mod probe;
mod walk;
pub use probe::command_output;
pub use walk::{identity, measure, project_activity};

use rayon::prelude::*;
use rdisk_model::{Bytes, Category, CleanAction, Item, ScanEvent, Skipped, Tier};
use rdisk_rules::{Detector, Rule, Staleness};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Revision of the persisted scanner/rule contract. Cache values never authorize cleaning.
const CACHE_REVISION: u32 = 1;
/// One day in Unix seconds.
pub const DAY: u64 = 86_400;

/// Explicit scan inputs; tests never need the process home or environment.
#[derive(Clone, Debug)]
pub struct Options {
    /// Absolute scan boundary. Symlinks in its ancestry are resolved once at admission.
    pub root: PathBuf,
    /// User home used to interpret catalog paths; may differ from the scan boundary.
    pub home: PathBuf,
    /// Project inactivity threshold, in days.
    pub stale_days: u32,
    /// Injected wall clock, in Unix seconds.
    pub now: u64,
    /// An explicitly configured shared CARGO_TARGET_DIR; never inferred from a directory name.
    pub cargo_target: Option<PathBuf>,
    /// Optional cache file. The owner must keep it outside matched paths.
    pub cache: Option<PathBuf>,
    /// Optional OS temporary directory, restricted to the scan boundary.
    pub temporary: Option<PathBuf>,
    /// Explicit subtrees to search within root; empty means search root itself.
    pub search_roots: Vec<PathBuf>,
    /// Enables bounded external tool probes. Off for isolated fixture scans.
    pub external_tools: bool,
}

impl Options {
    /// Constructs a local scan without probing or walking anything.
    pub fn new(root: PathBuf, home: PathBuf) -> Self {
        Self {
            root,
            home,
            stale_days: 30,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            cargo_target: None,
            cache: None,
            temporary: None,
            search_roots: Vec::new(),
            external_tools: false,
        }
    }
}

/// Owned cancellation signal shared with blocking filesystem workers.
#[derive(Clone, Debug, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    /// Requests termination at the next directory/file boundary.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    /// Returns whether the caller requested cancellation.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Serialize, Deserialize)]
struct Cache {
    revision: u32,
    root: PathBuf,
    home: PathBuf,
    stale_days: u32,
    items: Vec<Item>,
}

/// Scans on the calling worker, streaming events from a bounded Rayon pool.
///
/// Does not follow symlinks or cross filesystem device boundaries. Errors on child
/// paths become warning events. A root admission error returns `Err`. Cached items
/// are display-only and are replaced immediately by the Started event.
///
/// # Errors
/// Returns root metadata/canonicalization errors or worker-pool creation failures.
pub fn scan(
    options: &Options,
    cancellation: &Cancellation,
    emit: impl Fn(ScanEvent) + Sync,
) -> io::Result<Vec<Item>> {
    let started = Instant::now();
    let root = fs::canonicalize(&options.root)?;
    let home = fs::canonicalize(&options.home)?;
    if root.to_str().is_none() || home.to_str().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "scan root and home must be UTF-8 paths",
        ));
    }
    let options = Options {
        root,
        home,
        cargo_target: options
            .cargo_target
            .as_ref()
            .and_then(|path| fs::canonicalize(path).ok()),
        temporary: options
            .temporary
            .as_ref()
            .and_then(|path| fs::canonicalize(path).ok()),
        ..options.clone()
    };
    let cached = options
        .cache
        .as_ref()
        .and_then(|path| fs::read(path).ok())
        .and_then(|data| serde_json::from_slice::<Cache>(&data).ok())
        .filter(|cache| {
            cache.revision == CACHE_REVISION
                && cache.root == options.root
                && cache.home == options.home
                && cache.stale_days == options.stale_days
        });
    if let Some(cache) = cached {
        emit(ScanEvent::Cached(cache.items));
    }

    emit(ScanEvent::Started {
        root: options.root.clone(),
    });
    let rules = rdisk_rules::catalog();
    let state = Scan {
        options: &options,
        cancellation,
        emit: &emit,
        rules: &rules,
        items: Mutex::new(BTreeMap::new()),
        matched: Mutex::new(HashSet::new()),
        pins: Mutex::new(std::collections::BTreeSet::new()),
        activity: Mutex::new(BTreeMap::new()),
    };
    let mut probes = Vec::new();
    if let Some(target) = &options.cargo_target {
        probes.push(target.clone());
    }
    for rule in &rules {
        match rule.detector {
            Detector::Exact(relative) => probes.push(options.home.join(relative)),
            Detector::Children { parent, .. } => {
                if let Ok(entries) = fs::read_dir(options.home.join(parent)) {
                    probes.extend(entries.filter_map(Result::ok).map(|e| e.path()));
                }
            }
            Detector::Project { .. } => {}
        }
    }
    for parent in [
        ".claude/projects",
        ".codex/sessions",
        ".codex/archived_sessions",
    ] {
        // The quick phase only probes roots; transcript discovery remains streaming.
        let path = options.home.join(parent);
        if path.starts_with(&options.root) && path.exists() {
            probes.push(path);
        }
    }
    let mut quick = Vec::new();
    for path in probes {
        if cancellation.is_cancelled() {
            break;
        }
        if path.to_str().is_none() {
            state.warn(
                path.parent().unwrap_or(&options.home),
                "Kept a non-UTF-8 filename",
            );
            continue;
        }
        if !path.starts_with(&options.root) || !safe_ancestry(&options.root, &path) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let Some(item) = state.detect(&path, &metadata, &[]) else {
            continue;
        };
        if !state.reserve(&item) {
            continue;
        }
        (state.emit)(ScanEvent::Found(item.clone()));
        quick.push(item);
    }

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(2, |n| n.get().min(8)))
        .build()
        .map_err(io::Error::other)?;
    pool.install(|| {
        rayon::join(
            || quick.into_par_iter().for_each(|item| state.size(item)),
            || {
                let roots = if options.search_roots.is_empty() {
                    vec![options.root.clone()]
                } else {
                    options.search_roots.clone()
                };
                roots.par_iter().for_each(|root| {
                    if root.starts_with(&options.root) && safe_ancestry(&options.root, root) {
                        match fs::symlink_metadata(root) {
                            Ok(m) => state.walk(root, identity(&m).device),
                            Err(error) => state.warn(root, error),
                        }
                    }
                });
            },
        );
    });

    if options.external_tools && !cancellation.is_cancelled() {
        let pins = state
            .pins
            .lock()
            .map_err(|_| io::Error::other("toolchain reference state poisoned"))?
            .clone();
        pool.install(|| {
            [0, 1, 2].par_iter().for_each(|kind| {
                let result = match kind {
                    0 => managed::toolchains(&options, &pins, cancellation),
                    1 => managed::simulators(&options, cancellation),
                    _ => managed::docker(&options, cancellation),
                };
                match result {
                    Ok(items) => {
                        for item in items {
                            if state.reserve(&item) {
                                (state.emit)(ScanEvent::Found(item.clone()));
                                if let Ok(mut items) = state.items.lock() {
                                    items.insert(item.path.clone(), item.clone());
                                }
                                (state.emit)(ScanEvent::Sized(item));
                            }
                        }
                    }
                    Err(error) => state.warn(&options.home, error),
                }
            });
        });
    }

    let items: Vec<_> = state
        .items
        .into_inner()
        .map_err(|_| io::Error::other("scan state poisoned"))?
        .into_values()
        .collect();
    if cancellation.is_cancelled() {
        emit(ScanEvent::Cancelled);
        return Ok(items);
    }

    if let Some(path) = &options.cache {
        let cache = Cache {
            revision: CACHE_REVISION,
            root: options.root.clone(),
            home: options.home.clone(),
            stale_days: options.stale_days,
            items: items.clone(),
        };
        let result = (|| -> io::Result<()> {
            use std::{io::Write, os::unix::fs::DirBuilderExt};
            let parent = path
                .parent()
                .ok_or_else(|| io::Error::other("cache path has no parent"))?;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
            temporary.write_all(&serde_json::to_vec(&cache)?)?;
            temporary.persist(path).map_err(|error| error.error)?;
            Ok(())
        })();
        if let Err(error) = result {
            emit(ScanEvent::Warning(Skipped {
                path: path.clone(),
                reason: format!("Cannot save scan cache: {error}"),
            }));
        }
    }
    emit(ScanEvent::Finished {
        elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
        items: items.len(),
    });
    Ok(items)
}

struct Scan<'a, F> {
    options: &'a Options,
    cancellation: &'a Cancellation,
    emit: &'a F,
    rules: &'a [Rule],
    items: Mutex<BTreeMap<PathBuf, Item>>,
    matched: Mutex<HashSet<PathBuf>>,
    pins: Mutex<std::collections::BTreeSet<String>>,
    activity: Mutex<BTreeMap<PathBuf, Arc<OnceLock<Option<u64>>>>>,
}

impl<F: Fn(ScanEvent) + Sync> Scan<'_, F> {
    fn warn(&self, path: &Path, error: impl ToString) {
        // An incomplete source inventory cannot establish that a toolchain is unused.
        if let Ok(mut pins) = self.pins.lock() {
            pins.insert("*".into());
        }
        (self.emit)(ScanEvent::Warning(Skipped {
            path: path.into(),
            reason: error.to_string(),
        }));
    }

    fn reserve(&self, item: &Item) -> bool {
        let Ok(mut matched) = self.matched.lock() else {
            return false;
        };
        if matched
            .iter()
            .any(|p| item.path.starts_with(p) || p.starts_with(&item.path))
        {
            return false;
        }
        matched.insert(item.path.clone())
    }

    fn detect(&self, path: &Path, metadata: &fs::Metadata, siblings: &[String]) -> Option<Item> {
        if recovery_item(&self.options.home, path) {
            return None;
        }
        let relative = path.strip_prefix(&self.options.home).ok();
        let rule = self.rules.iter().find(|rule| {
            let candidate=if matches!(rule.detector,Detector::Project {..}) {path.strip_prefix(&self.options.root).ok()} else {relative};
            candidate.is_some_and(|candidate|rule.matches(candidate,siblings,metadata.is_dir()))
                && !relative.is_some_and(|relative|self.rules.iter().any(|specific|matches!(specific.detector,Detector::Exact(p) if Path::new(p).starts_with(relative) && Path::new(p)!=relative)))
        });
        let transcript = relative.and_then(rdisk_rules::transcript);
        let temporary = self
            .options
            .temporary
            .as_ref()
            .is_some_and(|p| path.parent() == Some(p.as_path()));
        let shared = metadata.is_dir()
            && path != self.options.home
            && !self.options.home.starts_with(path)
            && self.options.cargo_target.as_deref() == Some(path);
        if rule.is_none() && transcript.is_none() && !temporary && !shared {
            return None;
        }
        let mut activity = None;
        let mut stale = false;
        let (id, category, tier, regenerate, action, age) = if let Some(rule) = rule {
            (
                rule.id,
                rule.category,
                rule.tier,
                rule.regenerate,
                rule.action.clone(),
                rule.staleness,
            )
        } else if let Some(id) = transcript {
            (
                id,
                Category::AgentSessions,
                Tier::Review,
                "Session history cannot be recreated. Restore from Trash before emptying it.",
                CleanAction::Trash,
                Staleness::Untouched(30),
            )
        } else if shared {
            (
                "cargo-shared",
                Category::Developer,
                Tier::Rebuild,
                "Run cargo build. This target directory may be shared by active projects.",
                CleanAction::Trash,
                Staleness::None,
            )
        } else {
            (
                "os-temp",
                Category::TemporaryFiles,
                Tier::Safe,
                "The application recreates temporary data.",
                CleanAction::Trash,
                Staleness::Untouched(3),
            )
        };
        match age {
            Staleness::Project => {}
            Staleness::Untouched(days) => {
                let newest =
                    walk::newest_activity(path, self.cancellation, id == "os-temp").ok()?;
                if self.options.now.saturating_sub(newest) < u64::from(days) * DAY {
                    return None;
                }
                activity = Some(newest);
                stale = true;
            }
            Staleness::None => {}
        }
        let name = if age == Staleness::Project {
            path.parent().and_then(Path::file_name)
        } else {
            path.file_name()
        }
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
        Some(Item {
            id: format!("{id}:{}", path.display()),
            rule: id.into(),
            path: path.into(),
            name,
            category,
            tier,
            bytes: Bytes(0),
            activity,
            stale,
            regenerate: regenerate.into(),
            action,
            identity: identity(metadata),
        })
    }

    fn update_project_activity(&self, item: &mut Item) {
        if let Some(parent) = item.path.parent() {
            let cached = self
                .activity
                .lock()
                .ok()
                .map(|mut activities| Arc::clone(activities.entry(parent.into()).or_default()));
            item.activity = cached.and_then(|cached| {
                *cached.get_or_init(|| project_activity(parent, self.cancellation).ok().flatten())
            });
        }
        item.stale = item.activity.is_some_and(|time| {
            self.options.now.saturating_sub(time) >= u64::from(self.options.stale_days) * DAY
        });
    }

    fn size(&self, mut item: Item) {
        if self.cancellation.is_cancelled() {
            return;
        }
        if self
            .rules
            .iter()
            .any(|rule| rule.id == item.rule && rule.staleness == Staleness::Project)
        {
            self.update_project_activity(&mut item);
        }
        match measure(&item.path, self.cancellation) {
            Ok(bytes) => item.bytes = bytes,
            Err(error) => {
                self.warn(&item.path, format!("Incomplete size: {error}"));
                return;
            }
        }
        if self.cancellation.is_cancelled() {
            return;
        }
        if let Ok(mut items) = self.items.lock() {
            items.insert(item.path.clone(), item.clone());
        }
        (self.emit)(ScanEvent::Sized(item));
    }

    fn walk(&self, directory: &Path, device: u64) {
        if self.cancellation.is_cancelled() {
            return;
        }
        if self.matched.lock().is_ok_and(|m| m.contains(directory)) {
            return;
        }
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) => {
                self.warn(directory, error);
                return;
            }
        };
        let entries: Vec<_> = entries
            .filter_map(|entry| match entry {
                Ok(entry) => Some(entry),
                Err(error) => {
                    self.warn(directory, error);
                    None
                }
            })
            .collect();
        let siblings: Vec<_> = entries
            .iter()
            .filter(|entry| {
                entry.file_type().is_ok_and(|kind| {
                    kind.is_file()
                        || (kind.is_dir()
                            && entry.file_name().to_string_lossy().ends_with(".xcodeproj"))
                })
            })
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        if self.options.external_tools
            && directory != self.options.root
            && siblings.iter().any(|name| name == ".git")
            && fs::symlink_metadata(directory.join(".git")).is_ok_and(|m| m.is_file())
        {
            match managed::worktree(directory, self.cancellation) {
                Ok(Some(mut item)) => {
                    item.stale = item.activity.is_some_and(|time| {
                        self.options.now.saturating_sub(time)
                            >= u64::from(self.options.stale_days) * DAY
                    });
                    if self.reserve(&item) {
                        (self.emit)(ScanEvent::Found(item.clone()));
                        if let Ok(mut items) = self.items.lock() {
                            items.insert(item.path.clone(), item.clone());
                        }
                        (self.emit)(ScanEvent::Sized(item));
                        return;
                    }
                }
                Ok(None) => {}
                Err(error) => self.warn(directory, error),
            }
        }
        entries.par_iter().for_each(|entry| {
            if self.cancellation.is_cancelled() {
                return;
            }
            let path = entry.path();
            if path.to_str().is_none() {
                self.warn(
                    directory,
                    format!("Kept non-UTF-8 filename: {:?}", entry.file_name()),
                );
                return;
            }
            if path == self.options.home.join(".rustup/toolchains") {
                return;
            }
            if recovery_item(&self.options.home, &path) {
                return;
            }
            let metadata = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) => {
                    self.warn(&path, e);
                    return;
                }
            };
            if metadata.file_type().is_symlink() || identity(&metadata).device != device {
                return;
            }
            if metadata.is_file()
                && (entry.file_name() == "rust-toolchain"
                    || entry.file_name() == "rust-toolchain.toml")
                && let Ok(mut pins) = self.pins.lock()
            {
                pins.insert(managed::toolchain_pin(&path));
            }
            if let Some(item) = self.detect(&path, &metadata, &siblings) {
                if self.reserve(&item) {
                    (self.emit)(ScanEvent::Found(item.clone()));
                    self.size(item);
                }
            } else if metadata.is_dir() && entry.file_name() != ".git" {
                self.walk(&path, device);
            }
        });
    }
}

/// Rejects any symlink component below the admitted root, including the leaf.
pub fn safe_ancestry(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let mut current = root.to_path_buf();
    for component in relative.components() {
        if !matches!(component, std::path::Component::Normal(_)) {
            return false;
        }
        current.push(component);
        if !fs::symlink_metadata(&current).is_ok_and(|m| !m.file_type().is_symlink()) {
            return false;
        }
    }
    true
}

fn recovery_item(home: &Path, path: &Path) -> bool {
    if !path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("rdisk-"))
    {
        return false;
    }
    let relative = path.strip_prefix(home).ok();
    relative.is_some_and(|path| {
        matches!(
            path.parent().and_then(Path::to_str),
            Some(".Trash" | ".local/share/Trash/files")
        )
    }) || path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .is_some_and(|name| name == ".Trashes" || name.to_string_lossy().starts_with(".Trash-"))
}
