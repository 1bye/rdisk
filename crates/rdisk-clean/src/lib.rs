//! Single-use clean plans, conservative in-use protection, and durable Trash undo.

mod journal;
mod tools;
pub use journal::{Journal, TrashEntry};

use rdisk_model::{Bytes, CleanAction, CleanPlan, CleanReport, Item, Selection, Skipped};
use rdisk_scan::{Cancellation, Options};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

/// The status prefix for a denied macOS Trash operation.
pub const MACOS_TRASH_ACCESS_DENIED: &str = "macOS blocked access to Trash.";

/// A captured list of open paths, or a guard failure that must prevent cleaning.
#[derive(Clone, Debug)]
pub enum InUse {
    /// Paths held by the user's running processes, including working directories.
    Paths(Vec<PathBuf>),
    /// The guard could not establish whether paths were in use.
    Unavailable(String),
}

impl InUse {
    /// Captures open paths with the system lsof, without running a shell.
    pub fn capture() -> Self {
        let output = Command::new("lsof")
            .args(["-n", "-P", "-F0n", "-u"])
            .arg(user_id())
            .output();
        match output {
            Ok(output) if output.status.success() => {
                use std::os::unix::ffi::OsStringExt;
                let paths = output
                    .stdout
                    .split(|b| *b == 0)
                    .filter_map(|field| {
                        let field = field.strip_prefix(b"\n").unwrap_or(field);
                        field.strip_prefix(b"n/").map(|name| {
                            let mut path = vec![b'/'];
                            path.extend_from_slice(name);
                            PathBuf::from(std::ffi::OsString::from_vec(path))
                        })
                    })
                    .map(|path| fs::canonicalize(&path).unwrap_or(path))
                    .collect();
                Self::Paths(paths)
            }
            Ok(output) => Self::Unavailable(format!(
                "in-use check failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Err(error) => Self::Unavailable(format!("cannot run lsof: {error}")),
        }
    }

    fn check(&self, path: &Path) -> io::Result<()> {
        match self {
            Self::Paths(paths) if paths.iter().any(|p| p.starts_with(path)) => {
                Err(io::Error::other("skipped, in use by a running process"))
            }
            Self::Paths(_) => Ok(()),
            Self::Unavailable(reason) => Err(io::Error::other(reason.clone())),
        }
    }
}

fn user_id() -> String {
    // SAFETY: geteuid has no pointer or lifetime preconditions.
    unsafe { libc::geteuid() }.to_string()
}

/// Owns one pending plan and a durable undo journal. Callers cannot execute arbitrary paths.
#[derive(Debug)]
pub struct Cleaner {
    pending: Option<CleanPlan>,
    journal: Journal,
}

impl Cleaner {
    /// Uses an explicit journal and Trash directory; tests pass temporary paths for both.
    ///
    /// # Errors
    /// Rejects unreadable, corrupt, or unsafe journal state.
    pub fn new(journal: PathBuf, trash: PathBuf) -> io::Result<Self> {
        Ok(Self {
            pending: None,
            journal: Journal::open(journal, trash)?,
        })
    }

    /// Invalidates any previous plan after a new scan or selection change.
    pub fn invalidate(&mut self) {
        self.pending = None;
    }

    /// Whether durable Trash entries can be restored, including after restarting the app.
    pub fn undo_available(&self) -> bool {
        self.journal.has_entries()
    }

    /// Creates a dry run without moving files or running cleanup tools.
    ///
    /// # Errors
    /// Rejects unknown IDs and inaccessible scan roots. Item failures are listed as skips.
    pub fn plan(
        &mut self,
        options: &Options,
        items: &[Item],
        selection: &Selection,
    ) -> io::Result<CleanPlan> {
        self.pending = None;
        let root = fs::canonicalize(&options.root)?;
        if selection
            .0
            .iter()
            .any(|id| !items.iter().any(|i| &i.id == id))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unknown item identifier",
            ));
        }
        let selected: Vec<_> = items
            .iter()
            .filter(|item| selection.0.contains(&item.id))
            .collect();
        let mut eligible = Vec::new();
        let mut skipped = Vec::new();
        for (index, &item) in selected.iter().enumerate() {
            let validation = (|| {
                if self.journal.protects(&item.path) {
                    return Err(io::Error::other(
                        "path contains rdisk recovery state or Trash",
                    ));
                }
                validate(options, item)?;
                // A planned ancestor must never move a path reported as skipped.
                if selected.iter().enumerate().any(|(other_index, other)| {
                    other_index != index
                        && (other.path.starts_with(&item.path)
                            || item.path.starts_with(&other.path))
                }) {
                    return Err(io::Error::other("overlapping clean paths"));
                }
                Ok(())
            })();
            match validation {
                Ok(()) => eligible.push(item.clone()),
                Err(error) => skipped.push(Skipped {
                    path: item.path.clone(),
                    reason: error.to_string(),
                }),
            }
        }
        let bytes = Bytes(
            eligible
                .iter()
                .fold(0u64, |n, i| n.saturating_add(i.bytes.0)),
        );
        let plan = CleanPlan {
            id: Uuid::new_v4().to_string(),
            root,
            items: eligible,
            skipped,
            bytes,
        };
        self.pending = Some(plan.clone());
        Ok(plan)
    }

    /// Consumes the exact approved plan, revalidating each item immediately before action.
    ///
    /// Individual failures become skipped entries. Moving to Trash is reversible and
    /// does not claim the space was already freed. Tool operations cannot be undone.
    ///
    /// # Errors
    /// Rejects missing or mismatched tokens and unsafe/unwritable journal state.
    pub fn run(
        &mut self,
        plan_id: &str,
        options: &Options,
        in_use: &InUse,
        progress: impl Fn(&Path),
    ) -> io::Result<CleanReport> {
        if self.pending.as_ref().is_none_or(|p| p.id != plan_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "clean.run requires the id from a prior clean.plan",
            ));
        }
        let plan = self
            .pending
            .take()
            .ok_or_else(|| io::Error::other("plan already consumed"))?;
        if fs::canonicalize(&options.root)? != plan.root {
            return Err(io::Error::other("scan boundary changed"));
        }
        self.journal.prepare()?;
        let mut report = CleanReport {
            skipped: plan.skipped,
            ..CleanReport::default()
        };
        for item in plan.items {
            progress(&item.path);
            let result = (|| -> io::Result<()> {
                validate(options, &item)?;
                in_use.check(&item.path)?;
                match &item.action {
                    CleanAction::Inspect => {
                        return Err(io::Error::other("read-only inventory item"));
                    }
                    CleanAction::Trash => {
                        let bytes = self.journal.trash(&item.path, item.identity)?;
                        report.trashed.0 = report.trashed.0.saturating_add(bytes.0);
                    }
                    CleanAction::Tool(tool) => {
                        // Check the entire subtree before running the tool.
                        rdisk_scan::measure(&item.path, &Cancellation::default())?;
                        let freed = tools::run(tool, &item.path, options)?;
                        report.freed.0 = report.freed.0.saturating_add(freed.0);
                    }
                }
                report.completed.push(item.path.clone());
                Ok(())
            })();
            if let Err(error) = result {
                report.skipped.push(Skipped {
                    path: item.path,
                    reason: error.to_string(),
                });
            }
        }
        report.undo_available = self.journal.has_entries();
        Ok(report)
    }

    /// Restores journalled entries without overwriting recreated output.
    ///
    /// # Errors
    /// Returns journal persistence errors; path conflicts are reported as skipped.
    pub fn undo(&mut self) -> io::Result<CleanReport> {
        self.pending = None;
        self.journal.undo()
    }
}

