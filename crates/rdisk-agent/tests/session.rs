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
