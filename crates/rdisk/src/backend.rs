//! Application-owned local/SSH sessions and the presentation snapshot shared by commands.

use rdisk_agent::Session;
use rdisk_model::{Machine, Request, Response, ScanEvent, ScanMode, Selection};
use rdisk_remote::{Agents, Remote, Target};
use rdisk_scan::Cancellation;
use rdisk_ui::{Host, Phase, State};
use std::{
    collections::BTreeMap,
    fs, io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

enum Connection {
    Local(Box<Session>),
    Remote(Remote),
}

#[derive(Clone)]
pub(crate) struct Events {
    immediate: async_channel::Receiver<()>,
    scan: async_channel::Receiver<()>,
}

impl Events {
    pub(crate) async fn next<F: std::future::Future<Output = ()>>(
        &self,
        delay: impl FnOnce() -> F,
    ) -> Result<(), async_channel::RecvError> {
        use futures::{FutureExt, select_biased};

        select_biased! {
            event = self.immediate.recv().fuse() => event?,
            event = self.scan.recv().fuse() => {
                event?;
                select_biased! {
                    event = self.immediate.recv().fuse() => event?,
                    _ = delay().fuse() => {},
                }
            },
        }
        // The snapshot includes all queued scan changes, including an urgent flush.
        let _ = self.scan.try_recv();
        Ok(())
    }
}

pub(crate) struct Backend {
    connections: Mutex<BTreeMap<String, Connection>>,
    state: Mutex<State>,
    cancellation: Mutex<Cancellation>,
    remote_interrupt: Mutex<Option<rdisk_remote::Interrupt>>,
    notify: async_channel::Sender<()>,
    scan_notify: async_channel::Sender<()>,
    home: PathBuf,
    agents: Agents,
}

impl Backend {
    pub(crate) fn new(home: PathBuf) -> io::Result<(Arc<Self>, Events)> {
        let home = fs::canonicalize(home)?;
        let state_dir = home.join(".local/state/rdisk");
        let trash = if cfg!(target_os = "macos") {
            home.join(".Trash")
        } else {
            home.join(".local/share/Trash/files")
        };
        let mut session = Session::new(home.clone(), state_dir.clone(), trash)?;
        session.configure(
            Some(state_dir.join("scan.json")),
            std::env::var_os("CARGO_TARGET_DIR")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
            std::env::var_os("HOME")
                .and_then(|path| fs::canonicalize(path).ok())
                .filter(|actual| actual == &home)
                .map(|_| std::env::temp_dir()),
        );
        if std::env::var_os("HOME")
            .and_then(|path| fs::canonicalize(path).ok())
            .as_ref()
            == Some(&home)
        {
            session.enable_tool_probes();
        }
        let (notify, events) = async_channel::bounded(1);
        let (scan_notify, scan) = async_channel::bounded(1);
        let mut agents = Agents {
            upload: true,
            ..Agents::default()
        };
        if let Some(target) = Target::native()
            && let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            let binary = parent.join("rdisk-agent");
            if binary.is_file() {
                agents.binaries.insert(target, binary);
            }
            for target in [
                Target::MacArm64,
                Target::MacX64,
                Target::LinuxArm64,
                Target::LinuxX64,
            ] {
                for candidate in [
                    parent
                        .join("../Resources/agents")
                        .join(target.triple())
                        .join("rdisk-agent"),
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("assets/agents")
                        .join(target.triple())
                        .join("rdisk-agent"),
                ] {
                    if candidate.is_file() {
                        agents.binaries.insert(target, candidate);
                    }
                }
            }
        }
        let state = State {
            host: "local".into(),
            disk_name: "This Mac".into(),
            undo_available: session.undo_available(),
            ..State::default()
        };
        let backend = Self {
            connections: Mutex::new(BTreeMap::from([(
                "local".into(),
                Connection::Local(Box::new(session)),
            )])),
            state: Mutex::new(state),
            cancellation: Mutex::new(Cancellation::default()),
            remote_interrupt: Mutex::new(None),
            notify,
            scan_notify,
            home,
            agents,
        };
        Ok((
            Arc::new(backend),
            Events {
                immediate: events,
                scan,
            },
        ))
    }

    pub(crate) fn snapshot(&self) -> State {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn update(&self, f: impl FnOnce(&mut State) -> bool) {
        self.update_with(&self.notify, f);
    }

    fn update_with(&self, notify: &async_channel::Sender<()>, f: impl FnOnce(&mut State) -> bool) {
        let changed = if let Ok(mut state) = self.state.lock() {
            f(&mut state)
        } else {
            false
        };
        if changed {
            let _ = notify.try_send(());
        }
    }

    pub(crate) fn shutdown(&self) {
        self.cancel();
        self.notify.close();
        self.scan_notify.close();
    }

    pub(crate) fn cancel_scan_on_quit(&self) {
        let scanning = self
            .state
            .lock()
            .is_ok_and(|state| state.phase == Phase::Scanning);
        if scanning {
            self.cancel();
        }
    }

    pub(crate) fn cancel(&self) {
        if let Ok(token) = self.cancellation.lock() {
            token.cancel();
        }
        if let Ok(handle) = self.remote_interrupt.lock()
            && let Some(handle) = handle.as_ref()
        {
            handle.cancel();
        }
    }

    pub(crate) fn connect(&self, host: String) -> io::Result<()> {
        let remote = Remote::connect(&host, &self.agents)?;
        let undo_available = remote.undo_available();
        self.connections
            .lock()
            .map_err(|_| io::Error::other("connection state poisoned"))?
            .insert(host.clone(), Connection::Remote(remote));
        self.update(|s| {
            s.hosts.insert(
                host.clone(),
                Host {
                    machine: Machine {
                        id: host.clone(),
                        name: host.clone(),
                        ssh: Some(host.clone()),
                    },
                    volumes: Vec::new(),
                },
            );
            s.host = host.clone();
            s.root = PathBuf::new();
            s.disk_name = host.clone();
            s.undo_available = undo_available;
            s.items.clear();
            s.selection = Selection::default();
            s.plan = None;
            s.report = None;
            s.message = "Connected. Choose a disk in the sidebar.".into();
            s.phase = Phase::Idle;
            s.scan_mode = ScanMode::Deep;
            s.warnings.clear();
            s.needs_disk_access = false;
            true
        });
        self.request(&host, Request::Volumes)?;
        Ok(())
    }

    pub(crate) fn initialize(&self) -> io::Result<()> {
        let inventory = rdisk_volumes::list();
        let volumes = inventory.as_deref().unwrap_or_default();
        self.update(|s| {
            // Startup discovery can finish after a command or another disk selection.
            if s.host == "local" && s.root.as_os_str().is_empty() {
                let selected = volumes
                    .iter()
                    .filter(|volume| self.home.starts_with(&volume.mount))
                    .max_by_key(|volume| volume.mount.components().count());
                if let Some(volume) = selected {
                    s.root = volume.mount.clone();
                    s.disk_name.clone_from(&volume.name);
                } else {
                    s.root.clone_from(&self.home);
                    s.disk_name = "Home".into();
                }
                if let Err(error) = &inventory {
                    s.phase = Phase::Failed;
                    s.message = error.to_string();
                }
            }
            s.hosts.insert(
                "local".into(),
                Host {
                    machine: Machine {
                        id: "local".into(),
                        name: if cfg!(target_os = "macos") {
                            "This Mac".into()
                        } else {
                            "This machine".into()
                        },
                        ssh: None,
                    },
                    volumes: volumes.to_vec(),
                },
            );
            true
        });
        inventory.map(|_| ())
    }

    pub(crate) fn open_disk(&self, host: String, root: PathBuf, name: String) -> io::Result<()> {
        self.set_disk(host, root, name, Phase::Idle, ScanMode::Deep)
    }

    pub(crate) fn scan(
        &self,
        host: String,
        root: PathBuf,
        name: String,
        mode: ScanMode,
    ) -> io::Result<()> {
        self.set_disk(host.clone(), root.clone(), name, Phase::Scanning, mode)?;
        let request = match mode {
            ScanMode::Deep => Request::Scan {
                root,
                stale_days: 30,
            },
            ScanMode::Quick => Request::QuickScan {
                root,
                stale_days: 30,
            },
        };
        self.request(&host, request)?;
        Ok(())
    }

    fn set_disk(
        &self,
        host: String,
        root: PathBuf,
        name: String,
        phase: Phase,
        mode: ScanMode,
    ) -> io::Result<()> {
        // Serialize selection with refresh admission so old results cannot enter the new view.
        let connections = self
            .connections
            .lock()
            .map_err(|_| io::Error::other("connection state poisoned"))?;
        let undo_available = match connections
            .get(&host)
            .ok_or_else(|| io::Error::other("unknown host"))?
        {
            Connection::Local(session) => session.undo_available(),
            Connection::Remote(remote) => remote.undo_available(),
        };
        self.update(|s| {
            s.host = host;
            s.root = root;
            s.disk_name = name;
            s.phase = phase;
            s.scan_mode = mode;
            s.items.clear();
            s.selection = Selection::default();
            s.plan = None;
            s.report = None;
            s.cleaning = None;
            s.undo_available = undo_available;
            s.warnings.clear();
            s.message.clear();
            s.needs_disk_access = false;
            true
        });
        Ok(())
    }

    pub(crate) fn request(&self, host: &str, request: Request) -> io::Result<Vec<Response>> {
        if matches!(request, Request::Cancel) {
            self.cancel();
            return Ok(vec![Response::Ready]);
        }
        let token = Cancellation::default();
        let mut connections = if matches!(request, Request::Refresh) {
            self.connections.try_lock().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "another operation is in progress",
                )
            })?
        } else {
            self.connections
                .lock()
                .map_err(|_| io::Error::other("connection state poisoned"))?
        };
        {
            let state = self
                .state
                .lock()
                .map_err(|_| io::Error::other("presentation state poisoned"))?;
            if matches!(request, Request::Refresh)
                && (state.phase != Phase::Ready
                    || state.host != host
                    || state.scan_mode == ScanMode::Quick)
            {
                return Ok(Vec::new());
            }
            if state.phase == Phase::Idle
                && matches!(
                    request,
                    Request::Selection { .. } | Request::Plan | Request::Clean { .. }
                )
            {
                return Err(io::Error::other("scan the selected disk before cleaning"));
            }
        }
        let previous = matches!(request, Request::Refresh).then(|| self.snapshot());
        if matches!(
            request,
            Request::Scan { .. } | Request::QuickScan { .. } | Request::Refresh
        ) {
            *self
                .cancellation
                .lock()
                .map_err(|_| io::Error::other("cancellation state poisoned"))? = token.clone();
        }
        let connection = connections
            .get_mut(host)
            .ok_or_else(|| io::Error::other("unknown host"))?;
        let responses = Mutex::new(Vec::new());
        let emit = |response: Response| {
            if previous.is_some() && matches!(response, Response::Scan(ScanEvent::Started { .. })) {
                self.update(|state| {
                    state.phase = Phase::Scanning;
                    state.plan = None;
                    state.warnings.clear();
                    state.message = "Updating scan…".into();
                    true
                });
            } else {
                self.apply(host, &response);
            }
            if let (Some(previous), Response::Results(items)) = (&previous, &response) {
                self.update(|state| {
                    let selection = previous.selection.reconciled(&previous.items, items);
                    let changed = state.selection != selection;
                    state.selection = selection;
                    changed
                });
            }
            // Streaming events are presentation updates; command results retain only final payloads.
            if !matches!(response, Response::Scan(_) | Response::Progress { .. })
                && let Ok(mut responses) = responses.lock()
            {
                responses.push(response);
            }
        };
        match connection {
            Connection::Local(session) => session.handle(request.clone(), &token, emit),
            Connection::Remote(remote) => {
                *self
                    .remote_interrupt
                    .lock()
                    .map_err(|_| io::Error::other("remote interrupt state poisoned"))? =
                    Some(remote.interrupt_handle());
                remote.send(&request)?;
                loop {
                    if token.is_cancelled() {
                        remote.cancel();
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "remote operation cancelled; reconnect to continue",
                        ));
                    }
                    let response = remote.receive()?;
                    let done = matches!(response, Response::Ready | Response::Error(_));
                    emit(response);
                    if done {
                        break;
                    }
                }
                *self
                    .remote_interrupt
                    .lock()
                    .map_err(|_| io::Error::other("remote interrupt state poisoned"))? = None;
            }
        }
        let undo_available = match connection {
            Connection::Local(session) => session.undo_available(),
            Connection::Remote(remote) => remote.undo_available(),
        };
        self.update(|state| {
            if state.host == host && state.undo_available != undo_available {
                state.undo_available = undo_available;
                true
            } else {
                false
            }
        });
        let responses = responses
            .into_inner()
            .map_err(|_| io::Error::other("response state poisoned"))?;
        if let Some(error) = responses.iter().find_map(|r| {
            if let Response::Error(e) = r {
                Some(e)
            } else {
                None
            }
        }) {
            return Err(io::Error::other(error.clone()));
        }
        if let Request::Selection { ids, on } = request {
            self.update(|s| {
                let mut changed = s.plan.take().is_some();
                for id in ids {
                    if on {
                        changed |= s.selection.0.insert(id);
                    } else {
                        changed |= s.selection.0.remove(&id);
                    }
                }
                changed
            });
        }
        Ok(responses)
    }

    fn apply(&self, host: &str, response: &Response) {
        let notify = if matches!(
            response,
            Response::Scan(
                ScanEvent::Found(_)
                    | ScanEvent::Sized(_)
                    | ScanEvent::Cached(_)
                    | ScanEvent::Warning(_)
            )
        ) {
            &self.scan_notify
        } else {
            &self.notify
        };
        self.update_with(notify, |s| match response {
            Response::Volumes(volumes) => {
                if let Some(h) = s.hosts.get_mut(host)
                    && h.volumes != *volumes
                {
                    h.volumes = volumes.clone();
                    true
                } else {
                    false
                }
            }
            Response::Scan(event) if s.host == host => match event {
                ScanEvent::Cached(items) => {
                    let selection = Selection::automatic(items);
                    let changed = s.items != *items || s.selection != selection;
                    if changed {
                        s.items = items.clone();
                        s.selection = selection;
                    }
                    changed
                }
                ScanEvent::Started { .. } => {
                    let changed = !s.items.is_empty()
                        || !s.selection.0.is_empty()
                        || s.phase != Phase::Scanning;
                    s.items.clear();
                    s.selection = Selection::default();
                    s.phase = Phase::Scanning;
                    changed
                }
                ScanEvent::Found(item) | ScanEvent::Sized(item) => {
                    let mut changed = false;
                    if let Some(existing) = s.items.iter_mut().find(|i| i.id == item.id) {
                        if existing != item {
                            *existing = item.clone();
                            changed = true;
                        }
                    } else {
                        s.items.push(item.clone());
                        changed = true;
                    }
                    if item.preselected() {
                        changed |= s.selection.0.insert(item.id.clone());
                    }
                    changed
                }
                ScanEvent::Warning(warning) => {
                    let access = s.needs_disk_access;
                    if warning.reason.contains("Permission denied")
                        || warning.reason.contains("Operation not permitted")
                    {
                        s.needs_disk_access = cfg!(target_os = "macos");
                    }
                    let message = format!("{}: {}", warning.path.display(), warning.reason);
                    let mut changed = access != s.needs_disk_access || s.message != message;
                    s.message = message;
                    if s.warnings.len() < 100 {
                        s.warnings.push(warning.clone());
                        changed = true;
                    }
                    changed
                }
                ScanEvent::Finished { elapsed_ms, .. } => {
                    let message = format!(
                        "Scanned in {:.2} s · {} items",
                        *elapsed_ms as f64 / 1000.,
                        s.items.len()
                    );
                    let changed = s.phase != Phase::Ready || s.message != message;
                    s.phase = Phase::Ready;
                    s.message = message;
                    changed
                }
                ScanEvent::Cancelled => {
                    let message = "Scan cancelled. Rescan to create a clean plan.";
                    let changed = s.phase != Phase::Idle
                        || !s.items.is_empty()
                        || !s.selection.0.is_empty()
                        || s.message != message;
                    s.phase = Phase::Idle;
                    s.items.clear();
                    s.selection = Selection::default();
                    s.message = message.into();
                    changed
                }
            },
            Response::Plan(plan) if s.host == host => {
                let changed = s.plan.as_ref() != Some(plan);
                s.plan = Some(plan.clone());
                changed
            }
            Response::Clean(report) if s.host == host => {
                let message = if report.restored {
                    "Undo complete. Rescan to refresh."
                } else {
                    "Cleanup complete"
                };
                let changed = s.report.as_ref() != Some(report)
                    || s.phase != Phase::Cleaned
                    || s.undo_available != report.undo_available
                    || s.cleaning.is_some()
                    || s.plan.is_some()
                    || s.message != message
                    || s.items
                        .iter()
                        .any(|item| report.completed.contains(&item.path))
                    || (report.restored && (!s.items.is_empty() || !s.selection.0.is_empty()));
                if !changed {
                    return false;
                }
                s.undo_available = report.undo_available;
                s.cleaning = None;
                s.report = Some(report.clone());
                s.plan = None;
                s.phase = Phase::Cleaned;
                s.items
                    .retain(|item| !report.completed.contains(&item.path));
                s.selection
                    .0
                    .retain(|id| s.items.iter().any(|item| &item.id == id));
                if report.restored {
                    s.items.clear();
                    s.selection = Selection::default();
                }
                s.message = message.into();
                changed
            }
            Response::Results(items) if s.host == host => {
                let mut changed = s.items != *items;
                if changed {
                    s.items = items.clone();
                }
                let selected = s.selection.0.len();
                s.selection.0.retain(|id| items.iter().any(|i| &i.id == id));
                changed |= s.selection.0.len() != selected;
                changed
            }
            Response::Progress { path } if s.host == host => {
                let cleaning = s
                    .items
                    .iter()
                    .find(|item| &item.path == path)
                    .map(|item| item.category);
                let message = format!("Cleaning {}", path.display());
                let changed = s.cleaning != cleaning || s.message != message;
                s.cleaning = cleaning;
                s.message = message;
                changed
            }
            Response::Error(error) => {
                let changed = s.phase != Phase::Failed || s.message != *error;
                s.phase = Phase::Failed;
                s.message = error.clone();
                changed
            }
            _ => false,
        });
    }
}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
