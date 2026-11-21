//! Filesystem-free disk cleaner views: application snapshots in, typed intents out.

mod glyph;
mod icon_cache;
mod matrix;
mod modal;
mod presentation;
mod theme;
mod view;
pub use theme::Theme;
pub use view::DiskView;

use rdisk_model::{
    CleanPlan, CleanReport, Item, Machine, MapSnapshot, ScanMode, Selection, Skipped, Volume,
};
use std::{collections::BTreeMap, path::PathBuf};

/// Observable application phase. Empty and failed scans retain usable navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// A disk is selected and waiting for an explicit scan.
    #[default]
    Idle,
    /// A completed, selectable scan.
    Ready,
    /// Incremental results are arriving.
    Scanning,
    /// A previously confirmed plan is executing.
    Cleaning,
    /// A cleanup or Undo operation completed.
    Cleaned,
    /// A service request failed.
    Failed,
}

/// Disk inventory for a local or remote machine.
#[derive(Clone, Debug)]
pub struct Host {
    /// Host identity and SSH destination.
    pub machine: Machine,
    /// Current mounted-volume snapshot.
    pub volumes: Vec<Volume>,
}

/// An owned, cheap-to-consume presentation snapshot; no handles or IO live here.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// Connected machine inventories, keyed by identity.
    pub hosts: BTreeMap<String, Host>,
    /// Host currently owning the main pane.
    pub host: String,
    /// Selected mount or explicitly selected scan root.
    pub root: PathBuf,
    /// Main-pane title.
    pub disk_name: String,
    /// Current operation.
    pub phase: Phase,
    /// Scope of the current scan and its results.
    pub scan_mode: ScanMode,
    /// Latest allocation snapshot for the selected disk.
    pub map: Option<std::sync::Arc<MapSnapshot>>,
    /// Whether an explicit map operation is active.
    pub map_running: bool,
    /// Percentage of volume used bytes measured so far.
    pub map_percent: u64,
    /// Most recent disk map error.
    pub map_error: Option<String>,
    /// Non-blocking warnings reported during the map.
    pub map_warnings: Vec<Skipped>,
    /// Most recently reported path during an active scan.
    pub scan_path: Option<PathBuf>,
    /// Timestamp of the latest successful scan for this root.
    pub scan_finished_at: Option<std::time::SystemTime>,
    /// Deduplicated live items.
    pub items: Vec<Item>,
    /// Authoritative selection for this scan.
    pub selection: Selection,
    /// Reviewable pending plan, invalidated by any selection change.
    pub plan: Option<CleanPlan>,
    /// Last cleanup report.
    pub report: Option<CleanReport>,
    /// Category currently executing a confirmed plan.
    pub cleaning: Option<rdisk_model::Category>,
    /// Saved journal entries remain reachable after relaunch or a new scan.
    pub undo_available: bool,
    /// Non-blocking permission and traversal warnings.
    pub warnings: Vec<Skipped>,
    /// Last request error or operation status.
    pub message: String,
    /// Whether to show the inline macOS Full Disk Access action.
    pub needs_disk_access: bool,
}

impl State {
    /// Busy operations disable mutations; cancellation remains available.
    pub fn busy(&self) -> bool {
        self.map_running || matches!(self.phase, Phase::Scanning | Phase::Cleaning)
    }
}

/// User requests handled by the application, never by filesystem code in the view.
#[derive(Clone, Debug)]
pub enum Intent {
    /// Resolve small native icons for currently rendered local item identifiers.
    LoadIcons(Vec<String>),
    /// Open a disk without starting a scan.
    OpenDisk {
        /// Host identity.
        host: String,
        /// Mounted volume or explicit root.
        root: PathBuf,
        /// Disk label.
        name: String,
    },
    /// Start a fresh scan of the selected disk.
    Scan {
        /// Host identity.
        host: String,
        /// Mounted volume or explicit root.
        root: PathBuf,
        /// Disk label.
        name: String,
        /// Coverage requested by the user.
        mode: ScanMode,
    },
    /// Measure the selected disk.
    Map,
    /// Reveal a path from the current local map.
    RevealMap(PathBuf),
    /// Set a known set of item identifiers.
    Select {
        /// Item identifiers.
        ids: Vec<String>,
        /// Desired checked state.
        on: bool,
    },
    /// Generate the exact dry-run plan.
    Plan {
        /// Session-excluded items to deselect before requesting the plan.
        excluded: Vec<String>,
    },
    /// Reveal a current local scan item in Finder.
    Reveal(String),
    /// Execute a reviewed plan token.
    Clean(String),
    /// Clear the pending confirmation.
    DismissPlan,
    /// Restore journalled Trash entries.
    Undo,
    /// Cancel the running scan.
    Cancel,
    /// Connect or upload an agent, then enumerate its volumes.
    Connect(String),
    /// Open the OS Full Disk Access preferences.
    AllowDiskAccess,
}
