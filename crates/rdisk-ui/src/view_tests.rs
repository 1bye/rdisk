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
