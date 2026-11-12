//! Headless protocol session shared by the agent binary and desktop command service.

use rdisk_clean::{Cleaner, InUse};
use rdisk_model::{Item, PROTOCOL_VERSION, Request, Response, Selection};
use rdisk_scan::{Cancellation, Options};
use std::{fs, io, path::PathBuf};

/// One client's authoritative live scan, selection, pending plan, and undo journal.
#[derive(Debug)]
pub struct Session {
    options: Options,
    items: Vec<Item>,
    selection: Selection,
    cleaner: Cleaner,
}

impl Session {
    /// Opens a session with explicit home/state/Trash paths and no scan side effects.
    ///
    /// # Errors
    /// Returns home admission or existing journal decoding errors.
    pub fn new(home: PathBuf, state: PathBuf, trash: PathBuf) -> io::Result<Self> {
        let home = fs::canonicalize(home)?;
        let options = Options::new(home.clone(), home);
        Ok(Self {
            options,
            items: Vec::new(),
            selection: Selection::default(),
            cleaner: Cleaner::new(state.join("undo.json"), trash)?,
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

    /// Reports recoverable Trash moves before a new scan or clean operation starts.
    pub fn undo_available(&self) -> bool {
        self.cleaner.undo_available()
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
        emit: &(impl Fn(Response) + Sync),
    ) -> io::Result<()> {
        match request {
            Request::Hello => emit(Response::Hello {
                protocol: PROTOCOL_VERSION,
                version: env!("CARGO_PKG_VERSION").into(),
                undo_available: self.undo_available(),
            }),
            Request::Volumes => emit(Response::Volumes(rdisk_volumes::list()?)),
            Request::Scan { root, stale_days } => {
                if stale_days == 0 || stale_days > 36_500 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "stale_days must be between 1 and 36500",
                    ));
                }
                self.cleaner.invalidate();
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
                let items = rdisk_scan::scan(&self.options, cancellation, |event| {
                    emit(Response::Scan(event))
                })?;
                if !cancellation.is_cancelled() {
                    self.selection = Selection::automatic(&items);
                    self.items = items;
                }
                emit(Response::Results(self.items.clone()));
            }
            Request::Results => emit(Response::Results(self.items.clone())),
            Request::Selection { ids, on } => {
                if ids.iter().any(|id| !self.items.iter().any(|i| &i.id == id)) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "unknown item identifier",
                    ));
                }
                self.cleaner.invalidate();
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
                emit(Response::Clean(self.cleaner.undo()?));
                self.items.clear();
                self.selection = Selection::default();
            }
            Request::Cancel => cancellation.cancel(),
        }
        Ok(())
    }
}
