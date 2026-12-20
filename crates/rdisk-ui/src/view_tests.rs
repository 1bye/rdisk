//! Covers: viewport-bounded rendering, real wheel dispatch, deep scrolling and stable updates.
//! Real: DiskView, Rake views and GPUI's list/layout engine.
//! Doubles: GPUI TestPlatform; synthetic items, no filesystem or icon IO.
//! Requires: view-test-support and bundled fonts; no native GPU or real home.

use super::*;
use rdisk_model::{Identity, Selection, Tier, VolumeKind};

fn state(count: usize) -> State {
    let items = (0..count)
        .map(|index| rdisk_model::Item {
            id: format!("rust:{index:05}"),
            rule: "rust".into(),
            path: format!("/fixture/project-{index:05}/target").into(),
            name: format!("project-{index:05}"),
            category: Category::Developer,
            tier: Tier::Rebuild,
            bytes: Bytes(4096),
            activity: Some(0),
            stale: true,
            regenerate: "Run cargo build".into(),
            action: CleanAction::Trash,
            identity: Identity {
                device: 0,
                inode: index as u64,
                changed_ns: 0,
            },
            docker_usage: Vec::new(),
        })
        .collect::<Vec<_>>();
    State {
        host: "fixture".into(),
        root: "/fixture".into(),
        disk_name: "Fixture".into(),
        phase: Phase::Ready,
        selection: Selection::automatic(&items),
        items,
        ..State::default()
    }
}

fn disk_view(state: State, cx: &mut Context<DiskView>) -> DiskView {
    let mut view = DiskView::new(state, cx);
    view.home = false;
    view
}

fn test_context() -> gpui::TestAppContext {
    let cx = gpui::TestAppContext::single();
    cx.update(|cx| {
        // Animations render their final state immediately so fixed-coordinate
        // clicks land on settled layout. Reduce-motion behavior is covered too.
        cx.set_reduce_motion(true);
        rake::theme::install(cx, Theme::default());
        cx.text_system()
            .add_fonts(vec![
                std::borrow::Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist.ttf")),
                std::borrow::Cow::Borrowed(include_bytes!("../../../assets/fonts/GeistMono.ttf")),
            ])
            .expect("fixture fonts");
    });
    cx
}

fn draw(cx: &mut gpui::TestAppContext, window: gpui::WindowHandle<DiskView>) {
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .expect("draw fixture");
}

#[test]
fn cleanup_report_reveals_skips_above_inventory() {
    let mut cx = test_context();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        disk_view(state(80), cx)
    });
    window
        .update(&mut cx, |view, _, cx| {
            view.list.scroll_to(gpui::ListOffset {
                item_ix: 40,
                offset_in_item: px(0.),
            });
            let mut next = view.state.clone();
            next.phase = Phase::Cleaned;
            next.report = Some(rdisk_model::CleanReport {
                skipped: vec![rdisk_model::Skipped {
                    path: next.items[0].path.clone(),
                    reason: "macOS blocked access to Trash.".into(),
                }],
                ..Default::default()
            });
            view.set_state(next, cx);
            assert_eq!(view.rows[0].kind, ContentRow::Skipped(0));
            assert_eq!(view.list.logical_scroll_top().item_ix, 0);
        })
        .expect("reveal cleanup skips");
    draw(&mut cx, window);
}

#[test]
fn skipped_only_plan_can_be_closed_with_the_keyboard() {
    let mut cx = test_context();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        let mut state = state(1);
        state.plan = Some(rdisk_model::CleanPlan {
            id: "fixture-plan".into(),
            root: state.root.clone(),
            items: vec![],
            skipped: vec![rdisk_model::Skipped {
                path: state.items[0].path.clone(),
                reason: "Path changed since scanning. Scan again.".into(),
            }],
            bytes: Bytes(0),
        });
        DiskView::new(state, cx)
    });
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let _subscription = window
        .update(&mut cx, |_, _, cx| {
            let events = events.clone();
            cx.subscribe_self(move |_, event: &Intent, _| events.borrow_mut().push(event.clone()))
        })
        .expect("subscribe to plan actions");
    draw(&mut cx, window);
    press_key(&mut cx, window, "tab");
    press_key(&mut cx, window, "enter");
    assert!(matches!(events.borrow().as_slice(), [Intent::DismissPlan]));
}

