//! Single-use clean plans, conservative in-use protection, and durable Trash undo.

mod journal;
mod tools;
pub use journal::{Journal, TrashEntry};

use rdisk_model::{Bytes, CleanAction, CleanPlan, CleanReport, Item, Selection, Skipped};
use rdisk_rules::{Detector, Rule};
use rdisk_scan::{Cancellation, Options};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    ops::Bound::{Excluded, Unbounded},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

/// The status prefix for a denied macOS Trash operation.
pub const MACOS_TRASH_ACCESS_DENIED: &str = "macOS blocked access to Trash.";

const TRASH_BATCH_SIZE: usize = 32;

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
                let unique_paths: BTreeSet<_> = output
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
                    .collect();
                let paths = unique_paths
                    .into_iter()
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
}

fn user_id() -> String {
    // SAFETY: geteuid has no pointer or lifetime preconditions.
    unsafe { libc::geteuid() }.to_string()
}

/// Scan context captured with a persisted plan so a later process can revalidate it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanContext {
    /// Canonical scan boundary recorded in the plan.
    pub root: PathBuf,
    /// Canonical user home used by catalog rule validation.
    pub home: PathBuf,
    /// Project inactivity threshold in days.
    pub stale_days: u32,
    /// Explicit shared CARGO_TARGET_DIR captured at plan time.
    pub cargo_target: Option<PathBuf>,
    /// OS temporary directory captured at plan time.
    pub temporary: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct StoredPlan {
    plan: CleanPlan,
    context: PlanContext,
}

