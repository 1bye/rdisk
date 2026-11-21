//! Portable disk-cleaning contracts shared by the desktop app and SSH agent.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt, path::PathBuf};

/// A count of bytes, using decimal units when displayed.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct Bytes(pub u64);

impl fmt::Display for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (scale, unit) = if self.0 >= 1_000_000_000 {
            (1_000_000_000., "GB")
        } else if self.0 >= 1_000_000 {
            (1_000_000., "MB")
        } else if self.0 >= 1_000 {
            (1_000., "KB")
        } else {
            (1., "B")
        };
        write!(f, "{:.1} {unit}", self.0 as f64 / scale)
    }
}

/// The host owning a set of mounted volumes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Machine {
    /// Stable local name or SSH configuration alias.
    pub id: String,
    /// Human-readable sidebar heading.
    pub name: String,
    /// An SSH destination; absence means this machine.
    pub ssh: Option<String>,
}

/// Storage medium, including devices whose rotation status is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum VolumeKind {
    /// Solid-state media.
    Ssd,
    /// Rotating media.
    Hdd,
    /// A remotely mounted filesystem.
    Network,
    /// The OS did not identify the medium.
    Unknown,
}

/// An owned snapshot of one mounted filesystem.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Volume {
    /// Mount path; unique within its machine.
    pub mount: PathBuf,
    /// Display name reported by the operating system.
    pub name: String,
    /// Storage medium.
    pub kind: VolumeKind,
    /// Total filesystem capacity.
    pub capacity: Bytes,
    /// Space available to this user.
    pub free: Bytes,
    /// Whether the device can be removed.
    pub removable: bool,
    /// Whether the device is attached externally.
    pub external: bool,
}

/// Exclusive ownership categories, in cell-bar order.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub enum Category {
    /// Rebuildable project and toolchain output.
    Developer,
    /// Downloaded dependencies and package-manager caches.
    PackageCaches,
    /// AI tool diagnostics, history and models.
    AgentSessions,
    /// Recreated application caches.
    AppCaches,
    /// Application logs and crash reports.
    Logs,
    /// Installers, downloads and backups needing review.
    Installers,
    /// Old temporary files and Trash contents.
    TemporaryFiles,
}

impl Category {
    /// Fixed visual order; every item belongs to exactly one entry.
    pub const ALL: [Self; 7] = [
        Self::Developer,
        Self::PackageCaches,
        Self::AgentSessions,
        Self::AppCaches,
        Self::Logs,
        Self::Installers,
        Self::TemporaryFiles,
    ];

    /// Short display label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Developer => "Developer",
            Self::PackageCaches => "Package caches",
            Self::AgentSessions => "Agent sessions",
            Self::AppCaches => "App caches",
            Self::Logs => "Logs",
            Self::Installers => "Installers",
            Self::TemporaryFiles => "Temporary files",
        }
    }

    /// Light-theme category color, encoded as RGB.
    pub fn color(self) -> u32 {
        match self {
            Self::Developer => 0x7C5CFA,
            Self::PackageCaches => 0xFF6B3D,
            Self::AgentSessions => 0x12B886,
            Self::AppCaches => 0x3B82F6,
            Self::Logs => 0xF5B700,
            Self::Installers => 0xF0509A,
            Self::TemporaryFiles => 0x22B8CF,
        }
    }

    /// Vendored Kubai asset basename.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Developer => "file-code",
            Self::PackageCaches => "cube",
            Self::AgentSessions => "sparkles",
            Self::AppCaches => "layers",
            Self::Logs => "file",
            Self::Installers => "download",
            Self::TemporaryFiles => "hourglass",
        }
    }
}

/// Recovery effort; history and user data always require explicit review.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Tier {
    /// Recreated automatically.
    Safe,
    /// Requires a build or download.
    Rebuild,
    /// May contain irreplaceable user data.
    Review,
}

/// Closed set of permitted tool-owned cleanup operations. Never arbitrary shell code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Tool {
    /// uv's supported cache cleanup.
    Uv,
    /// Prune unreferenced pnpm store entries.
    Pnpm,
    /// Unused Docker objects, excluding volumes.
    Docker,
    /// Simulators whose runtime is unavailable.
    Simulators(String),
    /// One explicitly identified rustup toolchain.
    Rustup(String),
    /// Remove a clean, merged worktree through Git.
    Worktree,
}

/// The operation available for a scan result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum CleanAction {
    /// Inventory only. This item cannot appear in a clean plan.
    Inspect,
    /// Move the matched path to the user's Trash.
    Trash,
    /// Run the tool's supported cleaner; this operation cannot be undone.
    Tool(Tool),
}

/// Identity pinned during scan and checked again before moving a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Identity {
    /// Unix device number.
    pub device: u64,
    /// Unix inode number.
    pub inode: u64,
    /// Last-change timestamp in nanoseconds.
    pub changed_ns: i128,
}

/// A storage category reported by Docker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DockerStorage {
    /// Image layers stored by the engine.
    Images,
    /// Container writable layers.
    Containers,
    /// Docker-managed local volumes.
    LocalVolumes,
    /// Build cache reported by the engine.
    BuildCache,
}