fn press_key(cx: &mut gpui::TestAppContext, window: gpui::WindowHandle<DiskView>, key: &str) {
    cx.update_window(window.into(), |_, window, cx| {
        let keystroke =
            gpui::Keystroke::parse_with_os(key, cx.platform_info().os).expect("valid test key");
        window.dispatch_event(
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
    })
    .expect("press key");
    cx.run_until_parked();
}

fn click(
    cx: &mut gpui::TestAppContext,
    window: gpui::WindowHandle<DiskView>,
    position: gpui::Point<gpui::Pixels>,
) {
    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("click view");
    cx.run_until_parked();
}

#[test]
fn docker_usage_expands_the_existing_list_row() {
    use rdisk_model::{DockerStorage, DockerUsage};

    let mut cx = test_context();
    let window = cx.open_window(gpui::size(px(740.), px(420.)), |_, cx| {
        let mut fixture = state(1);
        fixture.items[0].rule = "docker-cache".into();
        disk_view(fixture, cx)
    });
    draw(&mut cx, window);
    let item = cx.read(|cx| window.read(cx).unwrap().list.bounds_for_item(0).unwrap());
    click(
        &mut cx,
        window,
        gpui::point(item.left() + px(100.), item.center().y),
    );
    draw(&mut cx, window);
    let before = cx.read(|cx| {
        window
            .read(cx)
            .unwrap()
            .list
            .bounds_for_item(0)
            .unwrap()
            .size
            .height
    });
    window
        .update(&mut cx, |view, _, cx| {
            let mut next = view.state.clone();
            next.items[0].docker_usage.push(DockerUsage {
                storage: DockerStorage::LocalVolumes,
                bytes: Some(Bytes(80_000_000_000)),
                total: Some(6),
                active: Some(4),
            });
            view.set_state(next, cx);
        })
        .unwrap();
    draw(&mut cx, window);
    cx.read(|cx| {
        let view = window.read(cx).unwrap();
        assert!(view.list.bounds_for_item(0).unwrap().size.height >= before + px(22.));
    });
}

#[test]
fn add_host_modal_traps_focus_and_blocks_background_interactions() {
    let mut cx = test_context();
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let window = cx.open_window(gpui::size(px(740.), px(420.)), |_, cx| {
        DiskView::new(state(5000), cx)
    });
    let captured = events.clone();
    let _subscription = window
        .update(&mut cx, |_, _, cx| {
            cx.subscribe_self(move |_, intent: &Intent, _| {
                captured.borrow_mut().push(intent.clone())
            })
        })
        .expect("subscribe to modal intents");
    draw(&mut cx, window);
    let before = cx.read(|cx| {
        let view = window.read(cx).expect("view");
        (view.list.viewport_bounds(), view.list.logical_scroll_top())
    });

    click(&mut cx, window, gpui::point(px(370.), px(98.)));
    draw(&mut cx, window);
    window
        .update(&mut cx, |view, window, _| {
            assert!(view.connecting && view.host_focus.is_focused(window));
            assert_eq!(
                view.list.viewport_bounds(),
                before.0,
                "modal must not shift content"
            );
        })
        .expect("initial modal focus");
    press_key(&mut cx, window, "enter");
    assert!(events.borrow().is_empty(), "empty input must not submit");
    press_key(&mut cx, window, "shift-tab");
    window
        .update(&mut cx, |view, window, _| {
            assert!(
                view.host_cancel_focus.is_focused(window),
                "skip disabled Connect"
            );
        })
        .expect("reverse tab");
    press_key(&mut cx, window, "tab");
    window
        .update(&mut cx, |view, window, _| {
            assert!(view.host_focus.is_focused(window), "wrap to input");
        })
        .expect("forward tab");

    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                position: gpui::point(px(700.), px(360.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-300.))),
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("wheel behind modal");
    draw(&mut cx, window);
    cx.read(|cx| {
        assert_eq!(
            window.read(cx).expect("view").list.logical_scroll_top(),
            before.1
        )
    });
    click(&mut cx, window, gpui::point(px(700.), px(25.)));
    draw(&mut cx, window);
    window
        .update(&mut cx, |view, window, _| {
            assert!(!view.connecting && view.add_host_focus.is_focused(window));
        })
        .expect("outside dismissal focus");
    assert!(
        events.borrow().is_empty(),
        "outside click must not activate Clean"
    );

    press_key(&mut cx, window, "enter");
    draw(&mut cx, window);
    press_key(&mut cx, window, "tab");
    press_key(&mut cx, window, "enter");
    draw(&mut cx, window);
    window
        .update(&mut cx, |view, window, _| {
            assert!(!view.connecting && view.add_host_focus.is_focused(window));
        })
        .expect("Cancel returns focus");
    press_key(&mut cx, window, "enter");
    draw(&mut cx, window);
    press_key(&mut cx, window, "escape");
    draw(&mut cx, window);
    window
        .update(&mut cx, |view, window, _| {
            assert!(!view.connecting && view.add_host_focus.is_focused(window));
        })
        .expect("Escape returns focus");

    press_key(&mut cx, window, "enter");
    draw(&mut cx, window);
    cx.simulate_keystrokes(window.into(), "d e v b o x");
    draw(&mut cx, window);
    press_key(&mut cx, window, "tab");
    press_key(&mut cx, window, "tab");
    window
        .update(&mut cx, |view, window, _| {
            assert!(view.host_connect_focus.is_focused(window));
        })
        .expect("Connect enters tab order");
    press_key(&mut cx, window, "tab");
    window
        .update(&mut cx, |view, window, _| {
            assert!(
                view.host_focus.is_focused(window),
                "focus must stay in modal"
            );
        })
        .expect("wrap to host");
    press_key(&mut cx, window, "enter");
    draw(&mut cx, window);
    assert!(matches!(events.borrow().as_slice(), [Intent::Connect(host)] if host == "devbox"));
    window
        .update(&mut cx, |view, window, _| {
            assert!(view.connecting && view.host_cancel_focus.is_focused(window));
            assert!(
                view.connect_progress()
                    .is_some_and(|c| c.step == crate::ConnectStep::Connecting)
            );
        })
        .expect("submit keeps the dialog open with progress");
    window
        .update(&mut cx, |view, window, cx| view.connect_host(window, cx))
        .expect("resubmit while running");
    assert_eq!(events.borrow().len(), 1, "a running attempt is not resent");

    let report = |step, error: Option<&'static str>| {
        move |view: &mut DiskView, _: &mut Window, cx: &mut Context<DiskView>| {
            let mut next = view.state.clone();
            next.connect = Some(crate::Connecting {
                host: "devbox".into(),
                step,
                agent_bytes: Some(2_100_000),
                error: error.map(str::to_owned),
            });
            view.set_state(next, cx);
        }
    };
    window
        .update(
            &mut cx,
            report(
                crate::ConnectStep::Installing,
                Some("Permission denied (publickey)"),
            ),
        )
        .expect("report failure");
    draw(&mut cx, window);
    press_key(&mut cx, window, "tab");
    press_key(&mut cx, window, "tab");
    window
        .update(&mut cx, |view, window, _| {
            assert!(
                view.host_focus.is_focused(window),
                "failure re-enables the field"
            );
        })
        .expect("field focus after failure");
    press_key(&mut cx, window, "enter");
    assert_eq!(events.borrow().len(), 2, "Enter retries after a failure");

    window
        .update(&mut cx, report(crate::ConnectStep::Done, None))
        .expect("report success");
    draw(&mut cx, window);
    window
        .update(&mut cx, |view, window, _| {
            assert!(!view.connecting && view.add_host_focus.is_focused(window));
        })
        .expect("success closes the dialog and returns focus");
}

