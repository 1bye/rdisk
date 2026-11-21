//! Covers: manual startup scans, coalesced notifications, terminal delivery, and no-op refreshes.
//! Real: Backend, local agent Session, notification channels and presentation state.
//! Doubles: manually advanced batch deadline; isolated temporary home.
//! Requires: no native UI, SSH host or real home.

use super::*;
use futures::{FutureExt, channel::oneshot};

#[cfg(target_os = "macos")]
#[test]
fn denied_trash_is_reported_as_skipped_and_offers_disk_access() {
    use std::os::unix::fs::PermissionsExt;

    if std::process::Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .expect("read effective UID")
        .stdout
        == b"0\n"
    {
        return;
    }
    let home = tempfile::tempdir().expect("fixture home");
    let (backend, _) = Backend::new(home.path().into()).expect("backend");
    let cache = backend.home.join(".npm/_cacache");
    fs::create_dir_all(&cache).expect("fixture cache");
    fs::write(cache.join("entry"), "fixture data").expect("cache entry");
    backend
        .scan(
            "local".into(),
            backend.home.clone(),
            "Fixture".into(),
            ScanMode::Quick,
        )
        .expect("fixture scan");
    assert!(!backend.snapshot().needs_disk_access);
    let plan = backend
        .request("local", Request::Plan)
        .expect("clean plan")
        .into_iter()
        .find_map(|response| match response {
            Response::Plan(plan) => Some(plan),
            _ => None,
        })
        .expect("plan response");
    assert_eq!(plan.items.len(), 1);

    let trash = backend.home.join(".Trash");
    fs::create_dir(&trash).expect("fixture Trash");
    fs::set_permissions(&trash, fs::Permissions::from_mode(0o000)).expect("block Trash");
    let result = backend.request("local", Request::Clean { plan_id: plan.id });
    fs::set_permissions(&trash, fs::Permissions::from_mode(0o700)).expect("restore Trash access");

    let responses = result.expect("denied Trash returns a cleanup report");
    let report = responses
        .iter()
        .find_map(|response| match response {
            Response::Clean(report) => Some(report),
            _ => None,
        })
        .expect("cleanup report");
    assert!(report.completed.is_empty());
    assert_eq!(report.trashed.0, 0);
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.skipped[0].path, cache);
    let error = &report.skipped[0].reason;
    assert!(
        error.contains(rdisk_clean::MACOS_TRASH_ACCESS_DENIED),
        "{error}"
    );
    assert!(error.contains("Full Disk Access"), "{error}");
    assert!(
        error.contains(trash.to_str().expect("fixture path")),
        "{error}"
    );
    let state = backend.snapshot();
    assert_eq!(state.phase, Phase::Cleaned);
    assert!(state.needs_disk_access, "show the Open Settings action");
    assert!(cache.join("entry").exists());
    assert!(!state.undo_available);
}

#[test]
fn disk_discovery_preserves_a_scan_started_during_launch() {
    let home = tempfile::tempdir().expect("fixture home");
    let (backend, _) = Backend::new(home.path().into()).expect("backend");
    backend
        .scan(
            "local".into(),
            backend.home.clone(),
            "Requested scan".into(),
            ScanMode::Deep,
        )
        .expect("scan before disk discovery");
    assert_eq!(backend.snapshot().phase, Phase::Ready);

    backend.initialize().expect("discover disks");
    let state = backend.snapshot();
    assert!(!state.hosts["local"].volumes.is_empty());
    assert_eq!(state.root, backend.home);
    assert_eq!(state.disk_name, "Requested scan");
    assert_eq!(state.phase, Phase::Ready);
}

