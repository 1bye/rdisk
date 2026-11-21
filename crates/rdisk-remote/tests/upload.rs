//! Covers: missing-agent upload, atomic staging, version handshake and protocol pipes.
//! Real: transport and upload shell commands in a temporary home.
//! Doubles: system SSH and remote agent; no network or real user home is accessed.
//! Requires: POSIX shell and uname.

use rdisk_model::{Request, Response};
use rdisk_remote::{Agents, Remote, Target};
use std::{
    collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command,
};

#[test]
fn upload_uses_the_matching_binary_and_negotiates_before_requests() {
    if let Some(home) = std::env::var_os("RDISK_SSH_FIXTURE_HOME") {
        let home = PathBuf::from(home);
        let binary = home.join("local-agent");
        let agents = Agents {
            upload: true,
            binaries: BTreeMap::from([(Target::native().expect("supported test host"), binary)]),
        };
        let mut remote = Remote::connect("fixture-host", &agents).expect("upload and connect");
        assert!(home.join(".local/share/rdisk/bin/rdisk-agent").is_file());
        remote.send(&Request::Results).expect("request");
        assert!(
            matches!(remote.receive().expect("results"),Response::Results(items) if items.is_empty())
        );
        assert!(matches!(
            remote.receive().expect("terminator"),
            Response::Ready
        ));
        remote.cancel();
        return;
    }
    let tree = tempfile::tempdir().expect("fixture");
    let bin = tree.path().join("bin");
    fs::create_dir(&bin).expect("fixture bin");
    let ssh = bin.join("ssh");
    fs::write(&ssh,"#!/bin/sh\nfor arg do command=$arg; done\nexport HOME=\"$RDISK_SSH_FIXTURE_HOME\"\nexec /bin/sh -c \"$command\"\n").expect("SSH fixture");
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).expect("SSH executable");
    let stale = tree.path().join(".local/share/rdisk/bin/rdisk-agent");
    fs::create_dir_all(stale.parent().expect("agent directory")).expect("stale agent directory");
    fs::write(&stale, format!(
        "#!/bin/sh\nread request\nprintf '%s\\n' '{{\"response\":\"hello\",\"data\":{{\"protocol\":4,\"version\":\"{}\"}}}}'\n",
        env!("CARGO_PKG_VERSION"),
    )).expect("old agent fixture");
    fs::set_permissions(&stale, fs::Permissions::from_mode(0o700)).expect("old agent executable");
    let hello = serde_json::to_string(&Response::Hello {
        protocol: rdisk_model::PROTOCOL_VERSION,
        version: env!("CARGO_PKG_VERSION").into(),
        undo_available: false,
    })
    .expect("hello");
    let ready = serde_json::to_string(&Response::Ready).expect("ready");
    let results = serde_json::to_string(&Response::Results(vec![])).expect("results");
    let agent = tree.path().join("local-agent");
    fs::write(&agent,format!("#!/bin/sh\nread request\nprintf '%s\\n' '{hello}' '{ready}'\nwhile read request; do printf '%s\\n' '{results}' '{ready}'; done\n")).expect("agent fixture");
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o700)).expect("agent executable");
    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "upload_uses_the_matching_binary_and_negotiates_before_requests",
            "--nocapture",
        ])
        .env("RDISK_SSH_FIXTURE_HOME", tree.path())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .output()
        .expect("isolated client");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(stale).expect("upgraded agent"),
        fs::read(agent).expect("local agent")
    );
}