#[test]
fn home_opens_disks_quick_scan_and_back_and_keeps_cached_scan_summaries() {
    let mut cx = test_context();
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let window = cx.open_window(gpui::size(px(740.), px(420.)), |_, cx| {
        let mut initial = state(0);
        initial.phase = Phase::Idle;
        initial.root = "/other".into();
        initial.host = "local".into();
        initial.hosts.insert(
            "local".into(),
            crate::Host {
                machine: rdisk_model::Machine {
                    id: "local".into(),
                    name: "This Mac".into(),
                    ssh: None,
                },
                volumes: [("/fixture", "Fixture disk"), ("/other", "Other disk")]
                    .into_iter()
                    .map(|(mount, name)| Volume {
                        mount: mount.into(),
                        name: name.into(),
                        kind: VolumeKind::Ssd,
                        capacity: Bytes(100_000),
                        free: Bytes(5000),
                        removable: false,
                        external: false,
                    })
                    .collect(),
            },
        );
        DiskView::new(initial, cx)
    });
    let captured = events.clone();
    let _subscription = window
        .update(&mut cx, |_, _, cx| {
            cx.subscribe_self(move |_, intent: &Intent, _| {
                captured.borrow_mut().push(intent.clone())
            })
        })
        .expect("subscribe to disk intents");

    draw(&mut cx, window);
    assert!(cx.read(|cx| window.read(cx).unwrap().home));
    click(&mut cx, window, gpui::point(px(105.), px(116.)));
    assert!(
        matches!(events.borrow().as_slice(),[Intent::Scan {root,mode:ScanMode::Quick,..}] if root==std::path::Path::new("/fixture")),
        "{:?}",
        events.borrow()
    );
    window
        .update(&mut cx, |view, _, cx| {
            let mut fixture = state(1);
            fixture.host = "local".into();
            fixture.hosts = view.state.hosts.clone();
            fixture.disk_name = "Fixture disk".into();
            fixture.scan_finished_at = Some(SystemTime::now());
            view.set_state(fixture, cx);
        })
        .expect("finish disk scan");
    draw(&mut cx, window);
    assert!(!cx.read(|cx| window.read(cx).unwrap().home));

    click(&mut cx, window, gpui::point(px(175.), px(26.)));
    draw(&mut cx, window);
    assert!(cx.read(|cx| window.read(cx).unwrap().disk_menu));
    press_key(&mut cx, window, "escape");
    assert!(!cx.read(|cx| window.read(cx).unwrap().disk_menu));

    click(&mut cx, window, gpui::point(px(110.), px(26.)));
    draw(&mut cx, window);
    assert!(cx.read(|cx| window.read(cx).unwrap().home));
    click(&mut cx, window, gpui::point(px(645.), px(190.)));
    assert!(
        matches!(events.borrow().last(),Some(Intent::Scan {root,mode:ScanMode::Quick,..}) if root==std::path::Path::new("/other")),
        "{:?}",
        events.borrow()
    );
    window
        .update(&mut cx, |view, _, cx| {
            let mut other = view.state.clone();
            other.root = "/other".into();
            other.phase = Phase::Scanning;
            other.scan_finished_at = None;
            view.set_state(other, cx);
            let summary = view
                .summaries
                .get(&("local".into(), "/fixture".into()))
                .expect("last scan retained after disk switch");
            assert_eq!(summary.selected, 4096);
        })
        .unwrap();
}

