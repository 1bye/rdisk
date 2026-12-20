//! Rake entry point and owned managed-worker bindings.

use crate::{backend::Backend, commands};
use rake::gpui::Styled;
use rake::{
    gpui::{
        self, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render,
        TitlebarOptions, Window, WindowBounds, WindowOptions, point, px, size,
    },
    prelude::*,
};
use rdisk_model::Request;
use rdisk_ui::{DiskView, Intent, Phase};
use std::{
    collections::{BTreeSet, VecDeque},
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

type WorkQueue = Arc<Mutex<Option<VecDeque<Intent>>>>;

struct Root {
    view: Entity<DiskView>,
    backend: Arc<Backend>,
    runtime: RuntimeContext,
    work: Option<AsyncAction<(), io::Error>>,
    work_queue: Option<WorkQueue>,
    loading_icons: BTreeSet<(String, PathBuf)>,
    _events: gpui::Task<()>,
    _refresh: gpui::Task<()>,
    _disk_access_prompt: Option<gpui::Subscription>,
    _subscription: gpui::Subscription,
}

impl Drop for Root {
    fn drop(&mut self) {
        self.backend.cancel();
    }
}

impl Root {
    fn intent(&mut self, intent: &Intent, cx: &mut Context<Self>) {
        if let Intent::LoadIcons(ids) = intent {
            self.load_icons(ids, cx);
            return;
        }
        if matches!(intent, Intent::Cancel) {
            self.backend.cancel();
            return;
        }
        if matches!(intent, Intent::DismissPlan) {
            self.backend.update(|s| s.plan.take().is_some());
            return;
        }
        if matches!(intent, Intent::AllowDiskAccess) {
            open_disk_access_in_background(cx.background_executor());
            return;
        }
        let selection = matches!(intent, Intent::Select { .. });
        let ordered = selection || matches!(intent, Intent::Plan { .. });
        if !selection && self.backend.busy() {
            return;
        }
        // Review must see every preceding checkbox edit, including edits waiting on a refresh.
        if ordered
            && self.work.as_ref().is_some_and(|work| work.is_running(cx))
            && let Some(queue) = &self.work_queue
            && let Some(pending) = queue.lock().unwrap_or_else(|err| err.into_inner()).as_mut()
        {
            pending.push_back(intent.clone());
            return;
        }
        if !ordered && self.work.as_ref().is_some_and(|work| work.is_running(cx)) {
            return;
        }
        let backend = Arc::clone(&self.backend);
        let intent = intent.clone();
        let executor = cx.background_executor().clone();
        if matches!(intent, Intent::Clean(_) | Intent::Undo) {
            backend.update(|s| {
                let changed = s.phase != Phase::Cleaning || s.plan.is_some();
                s.phase = Phase::Cleaning;
                s.plan = None;
                changed
            });
        }
        let queue = Arc::new(Mutex::new(Some(VecDeque::new())));
        self.work_queue = Some(Arc::clone(&queue));
        self.work = Some(self.runtime.action(cx, async move {
            let execute = |intent| {
                let backend = Arc::clone(&backend);
                executor.spawn(async move {
                    let state = backend.snapshot();
                    let host = &state.host;
                    let mapping = matches!(intent, Intent::Map);
                    let result = match intent {
                        Intent::OpenDisk { host, root, name } => {
                            backend.open_disk(host, root, name)
                        }
                        Intent::Scan {
                            host,
                            root,
                            name,
                            mode,
                        } => backend.scan(host, root, name, mode),
                        Intent::Map => backend
                            .request(
                                host,
                                Request::Map {
                                    root: state.root.clone(),
                                },
                            )
                            .map(|_| ()),
                        Intent::RevealMap(path) => {
                            if host == "local"
                                && state.map.as_ref().is_some_and(|map| {
                                    path.starts_with(&map.root)
                                        && path
                                            .components()
                                            .all(|part| part != std::path::Component::ParentDir)
                                })
                            {
                                reveal_in_finder(&path)
                            } else {
                                Ok(())
                            }
                        }
                        Intent::Select {
                            host,
                            root,
                            revision,
                            ids,
                            on,
                        } => backend.select_items(&host, &root, revision, ids, on),
                        Intent::Plan {
                            host,
                            root,
                            excluded,
                        } => backend.plan_excluding(&host, &root, &excluded),
                        Intent::Reveal(id) => {
                            if host == "local"
                                && let Some(item) = state.items.iter().find(|item| item.id == id)
                            {
                                reveal_in_finder(&item.path)
                            } else {
                                Ok(())
                            }
                        }
                        Intent::Clean(plan_id) => backend
                            .request(host, Request::Clean { plan_id })
                            .map(|_| ()),
                        Intent::Undo => backend.request(host, Request::Undo).map(|_| ()),
                        Intent::Connect(host) => backend.connect(host),
                        Intent::RemoveHost(host) => backend.remove_host(&host),
                        Intent::Cancel
                        | Intent::DismissPlan
                        | Intent::LoadIcons(_)
                        | Intent::AllowDiskAccess => Ok(()),
                    };
                    if let Err(error) = &result {
                        backend.update(|s| {
                            if mapping {
                                let message = Some(error.to_string());
                                let changed = s.map_error != message;
                                s.map_error = message;
                                return changed;
                            }
                            let changed =
                                s.phase != Phase::Failed || s.message != error.to_string();
                            s.phase = Phase::Failed;
                            s.message = error.to_string();
                            changed
                        });
                    }
                    result
                })
            };
            let mut intent = intent;
            loop {
                let result = execute(intent).await;
                let mut queue = queue.lock().unwrap_or_else(|err| err.into_inner());
                let Some(next) = queue.as_mut().and_then(VecDeque::pop_front) else {
                    *queue = None;
                    return result;
                };
                intent = next;
            }
        }));
    }

    fn load_icons(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let view = self.view.read(cx);
        let pending: Vec<_> = ids
            .iter()
            .filter_map(|id| view.icon_path(id).map(|path| (id.clone(), path)))
            .filter(|entry| self.loading_icons.insert(entry.clone()))
            .collect();
        if pending.is_empty() {
            return;
        }

        let icons = cx.background_executor().spawn(async move {
            pending
                .into_iter()
                .map(|(id, path)| {
                    let icon = crate::icons::load(&path);
                    ((id, path), icon)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |root, cx| {
            let icons = icons.await;
            root.update(cx, |root, cx| {
                root.view.update(cx, |view, cx| {
                    for ((id, path), icon) in icons {
                        if view.icon_path(&id).as_ref() == Some(&path) {
                            view.set_icon(id.clone(), icon, cx);
                            cx.notify();
                        }
                        root.loading_icons.remove(&(id, path));
                    }
                });
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::div().size_full().child(self.view.clone())
    }
}

/// Reads the macOS "Reduce motion" accessibility setting once at startup.
/// `gpui-pre` does not wire `accessibilityDisplayShouldReduceMotion` itself;
/// the preference lives in the `com.apple.universalaccess` defaults domain.
fn platform_reduce_motion() -> bool {
    cfg!(target_os = "macos")
        && std::process::Command::new("/usr/bin/defaults")
            .args(["read", "com.apple.universalaccess", "reduceMotion"])
            .output()
            .map(|out| out.status.success() && out.stdout.trim_ascii() == b"1")
            .unwrap_or(false)
}

fn reveal_in_finder(path: &std::path::Path) -> io::Result<()> {
    if !cfg!(target_os = "macos") || !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Finder is unavailable",
        ));
    }
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("Cannot reveal the item in Finder"))
    }
}

fn open_disk_access() -> io::Result<()> {
    if !cfg!(target_os = "macos") {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Full Disk Access is a macOS setting",
        ));
    }
    let status = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("cannot open System Settings"))
    }
}