#[test]
fn startup_discovers_disks_without_scanning_until_requested() {
    let home = tempfile::tempdir().expect("fixture home");
    let (backend, _) = Backend::new(home.path().into()).expect("backend");
    let project = backend.home.join("project");
    fs::create_dir_all(project.join("target/debug")).expect("fixture target");
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\n",
    )
    .expect("fixture manifest");
    fs::write(project.join("target/debug/output"), [0; 8192]).expect("fixture output");

    backend.initialize().expect("discover disks");
    let state = backend.snapshot();
    assert_eq!(state.phase, Phase::Idle);
    assert!(!state.hosts["local"].volumes.is_empty());
    assert!(state.items.is_empty(), "startup scanned without a request");
    let cache = backend.home.join(".local/state/rdisk/scan.json");
    assert!(!cache.exists(), "startup wrote a scan snapshot");

    backend
        .request("local", Request::Refresh)
        .expect("idle refresh");
    assert!(!cache.exists(), "idle refresh started the first scan");
    backend
        .scan(
            "local".into(),
            backend.home.clone(),
            "Fixture".into(),
            ScanMode::Deep,
        )
        .expect("explicit scan");
    assert!(
        backend
            .snapshot()
            .items
            .iter()
            .any(|item| item.path == project.join("target")),
        "an explicit scan must still find project output"
    );

    let plan = backend
        .request("local", Request::Plan)
        .expect("scan plan")
        .into_iter()
        .find_map(|response| match response {
            Response::Plan(plan) => Some(plan),
            _ => None,
        })
        .expect("plan response");
    backend.update(|s| {
        s.needs_disk_access = true;
        true
    });
    let other = backend.home.join("other-disk");
    fs::create_dir(&other).expect("other disk fixture");
    backend
        .open_disk("local".into(), other.clone(), "Other disk".into())
        .expect("open disk");
    let state = backend.snapshot();
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.root, other);
    assert!(state.items.is_empty() && state.selection.0.is_empty());
    assert!(state.plan.is_none() && !state.needs_disk_access);
    assert!(
        backend
            .request("local", Request::Refresh)
            .expect("idle refresh")
            .is_empty()
    );
    assert!(
        backend
            .request("local", Request::Clean { plan_id: plan.id })
            .is_err(),
        "opening another disk must block the previous disk's plan"
    );
    assert!(project.join("target/debug/output").exists());
}

#[test]
fn duplicate_items_are_silent_and_user_actions_bypass_batching() {
    let home = tempfile::tempdir().expect("fixture home");
    let (backend, events) = Backend::new(home.path().into()).expect("backend");
    let mut item = rdisk_model::Item {
        id: "fixture:target".into(),
        rule: "rust".into(),
        path: home.path().join("target"),
        name: "fixture".into(),
        category: rdisk_model::Category::Developer,
        tier: rdisk_model::Tier::Rebuild,
        bytes: rdisk_model::Bytes(1024),
        activity: Some(0),
        stale: true,
        regenerate: "cargo build".into(),
        action: rdisk_model::CleanAction::Trash,
        identity: rdisk_model::Identity {
            device: 0,
            inode: 1,
            changed_ns: 0,
        },
        docker_usage: Vec::new(),
    };
    backend.apply("local", &Response::Scan(ScanEvent::Found(item.clone())));
    events.scan.try_recv().expect("new item");
    backend.apply("local", &Response::Scan(ScanEvent::Sized(item.clone())));
    backend.apply("other", &Response::Scan(ScanEvent::Found(item.clone())));
    backend.apply("local", &Response::Results(vec![item.clone()]));
    assert!(events.scan.is_empty());
    assert!(events.immediate.is_empty());

    item.bytes.0 += 1;
    backend.apply("local", &Response::Scan(ScanEvent::Sized(item.clone())));
    let mut next = Box::pin(events.next(futures::future::pending));
    assert!(next.as_mut().now_or_never().is_none());
    backend.update(|state| state.selection.0.remove(&item.id));
    assert_eq!(next.as_mut().now_or_never(), Some(Ok(())));
    assert_eq!(backend.snapshot().items[0].bytes, item.bytes);
    assert!(backend.snapshot().selection.0.is_empty());
    backend.update(|state| state.selection.0.remove(&item.id));
    assert!(events.immediate.is_empty(), "unchanged selection published");
    assert!(events.scan.is_empty());
}

#[test]
fn scan_bursts_wait_for_one_batch_and_publish_the_latest_state() {
    let home = tempfile::tempdir().expect("fixture home");
    let (backend, events) = Backend::new(home.path().into()).expect("backend");
    let (tick, timer) = oneshot::channel();
    let mut next = Box::pin(events.next(|| async { timer.await.expect("batch timer") }));

    for index in 0..1000 {
        backend.apply(
            "local",
            &Response::Scan(ScanEvent::Warning(rdisk_model::Skipped {
                path: "/fixture".into(),
                reason: format!("warning {index}"),
            })),
        );
        assert!(
            next.as_mut().now_or_never().is_none(),
            "stream published before the batch deadline"
        );
    }
    tick.send(()).expect("advance batch clock");
    assert_eq!(next.as_mut().now_or_never(), Some(Ok(())));
    assert_eq!(backend.snapshot().message, "/fixture: warning 999");
    assert!(events.scan.is_empty());
    assert!(events.immediate.is_empty());
}

