//! Parallel, cancellable discovery and conservative allocated-byte accounting.

mod index;
pub mod managed;
pub(crate) mod map;
mod probe;
mod profile;
mod quick;
mod walk;
pub use index::Scanner;
pub use map::map;
pub use probe::command_output;
pub use walk::{identity, measure, project_activity};

use rayon::prelude::*;
use rdisk_model::{Bytes, Category, CleanAction, Identity, Item, ScanEvent, Skipped, Tier, Tool};
use rdisk_rules::{Detector, Rule, Staleness};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use walk::{DiscoveryEntry, EntryKind};

/// Revision of the persisted scanner/rule contract. Cache values never authorize cleaning.
const CACHE_REVISION: u32 = 2;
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
    /// Optional worker count (1–64); the default uses at most eight workers.
    pub workers: Option<usize>,
    /// Emit additive phase timings and operation counts to stderr.
    pub profile: bool,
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
            workers: None,
            profile: false,
        }
    }
}

/// Owned cancellation signal shared with blocking filesystem workers.
#[derive(Clone, Debug, Default)]
pub struct Cancellation {
    signal: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl Cancellation {
    /// Requests termination at the next directory/file boundary.
    pub fn cancel(&self) {
        self.signal.store(true, Ordering::Release);
    }
    /// Returns whether the caller requested cancellation.
    pub fn is_cancelled(&self) -> bool {
        self.signal.load(Ordering::Acquire)
            || self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn until(&self, deadline: Instant) -> Self {
        Self {
            signal: Arc::clone(&self.signal),
            deadline: Some(self.deadline.map_or(deadline, |outer| outer.min(deadline))),
        }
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
    scan_with(options, cancellation, emit, None, Instant::now(), None)
}

/// Finds independently eligible cleanup items in a bounded first pass.
///
/// Scans known cache paths and nearby developer projects. An item whose measurement
/// exceeds the pass or item budget is deferred. Only fully sized items are emitted.
/// Filesystem calls already in progress may run past a cooperative limit.
///
/// # Errors
/// Returns the same admission and worker setup errors as [`scan`].
pub fn quick_scan(
    options: &Options,
    cancellation: &Cancellation,
    emit: impl Fn(ScanEvent) + Sync,
) -> io::Result<Vec<Item>> {
    let started = Instant::now();
    let options = Options {
        cache: None,
        temporary: None,
        cargo_target: None,
        external_tools: false,
        ..options.clone()
    };
    scan_with(
        &options,
        cancellation,
        emit,
        None,
        started,
        Some(started + quick::PASS),
    )
}

fn worker_pool(workers: Option<usize>) -> io::Result<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(
            workers.unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(2, |n| n.get().min(8))
            }),
        )
        .build()
        .map_err(io::Error::other)
}