/// Owns one pending plan and a durable undo journal. Callers cannot execute arbitrary paths.
#[derive(Debug)]
pub struct Cleaner {
    pending: Option<CleanPlan>,
    journal: Journal,
    plan_file: Option<PathBuf>,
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
            plan_file: None,
        })
    }

    /// Persists issued plans at `path` so a separate process can claim and run them.
    ///
    /// Claims are atomic renames, so a plan id stays single-use across processes.
    ///
    /// # Errors
    /// Rejects relative paths or parents that cannot be resolved.
    pub fn set_plan_file(&mut self, path: PathBuf) -> io::Result<()> {
        self.plan_file = Some(journal::resolve_parent(&path)?);
        Ok(())
    }

    /// Drops the pending plan and its persisted copy after a scan or selection change.
    ///
    /// # Errors
    /// Returns plan-file removal failures; the in-memory plan is always dropped.
    pub fn invalidate(&mut self) -> io::Result<()> {
        self.pending = None;
        self.remove_plan_file()
    }

    /// Claims the persisted plan issued for `plan_id` and returns the context needed to run it.
    ///
    /// The claim is an atomic rename, so two processes cannot adopt the same plan.
    /// The caller must still pass `plan_id` to [`Cleaner::run`], which revalidates
    /// every approved path immediately before acting on it.
    ///
    /// # Errors
    /// Rejects unconfigured persistence, missing, corrupt, mismatched, or consumed plans.
    pub fn load_plan(&mut self, plan_id: &str) -> io::Result<PlanContext> {
        let Some(path) = self.plan_file.clone() else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "plan persistence is not configured",
            ));
        };
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unknown plan id; issue a new plan first",
                ));
            }
            Err(error) => return Err(error),
        };
        let stored: StoredPlan = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if stored.plan.id != plan_id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "plan id does not match the pending plan",
            ));
        }
        let claim = path.with_file_name(format!(".claim-{}", Uuid::new_v4()));
        match fs::rename(&path, &claim) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "plan was already consumed",
                ));
            }
            Err(error) => return Err(error),
        }
        if fs::read(&claim)? != bytes {
            let _ = fs::rename(&claim, &path);
            return Err(io::Error::other("plan changed while loading; try again"));
        }
        fs::remove_file(&claim)?;
        self.pending = Some(stored.plan);
        Ok(stored.context)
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
        self.clear_pending()?;
        let root = fs::canonicalize(&options.root)?;
        let known_ids: BTreeSet<_> = items.iter().map(|item| item.id.as_str()).collect();
        if selection
            .0
            .iter()
            .any(|id| !known_ids.contains(id.as_str()))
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
        let mut paths = BTreeMap::<&Path, usize>::new();
        for item in &selected {
            *paths.entry(&item.path).or_default() += 1;
        }
        let options = normalized_options(options, root.clone())?;
        let rules = rdisk_rules::catalog();
        let mut eligible = Vec::new();
        let mut skipped = Vec::new();
        for item in selected {
            let validation = (|| {
                if self.journal.protects(&item.path) {
                    return Err(io::Error::other(
                        "path contains rdisk recovery state or Trash",
                    ));
                }
                validate(&options, &rules, item)?;
                // A planned ancestor must never move a path reported as skipped.
                let path = item.path.as_path();
                if paths.get(path).is_some_and(|count| *count > 1)
                    || path
                        .ancestors()
                        .skip(1)
                        .any(|ancestor| paths.contains_key(ancestor))
                    || paths
                        .range::<Path, _>((Excluded(path), Unbounded))
                        .next()
                        .is_some_and(|(next, _)| next.starts_with(path))
                {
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
        let context = PlanContext {
            root: plan.root.clone(),
            home: options.home.clone(),
            stale_days: options.stale_days,
            cargo_target: options.cargo_target.clone(),
            temporary: options.temporary.clone(),
        };
        self.store_plan(context, &plan)?;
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
        self.remove_plan_file()?;
        if fs::canonicalize(&options.root)? != plan.root {
            return Err(io::Error::other("scan boundary changed"));
        }
        let options = normalized_options(options, plan.root)?;
        let rules = rdisk_rules::catalog();
        let open_paths: Result<BTreeSet<&Path>, &str> = match in_use {
            InUse::Paths(paths) => Ok(paths.iter().map(PathBuf::as_path).collect()),
            InUse::Unavailable(reason) => Err(reason),
        };
        self.journal.prepare()?;
        let mut report = CleanReport {
            skipped: plan.skipped,
            ..CleanReport::default()
        };
        // Reserve bounded groups before any move, then revalidate each item immediately before it is used.
        let mut discarded = false;
        for batch in plan.items.chunks(TRASH_BATCH_SIZE) {
            let reservations = if open_paths.is_ok() {
                self.journal
                    .reserve_trash(batch)
                    .unwrap_or_else(|_| vec![None; batch.len()])
            } else {
                vec![None; batch.len()]
            };
            for (item, reservation) in batch.iter().zip(&reservations) {
                progress(&item.path);
                let validation = (|| -> io::Result<()> {
                    validate(&options, &rules, item)?;
                    if open_paths
                        .as_ref()
                        .map_err(|reason| io::Error::other(*reason))?
                        .range::<Path, _>((
                            std::ops::Bound::Included(item.path.as_path()),
                            Unbounded,
                        ))
                        .next()
                        .is_some_and(|open| open.starts_with(&item.path))
                    {
                        return Err(io::Error::other("skipped, in use by a running process"));
                    }
                    Ok(())
                })();
                if validation.is_err()
                    && let Some(entry) = reservation
                {
                    discarded |= self.journal.discard_reservation(entry);
                }
                let result = validation.and_then(|()| {
                    match &item.action {
                        CleanAction::Inspect => {
                            return Err(io::Error::other("read-only inventory item"));
                        }
                        CleanAction::Trash => {
                            let bytes = self.journal.trash(
                                &item.path,
                                item.identity,
                                reservation.as_ref(),
                            )?;
                            report.trashed.0 = report.trashed.0.saturating_add(bytes.0);
                        }
                        CleanAction::Tool(tool) => {
                            // Check the entire subtree before running the tool.
                            rdisk_scan::measure(&item.path, &Cancellation::default())?;
                            let freed = tools::run(tool, &item.path, &options)?;
                            report.freed.0 = report.freed.0.saturating_add(freed.0);
                        }
                    }
                    report.completed.push(item.path.clone());
                    Ok(())
                });
                if let Err(error) = result {
                    report.skipped.push(Skipped {
                        path: item.path.clone(),
                        reason: error.to_string(),
                    });
                }
            }
        }
        if discarded {
            self.journal.save()?;
        }
        report.undo_available = self.journal.has_entries();
        Ok(report)
    }

    /// Restores journalled entries without overwriting recreated output.
    ///
    /// # Errors
    /// Returns journal persistence errors; path conflicts are reported as skipped.
    pub fn undo(&mut self) -> io::Result<CleanReport> {
        self.clear_pending()?;
        self.journal.undo()
    }

    fn clear_pending(&mut self) -> io::Result<()> {
        self.pending = None;
        self.remove_plan_file()
    }

    fn remove_plan_file(&self) -> io::Result<()> {
        if let Some(path) = &self.plan_file
            && let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
        Ok(())
    }

    fn store_plan(&self, context: PlanContext, plan: &CleanPlan) -> io::Result<()> {
        let Some(path) = &self.plan_file else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
        let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(&StoredPlan {
            plan: plan.clone(),
            context,
        })?)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        if let Some(parent) = path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    }
}

fn normalized_options(options: &Options, root: PathBuf) -> io::Result<Options> {
    Ok(Options {
        root,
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
    })
}

fn validate(options: &Options, rules: &[Rule], item: &Item) -> io::Result<()> {
    if !item.cleanable() {
        return Err(io::Error::other("read-only inventory item"));
    }
    if item.path == options.root
        || fs::canonicalize(&options.root)? != options.root
        || !rdisk_scan::safe_ancestry(&options.root, &item.path)
    {
        return Err(io::Error::other(
            "Path is missing, inaccessible, or has unsafe ancestry. Scan again.",
        ));
    }
    let m = fs::symlink_metadata(&item.path)?;
    if rdisk_scan::identity(&m) != item.identity {
        return Err(io::Error::other("Path changed since scanning. Scan again."));
    }
    let relative = item.path.strip_prefix(&options.home).ok();
    let rule = rules
        .iter()
        .find(|rule| rule.id == item.rule && rule.action == item.action && rule.tier == item.tier);
    let matches_rule = if let Some(rule) = rule {
        if matches!(rule.detector, Detector::Project { .. }) {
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
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            item.path
                .strip_prefix(&options.root)
                .is_ok_and(|path| rule.matches(path, &siblings, m.is_dir()))
        } else {
            relative.is_some_and(|path| rule.matches(path, &[], m.is_dir()))
        }
    } else {
        false
    };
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
    if !matches_rule && !special && !managed {
        return Err(io::Error::other("path is no longer authorized by its rule"));
    }
    rdisk_scan::revalidate_age(options, item)?;
    Ok(())
}
