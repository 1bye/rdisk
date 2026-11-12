//! Covers: toolchain references, unavailable-device filtering, and local Docker evidence.
//! Real: detectors, bounded subprocesses, and temporary trees.
//! Doubles: rustup, simctl, and Docker command output. Requires: POSIX shell.

use rdisk_scan::{Cancellation, Options, managed};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    fs::write(path, content).expect("fixture file");
}

#[test]
fn live_tool_detectors_require_fixture_evidence() {
    if let Some(home) = std::env::var_os("RDISK_MANAGED_FIXTURE_HOME") {
        let home = fs::canonicalize(PathBuf::from(home)).expect("canonical fixture");
        let options = Options::new(home.clone(), home);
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
        }
        let docker = managed::docker(&options, &Cancellation::default()).expect("Docker evidence");
        assert_eq!(docker.len(), 1);
        assert_eq!(docker[0].bytes.0, 1_500_000_000);
        managed::validate(&options, &docker[0]).expect("live Docker revalidation");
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
        "#!/bin/sh\nprintf '%s\\n' '{\"devices\":{\"fixture\":[{\"isAvailable\":false,\"state\":\"Shutdown\",\"udid\":\"00000000-0000-0000-0000-000000000001\",\"name\":\"Unavailable fixture\"},{\"isAvailable\":true,\"state\":\"Shutdown\",\"udid\":\"00000000-0000-0000-0000-000000000002\",\"name\":\"Keep\"}]}}'\n",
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
    write(&home.join(".docker/config.json"), "{}");
    write(
        &home.join("Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw"),
        "VM fixture",
    );
    write(&home.join("docker-root/cache"), "cache");
    let docker = bin.join("docker");
    write(
        &docker,
        "#!/bin/sh\ncase \"$1 $2\" in\n 'context inspect') printf '%s\\n' 'unix:///fixture/docker.sock';;\n 'info --format') printf '%s\\n' \"$RDISK_MANAGED_FIXTURE_HOME/docker-root\";;\n 'system df') printf '%s\\n' '{\"Type\":\"Build Cache\",\"Reclaimable\":\"1.5GB (100%)\"}';;\n *) exit 1;;\nesac\n",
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
        .env("RDISK_MANAGED_FIXTURE_HOME", home)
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