#[test]
fn map_tab_starts_explicitly_and_drills_with_keyboard_and_breadcrumb() {
    use rdisk_model::{MapKind, MapNode, MapSnapshot};

    let mut cx = test_context();
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let window = cx.open_window(gpui::size(px(960.), px(620.)), |_, cx| {
        disk_view(state(2), cx)
    });
    let captured = events.clone();
    let _subscription = window
        .update(&mut cx, |_, _, cx| {
            cx.subscribe_self(move |_, intent: &Intent, _| {
                captured.borrow_mut().push(intent.clone())
            })
        })
        .expect("subscribe to map intents");
    let click_control = |cx: &mut gpui::TestAppContext, selector| {
        let bounds = gpui::VisualTestContext::from_window(window.into(), cx)
            .debug_bounds(selector)
            .expect("map control is rendered");
        click(cx, window, bounds.center());
    };
    draw(&mut cx, window);
    click_control(&mut cx, "tab-map");
    draw(&mut cx, window);
    assert!(cx.read(|cx| window.read(cx).unwrap().map_view.active));
    assert!(
        events.borrow().is_empty(),
        "switching tabs must not start a map"
    );
    click_control(&mut cx, "map-start");
    assert!(matches!(events.borrow().as_slice(), [Intent::Map]));

    fn folder(name: &str, size: u64, children: Vec<MapNode>) -> MapNode {
        MapNode {
            name: name.into(),
            kind: MapKind::Directory,
            bytes: Bytes(size),
            files: 1,
            modified: 0,
            children,
        }
    }
    window
        .update(&mut cx, |view, window, cx| {
            let root = folder(
                "fixture",
                81_920,
                vec![
                    folder(
                        "project-00000",
                        65_536,
                        vec![folder("target", 61_440, vec![])],
                    ),
                    folder(
                        "project-00001",
                        16_384,
                        vec![folder("target", 12_288, vec![])],
                    ),
                ],
            );
            let mut next = view.state.clone();
            next.map = Some(Arc::new(MapSnapshot {
                root: next.root.clone(),
                tree: root,
                measured: Bytes(81_920),
                used: Bytes(163_840),
                cached: false,
                complete: true,
            }));
            view.set_state(next, cx);
            view.map_view.keyboard.focus(window, cx);
        })
        .expect("publish map");
    draw(&mut cx, window);
    press_key(&mut cx, window, "down");
    press_key(&mut cx, window, "enter");
    draw(&mut cx, window);
    assert_eq!(
        cx.read(|cx| window.read(cx).unwrap().map_view.location_depth()),
        1
    );
    click_control(&mut cx, "map-crumb-0");
    draw(&mut cx, window);
    assert_eq!(
        cx.read(|cx| window.read(cx).unwrap().map_view.location_depth()),
        0
    );
    press_key(&mut cx, window, "down");
    draw(&mut cx, window);
    click_control(&mut cx, "map-show-items");
    draw(&mut cx, window);
    cx.read(|cx| {
        let view = window.read(cx).unwrap();
        assert!(!view.map_view.active, "Show items opens Clean");
        assert_eq!(
            view.item_filter,
            Some(BTreeSet::from(["rust:00000".into()]))
        );
        assert_eq!(view.rows.len(), 1);
    });
}

#[test]
fn row_actions_reveal_and_exclude_only_the_expanded_project() {
    let mut cx = test_context();
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let window = cx.open_window(gpui::size(px(960.), px(620.)), |_, cx| {
        let mut fixture = state(2);
        fixture.host = "local".into();
        disk_view(fixture, cx)
    });
    let captured = events.clone();
    let _subscription = window
        .update(&mut cx, |_, _, cx| {
            cx.subscribe_self(move |_, intent: &Intent, _| {
                captured.borrow_mut().push(intent.clone())
            })
        })
        .unwrap();
    draw(&mut cx, window);
    let first = cx.read(|cx| window.read(cx).unwrap().list.bounds_for_item(0).unwrap());
    click(
        &mut cx,
        window,
        gpui::point(first.left() + px(100.), first.top() + px(18.)),
    );
    draw(&mut cx, window);
    cx.read(|cx| {
        let view = window.read(cx).unwrap();
        assert_eq!(view.expanded_item.as_deref(), Some("rust:00000"));
        assert!(view.list.bounds_for_item(0).unwrap().size.height > px(ITEM_HEIGHT));
    });
    if cfg!(target_os = "macos") {
        click(
            &mut cx,
            window,
            gpui::point(first.right() - px(135.), first.top() + px(18.)),
        );
        assert!(
            events
                .borrow()
                .iter()
                .any(|intent| matches!(intent,Intent::Reveal(id) if id=="rust:00000"))
        );
    }
    click(
        &mut cx,
        window,
        gpui::point(first.right() - px(103.), first.top() + px(18.)),
    );
    draw(&mut cx, window);
    cx.read(|cx| {
        let view = window.read(cx).unwrap();
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].key, "item-rust:00001");
        assert_eq!(view.cleaned_totals(), (4096, 4096));
    });
    window
        .update(&mut cx, |view, window, cx| {
            view.clean_focus.focus(window, cx)
        })
        .unwrap();
    press_key(&mut cx, window, "enter");
    assert!(
        matches!(events.borrow().last(),Some(Intent::Plan {excluded,..}) if excluded==&["rust:00000"])
    );
}