fn scan_with(
    options: &Options,
    cancellation: &Cancellation,
    emit: impl Fn(ScanEvent) + Sync,
    observations: Option<&mut index::Observations>,
    started: Instant,
    quick_deadline: Option<Instant>,
) -> io::Result<Vec<Item>> {
    let profile = profile::Profile::with_started(options.profile, started);
    profile.duration(11, started.elapsed());
    if options
        .workers
        .is_some_and(|workers| workers == 0 || workers > 64)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "scan workers must be between 1 and 64",
        ));
    }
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
    let quick_device = quick_deadline
        .map(|_| {
            let base = if options.home.starts_with(&options.root) {
                &options.home
            } else {
                &options.root
            };
            fs::symlink_metadata(base).map(|metadata| identity(&metadata).device)
        })
        .transpose()?;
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
        quick_deadline,
        emit: &emit,
        rules: &rules,
        file_parents: rules
            .iter()
            .filter_map(|rule| match rule.detector {
                Detector::Children { parent, .. } => Some(options.home.join(parent)),
                _ => None,
            })
            .collect(),
        file_paths: rules
            .iter()
            .filter_map(|rule| match rule.detector {
                Detector::Exact(path) => Some(options.home.join(path)),
                _ => None,
            })
            .collect(),
        project_outputs: rules
            .iter()
            .filter_map(|rule| match rule.detector {
                Detector::Project { outputs, .. } => Some(outputs.iter().copied()),
                _ => None,
            })
            .flatten()
            .collect(),
        simulator_storage: options.home.join("Library/Developer/CoreSimulator"),
        toolchain_storage: options.home.join(".rustup/toolchains"),
        items: Mutex::new(BTreeMap::new()),
        matched: Mutex::new(BTreeSet::new()),
        pins: Mutex::new(std::collections::BTreeSet::new()),
        activity: walk::ActivityCache::default(),
        worktree_merges: managed::WorktreeMerges::default(),
        previous: observations.as_deref(),
        branches: Mutex::new(HashSet::new()),
        pin_paths: Mutex::new(BTreeMap::new()),
        warning_paths: Mutex::new(HashSet::new()),
        sizing_split: Mutex::new(()),
        profile: &profile,
    };
    let mut probes = Vec::new();
    if let Some(target) = &options.cargo_target {
        probes.push(target.clone());
    }
    for rule in &rules {
        if quick_deadline.is_some() && state.done_discovering() {
            break;
        }
        if quick_deadline.is_some() && !quick::eligible(rule) {
            continue;
        }
        match rule.detector {
            Detector::Exact(relative) => probes.push(options.home.join(relative)),
            Detector::Children { parent, .. } => {
                let directory = options.home.join(parent);
                if quick_device.is_some_and(|device| {
                    !safe_ancestry(&options.root, &directory)
                        || !fs::symlink_metadata(&directory)
                            .is_ok_and(|m| m.is_dir() && identity(&m).device == device)
                }) {
                    continue;
                }
                if let Ok(entries) = fs::read_dir(directory) {
                    let limit = quick_deadline.map_or(usize::MAX, |_| quick::CHILDREN);
                    probes.extend(
                        entries
                            .take(limit)
                            .take_while(|_| quick_deadline.is_none() || !state.done_discovering())
                            .filter_map(Result::ok)
                            .map(|e| e.path()),
                    );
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
        if quick_deadline.is_none() && path.starts_with(&options.root) && path.exists() {
            probes.push(path);
        }
    }
    let mut seen_probes = HashSet::new();
    probes.retain(|path| seen_probes.insert(path.clone()));
    let mut quick = Vec::new();
    for path in probes {
        if state.done_discovering() {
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
        let identity = identity(&metadata);
        if metadata.file_type().is_symlink()
            || quick_device.is_some_and(|device| identity.device != device)
        {
            continue;
        }
        let Some(item) = state.detect(&path, metadata.is_dir(), identity, &[]) else {
            continue;
        };
        if !state.reserve(&item.item) {
            continue;
        }
        if quick_deadline.is_none() {
            (state.emit)(ScanEvent::Found(item.item.clone()));
        }
        quick.push(item);
    }

    let pool = worker_pool(options.workers)?;
    let filesystem_done = AtomicBool::new(false);
    let scan_filesystem = || {
        let _span = profile.span(21, &options.root);
        rayon::join(
            || quick.into_par_iter().for_each(|item| state.size(item)),
            || {
                let roots = if let Some(device) = quick_device {
                    quick::roots(&options, device)
                } else if options.search_roots.is_empty() {
                    vec![(options.root.clone(), None)]
                } else {
                    options
                        .search_roots
                        .iter()
                        .cloned()
                        .map(|root| (root, None))
                        .collect()
                };
                roots.par_iter().for_each(|(root, depth)| {
                    if state.done_discovering() || !safe_ancestry(&options.root, root) {
                        return;
                    }
                    if depth.is_some()
                        && root
                            .ancestors()
                            .skip(1)
                            .take_while(|ancestor| ancestor.starts_with(&options.root))
                            .any(quick::worktree)
                    {
                        return;
                    }
                    #[cfg(target_os = "macos")]
                    let bulk = depth.is_none() && walk::bulk::is_apfs(root);
                    #[cfg(not(target_os = "macos"))]
                    let bulk = false;
                    match fs::symlink_metadata(root) {
                        Ok(m)
                            if quick_device.is_none_or(|device| identity(&m).device == device) =>
                        {
                            state.walk(root, identity(&m).device, bulk, *depth);
                        }
                        Ok(_) => {}
                        Err(error) => state.warn(root, error),
                    }
                });
            },
        );
        filesystem_done.store(true, Ordering::Relaxed);
    };

    let simulator_items = if cfg!(target_os = "macos") && options.external_tools {
        pool.install(|| {
            rayon::join(scan_filesystem, || {
                if cancellation.is_cancelled() {
                    return Vec::new();
                }
                let _span = profile.span(9, &options.home);
                managed::simulator_inventory(
                    &options,
                    cancellation,
                    &profile,
                    state.previous,
                    &filesystem_done,
                    |path, error| state.warn(path, error),
                )
            })
            .1
        })
    } else {
        pool.install(scan_filesystem);
        Vec::new()
    };

    if options.external_tools && !cancellation.is_cancelled() {
        // Reserve managed paths after filesystem discovery has claimed its results.
        state.publish_managed(Ok(simulator_items));
        let pins = state
            .pins
            .lock()
            .map_err(|_| io::Error::other("toolchain reference state poisoned"))?
            .clone();
        pool.install(|| {
            rayon::join(
                || {
                    let _span = profile.span(8, &options.home);
                    state.publish_managed(managed::toolchains(&options, &pins, cancellation));
                },
                || {
                    let _span = profile.span(10, &options.home);
                    state.publish_managed(managed::docker(&options, cancellation));
                },
            );
        });
    }

    let branches = state
        .branches
        .into_inner()
        .map_err(|_| io::Error::other("index poisoned"))?;
    let pin_paths = state
        .pin_paths
        .into_inner()
        .map_err(|_| io::Error::other("pin index poisoned"))?;
    let warnings = state
        .warning_paths
        .into_inner()
        .map_err(|_| io::Error::other("warning index poisoned"))?;
    let mut items: Vec<_> = state
        .items
        .into_inner()
        .map_err(|_| io::Error::other("scan state poisoned"))?
        .into_values()
        .collect();
    if cancellation.is_cancelled() {
        profile.finish("cancelled");
        emit(ScanEvent::Cancelled);
        return Ok(items);
    }
    if quick_deadline.is_some() {
        // Exclude items whose identity changed while other quick measurements ran.
        items.retain(|item| {
            fs::symlink_metadata(&item.path)
                .is_ok_and(|metadata| identity(&metadata) == item.identity)
        });
    }

    if let Some(observations) = observations {
        let _span = profile.span(12, &options.home);
        let mut next = index::Observations {
            covered: observations.covered.clone(),
            project_reuse: observations.project_reuse,
            ..index::Observations::default()
        };
        for path in branches {
            next.branches.insert(
                path,
                index::Branch {
                    items: Vec::new(),
                    pins: BTreeSet::new(),
                },
            );
        }
        // Assign by path ancestry, rather than testing every item against every branch.
        // There can be nested root/home boundaries; both owners need complete snapshots.
        for warning in warnings {
            for path in warning.ancestors() {
                next.branches.remove(path);
            }
        }
        for item in &items {
            if matches!(
                item.action,
                CleanAction::Inspect
                    | CleanAction::Tool(Tool::Docker | Tool::Rustup(_) | Tool::Simulators(_))
            ) {
                continue;
            }
            for path in item.path.ancestors() {
                if let Some(branch) = next.branches.get_mut(path) {
                    branch.items.push(item.clone());
                }
            }
        }
        for (pin, values) in pin_paths {
            for path in pin.ancestors() {
                if let Some(branch) = next.branches.get_mut(path) {
                    branch.pins.extend(values.iter().cloned());
                }
            }
        }
        next.items = items
            .iter()
            .cloned()
            .map(|item| (item.path.clone(), item))
            .collect();
        *observations = next;
    }
    if let Some(path) = &options.cache {
        let _span = profile.span(13, path);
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
            let mut temporary = tempfile::Builder::new()
                .prefix(".rdisk-scan-cache-")
                .tempfile_in(parent)?;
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
    profile.finish("finished");
    emit(ScanEvent::Finished {
        elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
        items: items.len(),
    });
    Ok(items)
}

fn contains_overlap(paths: &BTreeSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().any(|ancestor| paths.contains(ancestor))
        || paths
            .range(path.to_owned()..)
            .next()
            .is_some_and(|next| next.starts_with(path))
}

fn reserve_path(matched: &mut BTreeSet<PathBuf>, path: &Path) -> bool {
    if contains_overlap(matched, path) {
        return false;
    }
    matched.insert(path.to_owned())
}

struct Detected {
    item: Item,
    measured: Option<Bytes>,
}

struct Scan<'a, F> {
    options: &'a Options,
    cancellation: &'a Cancellation,
    quick_deadline: Option<Instant>,
    emit: &'a F,
    rules: &'a [Rule],
    file_parents: HashSet<PathBuf>,
    file_paths: HashSet<PathBuf>,
    project_outputs: HashSet<&'static str>,
    simulator_storage: PathBuf,
    toolchain_storage: PathBuf,
    items: Mutex<BTreeMap<PathBuf, Item>>,
    matched: Mutex<BTreeSet<PathBuf>>,
    pins: Mutex<std::collections::BTreeSet<String>>,
    activity: walk::ActivityCache,
    worktree_merges: managed::WorktreeMerges,
    previous: Option<&'a index::Observations>,
    branches: Mutex<HashSet<PathBuf>>,
    pin_paths: Mutex<BTreeMap<PathBuf, BTreeSet<String>>>,
    warning_paths: Mutex<HashSet<PathBuf>>,
    sizing_split: Mutex<()>,
    profile: &'a profile::Profile,
}

impl<F: Fn(ScanEvent) + Sync> Scan<'_, F> {
    fn publish_managed(&self, result: io::Result<Vec<Item>>) {
        match result {
            Ok(items) => {
                for item in items {
                    if self.reserve(&item) {
                        (self.emit)(ScanEvent::Found(item.clone()));
                        if let Ok(mut current) = self.items.lock() {
                            current.insert(item.path.clone(), item.clone());
                        }
                        (self.emit)(ScanEvent::Sized(item));
                    }
                }
            }
            Err(error) => self.warn(&self.options.home, error),
        }
    }

    fn done_discovering(&self) -> bool {
        self.cancellation.is_cancelled()
            || self
                .quick_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn warn(&self, path: &Path, error: impl ToString) {
        if let Ok(mut warnings) = self.warning_paths.lock() {
            warnings.insert(path.to_owned());
        }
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
        let _span = self.profile.span(2, &item.path);
        let Ok(mut matched) = self.matched.lock() else {
            return false;
        };
        reserve_path(&mut matched, &item.path)
    }

    fn previous_item(&self, path: &Path, identity: Identity) -> Option<&Item> {
        self.previous?.current_item(path, identity)
    }

    fn detect(
        &self,
        path: &Path,
        is_dir: bool,
        identity: Identity,
        siblings: &[String],
    ) -> Option<Detected> {
        let classification = self.profile.span(1, path);
        if recovery_item(&self.options.home, path) {
            return None;
        }
        let relative = path.strip_prefix(&self.options.home).ok();
        let project_output = is_dir
            && !siblings.is_empty()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| self.project_outputs.contains(name));
        let has_candidates = project_output
            || (is_dir && self.file_paths.contains(path))
            || path
                .parent()
                .is_some_and(|parent| self.file_parents.contains(parent));
        let rule = has_candidates.then(|| self.rules.iter().find(|rule| {
            let candidate=if matches!(rule.detector,Detector::Project {..}) {path.strip_prefix(&self.options.root).ok()} else {relative};
            candidate.is_some_and(|candidate|rule.matches(candidate,siblings,is_dir))
                && !relative.is_some_and(|relative|self.rules.iter().any(|specific|matches!(specific.detector,Detector::Exact(p) if Path::new(p).starts_with(relative) && Path::new(p)!=relative)))
        })).flatten();
        if self.quick_deadline.is_some() && !rule.is_some_and(quick::eligible) {
            return None;
        }
        let transcript = relative.and_then(rdisk_rules::transcript);
        let temporary = self
            .options
            .temporary
            .as_ref()
            .is_some_and(|p| path.parent() == Some(p.as_path()));
        let shared = is_dir
            && path != self.options.home
            && !self.options.home.starts_with(path)
            && self.options.cargo_target.as_deref() == Some(path);
        if rule.is_none() && transcript.is_none() && !temporary && !shared {
            return None;
        }
        let mut activity = None;
        let mut measured = None;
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
        drop(classification);
        match age {
            Staleness::Project => {}
            Staleness::Untouched(days) => {
                let cached = self
                    .previous_item(path, identity)
                    .filter(|item| id != "os-temp" && item.rule == id)
                    .and_then(|item| item.activity.map(|time| Some((time, item.bytes))));
                let measurement = cached.map(Ok).unwrap_or_else(|| {
                    walk::aged_measure(
                        path,
                        self.cancellation,
                        id == "os-temp",
                        self.options.now,
                        u64::from(days) * DAY,
                        self.profile,
                    )
                });
                match measurement {
                    Ok(Some((newest, bytes))) => {
                        activity = Some(newest);
                        measured = Some(bytes);
                        stale = true;
                    }
                    Ok(None) => return None,
                    Err(error) => {
                        self.warn(path, error);
                        return None;
                    }
                }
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
        if measured.is_none() {
            measured = self.previous_item(path, identity).map(|item| {
                self.profile.entries(7, 1);
                item.bytes
            });
        }
        Some(Detected {
            item: Item {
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
                identity,
                docker_usage: Vec::new(),
            },
            measured,
        })
    }

    fn update_project_activity(&self, item: &mut Item, cancellation: &Cancellation) {
        let cached = self.previous.and_then(|previous| {
            let parent = item.path.parent()?;
            if !previous.project_reuse || previous.changed(parent) || previous.git_changed {
                return None;
            }
            previous
                .items
                .get(&item.path)
                .filter(|old| old.identity == item.identity && old.rule == item.rule)
        });
        if let Some(cached) = cached {
            item.activity = cached.activity;
        } else if let Some(parent) = item.path.parent() {
            // Candidate deadlines can differ, so one timed-out job cannot supply another's age.
            let activity;
            let observations = if self.quick_deadline.is_some() {
                activity = walk::ActivityCache::default();
                &activity
            } else {
                &self.activity
            };
            item.activity = observations
                .project(parent, cancellation, self.profile)
                .ok()
                .flatten();
        }
        item.stale = item.activity.is_some_and(|time| {
            self.options.now.saturating_sub(time) >= u64::from(self.options.stale_days) * DAY
        });
    }

    fn size(&self, detected: Detected) {
        let Detected { mut item, measured } = detected;
        if self.done_discovering() {
            return;
        }
        let budget = self.quick_deadline.map(|deadline| {
            self.cancellation
                .until(deadline.min(Instant::now() + quick::ITEM))
        });
        let cancellation = budget.as_ref().unwrap_or(self.cancellation);
        if self
            .rules
            .iter()
            .any(|rule| rule.id == item.rule && rule.staleness == Staleness::Project)
        {
            self.update_project_activity(&mut item, cancellation);
        }
        if cancellation.is_cancelled() {
            return;
        }
        match measured.map(Ok).unwrap_or_else(|| {
            let split = budget.is_none().then_some(&self.sizing_split);
            walk::measure_profiled(&item.path, cancellation, self.profile, split)
        }) {
            Ok(bytes) => item.bytes = bytes,
            Err(_) if budget.is_some() && cancellation.is_cancelled() => return,
            Err(error) => {
                self.warn(&item.path, format!("Incomplete size: {error}"));
                return;
            }
        }
        if cancellation.is_cancelled() {
            return;
        }
        if budget.is_some() {
            let mut found = item.clone();
            found.bytes = Bytes(0);
            (self.emit)(ScanEvent::Found(found));
        }
        if let Ok(mut items) = self.items.lock() {
            items.insert(item.path.clone(), item.clone());
        }
        (self.emit)(ScanEvent::Sized(item));
    }

    fn walk(&self, directory: &Path, device: u64, bulk: bool, depth: Option<usize>) {
        if self.done_discovering()
            || (depth.is_some() && quick::worktree(directory))
            || (cfg!(target_os = "macos")
                && (directory.starts_with(&self.simulator_storage)
                    || directory.starts_with("/Library/Developer/CoreSimulator")))
        {
            return;
        }
        if self.matched.lock().is_ok_and(|m| m.contains(directory)) {
            return;
        }
        let base = if directory.starts_with(&self.options.home) {
            &self.options.home
        } else {
            &self.options.root
        };
        if self.previous.is_some()
            && directory
                .strip_prefix(base)
                .is_ok_and(|relative| (1..=3).contains(&relative.components().take(4).count()))
        {
            if let Ok(mut branches) = self.branches.lock() {
                branches.insert(directory.to_owned());
            }
            if let Some((previous, branch)) = self
                .previous
                .and_then(|previous| Some((previous, previous.branch(directory)?)))
            {
                self.profile.entries(6, 1);
                if let Ok(mut pins) = self.pins.lock() {
                    pins.extend(branch.pins.iter().cloned());
                }
                // Retain pins on branch replay, including branches without cleanup candidates.
                if let (Ok(mut branches), Ok(mut pins)) =
                    (self.branches.lock(), self.pin_paths.lock())
                {
                    // Keep deeper checkpoints available if a later edit invalidates this parent.
                    for (path, nested) in previous
                        .branches
                        .range(directory.to_owned()..)
                        .take_while(|(path, _)| path.starts_with(directory))
                    {
                        branches.insert(path.clone());
                        if !nested.pins.is_empty() {
                            pins.insert(path.clone(), nested.pins.clone());
                        }
                    }
                }
                for cached in &branch.items {
                    let mut item = cached.clone();
                    if item.tier == Tier::Rebuild {
                        item.stale = item.activity.is_some_and(|time| {
                            self.options.now.saturating_sub(time)
                                >= u64::from(self.options.stale_days) * DAY
                        });
                    }
                    if self.reserve(&item) {
                        let mut provisional = item.clone();
                        provisional.bytes = Bytes(0);
                        provisional.stale = false;
                        (self.emit)(ScanEvent::Found(provisional));
                        if let Ok(mut items) = self.items.lock() {
                            items.insert(item.path.clone(), item.clone());
                        }
                        (self.emit)(ScanEvent::Sized(item));
                    }
                }
                return;
            }
        }
        let discovery = self.profile.span(0, directory);
        let Some(entries) = self.discovery_entries(directory, device, bulk) else {
            return;
        };
        let mut siblings = Vec::new();
        if entries.iter().any(|entry| {
            matches!(entry.kind, Ok(EntryKind::Directory))
                && entry
                    .name
                    .to_str()
                    .is_some_and(|name| self.project_outputs.contains(name))
        }) {
            siblings.extend(entries.iter().filter_map(|entry| match entry.kind {
                Ok(EntryKind::File) => Some(entry.name.to_string_lossy().into_owned()),
                Ok(EntryKind::Directory)
                    if entry.name.to_string_lossy().ends_with(".xcodeproj") =>
                {
                    Some(entry.name.to_string_lossy().into_owned())
                }
                _ => None,
            }));
        }
        self.profile.entries(0, entries.len() as u64);
        drop(discovery);
        if self.options.external_tools
            && directory != self.options.root
            && entries
                .iter()
                .any(|entry| entry.name == ".git" && matches!(entry.kind, Ok(EntryKind::File)))
            && fs::symlink_metadata(directory.join(".git")).is_ok_and(|m| m.is_file())
        {
            let _span = self.profile.span(7, directory);
            match managed::worktree_profiled(
                directory,
                self.cancellation,
                self.profile,
                Some(&self.worktree_merges),
            ) {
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
        let temporary = self.options.temporary.as_deref() == Some(directory);
        let scan_files = temporary || self.file_parents.contains(directory);
        entries.par_iter().for_each(|entry| {
            if self.done_discovering() {
                return;
            }
            let Some(name) = entry.name.to_str() else {
                self.warn(
                    directory,
                    format!("Kept non-UTF-8 filename: {:?}", entry.name),
                );
                return;
            };
            let kind = match &entry.kind {
                Ok(kind) => *kind,
                Err(error) => {
                    self.warn(&directory.join(&entry.name), error);
                    return;
                }
            };
            let pin_file = matches!(name, "rust-toolchain" | "rust-toolchain.toml");
            if kind == EntryKind::Other
                || (temporary && name.starts_with("rdisk-probe-"))
                || (kind == EntryKind::File
                    && !scan_files
                    && !pin_file
                    && !name.ends_with(".jsonl"))
            {
                return;
            }
            let path = directory.join(name);
            if path == self.toolchain_storage
                || recovery_item(&self.options.home, &path)
                || (kind == EntryKind::File
                    && !scan_files
                    && !pin_file
                    && path
                        .strip_prefix(&self.options.home)
                        .ok()
                        .and_then(rdisk_rules::transcript)
                        .is_none())
            {
                return;
            }
            let (kind, entry_identity) = if let Some(entry_identity) = entry.identity {
                (kind, entry_identity)
            } else {
                let _discovery = self.profile.span(0, &path);
                self.profile.entries(4, 1);
                match fs::symlink_metadata(&path) {
                    Ok(metadata) => {
                        let entry_identity = identity(&metadata);
                        if metadata.file_type().is_symlink() || entry_identity.device != device {
                            return;
                        }
                        (EntryKind::from(metadata.file_type()), entry_identity)
                    }
                    Err(error) => {
                        self.warn(&path, error);
                        return;
                    }
                }
            };
            if kind == EntryKind::File
                && pin_file
                && let Ok(mut pins) = self.pins.lock()
            {
                let pin = managed::toolchain_pin(&path);
                pins.insert(pin.clone());
                if let Ok(mut paths) = self.pin_paths.lock() {
                    paths.insert(path.clone(), BTreeSet::from([pin]));
                }
            }
            if let Some(item) = self.detect(
                &path,
                kind == EntryKind::Directory,
                entry_identity,
                &siblings,
            ) {
                if self.reserve(&item.item) {
                    if depth.is_none() {
                        (self.emit)(ScanEvent::Found(item.item.clone()));
                    }
                    self.size(item);
                }
            } else if kind == EntryKind::Directory && entry.name != ".git" && depth != Some(0) {
                self.walk(&path, device, bulk, depth.map(|remaining| remaining - 1));
            }
        });
    }

    fn discovery_entries(
        &self,
        directory: &Path,
        device: u64,
        bulk: bool,
    ) -> Option<Vec<DiscoveryEntry>> {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) => {
                self.warn(directory, error);
                return None;
            }
        };
        let limit = self.quick_deadline.map_or(usize::MAX, |_| quick::ENTRIES);
        let entries: Vec<_> = entries
            .take(limit)
            .take_while(|_| self.quick_deadline.is_none() || !self.done_discovering())
            .filter_map(|entry| match entry {
                Ok(entry) => Some(DiscoveryEntry {
                    name: entry.file_name(),
                    kind: entry.file_type().map(EntryKind::from),
                    identity: None,
                }),
                Err(error) => {
                    self.warn(directory, error);
                    None
                }
            })
            .collect();
        #[cfg(target_os = "macos")]
        if bulk && entries.len() >= 16 {
            let directories = entries
                .iter()
                .filter(|entry| matches!(entry.kind, Ok(EntryKind::Directory)))
                .count();
            // An extra enumeration pays off when it replaces enough directory stats.
            if directories >= 16
                && directories >= entries.len().div_ceil(2)
                && entries.iter().all(|entry| entry.kind.is_ok())
                && let Ok(discovered) = walk::bulk::discover(directory, device, self.cancellation)
            {
                self.profile.entries(10, discovered.len() as u64);
                return Some(discovered);
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (device, bulk);
        Some(entries)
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

/// Rechecks age eligibility from the live filesystem without trusting cached activity.
///
/// Manually selected active project outputs remain allowed. Outputs selected because
/// they were stale must still have known, old source activity at plan/run time.
///
/// # Errors
/// Returns fresh traversal errors or an error when the age policy no longer holds.
pub fn revalidate_age(options: &Options, item: &Item) -> io::Result<()> {
    let age = rdisk_rules::catalog()
        .iter()
        .find(|rule| rule.id == item.rule)
        .map(|rule| rule.staleness)
        .unwrap_or_else(|| match item.rule.as_str() {
            "os-temp" => Staleness::Untouched(3),
            "codex-transcript" | "claude-transcript" => Staleness::Untouched(30),
            _ => Staleness::None,
        });
    let cancellation = Cancellation::default();
    let eligible = match age {
        Staleness::Project if item.stale => item
            .path
            .parent()
            .map(|parent| project_activity(parent, &cancellation))
            .transpose()?
            .flatten()
            .is_some_and(|time| {
                options.now.saturating_sub(time) >= u64::from(options.stale_days) * DAY
            }),
        Staleness::Untouched(days) => walk::aged_measure(
            &item.path,
            &cancellation,
            item.rule == "os-temp",
            options.now,
            u64::from(days) * DAY,
            &profile::Profile::new(false),
        )?
        .is_some(),
        _ => true,
    };
    if eligible {
        Ok(())
    } else {
        Err(io::Error::other("Path is no longer stale. Scan again."))
    }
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

#[cfg(test)]
mod overlap_tests {
    use super::*;
    #[test]
    fn ordered_reservations_reject_both_overlap_directions_but_allow_siblings() {
        let mut matched = BTreeSet::new();
        for path in ["/a/project/target", "/a/project-2/target", "/b/cache"] {
            assert!(reserve_path(&mut matched, Path::new(path)));
        }
        for path in [
            "/a/project/target",
            "/a/project",
            "/a/project/target/debug",
            "/a",
            "/",
        ] {
            assert!(!reserve_path(&mut matched, Path::new(path)));
        }
        assert!(reserve_path(
            &mut matched,
            Path::new("/a/project/target-other")
        ));
    }
}