impl DockerStorage {
    /// Label for the Docker storage breakdown.
    pub fn label(self) -> &'static str {
        match self {
            Self::Images => "Images",
            Self::Containers => "Containers",
            Self::LocalVolumes => "Local volumes",
            Self::BuildCache => "Build cache",
        }
    }
}

/// Read-only usage reported by Docker for one storage category.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DockerUsage {
    /// Storage category.
    pub storage: DockerStorage,
    /// Engine-reported bytes, which can include data shared with other categories.
    pub bytes: Option<Bytes>,
    /// Number reported by the engine, when available.
    pub total: Option<u64>,
    /// Active count reported by the engine, when available.
    pub active: Option<u64>,
}

/// A single matched subtree or file, never an overlapping parent/child pair.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Item {
    /// Stable, lossless identifier within the scan.
    pub id: String,
    /// Catalog rule responsible for this item.
    pub rule: String,
    /// Absolute path that accounts for this result.
    pub path: PathBuf,
    /// Project or application name.
    pub name: String,
    /// Exclusive category ownership.
    pub category: Category,
    /// Recovery risk.
    pub tier: Tier,
    /// Allocated bytes attributed to this item.
    pub bytes: Bytes,
    /// Latest source/commit activity, as Unix seconds. None means unknown.
    pub activity: Option<u64>,
    /// Whether the rule's age requirement is satisfied.
    pub stale: bool,
    /// How the user can recreate the affected data.
    pub regenerate: String,
    /// Catalog-authorized operation.
    pub action: CleanAction,
    /// Filesystem identity recorded by the scanner.
    pub identity: Identity,
    /// Docker-reported usage, separate from the row's cleanup estimate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub docker_usage: Vec<DockerUsage>,
}

impl Item {
    /// Whether the catalog allows this item to be selected for cleanup.
    pub fn cleanable(&self) -> bool {
        self.action != CleanAction::Inspect
    }

    /// Review items are never selected by automatic cleaning.
    pub fn preselected(&self) -> bool {
        self.cleanable() && (self.tier == Tier::Safe || (self.tier == Tier::Rebuild && self.stale))
    }
}

/// Selected item identifiers. Selection is independent of expanded UI rows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Selection(pub BTreeSet<String>);

impl Selection {
    /// Preserves choices during refresh, dropping automatic selection when activity changes.
    pub fn reconciled(&self, previous: &[Item], current: &[Item]) -> Self {
        Self(
            current
                .iter()
                .filter(|item| item.cleanable())
                .filter(|item| {
                    match previous
                        .iter()
                        .find(|old| old.id == item.id && old.identity == item.identity)
                    {
                        Some(old) => {
                            self.0.contains(&item.id) && (!old.preselected() || item.preselected())
                        }
                        None => item.preselected(),
                    }
                })
                .map(|item| item.id.clone())
                .collect(),
        )
    }

    /// Starts a selection using the catalog's conservative defaults.
    pub fn automatic(items: &[Item]) -> Self {
        Self(
            items
                .iter()
                .filter(|i| i.preselected())
                .map(|i| i.id.clone())
                .collect(),
        )
    }

    /// Total estimated reclaimable bytes for existing selected items.
    pub fn bytes(&self, items: &[Item]) -> Bytes {
        Bytes(
            items
                .iter()
                .filter(|i| i.cleanable() && self.0.contains(&i.id))
                .fold(0u64, |n, i| n.saturating_add(i.bytes.0)),
        )
    }
}

/// An immutable server-issued plan; execution accepts its identifier, never caller paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CleanPlan {
    /// Unpredictable, single-use approval token.
    pub id: String,
    /// Canonical scan boundary.
    pub root: PathBuf,
    /// Exact items approved at planning time.
    pub items: Vec<Item>,
    /// Selected paths excluded by validation before approval.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<Skipped>,
    /// Estimated unique bytes; moving to Trash retains disk usage until emptied.
    pub bytes: Bytes,
}

/// A skipped item and an actionable reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Skipped {
    /// Path that was left untouched.
    pub path: PathBuf,
    /// Why the operation was rejected or failed.
    pub reason: String,
}

/// Outcome of a clean operation, preserving truthful Trash semantics.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CleanReport {
    /// True when this report describes Undo rather than a clean operation.
    pub restored: bool,
    /// Estimated bytes moved to Trash; not yet freed from the volume.
    pub trashed: Bytes,
    /// Net available-space increase observed while tool cleaners ran.
    pub freed: Bytes,
    /// Paths successfully handled.
    pub completed: Vec<PathBuf>,
    /// Items left in place, including in-use paths.
    pub skipped: Vec<Skipped>,
    /// Whether at least one Trash entry is journalled for Undo.
    pub undo_available: bool,
}

