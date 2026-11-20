//! Covers: toolchain references, simulator inventory and cancellation, and local Docker evidence.
//! Real: detectors, bounded subprocesses, and temporary trees.
//! Doubles: rustup, simctl, and Docker command output. Requires: POSIX shell.

use rdisk_model::{Bytes, CleanAction, DockerStorage, ScanEvent, Selection};
use rdisk_scan::{Cancellation, Options, managed};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    fs::write(path, content).expect("fixture file");
}

#[test]
fn live_tool_detectors_require_fixture_evidence() {
    if let Some(home) = std::env::var_os("RDISK_MANAGED_FIXTURE_HOME") {
        let home = fs::canonicalize(PathBuf::from(home)).expect("canonical fixture");
        let mut options = Options::new(home.clone(), home);
        options.external_tools = true;
        let pins = BTreeSet::from(["pinned".into()]);
        let toolchains =
            managed::toolchains(&options, &pins, &Cancellation::default()).expect("toolchains");
        assert_eq!(toolchains.len(), 1);
        assert_eq!(toolchains[0].name, "old-target");
        let simulators =
            managed::simulators(&options, &Cancellation::default()).expect("simulators");
        assert_eq!(simulators.len(), usize::from(cfg!(target_os = "macos")));
        if let Some(simulator) = simulators.first() {
            assert_eq!(simulator.name, "Unavailable fixture");
            let cancel = Cancellation::default();
            let mut scanner = rdisk_scan::Scanner::default();
            let inventory = scanner
                .scan(&options, &cancel, |_| {})
                .expect("scan inventory");
            let read_only: Vec<_> = inventory
                .iter()
                .filter(|item| item.action == CleanAction::Inspect)
                .collect();
            assert_eq!(read_only.len(), 2);
            assert!(read_only.iter().all(|i| i.bytes.0 > 0 && !i.preselected()));
            assert!(read_only.iter().any(|i| i.rule == "simulator-runtime"));
            assert!(read_only.iter().any(|i| i.rule == "simulator-device"));
            assert!(inventory.iter().any(|i| i == simulator));
            assert!(!inventory.iter().any(|i| i.rule == "rust"));
            let selected = Selection(read_only.iter().map(|i| i.id.clone()).collect());
            assert_eq!(selected.bytes(&inventory).0, 0);
            assert_eq!(
                selected.reconciled(&inventory, &inventory),
                Selection::default()
            );
            let device = read_only
                .iter()
                .find(|i| i.rule == "simulator-device")
                .unwrap();
            fs::write(device.path.join("project/target/build"), vec![1; 65536])
                .expect("grow nested simulator data");
            let started = std::time::Instant::now();
            while !scanner.needs_refresh() && started.elapsed() < std::time::Duration::from_secs(3)
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(scanner.needs_refresh());
            let refreshed = scanner
                .scan(&options, &cancel, |_| {})
                .expect("simulator refresh");
            assert!(
                refreshed
                    .iter()
                    .any(|item| item.id == device.id && item.bytes > device.bytes)
            );
            assert_eq!(
                refreshed,
                rdisk_scan::scan(&options, &cancel, |_| {}).expect("fresh inventory")
            );

            write(&options.home.join("block-simctl"), "");
            let pid_file = options.home.join("simctl-pid");
            let cancellation = Cancellation::default();
            let cancelled = AtomicBool::new(false);
            let options = Options {
                workers: Some(2),
                ..options.clone()
            };
            let partial = rdisk_scan::scan(&options, &cancellation, |event| match event {
                ScanEvent::Sized(item) if item.rule == "npm" => {
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while !pid_file.is_file() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    assert!(pid_file.is_file(), "simctl must start during discovery");
                    cancellation.cancel();
                }
                ScanEvent::Cancelled => cancelled.store(true, Ordering::Relaxed),
                _ => {}
            })
            .expect("cancel overlap");
            assert!(cancelled.load(Ordering::Relaxed));
            assert!(
                partial
                    .iter()
                    .all(|item| !item.rule.starts_with("simulator-"))
            );
            let pid = fs::read_to_string(pid_file).expect("simctl process ID");
            let pid: u32 = pid.trim().parse().expect("numeric simctl process ID");
            assert!(pid > 0);
            assert!(
                !Command::new("/bin/kill")
                    .arg("-0")
                    .arg(pid.to_string())
                    .output()
                    .expect("check simulator probe process")
                    .status
                    .success(),
                "simctl process must be reaped on cancellation"
            );
            fs::remove_file(options.home.join("block-simctl")).expect("reset simctl fixture");
        }
        let docker = managed::docker(&options, &Cancellation::default()).expect("Docker evidence");
        assert_eq!(docker.len(), 1);
        assert_eq!(docker[0].bytes.0, 1_500_000_000);
        let usage = &docker[0].docker_usage;
        assert_eq!(usage.len(), 4);
        let volumes = usage
            .iter()
            .find(|row| row.storage == DockerStorage::LocalVolumes)
            .unwrap();
        assert_eq!(volumes.bytes, Some(Bytes(2_750_000_000_000)));
        assert_eq!((volumes.total, volumes.active), (Some(4), Some(2)));
        assert!(
            usage
                .iter()
                .any(|row| row.storage == DockerStorage::Containers && row.bytes.is_none())
        );
        managed::validate(&options, &docker[0]).expect("live Docker revalidation");

        write(&options.home.join("docker-read-only"), "fixture");
        let inventory = managed::docker(&options, &Cancellation::default()).expect("usage only");
        assert_eq!(inventory.len(), 1);
        assert!(!inventory[0].cleanable());
        assert_eq!(inventory[0].bytes, Bytes(0));
        assert_eq!(inventory[0].docker_usage.len(), 4);
        assert!(managed::validate(&options, &docker[0]).is_err());
        let snapshot = rdisk_scan::scan(&options, &Cancellation::default(), |_| {})
            .expect("scan with read-only Docker");
        assert!(snapshot.contains(&inventory[0]));
        return;
    }
    let tree = tempfile::tempdir().expect("fixture");
    let home = tree.path();
    let bin = home.join("bin");
    fs::create_dir(&bin).expect("bin");
    for toolchain in [
        "stable-target",
        "pinned-target",
        "override-target",
        "old-target",
    ] {
        write(
            &home
                .join(".rustup/toolchains")
                .join(toolchain)
                .join("bin/rustc"),
            "fixture",
        );
    }
    let rustup = bin.join("rustup");
    write(
        &rustup,
        "#!/bin/sh\ncase \"$1 $2\" in\n 'toolchain list') printf '%s\\n' 'stable-target (active, default)' pinned-target override-target old-target;;\n 'override list') printf '%s\\n' '/fixture override-target';;\n *) exit 1;;\nesac\n",
    );
    let xcrun = bin.join("xcrun");
    write(
        &xcrun,
        r#"#!/bin/sh
if [ "$2" = runtime ]; then
  printf '{"fixture":{"path":"%s/Library/Developer/CoreSimulator/Images/fixture.dmg","runtimeIdentifier":"com.apple.CoreSimulator.SimRuntime.iOS-26-0"},"outside":{"path":"%s/outside.dmg"}}\n' "$RDISK_MANAGED_FIXTURE_HOME" "$RDISK_MANAGED_FIXTURE_HOME"
elif [ -f "$RDISK_MANAGED_FIXTURE_HOME/block-simctl" ]; then
  printf '%d\n' "$$" > "$RDISK_MANAGED_FIXTURE_HOME/simctl-pid"
  exec /bin/sleep 30
else
  printf '%s\n' '{"devices":{"fixture":[{"isAvailable":false,"state":"Shutdown","udid":"00000000-0000-0000-0000-000000000001","name":"Unavailable fixture"},{"isAvailable":true,"state":"Booted","udid":"00000000-0000-0000-0000-000000000002","name":"Keep"}]}}'
fi
"#,
    );
    for id in [
        "00000000-0000-0000-0000-000000000001",
        "00000000-0000-0000-0000-000000000002",
    ] {
        write(
            &home
                .join("Library/Developer/CoreSimulator/Devices")
                .join(id)
                .join("data"),
            "device fixture",
        );
    }
    let sim = home.join("Library/Developer/CoreSimulator");
    write(&sim.join("Images/fixture.dmg"), "image fixture");
    write(&home.join(".npm/_cacache/data"), "npm fixture");
    write(&home.join("outside.dmg"), "outside fixture");
    let device_data = sim.join("Devices/00000000-0000-0000-0000-000000000002");
    write(&device_data.join("project/Cargo.toml"), "[package]");
    write(
        &device_data.join("project/target/build"),
        "embedded project",
    );
    write(&home.join(".docker/config.json"), "{}");
    write(
        &home.join("Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw"),
        "VM fixture",
    );
    write(&home.join("docker-root/cache"), "cache");
    let docker = bin.join("docker");
    write(
        &docker,
        r#"#!/bin/sh
case "$1 $2" in
 'context inspect') printf '%s\n' 'unix:///fixture/docker.sock';;
 'info --format') printf '%s\n' "$RDISK_MANAGED_FIXTURE_HOME/docker-root";;
 'system df')
   cache='1.5GB (100%)'
   if [ -f "$RDISK_MANAGED_FIXTURE_HOME/docker-read-only" ]; then
     cache='0B'
   fi
   printf '%s\n' '{"Type":"Images","TotalCount":"4","Active":"2","Size":"500 MB","Reclaimable":"0B"}'
   printf '%s\n' '{"Type":"Containers","TotalCount":"2","Active":"1","Size":"unknown","Reclaimable":"50GB"}'
   printf '%s\n' '{"Type":"Local Volumes","TotalCount":"4","Active":"2","Size":"2.75TB","Reclaimable":"999GB"}'
   printf '{"Type":"Build Cache","TotalCount":"7","Active":"2","Size":"2GB","Reclaimable":"%s"}\n' "$cache"
   ;;
 *) exit 1;;
esac
"#,
    );
    for path in [&rustup, &xcrun, &docker] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("executable fixture");
    }
    let output = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "live_tool_detectors_require_fixture_evidence",
            "--nocapture",
        ])
        .env(
            "RDISK_MANAGED_FIXTURE_HOME",
            fs::canonicalize(home).expect("canonical home"),
        )
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("DOCKER_HOST")
        .env_remove("DOCKER_CONTEXT")
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .output()
        .expect("isolated detector process");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
