//! Headless protocol session shared by the agent binary and desktop command service.

use rdisk_clean::{Cleaner, InUse};
use rdisk_model::{Item, PROTOCOL_VERSION, Request, Response, ScanEvent, Selection};
use rdisk_scan::{Cancellation, Options};
use std::{fs, io, path::PathBuf};

/// One client's authoritative live scan, selection, pending plan, and undo journal.
#[derive(Debug)]
pub struct Session {
    options: Options,
    items: Vec<Item>,
    selection: Selection,
    cleaner: Cleaner,
    scanner: rdisk_scan::Scanner,
}

impl Session {
    /// Opens a session with explicit home/state/Trash paths and no scan side effects.
    ///
    /// # Errors
    /// Returns home admission or existing journal decoding errors.
    pub fn new(home: PathBuf, state: PathBuf, trash: PathBuf) -> io::Result<Self> {
        let home = fs::canonicalize(home)?;
        let options = Options::new(home.clone(), home);
        let mut cleaner = Cleaner::new(state.join("undo.json"), trash)?;
        cleaner.set_plan_file(state.join("plan.json"))?;
        Ok(Self {
            options,
            items: Vec::new(),
            selection: Selection::default(),
            scanner: rdisk_scan::Scanner::default(),
            cleaner,
        })
    }

    /// Configures optional, explicit scanner paths at the application boundary.
    pub fn configure(
        &mut self,
        cache: Option<PathBuf>,
        cargo_target: Option<PathBuf>,
        temporary: Option<PathBuf>,
    ) {
        self.options.cache = cache;
        self.options.cargo_target = cargo_target;
        self.options.temporary = temporary;
    }

    /// Enables read-only tool probes for an actual user session, after fixture paths are resolved.
    pub fn enable_tool_probes(&mut self) {
        self.options.external_tools = true;
    }

    /// Sets an explicit worker limit for headless profiling and disk-specific scheduling.
    pub fn set_scan_workers(&mut self, workers: usize) {
        self.options.workers = Some(workers);
    }

    /// Emits scanner phase measurements on stderr without changing the wire protocol.
    pub fn enable_profiling(&mut self) {
        self.options.profile = true;
    }

    /// Reports recoverable Trash moves before a new scan or clean operation starts.
    pub fn undo_available(&self) -> bool {
        self.cleaner.undo_available()
    }

    /// Claims the persisted plan for `plan_id` and restores the scan context needed to run it.
    ///
    /// # Errors
    /// Rejects unknown, mismatched, or already-consumed plan ids.
    pub fn adopt_plan(&mut self, plan_id: &str) -> io::Result<()> {
        let context = self.cleaner.load_plan(plan_id)?;
        self.options.root = context.root;
        self.options.home = context.home;
        self.options.stale_days = context.stale_days;
        self.options.cargo_target = context.cargo_target;
        self.options.temporary = context.temporary;
        self.options.now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Ok(())
    }

    /// Dispatches one request, streaming updates and ending with Ready or Error.
    ///
    /// Execution is blocking; desktop callers use Rake's worker executor. The emit
    /// callback may apply backpressure. Cancellation is checked by scan workers.
    pub fn handle(
        &mut self,
        request: Request,
        cancellation: &Cancellation,
        emit: impl Fn(Response) + Sync,
    ) {
        let result = self.dispatch(request, cancellation, &emit);
        match result {
            Ok(()) => emit(Response::Ready),
            Err(error) => emit(Response::Error(error.to_string())),
        }
    }

