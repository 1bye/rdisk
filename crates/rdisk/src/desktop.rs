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
use std::{io, path::PathBuf, sync::Arc};

struct Root {
    view: Entity<DiskView>,
    backend: Arc<Backend>,
    runtime: RuntimeContext,
    work: Option<AsyncAction<(), io::Error>>,
    _events: gpui::Task<()>,
    _refresh: gpui::Task<()>,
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
            self.view.update(cx, |view, cx| {
                crate::icons::apply(view, ids, cx);
                cx.notify();
            });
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
            cx.background_executor()
                .spawn(async {
                    if let Err(error) = open_disk_access() {
                        rake::warn!(%error, "could not open Full Disk Access settings");
                    }
                })
                .detach();
            return;
        }
        if self.backend.snapshot().busy()
            || self.work.as_ref().is_some_and(|work| work.is_running(cx))
        {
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
        self.work = Some(self.runtime.action(cx, async move {
            executor
                .spawn(async move {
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
                        Intent::Select { ids, on } => backend
                            .request(host, Request::Selection { ids, on })
                            .map(|_| ()),
                        Intent::Plan { excluded } => backend.plan_excluding(host, &excluded),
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
                .await
        }));
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::div().size_full().child(self.view.clone())
    }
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

#[rake::app]
fn app() -> Result<App, Box<dyn std::error::Error>> {
    let home = std::env::var_os("RDISK_HOME")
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
        .try_root_with(move |runtime, _, cx| {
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
                            let snapshot = updates.snapshot();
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
                            let state = refresh.snapshot();
                            if state.phase != Phase::Ready || state.plan.is_some() {
                                continue;
                            }
                            let refresh = Arc::clone(&refresh);
                            refresh_executor
                                .spawn(async move {
                                    let _ = refresh.request(&state.host, Request::Refresh);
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
                        _events: listener,
                        _refresh: refresher,
                        _subscription: subscription,
                    }
                })
                .into())
        }))
}