/// Streaming scan protocol. A completed scan replaces any cached snapshot.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum ScanEvent {
    /// A previously persisted, untrusted snapshot for immediate display.
    Cached(Vec<Item>),
    /// A new live scan starts; cached entries must be discarded.
    Started {
        /// Canonical boundary.
        root: PathBuf,
    },
    /// A rule matched; sizing may still be pending.
    Found(Item),
    /// Replaces the complete item after sizing.
    Sized(Item),
    /// A readable portion was skipped; scanning continues elsewhere.
    Warning(Skipped),
    /// Live scan finished successfully.
    Finished {
        /// Elapsed wall time.
        elapsed_ms: u64,
        /// Number of matched items.
        items: usize,
    },
    /// Cooperative cancellation completed.
    Cancelled,
}

/// One entry in the bounded disk map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MapNode {
    /// A basename, or the label of an aggregate bucket.
    pub name: String,
    /// Entry type and navigation semantics.
    pub kind: MapKind,
    /// Allocated bytes, including descendants.
    pub bytes: Bytes,
    /// Number of distinct regular files measured here.
    pub files: u64,
    /// Latest modification time in Unix seconds.
    pub modified: i64,
    /// Largest children in descending size order, followed by an optional bucket.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<MapNode>,
}

/// Type of a disk map entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MapKind {
    /// A real directory.
    Directory,
    /// A regular file.
    File,
    /// Omitted immediate entries.
    More(u64),
}

/// A display snapshot and its measurement progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MapSnapshot {
    /// Physical, canonical root on the measured device.
    pub root: PathBuf,
    /// Largest entries measured so far.
    pub tree: MapNode,
    /// Bytes measured, including reused observations.
    pub measured: Bytes,
    /// Capacity minus available bytes at admission.
    pub used: Bytes,
    /// Whether the traversal reached the end.
    pub complete: bool,
    /// Whether the tree was loaded before checking for changes.
    pub cached: bool,
}

/// Live updates for an explicitly requested map.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum MapEvent {
    /// The latest bounded tree.
    Snapshot(MapSnapshot),
    /// A directory or entry could not be inspected.
    Warning(Skipped),
    /// Cooperative cancellation completed.
    Cancelled,
}

/// Versioned newline-delimited request protocol; one request per JSON line.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "command",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Request {
    /// Negotiate the protocol before sending operations.
    Hello,
    /// Enumerate mounted filesystems.
    Volumes,
    /// Scan a canonical local root with a configurable age threshold.
    Scan {
        /// Scan boundary.
        root: PathBuf,
        /// Project inactivity threshold.
        stale_days: u32,
    },
    /// Scan known cache and project locations and finish with a selectable subset.
    QuickScan {
        /// Scan boundary.
        root: PathBuf,
        /// Project inactivity threshold.
        stale_days: u32,
    },
    /// Measure allocated space on one filesystem.
    Map {
        /// Directory or mounted volume to map.
        root: PathBuf,
    },
    /// Refresh the current scan only when native changes or reconciliation require it.
    Refresh,
    /// Retrieve current scan results.
    Results,
    /// Set selection for known item identifiers.
    Selection {
        /// Existing item identifiers.
        ids: Vec<String>,
        /// Select or deselect.
        on: bool,
    },
    /// Issue a dry-run plan for the current selection.
    Plan,
    /// Execute a previously issued, single-use plan.
    Clean {
        /// Token from Plan on this connection.
        plan_id: String,
    },
    /// Restore the last journalled Trash entries.
    Undo,
    /// Signal the active scan or map out of band on a streaming transport.
    ///
    /// The interrupted operation sends its own terminal response.
    Cancel,
}

/// Responses stream until Ready or Error terminates an operation.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "response", content = "data", rename_all = "snake_case")]
pub enum Response {
    /// Protocol version and binary version.
    Hello {
        /// Wire protocol revision.
        protocol: u32,
        /// Application release version.
        version: String,
        /// Whether a previous clean has recoverable Trash entries.
        #[serde(default)]
        undo_available: bool,
    },
    /// Scan update.
    Scan(ScanEvent),
    /// Disk map update.
    Map(MapEvent),
    /// A fragment of a map snapshot exceeding the transport frame limit.
    MapFragment {
        /// UTF-8 fragment of one serialized map update.
        text: String,
        /// Whether the fragment completes the update.
        last: bool,
    },
    /// Volume inventory.
    Volumes(Vec<Volume>),
    /// Current complete items.
    Results(Vec<Item>),
    /// Dry run, including exact paths and actions.
    Plan(CleanPlan),
    /// Completed clean or undo.
    Clean(CleanReport),
    /// The exact item currently being cleaned or skipped.
    Progress {
        /// Current plan path.
        path: PathBuf,
    },
    /// Human-readable failure; nothing is implicitly retried.
    Error(String),
    /// Terminal success marker for one operation.
    Ready,
}

/// Current wire protocol revision. Incompatible peers must refuse operations.
pub const PROTOCOL_VERSION: u32 = 5;

/// Scope of an explicitly requested scan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScanMode {
    /// A bounded pass through known cache paths and common developer folders.
    Quick,
    /// Full traversal and managed inventory.
    #[default]
    Deep,
}
