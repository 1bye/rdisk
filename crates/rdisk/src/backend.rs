//! Application-owned local/SSH sessions and the presentation snapshot shared by commands.

use rdisk_agent::Session;
use rdisk_model::{Machine, Request, Response, ScanEvent, Selection};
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

pub(crate) struct Backend {
    connections: Mutex<BTreeMap<String, Connection>>,
    state: Mutex<State>,
    cancellation: Mutex<Cancellation>,
    remote_interrupt: Mutex<Option<rdisk_remote::Interrupt>>,
    notify: async_channel::Sender<()>,
    home: PathBuf,
    agents: Agents,
}

impl Backend {
    pub(crate) fn new(home: PathBuf) -> io::Result<(Arc<Self>, async_channel::Receiver<()>)> {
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
                        .join("../../assets/agents")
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
            root: home.clone(),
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
            home,
            agents,
        };
        Ok((Arc::new(backend), events))
    }

    pub(crate) fn snapshot(&self) -> State {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn update(&self, f: impl FnOnce(&mut State)) {
        if let Ok(mut state) = self.state.lock() {
            f(&mut state);
        }
        let _ = self.notify.try_send(());
    }

    pub(crate) fn shutdown(&self) {
        self.cancel();
        self.notify.close();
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
            s.undo_available = undo_available;
            s.items.clear();
            s.selection = Selection::default();
            s.plan = None;
            s.report = None;
            s.message = "Connected. Choose a disk in the sidebar.".into();
            s.phase = Phase::Ready;
        });
        self.request(&host, Request::Volumes)?;
        Ok(())
    }

    pub(crate) fn initialize(&self) -> io::Result<()> {
        self.update(|s| {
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
                    volumes: Vec::new(),
                },
            );
        });
        self.request("local", Request::Volumes)?;
        let snapshot = self.snapshot();
        let volume = snapshot
            .hosts
            .get("local")
            .and_then(|h| {
                h.volumes
                    .iter()
                    .filter(|v| self.home.starts_with(&v.mount))
                    .max_by_key(|v| v.mount.components().count())
            })
            .cloned();
        let (root, name) = volume
            .map(|v| (v.mount, v.name))
            .unwrap_or_else(|| (self.home.clone(), "Home".into()));
        self.scan("local".into(), root, name)
    }

    pub(crate) fn scan(&self, host: String, root: PathBuf, name: String) -> io::Result<()> {
        self.update(|s| {
            s.host = host.clone();
            s.root = root.clone();
            s.disk_name = name;
            s.phase = Phase::Scanning;
            s.items.clear();
            s.selection = Selection::default();
            s.plan = None;
            s.report = None;
            s.warnings.clear();
            s.message.clear();
            s.needs_disk_access = false;
        });
        self.request(
            &host,
            Request::Scan {
                root,
                stale_days: 30,
            },
        )?;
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
        let previous = matches!(request, Request::Refresh).then(|| self.snapshot());
        if matches!(request, Request::Scan { .. } | Request::Refresh) {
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
                });
            } else {
                self.apply(host, &response);
            }
            if let (Some(previous), Response::Results(items)) = (&previous, &response) {
                self.update(|state| {
                    state.selection = previous.selection.reconciled(&previous.items, items);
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
            if state.host == host {
                state.undo_available = undo_available;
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
                for id in ids {
                    if on {
                        s.selection.0.insert(id);
                    } else {
                        s.selection.0.remove(&id);
                    }
                }
                s.plan = None;
            });
        }
        Ok(responses)
    }

    fn apply(&self, host: &str, response: &Response) {
        self.update(|s| match response {
            Response::Volumes(volumes) => {
                if let Some(h) = s.hosts.get_mut(host) {
                    h.volumes = volumes.clone();
                }
            }
            Response::Scan(event) if s.host == host => match event {
                ScanEvent::Cached(items) => {
                    s.items = items.clone();
                    s.selection = Selection::automatic(items);
                }
                ScanEvent::Started { .. } => {
                    s.items.clear();
                    s.selection = Selection::default();
                    s.phase = Phase::Scanning;
                }
                ScanEvent::Found(item) | ScanEvent::Sized(item) => {
                    if let Some(existing) = s.items.iter_mut().find(|i| i.id == item.id) {
                        *existing = item.clone();
                    } else {
                        s.items.push(item.clone());
                    }
                    if item.preselected() {
                        s.selection.0.insert(item.id.clone());
                    }
                }
                ScanEvent::Warning(warning) => {
                    if warning.reason.contains("Permission denied")
                        || warning.reason.contains("Operation not permitted")
                    {
                        s.needs_disk_access = cfg!(target_os = "macos");
                    }
                    s.message = format!("{}: {}", warning.path.display(), warning.reason);
                    if s.warnings.len() < 100 {
                        s.warnings.push(warning.clone());
                    }
                }
                ScanEvent::Finished { elapsed_ms, .. } => {
                    s.phase = Phase::Ready;
                    s.message = format!(
                        "Scanned in {:.2} s · {} items",
                        *elapsed_ms as f64 / 1000.,
                        s.items.len()
                    );
                }
                ScanEvent::Cancelled => {
                    s.phase = Phase::Ready;
                    s.items.clear();
                    s.selection = Selection::default();
                    s.message = "Scan cancelled. Rescan to create a clean plan.".into();
                }
            },
            Response::Plan(plan) if s.host == host => s.plan = Some(plan.clone()),
            Response::Clean(report) if s.host == host => {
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
                s.message = if report.restored {
                    "Undo complete. Rescan to refresh.".into()
                } else {
                    "Cleanup complete".into()
                };
            }
            Response::Results(items) if s.host == host => {
                s.items = items.clone();
                s.selection.0.retain(|id| items.iter().any(|i| &i.id == id));
            }
            Response::Progress { path } if s.host == host => {
                s.cleaning = s
                    .items
                    .iter()
                    .find(|item| &item.path == path)
                    .map(|item| item.category);
                s.message = format!("Cleaning {}", path.display());
            }
            Response::Error(error) => {
                s.phase = Phase::Failed;
                s.message = error.clone();
            }
            _ => {}
        });
    }
}
