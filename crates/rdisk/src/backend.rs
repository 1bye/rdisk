//! Application-owned local/SSH sessions and the presentation snapshot shared by commands.

use rdisk_agent::Session;
use rdisk_model::{Machine, MapEvent, Request, Response, ScanEvent, ScanMode, Selection, Skipped};
use rdisk_remote::{Agents, ConnectStage, Remote, Target};
use rdisk_scan::Cancellation;
use rdisk_ui::{ConnectStep, Connecting, Host, Phase, State, SuggestedHost};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

enum Connection {
    Local(Box<Session>),
    Remote(Remote),
}

const MAX_SCAN_WARNINGS: usize = 100;

#[derive(Default)]
struct ScanRefresh {
    elapsed_ms: Option<u64>,
    warnings: Vec<Skipped>,
    needs_disk_access: bool,
}

fn disk_access_warning(warning: &Skipped) -> bool {
    cfg!(target_os = "macos")
        && (warning.reason.contains("Permission denied")
            || warning.reason.contains("Operation not permitted"))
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
    remote_interrupt: Mutex<Option<(rdisk_remote::Interrupt, bool)>>,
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

    pub(crate) fn busy(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).busy()
    }

    pub(crate) fn refresh_host(&self) -> Option<String> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (state.phase == Phase::Ready
            && state.scan_mode == ScanMode::Deep
            && !state.busy()
            && state.plan.is_none())
        .then(|| state.host.clone())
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
        let scanning = self.state.lock().is_ok_and(|state| {
            state.phase == Phase::Scanning || state.refreshing_scan || state.map_running
        });
        if scanning {
            self.cancel();
        }
    }

    pub(crate) fn cancel(&self) {
        if let Ok(token) = self.cancellation.lock() {
            token.cancel();
        }
        if let Ok(handle) = self.remote_interrupt.lock()
            && let Some((handle, cooperative)) = handle.as_ref()
            && (!cooperative || handle.request_cancel().is_err())
        {
            handle.cancel();
        }
    }

    pub(crate) fn connect(&self, host: String) -> io::Result<()> {
        let progress = |step: ConnectStep, agent_bytes: Option<u64>, error: Option<String>| {
            self.update(|s| {
                let next = Some(Connecting {
                    host: host.clone(),
                    step,
                    agent_bytes: agent_bytes
                        .or_else(|| s.connect.as_ref().and_then(|c| c.agent_bytes)),
                    error,
                });
                let changed = s.connect != next;
                s.connect = next;
                changed
            });
        };
        progress(ConnectStep::Connecting, None, None);
        let result = self.connect_remote(&host, &progress);
        if let Err(error) = &result {
            let step = self
                .snapshot()
                .connect
                .map_or(ConnectStep::Connecting, |c| c.step);
            progress(step, None, Some(error.to_string()));
        }
        result
    }

    fn connect_remote(
        &self,
        host: &str,
        progress: &impl Fn(ConnectStep, Option<u64>, Option<String>),
    ) -> io::Result<()> {
        let host = host.to_owned();
        let remote = Remote::connect_with(&host, &self.agents, |stage| match stage {
            ConnectStage::Installing { bytes } => {
                progress(ConnectStep::Installing, Some(bytes), None);
            }
        })?;
        progress(ConnectStep::Listing, None, None);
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
            s.scan_path = None;
            s.scan_finished_at = None;
            s.items.clear();
            s.selection = Selection::default();
            s.plan = None;
            s.report = None;
            s.message = "Connected. Choose a disk on Home.".into();
            s.phase = Phase::Idle;
            s.scan_mode = ScanMode::Deep;
            s.refreshing_scan = false;
            s.warnings.clear();
            s.map = None;
            s.map_running = false;
            s.map_error = None;
            s.map_warnings.clear();
            s.needs_disk_access = false;
            true
        });
        self.request(&host, Request::Volumes)?;
        progress(ConnectStep::Done, None, None);
        Ok(())
    }

    pub(crate) fn remove_host(&self, host: &str) -> io::Result<()> {
        if host == "local" {
            return Err(io::Error::other("this machine cannot be removed"));
        }
        let removed = self
            .connections
            .lock()
            .map_err(|_| io::Error::other("connection state poisoned"))?
            .remove(host);
        drop(removed);
        self.update(|s| {
            let mut changed = s.hosts.remove(host).is_some();
            if s.connect.as_ref().is_some_and(|c| c.host == host) {
                s.connect = None;
                changed = true;
            }
            if s.host == host {
                s.host = "local".into();
                s.root = PathBuf::new();
                s.disk_name.clear();
                s.phase = Phase::Idle;
                s.items.clear();
                s.selection = Selection::default();
                s.plan = None;
                s.report = None;
                s.map = None;
                s.map_running = false;
                s.message.clear();
                changed = true;
            }
            changed
        });
        Ok(())
    }

    pub(crate) fn initialize(&self) -> io::Result<()> {
        let inventory = rdisk_volumes::list();
        let volumes = inventory.as_deref().unwrap_or_default();
        let suggested: Vec<_> = rdisk_remote::configured_hosts(&self.home)
            .into_iter()
            .map(|host| SuggestedHost {
                detail: match (host.user, host.hostname) {
                    (Some(user), Some(name)) => format!("{user}@{name}"),
                    (None, Some(name)) => name,
                    (Some(user), None) => format!("{user}@{}", host.alias),
                    (None, None) => String::new(),
                },
                alias: host.alias,
            })
            .collect();
        self.update(|s| {
            s.suggested_hosts = suggested;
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
            if s.host != host || s.root != root {
                s.map = None;
                s.map_error = None;
                s.map_warnings.clear();
            }
            s.host = host;
            s.root = root;
            s.disk_name = name;
            s.phase = phase;
            s.scan_mode = mode;
            s.scan_path = None;
            s.scan_finished_at = None;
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
        self.request_excluding(host, request, &[], None)
    }

    pub(crate) fn plan_excluding(
        &self,
        host: &str,
        root: &Path,
        excluded: &[String],
    ) -> io::Result<()> {
        self.request_excluding(host, Request::Plan, excluded, Some(root))
            .map(|_| ())
    }

    pub(crate) fn select_items(
        &self,
        host: &str,
        root: &Path,
        revision: u64,
        ids: Vec<String>,
        on: bool,
    ) -> io::Result<()> {
        let result = self.request_excluding(host, Request::Selection { ids, on }, &[], Some(root));
        self.update(|state| {
            state.selection_revision = revision;
            true
        });
        result.map(|_| ())
    }

    fn request_excluding(
        &self,
        host: &str,
        mut request: Request,
        excluded: &[String],
        disk_root: Option<&Path>,
    ) -> io::Result<Vec<Response>> {
        if matches!(request, Request::Cancel) {
            self.cancel();
            return Ok(vec![Response::Ready]);
        }
        let token = Cancellation::default();
        let mapping = matches!(request, Request::Map { .. });
        let refreshing = matches!(request, Request::Refresh);
        let mut connections = if refreshing {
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
            if let Some(root) = disk_root {
                if state.host != host || state.root != root || !state.can_select() {
                    return Ok(Vec::new());
                }
                if matches!(request, Request::Plan) && state.phase != Phase::Ready {
                    return Ok(Vec::new());
                }
                if let Request::Selection { ids, .. } = &mut request {
                    // A queued checkbox may refer to rows removed by the refresh.
                    let cleanable: BTreeSet<_> = state
                        .items
                        .iter()
                        .filter(|item| item.cleanable())
                        .map(|item| item.id.as_str())
                        .collect();
                    ids.retain(|id| cleanable.contains(id.as_str()));
                    if ids.is_empty() {
                        return Ok(Vec::new());
                    }
                }
            }
            if refreshing
                && (state.phase != Phase::Ready
                    || state.host != host
                    || state.busy()
                    || state.scan_mode == ScanMode::Quick
                    || state.plan.is_some())
            {
                return Ok(Vec::new());
            }
            if let Request::Map { root } = &request
                && (state.busy()
                    || state.host != host
                    || state.root != *root
                    || state.plan.is_some()
                    || root.as_os_str().is_empty())
            {
                return Err(io::Error::other(
                    "the selected disk is unavailable for mapping",
                ));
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
        let connection = connections
            .get_mut(host)
            .ok_or_else(|| io::Error::other("unknown host"))?;
        if !excluded.is_empty() {
            let ids: Vec<_> = {
                let state = self
                    .state
                    .lock()
                    .map_err(|_| io::Error::other("presentation state poisoned"))?;
                excluded
                    .iter()
                    .filter(|id| state.selection.0.contains(*id))
                    .cloned()
                    .collect()
            };
            if !ids.is_empty() {
                self.request_on(
                    connection,
                    host,
                    Request::Selection { ids, on: false },
                    &token,
                )?;
            }
        }
        if matches!(
            request,
            Request::Scan { .. }
                | Request::QuickScan { .. }
                | Request::Refresh
                | Request::Map { .. }
        ) {
            *self
                .cancellation
                .lock()
                .map_err(|_| io::Error::other("cancellation state poisoned"))? = token.clone();
        }
        if mapping {
            self.update(|state| {
                state.map_running = true;
                state.map_percent = 0;
                state.map_warnings.clear();
                state.map_error = None;
                true
            });
        }
        let result = self.request_on(connection, host, request, &token);
        if refreshing {
            self.update(|state| std::mem::take(&mut state.refreshing_scan));
        }
        if mapping {
            self.update(|state| {
                state.map_running = false;
                if let Err(error) = &result {
                    state.map_error = Some(error.to_string());
                }
                true
            });
        }
        result
    }

    fn request_on(
        &self,
        connection: &mut Connection,
        host: &str,
        request: Request,
        token: &Cancellation,
    ) -> io::Result<Vec<Response>> {
        let mapping = matches!(request, Request::Map { .. });
        let refresh = matches!(request, Request::Refresh).then(Mutex::<ScanRefresh>::default);
        let responses = Mutex::new(Vec::new());
        let emit = |response: Response| {
            if let Response::Map(event) = response {
                let mut old_map = None;
                self.update(|state| {
                    if state.host != host || !state.map_running {
                        return false;
                    }
                    match event {
                        MapEvent::Snapshot(snapshot) => {
                            if !snapshot.cached {
                                state.map_percent = snapshot
                                    .measured
                                    .0
                                    .saturating_mul(100)
                                    .checked_div(snapshot.used.0)
                                    .unwrap_or(0)
                                    .min(100);
                            }
                            if snapshot.cached
                                || snapshot.complete
                                || state
                                    .map
                                    .as_ref()
                                    .is_none_or(|map| !map.cached && !map.complete)
                            {
                                old_map = state.map.replace(Arc::new(snapshot));
                            }
                        }
                        MapEvent::Warning(warning) => {
                            if state.map_warnings.len() >= 100
                                || state.map_warnings.contains(&warning)
                            {
                                return false;
                            }
                            state.map_warnings.push(warning);
                        }
                        MapEvent::Cancelled => {}
                    }
                    true
                });
                // A skipped presentation update may leave the backend holding the last reference.
                drop(old_map);
                return;
            }
            if let Some(refresh) = &refresh {
                if let Response::Scan(event) = response {
                    if matches!(event, ScanEvent::Started { .. }) {
                        self.update(|state| {
                            if state.host != host || state.root.as_os_str().is_empty() {
                                return false;
                            }
                            state.refreshing_scan = true;
                            true
                        });
                    } else if let Ok(mut refresh) = refresh.lock() {
                        match event {
                            ScanEvent::Warning(warning) => {
                                refresh.needs_disk_access |= disk_access_warning(&warning);
                                if refresh.warnings.len() < MAX_SCAN_WARNINGS {
                                    refresh.warnings.push(warning);
                                }
                            }
                            ScanEvent::Finished { elapsed_ms, .. } => {
                                refresh.elapsed_ms = Some(elapsed_ms);
                            }
                            _ => {}
                        }
                    }
                    return;
                }
            } else if !mapping || !matches!(response, Response::Error(_)) {
                self.apply(host, &response);
            }
            // Streaming events are presentation updates; command results retain only final payloads.
            if !matches!(response, Response::Scan(_) | Response::Progress { .. })
                && let Ok(mut responses) = responses.lock()
            {
                responses.push(response);
            }
        };
        match connection {
            Connection::Local(session) => session.handle(request.clone(), token, emit),
            Connection::Remote(remote) => {
                // Send the map request before publishing its out-of-band Cancel handle.
                {
                    let mut slot = self
                        .remote_interrupt
                        .lock()
                        .map_err(|_| io::Error::other("remote interrupt state poisoned"))?;
                    remote.send(&request)?;
                    let handle = remote.interrupt_handle();
                    if token.is_cancelled() && mapping {
                        handle.request_cancel()?;
                    }
                    *slot = Some((handle, mapping));
                }
                let result = (|| -> io::Result<()> {
                    loop {
                        if token.is_cancelled() && !mapping {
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
                            return Ok(());
                        }
                    }
                })();
                *self
                    .remote_interrupt
                    .lock()
                    .map_err(|_| io::Error::other("remote interrupt state poisoned"))? = None;
                if result.is_err() {
                    remote.cancel();
                }
                result?;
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
        if let Some(refresh) = refresh {
            // Older agents can send Results before reporting a cancelled refresh.
            let refresh = refresh
                .into_inner()
                .map_err(|_| io::Error::other("refresh state poisoned"))?;
            if let Some(elapsed_ms) = refresh.elapsed_ms
                && let Some(Response::Results(items)) = responses
                    .iter()
                    .find(|response| matches!(response, Response::Results(_)))
            {
                self.update(|state| {
                    if state.host != host || !state.refreshing_scan {
                        return false;
                    }
                    state.selection = state.selection.reconciled(&state.items, items);
                    state.items.clone_from(items);
                    state.warnings = refresh.warnings;
                    state.needs_disk_access = refresh.needs_disk_access;
                    state.scan_finished_at = Some(std::time::SystemTime::now());
                    state.message = format!(
                        "Scanned in {:.2} s · {} items",
                        elapsed_ms as f64 / 1000.,
                        items.len()
                    );
                    state.refreshing_scan = false;
                    true
                });
            }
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
                        || s.scan_path.is_some()
                        || s.phase != Phase::Scanning;
                    s.scan_path = None;
                    s.items.clear();
                    s.selection = Selection::default();
                    s.phase = Phase::Scanning;
                    changed
                }
                ScanEvent::Found(item) | ScanEvent::Sized(item) => {
                    let mut changed = s.scan_path.as_ref() != Some(&item.path);
                    if changed {
                        s.scan_path = Some(item.path.clone());
                    }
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
                    s.needs_disk_access |= disk_access_warning(warning);
                    let message = format!("{}: {}", warning.path.display(), warning.reason);
                    let mut changed = access != s.needs_disk_access || s.message != message;
                    s.message = message;
                    if s.warnings.len() < MAX_SCAN_WARNINGS {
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
                    s.scan_finished_at = Some(std::time::SystemTime::now());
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
                let trash_denied = cfg!(target_os = "macos")
                    && host == "local"
                    && report.skipped.iter().any(|item| {
                        item.reason
                            .trim_start_matches("Undo: ")
                            .starts_with(rdisk_clean::MACOS_TRASH_ACCESS_DENIED)
                    });
                let all_skipped = report.completed.is_empty() && !report.skipped.is_empty();
                let message = match (report.restored, all_skipped) {
                    (true, true) => "Undo skipped",
                    (true, false) => "Undo complete. Rescan to refresh.",
                    (false, true) => "Cleanup skipped",
                    (false, false) => "Cleanup complete",
                };
                let changed = s.report.as_ref() != Some(report)
                    || s.phase != Phase::Cleaned
                    || s.undo_available != report.undo_available
                    || (trash_denied && !s.needs_disk_access)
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
                s.needs_disk_access |= trash_denied;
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