#[test]
fn review_groups_by_action_and_traps_focus_on_visible_buttons() {
    let mut cx = test_context();
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let window = cx.open_window(gpui::size(px(960.), px(620.)), |_, cx| {
        let mut fixture = state(2);
        fixture.items[1].action = CleanAction::Tool(Tool::Uv);
        fixture.plan = Some(rdisk_model::CleanPlan {
            id: "review-token".into(),
            root: fixture.root.clone(),
            items: fixture.items.clone(),
            skipped: vec![],
            bytes: Bytes(8192),
        });
        disk_view(fixture, cx)
    });
    let captured = events.clone();
    let _subscription = window
        .update(&mut cx, |_, _, cx| {
            cx.subscribe_self(move |_, intent: &Intent, _| {
                captured.borrow_mut().push(intent.clone())
            })
        })
        .unwrap();
    draw(&mut cx, window);
    window
        .update(&mut cx, |view, window, _| {
            let [trash, tools] = review_groups(view.state.plan.as_ref().unwrap());
            assert_eq!(trash.items[0].id, "rust:00000");
            assert_eq!(tools.items[0].id, "rust:00001");
            assert_eq!(view.plan_groups, BTreeSet::from([1]));
            assert!(view.sheet_focus[2].is_focused(window));
        })
        .unwrap();
    press_key(&mut cx, window, "shift-tab");
    press_key(&mut cx, window, "shift-tab");
    press_key(&mut cx, window, "enter");
    assert!(cx.read(|cx| window.read(cx).unwrap().plan_groups.contains(&0)));
    press_key(&mut cx, window, "shift-tab");
    press_key(&mut cx, window, "enter");
    assert!(matches!(events.borrow().as_slice(),[Intent::Clean(id)] if id=="review-token"));
    press_key(&mut cx, window, "escape");
    assert!(matches!(events.borrow().last(), Some(Intent::DismissPlan)));
}

#[test]
fn primary_action_stops_scanning_and_only_plans_when_ready() {
    let mut cx = test_context();
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let window = cx.open_window(gpui::size(px(740.), px(420.)), |_, cx| {
        let mut state = state(10);
        state.phase = Phase::Scanning;
        state.needs_disk_access = true;
        state.message = "/private/scan/path/should-not-appear".into();
        disk_view(state, cx)
    });
    let captured = events.clone();
    let _subscription = window
        .update(&mut cx, |view, window, cx| {
            view.clean_focus.focus(window, cx);
            cx.subscribe_self(move |_, intent: &Intent, _| {
                captured.borrow_mut().push(intent.clone())
            })
        })
        .expect("subscribe to real view intents");
    draw(&mut cx, window);
    press_key(&mut cx, window, "enter");
    assert!(matches!(events.borrow().as_slice(), [Intent::Cancel]));

    window
        .update(&mut cx, |view, window, cx| {
            let mut next = view.state.clone();
            next.phase = Phase::Ready;
            next.refreshing_scan = true;
            view.set_state(next, cx);
            view.clean_focus.focus(window, cx);
        })
        .expect("start a background refresh");
    draw(&mut cx, window);
    assert!(cx.read(|cx| !window.read(cx).unwrap().rendered_rows.is_empty()));
    press_key(&mut cx, window, "enter");
    assert!(matches!(events.borrow().as_slice(), [Intent::Cancel]));

    window
        .update(&mut cx, |view, window, cx| {
            let mut next = view.state.clone();
            next.refreshing_scan = false;
            next.message.clear();
            view.set_state(next, cx);
            view.clean_focus.focus(window, cx);
        })
        .expect("finish the background refresh");
    draw(&mut cx, window);
    press_key(&mut cx, window, "enter");
    assert!(matches!(
        events.borrow().as_slice(),
        [Intent::Cancel, Intent::Plan { .. }]
    ));

    window
        .update(&mut cx, |view, _, cx| {
            let mut next = view.state.clone();
            next.selection.0.clear();
            view.set_state(next, cx);
        })
        .expect("clear selection");
    draw(&mut cx, window);
    press_key(&mut cx, window, "enter");
    assert_eq!(
        events.borrow().len(),
        2,
        "disabled Clean must not emit a plan"
    );

    window
        .update(&mut cx, |view, _, cx| {
            let mut next = view.state.clone();
            next.phase = Phase::Failed;
            next.message = format!(
                "Path changed since scanning. Scan again.\n{}",
                next.items[0].path.display()
            );
            view.set_state(next, cx);
        })
        .expect("show stale plan error");
    draw(&mut cx, window);
    click(&mut cx, window, gpui::point(px(626.), px(26.)));
    assert!(
        matches!(events.borrow().last(), Some(Intent::Scan { root, mode: rdisk_model::ScanMode::Deep, .. }) if root == std::path::Path::new("/fixture"))
    );
}

