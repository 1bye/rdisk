//! Covers: public protocol sequencing, exact plans, selection invalidation, and cancellation.
//! Real: headless session, scanner, rules, and temporary filesystem. Doubles: none.
//! Requires: none. Every session uses an explicit temporary home and state.

use rdisk_model::{Request, Response};
use rdisk_scan::Cancellation;
use std::{fs, sync::Mutex};

fn call(session: &mut rdisk_agent::Session, request: Request) -> Vec<Response> {
    let replies = Mutex::new(Vec::new());
    session.handle(request, &Cancellation::default(), |r| {
        replies.lock().expect("responses").push(r)
    });
    replies.into_inner().expect("responses")
}

#[test]
fn quick_scan_issues_a_plan_and_deep_scan_restores_full_coverage() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path().join("home");
    let cache = home.join(".npm/_cacache");
    fs::create_dir_all(&cache).expect("cache directory");
    fs::write(cache.join("data"), [1; 8192]).expect("cache data");
    for folder in [
        "Projects/app",
        "Projects/linked/app",
        "Library/Containers/hidden/app",
    ] {
        let project = home.join(folder);
        fs::create_dir_all(project.join("target")).expect("target");
        fs::write(project.join("Cargo.toml"), "[package]").expect("marker");
        fs::write(project.join("target/output"), [2; 8192]).expect("output");
    }
    fs::write(home.join("Projects/linked/.git"), "gitdir: /unread").expect("worktree marker");
    let mut session = rdisk_agent::Session::new(
        home.clone(),
        tree.path().join("state"),
        tree.path().join("trash"),
    )
    .expect("session");
    let root = fs::canonicalize(home).expect("canonical fixture");
    let results = |responses: Vec<Response>| {
        assert!(matches!(responses.last(), Some(Response::Ready)));
        responses
            .into_iter()
            .find_map(|response| match response {
                Response::Results(items) => Some(items),
                _ => None,
            })
            .expect("scan results")
    };
    let quick = results(call(
        &mut session,
        Request::QuickScan {
            root: root.clone(),
            stale_days: 30,
        },
    ));
    assert_eq!(quick.len(), 2);
    assert!(
        quick
            .iter()
            .any(|item| item.path == root.join("Projects/app/target"))
    );
    assert!(quick.iter().all(|item| item.bytes.0 > 0));
    assert!(matches!(
        call(&mut session, Request::Refresh).as_slice(),
        [Response::Ready]
    ));
    let replies = call(&mut session, Request::Plan);
    let [Response::Plan(plan), Response::Ready] = replies.as_slice() else {
        panic!("quick scan should support an exact plan");
    };
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].path, root.join(".npm/_cacache"));
    assert!(plan.bytes.0 > 0);

    let deep = results(call(
        &mut session,
        Request::Scan {
            root,
            stale_days: 30,
        },
    ));
    assert_eq!(deep.len(), 4);
    assert!(quick.iter().all(|item| deep.contains(item)));
    assert!(matches!(
        call(
            &mut session,
            Request::Clean {
                plan_id: plan.id.clone()
            }
        )
        .as_slice(),
        [Response::Error(_)]
    ));
    assert!(cache.join("data").is_file());
}

#[test]
fn quick_plan_excludes_a_cache_changed_after_sizing() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path().join("home");
    let stable = home.join(".npm/_cacache");
    let changing = home.join(".cargo/registry");
    for path in [&stable, &changing] {
        fs::create_dir_all(path).expect("cache directory");
        fs::write(path.join("initial"), [1; 8192]).expect("cache data");
    }
    let mut session = rdisk_agent::Session::new(
        home.clone(),
        tree.path().join("state"),
        tree.path().join("trash"),
    )
    .expect("session");
    let changing = fs::canonicalize(changing).expect("changing cache path");
    session.handle(
        Request::QuickScan { root: home, stale_days: 30 },
        &Cancellation::default(),
        |response| {
            if matches!(response, Response::Scan(rdisk_model::ScanEvent::Sized(item)) if item.path == changing) {
                fs::write(changing.join("new"), [2; 8192]).expect("change cache during scan");
            }
        },
    );
    let replies = call(&mut session, Request::Plan);
    let [Response::Plan(plan), Response::Ready] = replies.as_slice() else {
        panic!("the stable cache should still be plannable");
    };
    assert_eq!(plan.items.len(), 1);
    assert_eq!(
        plan.items[0].path,
        fs::canonicalize(stable).expect("stable cache path")
    );
}

#[test]
fn plan_tokens_are_required_and_selection_changes_invalidate_them() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path().join("home");
    fs::create_dir_all(home.join(".npm/_cacache")).expect("fixture cache");
    fs::write(home.join(".npm/_cacache/data"), "cache").expect("fixture data");
    let mut session = rdisk_agent::Session::new(
        home.clone(),
        tree.path().join("state"),
        tree.path().join("trash"),
    )
    .expect("session");
    let replies = call(
        &mut session,
        Request::Scan {
            root: home,
            stale_days: 30,
        },
    );
    assert!(matches!(replies.last(), Some(Response::Ready)));
    let items = call(&mut session, Request::Results)
        .into_iter()
        .find_map(|r| {
            if let Response::Results(items) = r {
                Some(items)
            } else {
                None
            }
        })
        .expect("results");
    assert_eq!(items.len(), 1);
    assert!(matches!(
        call(
            &mut session,
            Request::Clean {
                plan_id: "forged".into()
            }
        )
        .last(),
        Some(Response::Error(_))
    ));
    let plan = call(&mut session, Request::Plan)
        .into_iter()
        .find_map(|r| {
            if let Response::Plan(plan) = r {
                Some(plan)
            } else {
                None
            }
        })
        .expect("plan");
    assert_eq!(plan.items[0].path, items[0].path);
    call(
        &mut session,
        Request::Selection {
            ids: vec![items[0].id.clone()],
            on: false,
        },
    );
    assert!(matches!(
        call(&mut session, Request::Clean { plan_id: plan.id }).last(),
        Some(Response::Error(_))
    ));
    assert!(items[0].path.exists());
    assert!(matches!(
        call(
            &mut session,
            Request::Selection {
                ids: vec!["unknown".into()],
                on: true
            }
        )
        .last(),
        Some(Response::Error(_))
    ));
}