#[test]
fn completion_cancellation_and_errors_flush_a_pending_batch_immediately() {
    for response in [
        Response::Scan(ScanEvent::Finished {
            elapsed_ms: 1,
            items: 0,
        }),
        Response::Scan(ScanEvent::Cancelled),
        Response::Error("fixture failure".into()),
    ] {
        let home = tempfile::tempdir().expect("fixture home");
        let (backend, events) = Backend::new(home.path().into()).expect("backend");
        backend.apply(
            "local",
            &Response::Scan(ScanEvent::Started {
                root: home.path().into(),
            }),
        );
        events
            .immediate
            .try_recv()
            .expect("scan start is immediate");
        backend.apply("local", &Response::Scan(ScanEvent::Cached(vec![])));
        backend.apply(
            "local",
            &Response::Scan(ScanEvent::Warning(rdisk_model::Skipped {
                path: "/fixture".into(),
                reason: "pending warning".into(),
            })),
        );
        let mut next = Box::pin(events.next(futures::future::pending));
        assert!(next.as_mut().now_or_never().is_none());

        backend.apply("local", &response);
        assert_eq!(
            next.as_mut().now_or_never(),
            Some(Ok(())),
            "terminal event waited for the batch timer"
        );
        assert_ne!(backend.snapshot().phase, Phase::Scanning);
        assert!(events.scan.is_empty());
    }
}

#[test]
fn unchanged_responses_and_empty_refreshes_do_not_publish() {
    let home = tempfile::tempdir().expect("fixture home");
    let (backend, events) = Backend::new(home.path().into()).expect("backend");
    backend.apply("other", &Response::Error("fixture failure".into()));
    events.immediate.try_recv().expect("first error");
    for _ in 0..100 {
        backend.apply("local", &Response::Ready);
        backend.apply("local", &Response::Results(vec![]));
        backend.apply("local", &Response::Scan(ScanEvent::Cached(vec![])));
        backend.apply("other", &Response::Error("fixture failure".into()));
        backend.apply("other", &Response::Results(vec![]));
        backend
            .request("local", Request::Refresh)
            .expect("empty refresh");
    }
    assert!(events.immediate.is_empty());
    assert!(events.scan.is_empty());
    backend.shutdown();
    assert_eq!(
        futures::executor::block_on(events.next(futures::future::pending)),
        Err(async_channel::RecvError)
    );
}

#[test]
fn plans_omit_session_exclusions_even_when_a_fresh_scan_preselects_them() {
    let home = tempfile::tempdir().expect("fixture home");
    let (backend, _) = Backend::new(home.path().into()).expect("backend");
    for folder in [".npm/_cacache", ".cache/go-build"] {
        let cache = backend.home.join(folder);
        fs::create_dir_all(&cache).expect("fixture cache");
        fs::write(cache.join("entry"), "fixture data").expect("fixture cache entry");
    }
    backend
        .scan(
            "local".into(),
            backend.home.clone(),
            "Fixture".into(),
            ScanMode::Quick,
        )
        .expect("scan the fixture");
    let scanned = backend.snapshot();
    let excluded = scanned
        .items
        .iter()
        .find(|item| item.path.ends_with("_cacache"))
        .expect("npm cache");
    assert!(scanned.selection.0.contains(&excluded.id));

    backend
        .plan_excluding("local", std::slice::from_ref(&excluded.id))
        .expect("plan with exclusions");

    let plan = backend.snapshot().plan.expect("published plan");
    assert!(
        !plan.items.is_empty(),
        "the other cleanup items should remain"
    );
    assert!(!plan.items.iter().any(|item| item.id == excluded.id));
}

#[test]
fn mapping_a_disk_preserves_its_clean_inventory() {
    let home = tempfile::tempdir().expect("fixture");
    let (backend, _) = Backend::new(home.path().into()).expect("backend");
    let cache = backend.home.join(".npm/_cacache");
    fs::create_dir_all(&cache).expect("cleanup fixture");
    fs::write(cache.join("data"), [1; 8192]).expect("allocated file");
    backend
        .scan(
            "local".into(),
            backend.home.clone(),
            "Fixture".into(),
            ScanMode::Quick,
        )
        .expect("cleanup scan");
    let before = backend.snapshot();
    assert_eq!(before.items.len(), 1);
    assert!(before.map.is_none());
    backend
        .request(
            "local",
            Request::Map {
                root: backend.home.clone(),
            },
        )
        .expect("explicit map");
    let after = backend.snapshot();
    assert_eq!(after.phase, Phase::Ready);
    assert_eq!(after.items, before.items);
    assert_eq!(after.selection, before.selection);
    assert!(
        after
            .map
            .as_ref()
            .is_some_and(|map| map.complete && map.tree.files >= 1)
    );
    assert!(!after.map_running);
    assert!(after.map_error.is_none());
}