#[test]
fn checkboxes_toggle_immediately_during_a_refresh() {
    let mut cx = test_context();
    let mut snapshot = state(2);
    snapshot.refreshing_scan = true;
    let window = cx.open_window(gpui::size(px(960.), px(620.)), |_, cx| {
        disk_view(snapshot.clone(), cx)
    });
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let captured = events.clone();
    let _subscription = window
        .update(&mut cx, |_, _, cx| {
            cx.subscribe_self(move |_, intent: &Intent, _| {
                captured.borrow_mut().push(intent.clone())
            })
        })
        .expect("subscribe to checkbox clicks");
    draw(&mut cx, window);
    let bounds = |cx: &mut gpui::TestAppContext, selector| {
        gpui::VisualTestContext::from_window(window.into(), cx)
            .debug_bounds(selector)
            .expect("checkbox is rendered")
            .center()
    };
    let category = bounds(&mut cx, "select-Developer");
    let row = bounds(&mut cx, "select-rust:00000");
    click(&mut cx, window, category);
    click(&mut cx, window, row);
    click(&mut cx, window, row);
    assert!(matches!(
        events.borrow().as_slice(),
        [Intent::Select { on: false, revision: 1, ids: group, .. },
         Intent::Select { on: true, revision: 2, ids: first, .. },
         Intent::Select { on: false, revision: 3, ids: second, .. }]
            if group.len() == 2 && first == &["rust:00000"] && second == first
    ));
    window
        .update(&mut cx, |view, _, cx| {
            assert!(view.state.selection.0.is_empty());
            view.set_state(snapshot.clone(), cx);
            assert!(
                view.state.selection.0.is_empty(),
                "refresh must preserve pending clicks"
            );

            snapshot.refreshing_scan = false;
            snapshot.selection_revision = 3;
            snapshot.selection.0.clear();
            view.set_state(snapshot, cx);
            assert!(view.pending_selection.is_empty(), "all clicks acknowledged");
        })
        .expect("reconcile selection with backend snapshots");
}

#[test]
fn streamed_snapshots_preserve_rows_when_order_is_unchanged() {
    let mut cx = test_context();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        disk_view(state(5000), cx)
    });
    let started = std::time::Instant::now();
    window
        .update(&mut cx, |view, _, cx| {
            let focus = view.rows[4000].focus.clone();
            let rebuilds = view.row_rebuilds;
            for step in 0..100 {
                let mut next = view.state.clone();
                next.message = format!("Scan update {step}");
                for item in &mut next.items {
                    item.bytes.0 += 1;
                }
                view.set_state(next, cx);
            }
            assert_eq!(view.rows[4000].focus, focus);
            assert_eq!(view.state.items[0].bytes, Bytes(4196));
            assert_eq!(
                view.row_rebuilds, rebuilds,
                "size/status updates rebuilt rows despite unchanged order"
            );
        })
        .expect("stream size and status updates");
    eprintln!("100 snapshots / 5000 items: {:?}", started.elapsed());

    window
        .update(&mut cx, |view, _, cx| {
            view.list.scroll_to(gpui::ListOffset {
                item_ix: 4000,
                offset_in_item: px(3.),
            });
            let key = view.rows[4000].key.clone();
            let focus = view.rows[4000].focus.clone();
            let rebuilds = view.row_rebuilds;
            let mut next = view.state.clone();
            next.items[4999].bytes = Bytes(1_000_000);
            view.set_state(next, cx);
            assert_eq!(view.rows[0].key, "item-rust:04999");
            let top = view.list.logical_scroll_top();
            assert_eq!(view.rows[top.item_ix].key, key);
            assert_eq!(view.rows[top.item_ix].focus, focus);
            assert_eq!(top.offset_in_item, px(3.));
            assert_eq!(view.row_rebuilds, rebuilds + 1);

            let mut next = view.state.clone();
            let mut sibling = next.items[4999].clone();
            sibling.id = "rust:sibling".into();
            sibling.path.set_file_name("other-target");
            next.items.push(sibling);
            view.set_state(next, cx);
            assert_eq!(
                view.rows.len(),
                5000,
                "one project must remain one grouped row"
            );
            assert_eq!(view.rows[0].kind, ContentRow::Item(vec![4999, 5000]));

            let mut next = view.state.clone();
            next.items.remove(0);
            view.set_state(next, cx);
            assert_eq!(view.rows.len(), 4999);
            assert_eq!(view.rows[0].kind, ContentRow::Item(vec![4998, 4999]));

            let mut next = view.state.clone();
            next.host = "another-host".into();
            view.set_state(next, cx);
            assert_eq!(
                view.list.logical_scroll_top().item_ix,
                0,
                "switching hosts must reset the viewport even with identical row keys"
            );
        })
        .expect("reorder and change grouped membership");
}