#[test]
fn wire_roundtrips_and_rejects_unrecognized_clean_arguments() {
    let legacy: rdisk_model::CleanPlan =
        serde_json::from_str(r#"{"id":"old","root":"/fixture","items":[],"bytes":0}"#)
            .expect("legacy plan");
    assert!(legacy.skipped.is_empty());
    let request = Request::Clean {
        plan_id: "issued-token".into(),
    };
    let json = serde_json::to_string(&request).expect("serialize");
    assert!(
        matches!(serde_json::from_str::<Request>(&json).expect("deserialize"),Request::Clean {plan_id} if plan_id=="issued-token")
    );
    assert!(
        serde_json::from_str::<Request>(
            r#"{"command":"clean","args":{"plan_id":"x","paths":["/etc"]}}"#
        )
        .is_err()
    );
}

#[test]
fn idle_refresh_preserves_selection_and_emits_no_redundant_results() {
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path().join("home");
    fs::create_dir_all(home.join(".npm/_cacache")).expect("cache");
    fs::write(home.join(".npm/_cacache/data"), "data").expect("data");
    let mut session = rdisk_agent::Session::new(
        home.clone(),
        tree.path().join("state"),
        tree.path().join("trash"),
    )
    .expect("session");
    session.configure(Some(home.join(".local/state/rdisk/scan.json")), None, None);
    let first = call(
        &mut session,
        Request::Scan {
            root: home,
            stale_days: 30,
        },
    );
    let id = first
        .iter()
        .find_map(|response| match response {
            Response::Results(items) => items.first().map(|item| item.id.clone()),
            _ => None,
        })
        .expect("item");
    call(
        &mut session,
        Request::Selection {
            ids: vec![id],
            on: false,
        },
    );
    // FSEvents may deliver pre-watch fixture creation late. Allow it to settle,
    // but a cache-write loop can never sustain a quiet observation window.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut quiet_since = std::time::Instant::now();
    loop {
        let refresh = call(&mut session, Request::Refresh);
        assert!(
            !refresh
                .iter()
                .any(|response| matches!(response, Response::Error(_)))
        );
        if refresh
            .iter()
            .any(|response| !matches!(response, Response::Ready))
        {
            quiet_since = std::time::Instant::now();
        }
        if quiet_since.elapsed() >= std::time::Duration::from_millis(500) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "own writes kept triggering scans"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let plan = call(&mut session, Request::Plan);
    assert!(
        plan.iter()
            .any(|response| matches!(response, Response::Plan(plan) if plan.items.is_empty()))
    );
}

#[test]
fn map_round_trips_without_replacing_cleanup_session_state() {
    use rdisk_model::{MapEvent, MapSnapshot, PROTOCOL_VERSION};

    let fixture = tempfile::tempdir().expect("fixture");
    let root = fixture.path().join("home");
    fs::create_dir_all(root.join(".npm/_cacache")).expect("cleanup fixture");
    fs::write(root.join(".npm/_cacache/file"), [1; 8192]).expect("allocated file");
    let mut session = rdisk_agent::Session::new(
        root.clone(),
        fixture.path().join("state"),
        fixture.path().join("trash"),
    )
    .expect("session");
    let initial = call(
        &mut session,
        Request::QuickScan {
            root: root.clone(),
            stale_days: 30,
        },
    );
    let cleanup = initial
        .iter()
        .find_map(|response| match response {
            Response::Results(items) => Some(items),
            _ => None,
        })
        .expect("cleanup results");
    assert!(!cleanup.is_empty());
    let request = Request::Map { root: root.clone() };
    let json = serde_json::to_string(&request).expect("map request JSON");
    let request = serde_json::from_str(&json).expect("decode map request");
    assert!(matches!(&request, Request::Map {root: path} if path == &root));
    let replies = call(&mut session, request);
    let map: &MapSnapshot = replies
        .iter()
        .find_map(|response| match response {
            Response::Map(MapEvent::Snapshot(map)) if map.complete => Some(map),
            _ => None,
        })
        .expect("completed map");
    assert_eq!(map.tree.files, 1);
    let json = serde_json::to_string(&Response::Map(MapEvent::Snapshot(map.clone())))
        .expect("snapshot JSON");
    assert!(matches!(
        serde_json::from_str::<Response>(&json).expect("decode map snapshot"),
        Response::Map(MapEvent::Snapshot(received)) if received == *map
    ));
    assert!(matches!(replies.last(), Some(Response::Ready)));
    assert!(matches!(
        call(&mut session, Request::Results).as_slice(),
        [Response::Results(items), Response::Ready] if items == cleanup
    ));
    assert_eq!(PROTOCOL_VERSION, 5);
}
