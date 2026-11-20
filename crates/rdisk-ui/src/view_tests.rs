//! Covers: viewport-bounded rendering, real wheel dispatch, deep scrolling and stable updates.
//! Real: DiskView, Rake views and GPUI's list/layout engine.
//! Doubles: GPUI TestPlatform; synthetic items, no filesystem or icon IO.
//! Requires: view-test-support and bundled fonts; no native GPU or real home.

use super::*;
use rdisk_model::{Identity, Selection};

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

fn test_context() -> gpui::TestAppContext {
    let cx = gpui::TestAppContext::single();
    cx.update(|cx| {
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
        DiskView::new(fixture, cx)
    });
    draw(&mut cx, window);
    let before = cx.read(|cx| {
        window
            .read(cx)
            .unwrap()
            .list
            .bounds_for_item(1)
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
        assert!(view.list.bounds_for_item(1).unwrap().size.height >= before + px(22.));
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

    click(&mut cx, window, gpui::point(px(100.), px(396.)));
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
            assert!(!view.connecting && view.add_host_focus.is_focused(window));
        })
        .expect("submit returns focus");
}

#[test]
fn disk_navigation_and_scan_are_separate_actions_in_the_empty_layout() {
    let mut cx = test_context();
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let window = cx.open_window(gpui::size(px(740.), px(420.)), |_, cx| {
        let mut state = state(0);
        state.phase = Phase::Idle;
        state.hosts.insert(
            "fixture".into(),
            crate::Host {
                machine: rdisk_model::Machine {
                    id: "fixture".into(),
                    name: "Fixture".into(),
                    ssh: None,
                },
                volumes: vec![rdisk_model::Volume {
                    mount: "/fixture".into(),
                    name: "Fixture disk".into(),
                    kind: VolumeKind::Ssd,
                    capacity: Bytes(1000),
                    free: Bytes(500),
                    removable: false,
                    external: false,
                }],
            },
        );
        DiskView::new(state, cx)
    });
    let captured = events.clone();
    let _subscription = window
        .update(&mut cx, |_, _, cx| {
            cx.subscribe_self(move |_, intent: &Intent, _| {
                captured.borrow_mut().push(intent.clone())
            })
        })
        .expect("subscribe to intents");
    draw(&mut cx, window);
    click(&mut cx, window, gpui::point(px(100.), px(100.)));
    assert!(
        matches!(events.borrow().as_slice(), [Intent::OpenDisk { root, .. }] if root == std::path::Path::new("/fixture"))
    );
    window
        .update(&mut cx, |view, window, cx| {
            assert_eq!(
                view.rows.len(),
                Category::ALL.len(),
                "idle view has no footer"
            );
            assert_eq!(
                view.rows
                    .iter()
                    .filter(|row| matches!(row.kind, ContentRow::Category(_)))
                    .count(),
                Category::ALL.len()
            );
            assert!(
                !view
                    .rows
                    .iter()
                    .any(|row| matches!(row.kind, ContentRow::Item(_)))
            );
            view.clean_focus.focus(window, cx);
        })
        .expect("focus Scan");
    draw(&mut cx, window);
    press_key(&mut cx, window, "enter");
    assert!(
        matches!(events.borrow().as_slice(), [Intent::OpenDisk { .. }, Intent::Scan { root, mode: rdisk_model::ScanMode::Quick, .. }] if root == std::path::Path::new("/fixture"))
    );
    click(&mut cx, window, gpui::point(px(610.), px(26.)));
    assert!(
        matches!(events.borrow().last(), Some(Intent::Scan { root, mode: rdisk_model::ScanMode::Deep, .. }) if root == std::path::Path::new("/fixture"))
    );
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
        DiskView::new(state, cx)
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

    let position = cx.read(|cx| {
        let view = window.read(cx).expect("view");
        let notice = view.list.bounds_for_item(0).expect("visible access notice");
        gpui::point(notice.right() - px(78.), notice.center().y)
    });
    click(&mut cx, window, position);
    assert!(matches!(
        events.borrow().as_slice(),
        [Intent::Cancel, Intent::AllowDiskAccess]
    ));

    window
        .update(&mut cx, |view, window, cx| {
            let mut next = view.state.clone();
            next.phase = Phase::Ready;
            next.message.clear();
            view.set_state(next, cx);
            view.clean_focus.focus(window, cx);
        })
        .expect("finish scan");
    draw(&mut cx, window);
    press_key(&mut cx, window, "enter");
    assert!(matches!(
        events.borrow().as_slice(),
        [Intent::Cancel, Intent::AllowDiskAccess, Intent::Plan]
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
        3,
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
    click(&mut cx, window, gpui::point(px(610.), px(26.)));
    assert!(
        matches!(events.borrow().last(), Some(Intent::Scan { root, mode: rdisk_model::ScanMode::Deep, .. }) if root == std::path::Path::new("/fixture"))
    );
}

#[test]
fn streamed_snapshots_preserve_rows_when_order_is_unchanged() {
    let mut cx = test_context();
    let window = cx.open_window(gpui::size(px(860.), px(560.)), |_, cx| {
        DiskView::new(state(5000), cx)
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
            assert_eq!(view.rows[1].key, "item-rust:04999");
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
                5001,
                "one project must remain one grouped row"
            );
            assert_eq!(view.rows[1].kind, ContentRow::Item(vec![4999, 5000]));

            let mut next = view.state.clone();
            next.items.remove(0);
            view.set_state(next, cx);
            assert_eq!(view.rows.len(), 5000);
            assert_eq!(view.rows[1].kind, ContentRow::Item(vec![4998, 4999]));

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
        DiskView::new(state(5000), cx)
    });
    draw(&mut cx, window);
    // Settle the post-layout height estimates as a native event loop would.
    draw(&mut cx, window);
    cx.read(|cx| {
        let view = window.read(cx).expect("view");
        assert_eq!(view.rows.len(), 5001);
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

    // Category headers have a different height from the unvisited item estimates.
    window
        .update(&mut cx, |view, _, cx| {
            let mut next = view.state.clone();
            for category in [Category::Logs, Category::Installers] {
                let mut item = next.items[0].clone();
                item.id = format!("{category:?}");
                item.category = category;
                next.items.push(item);
            }
            view.set_state(next, cx);
        })
        .expect("append mixed-height categories");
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
            "End must fully reveal a final category header"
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
