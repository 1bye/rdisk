//! Closed, argument-vector cleanup commands; no shell interpolation.

use rdisk_model::{Bytes, Tool};
use rdisk_scan::{Cancellation, Options};
use std::{io, path::Path, process::Command, time::Duration};

pub(super) fn run(tool: &Tool, path: &Path, options: &Options) -> io::Result<Bytes> {
    if matches!(tool, Tool::Docker) {
        // A VM may retain freed layers; count the observed host-filesystem change only.
        let before = space(path)?;
        for args in [
            ["builder", "prune", "--force"],
            ["image", "prune", "--force"],
        ] {
            rdisk_scan::command_output(
                Command::new("docker").args(args),
                &Cancellation::default(),
                Duration::from_secs(120),
            )?;
        }
        return Ok(Bytes(space(path)?.saturating_sub(before)));
    }
    let filesystem = path.parent().unwrap_or(path);
    let before = space(filesystem)?;
    let mut command = match tool {
        Tool::Uv => {
            let mut c = Command::new("uv");
            c.args(["cache", "clean", "--cache-dir"]).arg(path);
            c
        }
        Tool::Pnpm => {
            let mut c = Command::new("pnpm");
            c.args(["store", "prune", "--store-dir"]).arg(path);
            c
        }
        Tool::Rustup(name) => {
            let mut c = Command::new("rustup");
            c.env("RUSTUP_HOME", options.home.join(".rustup")).args([
                "toolchain",
                "uninstall",
                name,
            ]);
            c
        }
        Tool::Simulators(id) => {
            let mut c = Command::new("xcrun");
            c.args(["simctl", "--set"])
                .arg(options.home.join("Library/Developer/CoreSimulator/Devices"))
                .args(["delete", id]);
            c
        }
        Tool::Worktree => {
            let mut c = Command::new("git");
            c.args(["--no-optional-locks", "-C"])
                .arg(path)
                .args(["worktree", "remove", "--"])
                .arg(path);
            c
        }
        Tool::Docker => return Err(io::Error::other("Docker cleanup was already handled")),
    };
    rdisk_scan::command_output(
        &mut command,
        &Cancellation::default(),
        Duration::from_secs(120),
    )?;
    Ok(Bytes(space(filesystem)?.saturating_sub(before)))
}

// libc uses different counter widths on macOS and Linux.
#[cfg_attr(target_os = "linux", allow(clippy::unnecessary_cast))]
fn space(path: &Path) -> io::Result<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut status = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL terminated and status is valid writable statvfs storage.
    if unsafe { libc::statvfs(path.as_ptr(), status.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful statvfs initialized status.
    let status = unsafe { status.assume_init() };
    Ok((status.f_bavail as u64).saturating_mul(status.f_frsize))
}
