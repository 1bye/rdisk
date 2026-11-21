//! Connection-owned observations. Disk snapshots remain display-only after restart.

use crate::{Cancellation, Options, scan_with};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rdisk_model::{Identity, Item, ScanEvent};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

// Even apparently healthy native watches can lose events (network mounts, suspended hosts).
const RECONCILE: Duration = Duration::from_secs(300);
const MAX_DIRTY: usize = 4096;

#[derive(Default, Debug)]
struct Changes {
    paths: HashSet<PathBuf>,
    git_changed: bool,
    lost: bool,
    reason: Option<String>,
    cache: Option<PathBuf>,
    temporary: Option<PathBuf>,
}

impl Changes {
    fn record(&mut self, event: notify::Result<Event>) {
        let event = match event {
            Ok(mut event) if !event.need_rescan() && !event.paths.is_empty() => {
                event.paths.retain(|path| {
                    let cache = self.cache.as_ref().is_some_and(|cache| {
                        path == cache
                            || (path.parent() == cache.parent()
                                && (path.file_name().is_some_and(crate::map::is_cache_file)
                                    || path
                                        .file_name()
                                        .and_then(|name| name.to_str())
                                        .is_some_and(|name| {
                                            name.starts_with(".rdisk-scan-cache-")
                                        })))
                    });
                    let probe = self
                        .temporary
                        .as_ref()
                        .and_then(|root| path.strip_prefix(root).ok())
                        .and_then(|relative| relative.components().next())
                        .is_some_and(|part| {
                            part.as_os_str()
                                .to_str()
                                .is_some_and(|name| name.starts_with("rdisk-probe-"))
                        });
                    !cache && !probe
                });
                if event.paths.is_empty() {
                    return;
                }
                Ok(event)
            }
            event => event,
        };
        match event {
            Ok(event) if matches!(event.kind, EventKind::Access(_)) => {}
            Ok(event)
                if !event.need_rescan()
                    && !event.paths.is_empty()
                    && matches!(
                        event.kind,
                        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                    ) =>
            {
                for path in event.paths {
                    self.git_changed |= path.components().any(|part| part.as_os_str() == ".git");
                    self.paths.insert(path);
                }
                while self.paths.len() > MAX_DIRTY {
                    // Preserve invalidation coverage during build storms by widening scopes.
                    // Only an actual watcher gap invalidates the complete observation set.
                    self.paths = std::mem::take(&mut self.paths)
                        .into_iter()
                        .map(|path| path.parent().unwrap_or(&path).to_owned())
                        .collect();
                }
            }
            event => {
                self.lost = true;
                if self.reason.is_none() {
                    self.reason = Some(format!("{event:?}"));
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Branch {
    pub items: Vec<Item>,
    pub pins: BTreeSet<String>,
}

#[derive(Default, Debug)]
pub(crate) struct Observations {
    pub branches: BTreeMap<PathBuf, Branch>,
    pub items: BTreeMap<PathBuf, Item>,
    pub dirty: BTreeSet<PathBuf>,
    pub covered: BTreeSet<PathBuf>,
    pub project_reuse: bool,
    pub git_changed: bool,
}

impl Observations {
    pub fn covered(&self, path: &Path) -> bool {
        path.ancestors().any(|parent| self.covered.contains(parent))
    }

    pub fn changed(&self, path: &Path) -> bool {
        crate::contains_overlap(&self.dirty, path)
    }

    pub fn current_item(&self, path: &Path, identity: Identity) -> Option<&Item> {
        if !self.covered(path) || self.changed(path) {
            return None;
        }
        self.items
            .get(path)
            .filter(|item| item.identity == identity)
    }

    pub fn branch(&self, path: &Path) -> Option<&Branch> {
        let branch = self.branches.get(path)?;
        if !self.covered(path)
            || self.changed(path)
            || branch.items.iter().any(|item| {
                item.rule == "os-temp"
                    || (!self.project_reuse && item.tier == rdisk_model::Tier::Rebuild)
                    || (self.git_changed && item.tier == rdisk_model::Tier::Rebuild)
                    || item.activity.is_some()
                        && (item
                            .path
                            .parent()
                            .is_some_and(|parent| self.changed(parent))
                            || self.git_changed)
            })
        {
            return None;
        }
        Some(branch)
    }
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Owns native filesystem watches and reusable scan observations for one connection.
///
/// Only observations covered continuously by a healthy watcher are reused. Errors,
/// cancellation, changed inputs, and periodic reconciliation discard the index.
/// This is a presentation accelerator; cleanup must independently revalidate data.
#[derive(Default)]
pub struct Scanner {
    watcher: Option<RecommendedWatcher>,
    watch_attempt: Option<Instant>,
    covered: BTreeSet<PathBuf>,
    partial: bool,
    changes: Arc<Mutex<Changes>>,
    key: String,
    reconciled: Option<Instant>,
    clock: Option<u64>,
    observations: Observations,
}

impl std::fmt::Debug for Scanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scanner")
            .field("watching", &self.watcher.is_some())
            .field("branches", &self.observations.branches.len())
            .finish_non_exhaustive()
    }
}

impl Scanner {
    /// Discards live observations after cleanup, undo, or a known watcher gap.
    pub fn invalidate(&mut self) {
        self.observations = Observations::default();
        self.reconciled = None;
        self.clock = None;
    }

    /// Whether native events or the reconciliation deadline require a refresh.
    pub fn needs_refresh(&self) -> bool {
        // A cancelled or invalidated inventory requires an explicit Scan. Pending
        // native events must not silently restart work the user just cancelled.
        if self.reconciled.is_none() {
            return false;
        }
        self.reconciled
            .is_some_and(|time| time.elapsed() >= RECONCILE)
            || self
                .changes
                .lock()
                .is_ok_and(|changes| changes.lost || !changes.paths.is_empty())
    }

    /// Scans with the same events as [`crate::scan`], reusing unaffected branches.
    ///
    /// Watch setup is included in caller-visible latency. A failed watch falls back
    /// to a complete scan. No persistent snapshot is admitted as a live observation.
    ///
    /// # Errors
    /// Returns scan admission, traversal setup, or worker-pool errors.
    pub fn scan(
        &mut self,
        options: &Options,
        cancellation: &Cancellation,
        emit: impl Fn(ScanEvent) + Sync,
    ) -> io::Result<Vec<Item>> {
        let started = Instant::now();
        // Create owned cache storage before installing watches, so its parent
        // creation cannot become a user-data invalidation event.
        if let Some(parent) = options.cache.as_ref().and_then(|path| path.parent()) {
            use std::os::unix::fs::DirBuilderExt;
            let _ = std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent);
        }
        let key = format!(
            "{:?}",
            (
                &options.root,
                &options.home,
                &options.search_roots,
                &options.cargo_target,
                &options.temporary,
                &options.cache,
                options.stale_days,
                options.external_tools
            )
        );
        let mut configured = false;
        if key != self.key
            || (self.watcher.is_none()
                && self
                    .watch_attempt
                    .is_none_or(|time| time.elapsed() >= RECONCILE))
            || (self.partial
                && self
                    .watch_attempt
                    .is_some_and(|time| time.elapsed() >= RECONCILE))
        {
            configured = true;
            self.invalidate();
            self.watcher = None;
            self.covered.clear();
            self.partial = false;
            self.key = key;
            self.watch_attempt = Some(Instant::now());
            let cache = options.cache.as_ref().and_then(|path| {
                Some(
                    std::fs::canonicalize(path.parent()?)
                        .ok()?
                        .join(path.file_name()?),
                )
            });
            self.changes = Arc::new(Mutex::new(Changes {
                cache,
                temporary: options.temporary.clone(),
                ..Changes::default()
            }));
            let changes = Arc::clone(&self.changes);
            let watcher = RecommendedWatcher::new(
                move |event| {
                    if let Ok(mut changes) = changes.lock() {
                        changes.record(event);
                    }
                },
                Config::default().with_follow_symlinks(false),
            );
            let mut watch_error = None;
            if let Ok(mut watcher) = watcher {
                let roots = if options.search_roots.is_empty() {
                    vec![options.root.clone()]
                } else {
                    options.search_roots.clone()
                };
                #[cfg(not(target_os = "linux"))]
                {
                    let admitted = roots.iter().all(|root| {
                        if !crate::safe_ancestry(&options.root, root) {
                            return false;
                        }
                        match watcher.watch(root, RecursiveMode::Recursive) {
                            Ok(()) => true,
                            Err(error) => {
                                watch_error = Some(error.to_string());
                                false
                            }
                        }
                    });
                    if admitted {
                        self.covered.extend(roots.iter().cloned());
                        self.watcher = Some(watcher);
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    // A single enormous registration blocks inotify's event loop long
                    // enough to overflow its own OPEN events. Small requests let it drain.
                    self.partial = true;
                    for root in &roots {
                        if crate::safe_ancestry(&options.root, root) {
                            let _ = watch_scopes(
                                &mut watcher,
                                root,
                                6,
                                &mut self.covered,
                                &mut watch_error,
                                cancellation,
                            );
                        }
                    }
                    if !self.covered.is_empty() {
                        self.watcher = Some(watcher);
                    }
                }
            } else if let Err(error) = watcher {
                watch_error = Some(error.to_string());
            }
            if let Some(reason) = watch_error {
                emit(ScanEvent::Warning(rdisk_model::Skipped {
                    path: options.root.clone(),
                    reason: format!(
                        "Live filesystem watch limited; uncovered folders use fresh scans: {reason}"
                    ),
                }));
            }
        }
        let changes = self
            .changes
            .lock()
            .map(|mut changes| {
                let pending = std::mem::take(&mut *changes);
                changes.cache = pending.cache.clone();
                changes.temporary = pending.temporary.clone();
                pending
            })
            .unwrap_or(Changes {
                lost: true,
                reason: Some("watch state poisoned".into()),
                ..Changes::default()
            });
        let topology: Vec<_> = if self.partial {
            changes
                .paths
                .iter()
                .filter(|path| {
                    (self.covered.contains(*path) && !path.is_dir())
                        || (std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
                            && self.covered.iter().any(|scope| overlaps(scope, path)))
                })
                .collect()
        } else {
            Vec::new()
        };
        if self.partial && !changes.lost && !topology.is_empty() && !configured {
            self.watcher = None;
            self.watch_attempt = None;
            self.invalidate();
            return self.scan(options, cancellation, emit);
        }
        if self.partial && !topology.is_empty() {
            // notify can fail to add newly created inotify subdirectories at the
            // host's watch limit without reporting an error. Re-admit their scopes
            // explicitly. Changes during setup remain uncovered until reconciliation.
            self.covered
                .retain(|scope| !topology.iter().any(|path| overlaps(scope, path)));
        }
        if changes.lost {
            self.watcher = None;
            self.covered.clear();
            self.watch_attempt = None;
        }
        let full = self.watcher.is_none()
            || changes.lost
            || self.clock.is_some_and(|clock| {
                options.now < clock || options.now - clock >= RECONCILE.as_secs()
            })
            || self
                .reconciled
                .is_none_or(|time| time.elapsed() >= RECONCILE);
        if full {
            self.observations = Observations::default();
        }
        if options.profile {
            eprintln!(
                "RDISK_INDEX {}",
                serde_json::json!({
                    "mode":if full { "full" } else { "incremental" },
                    "watching":self.watcher.is_some(), "partial":self.partial, "covered_scopes":self.covered.len(), "lost_events":changes.lost, "lost_reason":changes.reason,
                    "dirty_paths":changes.paths.len(), "cached_branches":self.observations.branches.len(),
                    "dirty_sample":changes.paths.iter().take(8).collect::<Vec<_>>(),
                    "cached_items":self.observations.items.len(),
                })
            );
        }
        self.observations.dirty = changes.paths.into_iter().collect();
        self.observations.git_changed = changes.git_changed;
        self.observations.covered = self.covered.clone();
        self.observations.project_reuse = self
            .covered
            .iter()
            .any(|path| options.home.starts_with(path));
        let result = scan_with(
            options,
            cancellation,
            emit,
            self.watcher.as_ref().map(|_| &mut self.observations),
            started,
            None,
        );
        if cancellation.is_cancelled() || result.is_err() {
            self.invalidate();
        } else if full {
            self.reconciled = Some(Instant::now());
            self.clock = Some(options.now.saturating_add(started.elapsed().as_secs()));
            if self.watcher.is_none() {
                self.observations = Observations::default();
            }
        }
        result
    }
}

/// Register complete independent scopes, retaining parent watches for new names.
#[cfg(target_os = "linux")]
fn watch_scopes(
    watcher: &mut RecommendedWatcher,
    path: &Path,
    depth: usize,
    covered: &mut BTreeSet<PathBuf>,
    error: &mut Option<String>,
    cancellation: &Cancellation,
) -> bool {
    if cancellation.is_cancelled() {
        return false;
    }
    let mode = if depth == 0 {
        RecursiveMode::Recursive
    } else {
        RecursiveMode::NonRecursive
    };
    if let Err(reason) = watcher.watch(path, mode) {
        if error.is_none() {
            *error = Some(reason.to_string());
        }
        let _ = watcher.unwatch(path);
        return false;
    }
    if depth == 0 {
        covered.insert(path.to_owned());
        return true;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    let mut complete = true;
    for entry in entries {
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                if !watch_scopes(
                    watcher,
                    &entry.path(),
                    depth - 1,
                    covered,
                    error,
                    cancellation,
                ) {
                    complete = false;
                }
            }
            Ok(_) => {}
            Err(_) => complete = false,
        }
    }
    if complete {
        covered.insert(path.to_owned());
    }
    complete
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_and_errors_discard_proof() {
        let mut changes = Changes::default();
        changes.record(Ok(
            Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)
        ));
        assert!(changes.lost);
        let mut changes = Changes::default();
        changes.record(Err(notify::Error::generic("watch lost")));
        assert!(changes.lost);
    }

    #[test]
    fn build_event_storms_widen_scopes_without_losing_coverage() {
        let mut changes = Changes::default();
        for n in 0..20_000 {
            changes.record(Ok(Event::new(EventKind::Create(
                notify::event::CreateKind::File,
            ))
            .add_path(PathBuf::from(format!("/home/repo/target/debug/deps/{n}")))));
        }
        assert!(!changes.lost);
        assert!(changes.paths.len() <= MAX_DIRTY);
        assert!(
            changes
                .paths
                .iter()
                .any(|path| Path::new("/home/repo/target/debug/deps/19999").starts_with(path))
        );
    }

    #[test]
    fn stored_branches_require_complete_watch_coverage() {
        let watched = PathBuf::from("/home/projects/watched");
        let uncovered = PathBuf::from("/home/projects/uncovered");
        let mut observations = Observations::default();
        observations.covered.insert(watched.clone());
        for path in [&watched, &uncovered] {
            observations.branches.insert(
                path.clone(),
                Branch {
                    items: vec![],
                    pins: BTreeSet::new(),
                },
            );
        }
        assert!(observations.branch(&watched).is_some());
        assert!(observations.branch(&uncovered).is_none());
        observations.dirty.insert(watched.join("src/nested/file"));
        assert!(observations.branch(&watched).is_none());
    }

    #[test]
    fn shallow_replay_retains_checkpoints_and_matches_fresh_scans() {
        use std::fs;

        let home = tempfile::tempdir().expect("fixture");
        let root = fs::canonicalize(home.path()).expect("canonical root");
        let a = root.join("workspace/group/a");
        let b = root.join("archive/group/b");
        let new = root.join("archive/group/new");
        let seed = |project: &Path| {
            fs::create_dir_all(project.join("target")).expect("output");
            fs::write(project.join("Cargo.toml"), b"[package]").expect("manifest");
            fs::write(project.join("target/output"), b"fixture").expect("output file");
        };
        seed(&a);
        seed(&b);
        fs::write(b.join("rust-toolchain"), b"fixture-toolchain").expect("project pin");
        let options = Options::new(root.clone(), root.clone());
        let cancel = Cancellation::default();
        let mut observations = Observations {
            covered: BTreeSet::from([root.clone()]),
            project_reuse: true,
            ..Default::default()
        };
        let refresh = |observations: &mut Observations, paths: Vec<PathBuf>| {
            observations.dirty = paths.into_iter().collect();
            let current = scan_with(
                &options,
                &cancel,
                |_| {},
                Some(observations),
                Instant::now(),
                None,
            )
            .expect("incremental scan");
            assert_eq!(
                current,
                crate::scan(&options, &cancel, |_| {}).expect("fresh scan")
            );
            current
        };
        assert_eq!(refresh(&mut observations, vec![]).len(), 2);
        fs::write(a.join("target/output"), vec![1; 65536]).expect("grow output");
        assert_eq!(
            refresh(&mut observations, vec![a.join("target/output")]).len(),
            2
        );
        assert!(observations.branches[&b].pins.contains("fixture-toolchain"));
        fs::rename(&b, &new).expect("rename project");
        refresh(&mut observations, vec![b.clone(), new.clone()]);
        fs::remove_dir_all(&new).expect("delete project");
        assert_eq!(refresh(&mut observations, vec![new.clone()]).len(), 1);
        seed(&new);
        assert_eq!(refresh(&mut observations, vec![new]).len(), 2);
    }

    #[test]
    fn lost_watch_forces_a_fresh_inventory() {
        use std::fs;

        let home = tempfile::tempdir().expect("fixture");
        let root = fs::canonicalize(home.path()).expect("canonical root");
        let options = Options::new(root.clone(), root.clone());
        let cancel = Cancellation::default();
        let mut scanner = Scanner::default();
        assert!(
            scanner
                .scan(&options, &cancel, |_| {})
                .expect("first scan")
                .is_empty()
        );
        fs::create_dir_all(root.join("a/b/repo/target")).expect("output");
        fs::write(root.join("a/b/repo/Cargo.toml"), b"[package]").expect("manifest");
        scanner
            .changes
            .lock()
            .expect("changes")
            .record(Err(notify::Error::generic("watch gap")));
        let items = scanner
            .scan(&options, &cancel, |_| {})
            .expect("reconciliation");
        assert_eq!(
            items,
            crate::scan(&options, &cancel, |_| {}).expect("fresh scan")
        );
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn owned_cache_and_probe_writes_do_not_trigger_refreshes() {
        let mut changes = Changes {
            cache: Some("/home/state/scan.json".into()),
            temporary: Some("/tmp".into()),
            ..Changes::default()
        };
        for path in [
            "/home/state/scan.json",
            "/home/state/.rdisk-scan-cache-random",
            "/tmp/rdisk-probe-random",
            "/tmp/rdisk-probe-random/stdout",
        ] {
            changes.record(Ok(Event::new(EventKind::Modify(
                notify::event::ModifyKind::Any,
            ))
            .add_path(path.into())));
        }
        assert!(changes.paths.is_empty());
        assert!(!changes.lost);
        changes.record(Ok(Event::new(EventKind::Create(
            notify::event::CreateKind::File,
        ))
        .add_path("/home/state/user-file".into())));
        assert_eq!(changes.paths.len(), 1);
    }

    #[test]
    fn pending_events_do_not_restart_a_cancelled_inventory() {
        let mut scanner = Scanner::default();
        scanner
            .changes
            .lock()
            .expect("changes")
            .paths
            .insert("/home/source".into());
        assert!(!scanner.needs_refresh());
        scanner.reconciled = Some(Instant::now());
        assert!(scanner.needs_refresh());
        scanner.invalidate();
        assert!(!scanner.needs_refresh());
    }
}
