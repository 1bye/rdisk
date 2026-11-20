//! Optional scan-phase wall-time accounting; concurrent worker times are additive.

use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

const PHASES: [&str; 22] = [
    "discovery_io",
    "classification",
    "overlap",
    "source_walk",
    "git_log",
    "age_walk",
    "size_walk",
    "worktree",
    "toolchains",
    "simulators",
    "docker",
    "watch_setup",
    "index_commit",
    "cache_write",
    "worktree_head",
    "worktree_common_dir",
    "worktree_merged_branches",
    "worktree_upstream",
    "worktree_status",
    "worktree_size",
    "worktree_activity",
    "filesystem_scan",
];

pub(crate) enum WorktreePhase {
    Head = 14,
    CommonDir,
    MergedBranches,
    Upstream,
    Status,
    Size,
    Activity,
}

#[derive(Debug)]
pub(crate) struct Profile {
    enabled: bool,
    started: Instant,
    nanos: [AtomicU64; PHASES.len()],
    calls: [AtomicU64; PHASES.len()],
    entries: [AtomicU64; 12],
    slowest: Mutex<Vec<SlowOperation>>,
    status: Mutex<&'static str>,
}

#[derive(Debug, Serialize)]
struct SlowOperation {
    phase: &'static str,
    path: String,
    started_ms: f64,
    elapsed_ms: f64,
}

pub(crate) struct Span<'a> {
    profile: &'a Profile,
    phase: usize,
    path: &'a Path,
    started: Option<Instant>,
}

impl Profile {
    pub fn new(enabled: bool) -> Self {
        Self::with_started(enabled, Instant::now())
    }

    pub fn with_started(enabled: bool, started: Instant) -> Self {
        Self {
            enabled,
            started,
            nanos: std::array::from_fn(|_| AtomicU64::new(0)),
            calls: std::array::from_fn(|_| AtomicU64::new(0)),
            entries: std::array::from_fn(|_| AtomicU64::new(0)),
            slowest: Mutex::new(Vec::new()),
            status: Mutex::new("failed"),
        }
    }

    pub fn duration(&self, phase: usize, elapsed: std::time::Duration) {
        if self.enabled {
            self.nanos[phase].fetch_add(
                elapsed.as_nanos().min(u128::from(u64::MAX)) as u64,
                Ordering::Relaxed,
            );
            self.calls[phase].fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn span<'a>(&'a self, phase: usize, path: &'a Path) -> Span<'a> {
        Span {
            profile: self,
            phase,
            path,
            started: self.enabled.then(Instant::now),
        }
    }

    pub fn entries(&self, phase: usize, count: u64) {
        if self.enabled {
            self.entries[phase].fetch_add(count, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    pub fn entry_count(&self, phase: usize) -> u64 {
        self.entries[phase].load(Ordering::Relaxed)
    }

    pub fn finish(&self, status: &'static str) {
        if let Ok(mut current) = self.status.lock() {
            *current = status;
        }
    }
}

impl Drop for Span<'_> {
    fn drop(&mut self) {
        let Some(started) = self.started else {
            return;
        };
        let elapsed = started.elapsed();
        let nanos = elapsed.as_nanos().min(u128::from(u64::MAX)) as u64;
        self.profile.nanos[self.phase].fetch_add(nanos, Ordering::Relaxed);
        self.profile.calls[self.phase].fetch_add(1, Ordering::Relaxed);
        if elapsed.as_millis() >= 10
            && let Ok(mut slowest) = self.profile.slowest.lock()
        {
            slowest.push(SlowOperation {
                phase: PHASES[self.phase],
                path: self.path.display().to_string(),
                started_ms: started.duration_since(self.profile.started).as_secs_f64() * 1000.,
                elapsed_ms: elapsed.as_secs_f64() * 1000.,
            });
            slowest.sort_by(|a, b| b.elapsed_ms.total_cmp(&a.elapsed_ms));
            slowest.truncate(12);
        }
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        if !self.enabled {
            return;
        }
        #[derive(Serialize)]
        struct Metric {
            worker_ms: f64,
            calls: u64,
        }
        let phases: BTreeMap<_, _> = PHASES
            .iter()
            .enumerate()
            .map(|(i, name)| {
                (
                    *name,
                    Metric {
                        worker_ms: self.nanos[i].load(Ordering::Relaxed) as f64 / 1e6,
                        calls: self.calls[i].load(Ordering::Relaxed),
                    },
                )
            })
            .collect();
        let entries: BTreeMap<_, _> = [
            "discovery",
            "size",
            "source",
            "age",
            "discovery_metadata",
            "hardlink_records",
            "reused_branches",
            "reused_sizes",
            "git_status",
            "bulk_size",
            "bulk_discovery",
            "worktree_merge_cache_hits",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name, self.entries[i].load(Ordering::Relaxed)))
        .collect();
        let report = serde_json::json!({"wall_ms":self.started.elapsed().as_secs_f64()*1000.,"status":*self.status.lock().unwrap_or_else(|p|p.into_inner()),"phases":phases,"entries":entries,"slowest":*self.slowest.lock().unwrap_or_else(|p|p.into_inner())});
        eprintln!("RDISK_PROFILE {report}");
    }
}