#[test]
fn large_list_only_builds_the_viewport_and_preserves_its_anchor() {
    let mut cx = test_context();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        disk_view(state(5000), cx)
    });
    draw(&mut cx, window);
    // Settle the post-layout height estimates as a native event loop would.
    draw(&mut cx, window);
    cx.read(|cx| {
        let view = window.read(cx).expect("view");
        assert_eq!(view.rows.len(), 5000);
        assert!(!view.rendered_rows.is_empty());
        assert!(
            view.rendered_rows.len() < 64,
            "built {} rows for a single viewport",
            view.rendered_rows.len()
        );
    });

    window
        .update(&mut cx, |view, _, cx| {
            view.rendered_rows.clear();
            view.list.scroll_to_reveal_item(4000);
            cx.notify();
        })
        .expect("scroll deeply");
    draw(&mut cx, window);
    let (top, position) = cx.read(|cx| {
        let view = window.read(cx).expect("view");
        assert!(
            view.rendered_rows.iter().any(|index| *index >= 4000),
            "deep row was not built: rows={:?}, top={:?}, bounds={:?}",
            view.rendered_rows,
            view.list.logical_scroll_top(),
            view.list.viewport_bounds()
        );
        assert!(
            view.rendered_rows.len() < 64,
            "deep scroll built {} rows",
            view.rendered_rows.len()
        );
        (
            view.list.logical_scroll_top(),
            view.list.viewport_bounds().center(),
        )
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                position,
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-84.))),
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("wheel input");
    draw(&mut cx, window);
    cx.read(|cx| {
        assert_ne!(
            window
                .read(cx)
                .expect("view")
                .list
                .logical_scroll_top()
                .item_ix,
            top.item_ix,
            "wheel event must move the real list"
        )
    });

    window
        .update(&mut cx, |view, _, cx| {
            let top = view.list.logical_scroll_top();
            let key = view.rows[top.item_ix].key.clone();
            let focus = view.rows[top.item_ix].focus.clone();
            let mut next = view.state.clone();
            next.selection.0.clear();
            view.set_state(next, cx);
            let after = view.list.logical_scroll_top();
            assert_eq!(
                view.rows[after.item_ix].key, key,
                "selection update moved the visible item"
            );
            assert_eq!(
                view.rows[after.item_ix].focus, focus,
                "selection update lost its focus owner"
            );
        })
        .expect("update selection");

    // Expanded rows have a different height from the unvisited item estimates.
    window
        .update(&mut cx, |view, _, cx| {
            let last = view.rows.len() - 1;
            let ContentRow::Item(indices) = &view.rows[last].kind else {
                panic!("expected last project")
            };
            let id = view.state.items[indices[0]].id.clone();
            view.toggle_item(&id, last, cx);
        })
        .expect("expand the last project");
    cx.simulate_window_resize(window.into(), gpui::size(px(740.), px(420.)));
    draw(&mut cx, window);
    draw(&mut cx, window);
    window
        .update(&mut cx, |view, window, cx| {
            view.list_focus.focus(window, cx);
            view.rendered_rows.clear();
        })
        .expect("focus resized list");
    cx.simulate_keystrokes(window.into(), "end");
    draw(&mut cx, window);
    cx.read(|cx| {
        let view = window.read(cx).expect("view");
        let last = view.rows.len() - 1;
        let bounds = view
            .list
            .bounds_for_item(last)
            .expect("End must reach the last row after resizing");
        assert!(
            bounds.bottom() <= view.list.viewport_bounds().bottom() + px(1.),
            "End must fully reveal the last expanded project"
        );
        assert!(view.rendered_rows.len() < 64);
    });
    cx.simulate_keystrokes(window.into(), "home");
    draw(&mut cx, window);
    cx.read(|cx| {
        assert_eq!(
            window
                .read(cx)
                .expect("view")
                .list
                .logical_scroll_top()
                .item_ix,
            0
        );
    });
}

/// Same fixtures as `test_context` but with motion enabled, so retained
/// closing states and eased values can be observed before they settle.
fn test_context_motion() -> gpui::TestAppContext {
    let cx = gpui::TestAppContext::single();
    cx.update(|cx| {
        cx.set_reduce_motion(false);
        rake::theme::install(cx, Theme::default());
        cx.text_system()
            .add_fonts(vec![
                std::borrow::Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist.ttf")),
                std::borrow::Cow::Borrowed(include_bytes!("../../../assets/fonts/GeistMono.ttf")),
            ])
            .expect("fixture fonts");
    });
    cx
}

fn plan(items: &[rdisk_model::Item]) -> rdisk_model::CleanPlan {
    rdisk_model::CleanPlan {
        id: "fixture-plan".into(),
        root: "/fixture".into(),
        items: items.to_vec(),
        skipped: vec![],
        bytes: Bytes(items.iter().map(|item| item.bytes.0).sum()),
    }
}