fn open_disk_access_in_background(executor: &gpui::BackgroundExecutor) {
    executor
        .spawn(async {
            if let Err(error) = open_disk_access() {
                rake::warn!(%error, "could not open Full Disk Access settings");
            }
        })
        .detach();
}

fn prompt_for_disk_access(window: &mut Window, cx: &mut gpui::App) {
    let answer = window.prompt(
        gpui::PromptLevel::Info,
        "Full Disk Access",
        Some("Allow rdisk in System Settings so scans can include protected folders. If you’ve already granted access, choose Continue."),
        &[
            gpui::PromptButton::ok("Open Settings"),
            gpui::PromptButton::cancel("Continue"),
        ],
        cx,
    );
    let executor = cx.background_executor().clone();
    cx.spawn(async move |_| {
        if matches!(answer.await, Ok(0)) {
            open_disk_access_in_background(&executor);
        }
    })
    .detach();
}

#[rake::app]
fn app() -> Result<App, Box<dyn std::error::Error>> {
    let fixture_home = std::env::var_os("RDISK_HOME");
    let prompt_for_access = cfg!(target_os = "macos") && fixture_home.is_none();
    let home = fixture_home
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or("HOME is unset")?;
    let (backend, events) = Backend::new(home)?;
    let shutdown = Arc::clone(&backend);
    let app = App::new("dev.rake.rdisk")
        .service(Arc::clone(&backend))?
        .quit_guard(move |_| {
            shutdown.shutdown();
            async { Ok(()) }
        });
    Ok(app
        .commands(commands::register()?)
        .control(rake::control::ControlConfig::FromEnvironment)
        .theme(rdisk_ui::Theme::default())
        .window_options(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(100.), px(100.)),
                size(px(960.), px(620.)),
            ))),
            window_min_size: Some(size(px(740.), px(420.))),
            titlebar: Some(TitlebarOptions {
                title: Some("rdisk".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(16.), px(18.))),
            }),
            ..Default::default()
        })
        .try_root_with(move |runtime, window, cx| {
            cx.set_reduce_motion(platform_reduce_motion());
            cx.text_system()
                .add_fonts(vec![
                    std::borrow::Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist.ttf")),
                    std::borrow::Cow::Borrowed(include_bytes!(
                        "../../../assets/fonts/GeistMedium.ttf"
                    )),
                    std::borrow::Cow::Borrowed(include_bytes!(
                        "../../../assets/fonts/GeistMono.ttf"
                    )),
                ])
                .map_err(|e| rake::router::MountError(e.to_string()))?;
            let backend = Arc::clone(&backend);
            let events = events.clone();
            let mut lifecycle = runtime
                .client()
                .map_err(|error| rake::router::MountError(error.to_string()))?
                .watch();
            let disk_access_prompt = if !prompt_for_access {
                None
            } else if window.is_visible() {
                window.defer(cx, prompt_for_disk_access);
                None
            } else {
                let mut pending = true;
                Some(
                    window.observe_window_visibility(move |visibility, window, cx| {
                        if visibility.is_visible() && std::mem::take(&mut pending) {
                            window.defer(cx, prompt_for_disk_access);
                        }
                    }),
                )
            };
            Ok(cx
                .new(|cx| {
                    let view = cx.new(|cx| DiskView::new(backend.snapshot(), cx));
                    let subscription = cx.subscribe(&view, |this: &mut Root, _, intent, cx| {
                        this.intent(intent, cx)
                    });
                    let weak = view.downgrade();
                    let updates = Arc::clone(&backend);
                    let update_executor = cx.background_executor().clone();
                    let mut context = cx.to_async();
                    // This view-owned subscription must not count as finite work that quit waits for.
                    let listener = cx.spawn(async move |_, _| {
                        use futures::{FutureExt, select_biased};
                        let next_update = || {
                            events.next(|| {
                                update_executor.timer(std::time::Duration::from_millis(100))
                            })
                        };
                        // Keep an in-flight batch across lifecycle notifications.
                        let mut next = next_update().boxed_local().fuse();
                        loop {
                            select_biased! {
                                change=lifecycle.next().fuse()=>{
                                    if change.is_err() {break;}
                                    if lifecycle.snapshot().quit.phase.is_pending() {
                                        updates.cancel_scan_on_quit();
                                    }
                                    continue;
                                },
                                event=next=>if event.is_err() {break;},
                            }
                            next = next_update().boxed_local().fuse();
                            let backend = Arc::clone(&updates);
                            let snapshot = update_executor
                                .spawn(async move { backend.snapshot() })
                                .await;
                            if weak
                                .update(&mut context, |view, cx| {
                                    view.set_state(snapshot, cx);
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    });
                    let initial = Arc::clone(&backend);
                    let executor = cx.background_executor().clone();
                    let refresh = Arc::clone(&backend);
                    let refresh_executor = executor.clone();
                    let refresher = cx.spawn(async move |_, _| {
                        loop {
                            refresh_executor
                                .timer(std::time::Duration::from_secs(2))
                                .await;
                            let refresh = Arc::clone(&refresh);
                            refresh_executor
                                .spawn(async move {
                                    if let Some(host) = refresh.refresh_host() {
                                        let _ = refresh.request(&host, Request::Refresh);
                                    }
                                })
                                .await;
                        }
                    });
                    let work = runtime.action(cx, async move {
                        executor.spawn(async move { initial.initialize() }).await
                    });
                    Root {
                        view,
                        backend,
                        runtime,
                        work: Some(work),
                        work_queue: None,
                        loading_icons: BTreeSet::new(),
                        _events: listener,
                        _refresh: refresher,
                        _disk_access_prompt: disk_access_prompt,
                        _subscription: subscription,
                    }
                })
                .into())
        }))
}