    fn dispatch(
        &mut self,
        request: Request,
        cancellation: &Cancellation,
        emit: &(dyn Fn(Response) + Sync),
    ) -> io::Result<()> {
        self.options.now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        match request {
            Request::Hello => emit(Response::Hello {
                protocol: PROTOCOL_VERSION,
                version: env!("CARGO_PKG_VERSION").into(),
                undo_available: self.undo_available(),
            }),
            Request::Volumes => emit(Response::Volumes(rdisk_volumes::list()?)),
            Request::Scan {
                ref root,
                stale_days,
            }
            | Request::QuickScan {
                ref root,
                stale_days,
            } => {
                if stale_days == 0 || stale_days > 36_500 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "stale_days must be between 1 and 36500",
                    ));
                }
                self.cleaner.invalidate()?;
                self.items.clear();
                self.selection = Selection::default();
                self.options.root = fs::canonicalize(root)?;
                self.options.stale_days = stale_days;
                self.options.search_roots.clear();
                if self.options.home.starts_with(&self.options.root)
                    && self.options.home != self.options.root
                {
                    self.options.search_roots.push(self.options.home.clone());
                    if let Some(temporary) = self
                        .options
                        .temporary
                        .as_ref()
                        .and_then(|path| fs::canonicalize(path).ok())
                        && temporary.starts_with(&self.options.root)
                    {
                        self.options.temporary = Some(temporary.clone());
                        self.options.search_roots.push(temporary);
                    }
                }
                self.options.now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let events = |event| emit(Response::Scan(event));
                let items = if matches!(request, Request::QuickScan { .. }) {
                    self.scanner.invalidate();
                    rdisk_scan::quick_scan(&self.options, cancellation, events)
                } else {
                    self.scanner.scan(&self.options, cancellation, events)
                }?;
                if !cancellation.is_cancelled() {
                    self.selection = Selection::automatic(&items);
                    self.items = items;
                }
                emit(Response::Results(self.items.clone()));
            }
            Request::Map { root } => {
                let options = Options {
                    root,
                    ..self.options.clone()
                };
                rdisk_scan::map(&options, cancellation, |event| emit(Response::Map(event)))?;
            }
            Request::Refresh => {
                if !self.scanner.needs_refresh() {
                    return Ok(());
                }
                let started = std::time::Instant::now();
                emit(Response::Scan(ScanEvent::Started {
                    root: self.options.root.clone(),
                }));
                let items = self.scanner.scan(&self.options, cancellation, |event| {
                    if matches!(event, ScanEvent::Warning(_)) {
                        emit(Response::Scan(event));
                    }
                })?;
                if cancellation.is_cancelled() {
                    emit(Response::Scan(ScanEvent::Cancelled));
                    return Ok(());
                }
                self.cleaner.invalidate()?;
                self.selection = self.selection.reconciled(&self.items, &items);
                self.items = items;
                emit(Response::Results(self.items.clone()));
                emit(Response::Scan(ScanEvent::Finished {
                    elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                    items: self.items.len(),
                }));
            }
            Request::Results => emit(Response::Results(self.items.clone())),
            Request::Selection { ids, on } => {
                if ids
                    .iter()
                    .any(|id| !self.items.iter().any(|i| &i.id == id && i.cleanable()))
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "unknown or read-only item identifier",
                    ));
                }
                self.cleaner.invalidate()?;
                for id in ids {
                    if on {
                        self.selection.0.insert(id);
                    } else {
                        self.selection.0.remove(&id);
                    }
                }
            }
            Request::Plan => emit(Response::Plan(self.cleaner.plan(
                &self.options,
                &self.items,
                &self.selection,
            )?)),
            Request::Clean { plan_id } => {
                self.scanner.invalidate();
                let guard = InUse::capture();
                let report = self.cleaner.run(&plan_id, &self.options, &guard, |path| {
                    emit(Response::Progress { path: path.into() })
                })?;
                self.items.retain(|i| !report.completed.contains(&i.path));
                self.selection
                    .0
                    .retain(|id| self.items.iter().any(|i| &i.id == id));
                emit(Response::Clean(report));
            }
            Request::Undo => {
                self.scanner.invalidate();
                emit(Response::Clean(self.cleaner.undo()?));
                self.items.clear();
                self.selection = Selection::default();
            }
            Request::Cancel => cancellation.cancel(),
        }
        Ok(())
    }
}