#[test]
fn dismissed_plan_sheet_is_retained_for_the_close_animation() {
    let mut cx = test_context_motion();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        let mut fixture = state(1);
        fixture.plan = Some(plan(&fixture.items));
        DiskView::new(fixture, cx)
    });
    window
        .update(&mut cx, |view, _, cx| {
            let mut next = view.state.clone();
            next.plan = None;
            view.set_state(next, cx);
            assert!(view.closing_plan.is_some());
        })
        .expect("retain dismissed plan");
    cx.executor()
        .advance_clock(motion::QUICK + std::time::Duration::from_millis(50));
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(window.read(cx).expect("view").closing_plan.is_none());
    });
}

#[test]
fn dismissed_host_dialog_is_retained_for_the_close_animation() {
    let mut cx = test_context_motion();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        disk_view(state(1), cx)
    });
    window
        .update(&mut cx, |view, window, cx| {
            view.connecting = true;
            view.dismiss_host_dialog(window, cx);
            assert!(view.connecting && view.connecting_closing);
        })
        .expect("retain closing dialog");
    cx.executor()
        .advance_clock(motion::QUICK + std::time::Duration::from_millis(50));
    cx.run_until_parked();
    window
        .update(&mut cx, |view, _, _| assert!(!view.connecting))
        .expect("dialog dropped after close");
}

#[test]
fn reduce_motion_drops_closing_state_and_snaps_bands_immediately() {
    let mut cx = test_context();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        let mut fixture = state(1);
        fixture.plan = Some(plan(&fixture.items));
        disk_view(fixture, cx)
    });
    window
        .update(&mut cx, |view, window, cx| {
            view.connecting = true;
            view.dismiss_host_dialog(window, cx);
            assert!(!view.connecting && !view.connecting_closing);
            let mut next = view.state.clone();
            next.plan = None;
            next.items[0].bytes = Bytes(1 << 20);
            view.set_state(next, cx);
            assert!(view.closing_plan.is_none());
            assert_eq!(
                view.eased_bands,
                view.band_bytes().map(|bytes| bytes as f64),
                "bands snap to the new target under reduce motion"
            );
        })
        .expect("reduce motion settles immediately");
}

#[test]
fn matrix_bands_ease_toward_streamed_updates() {
    let mut cx = test_context_motion();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        let mut fixture = state(4);
        fixture.hosts.insert(
            fixture.host.clone(),
            Host {
                machine: rdisk_model::Machine {
                    id: fixture.host.clone(),
                    name: "Fixture".into(),
                    ssh: None,
                },
                volumes: vec![Volume {
                    mount: fixture.root.clone(),
                    name: fixture.disk_name.clone(),
                    kind: VolumeKind::Ssd,
                    capacity: Bytes(1_000_000),
                    free: Bytes(400_000),
                    removable: false,
                    external: false,
                }],
            },
        );
        disk_view(fixture, cx)
    });
    draw(&mut cx, window);
    window
        .update(&mut cx, |view, _, cx| {
            let mut next = view.state.clone();
            next.items[0].bytes.0 += 1;
            view.set_state(next, cx);
            assert!(
                view.band_animation.is_none(),
                "sub-dot change schedules no work"
            );

            let mut next = view.state.clone();
            next.items.iter_mut().for_each(|item| item.bytes.0 *= 8);
            view.set_state(next, cx);
            assert!(view.band_animation.is_some(), "visible change animates");
            assert_ne!(view.eased_bands, view.band_target);

            let mut next = view.state.clone();
            next.message = "Unrelated status".into();
            view.set_state(next, cx);
            assert!(view.band_animation.is_some());
        })
        .expect("start band chase");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    window
        .update(&mut cx, |view, _, cx| {
            assert_eq!(view.eased_bands, view.band_target, "bands settled");
            assert!(view.band_animation.is_none());

            view.map_view.active = true;
            let mut next = view.state.clone();
            next.items.iter_mut().for_each(|item| item.bytes.0 *= 2);
            view.set_state(next, cx);
            assert_eq!(view.eased_bands, view.band_target);
            assert!(view.band_animation.is_none(), "Map hides the matrix");
        })
        .expect("settle and switch tabs");
}

#[test]
fn streaming_keeps_inventory_rows_until_the_list_is_visible_again() {
    let mut cx = test_context();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        disk_view(state(2), cx)
    });
    window
        .update(&mut cx, |view, _, cx| {
            let rebuilds = view.row_rebuilds;
            let first_focus = view.rows[0].focus.clone();
            for count in 3..7 {
                let mut next = state(count);
                next.phase = Phase::Scanning;
                view.set_state(next, cx);
            }
            assert_eq!(view.row_rebuilds, rebuilds);
            assert_eq!(view.rows.len(), 2);
            let mut next = view.state.clone();
            next.phase = Phase::Ready;
            view.set_state(next, cx);
            assert_eq!(view.row_rebuilds, rebuilds + 1);
            assert_eq!(view.rows.len(), 6);
            assert_eq!(view.rows[0].focus, first_focus);
        })
        .expect("publish streamed inventory");
}
