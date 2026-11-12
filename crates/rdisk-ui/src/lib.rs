//! Filesystem-free disk cleaner views: application snapshots in, typed intents out.

mod view;
pub use view::DiskView;

use rake::gpui;
use rdisk_model::{CleanPlan, CleanReport, Item, Machine, Selection, Skipped, Volume};
use std::{collections::BTreeMap, path::PathBuf};

/// Observable application phase. Empty and failed scans retain usable navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Initial volume discovery or a completed, selectable scan.
    #[default]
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

/// Sidebar data for a local or remote machine.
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
        matches!(self.phase, Phase::Scanning | Phase::Cleaning)
    }
}

/// User requests handled by the application, never by filesystem code in the view.
#[derive(Clone, Debug)]
pub enum Intent {
    /// Select a disk and start a fresh scan.
    Scan {
        /// Host identity.
        host: String,
        /// Mounted volume or explicit root.
        root: PathBuf,
        /// Sidebar label.
        name: String,
    },
    /// Set a known set of item identifiers.
    Select {
        /// Item identifiers.
        ids: Vec<String>,
        /// Desired checked state.
        on: bool,
    },
    /// Generate the exact dry-run plan.
    Plan,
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

/// Light theme tokens, installed through Rake's ambient theme helpers.
#[derive(Clone, rake::Theme)]
pub struct Theme {
    /// Main window surface.
    pub surface: gpui::Rgba,
    /// Sidebar surface.
    pub sidebar: gpui::Rgba,
    /// Expanded item surface.
    pub inset: gpui::Rgba,
    /// Main text.
    pub ink: gpui::Rgba,
    /// Secondary text.
    pub muted: gpui::Rgba,
    /// Dividers and selected-card borders.
    pub border: gpui::Rgba,
    /// The single primary action color.
    pub accent: gpui::Rgba,
}

rake::theme!(Theme);

impl Default for Theme {
    fn default() -> Self {
        Self {
            surface: gpui::rgb(0xFFFFFF),
            sidebar: gpui::rgb(0xF6F6F8),
            inset: gpui::rgb(0xFBFBFC),
            ink: gpui::rgb(0x242429),
            muted: gpui::rgb(0x777781),
            border: gpui::rgb(0xECECEF),
            accent: gpui::rgb(0x6D4ED8),
        }
    }
}