fn validate(options: &Options, item: &Item) -> io::Result<()> {
    if !item.cleanable() {
        return Err(io::Error::other("read-only inventory item"));
    }
    let normalized = Options {
        root: fs::canonicalize(&options.root)?,
        home: fs::canonicalize(&options.home)?,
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
    let options = &normalized;
    let root = fs::canonicalize(&options.root)?;
    if item.path == root || !rdisk_scan::safe_ancestry(&root, &item.path) {
        return Err(io::Error::other(
            "Path is missing, inaccessible, or has unsafe ancestry. Scan again.",
        ));
    }
    let m = fs::symlink_metadata(&item.path)?;
    if rdisk_scan::identity(&m) != item.identity {
        return Err(io::Error::other("Path changed since scanning. Scan again."));
    }
    let relative = item.path.strip_prefix(&options.home).ok();
    let siblings = item
        .path
        .parent()
        .map(fs::read_dir)
        .transpose()?
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| {
                kind.is_file()
                    || (kind.is_dir()
                        && entry.file_name().to_string_lossy().ends_with(".xcodeproj"))
            })
        })
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let rule = rdisk_rules::catalog().into_iter().find(|r| {
        r.id == item.rule
            && (if matches!(r.detector, rdisk_rules::Detector::Project { .. }) {
                item.path.strip_prefix(&options.root).ok()
            } else {
                relative
            })
            .is_some_and(|p| r.matches(p, &siblings, m.is_dir()))
            && r.action == item.action
            && r.tier == item.tier
    });
    let special = relative
        .and_then(rdisk_rules::transcript)
        .is_some_and(|id| {
            id == item.rule
                && item.tier == rdisk_model::Tier::Review
                && item.action == CleanAction::Trash
        })
        || (item.rule == "cargo-shared"
            && options.cargo_target.as_deref() == Some(&item.path)
            && item.action == CleanAction::Trash)
        || (item.rule == "os-temp"
            && options
                .temporary
                .as_ref()
                .is_some_and(|p| item.path.parent() == Some(p))
            && item.action == CleanAction::Trash);
    let managed = rdisk_rules::MANAGED
        .iter()
        .any(|rule| rule.id == item.rule && rule.tier == item.tier);
    if managed {
        rdisk_scan::managed::validate(options, item)?;
    }
    if rule.is_none() && !special && !managed {
        return Err(io::Error::other("path is no longer authorized by its rule"));
    }
    rdisk_scan::revalidate_age(options, item)?;
    Ok(())
}
