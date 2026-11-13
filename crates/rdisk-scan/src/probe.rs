//! Bounded subprocess ownership for read-only detectors and tool cleaners.

use crate::Cancellation;
use std::{
    io::{self, Read, Seek},
    os::unix::process::CommandExt,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

/// Runs a subprocess with bounded output, a deadline, cooperative cancellation, and reaping.
///
/// Output is spooled to anonymous temporary files, avoiding pipe deadlocks and
/// detached reader threads. Timeout/cancellation kills the entire process group.
///
/// # Errors
/// Returns spawn, IO, timeout, cancellation, oversized-output or nonzero-exit errors.
pub fn command_output(
    command: &mut Command,
    cancellation: &Cancellation,
    timeout: Duration,
) -> io::Result<Output> {
    // Keep internal spool writes in an owned namespace that live inventory watches
    // can exclude. Otherwise Git probes themselves continually trigger rescans.
    let spool = tempfile::Builder::new().prefix("rdisk-probe-").tempdir()?;
    let mut stdout = tempfile::tempfile_in(spool.path())?;
    let mut stderr = tempfile::tempfile_in(spool.path())?;
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .process_group(0)
        .spawn()?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
        let oversized = stdout.metadata().is_ok_and(|m| m.len() > LIMIT)
            || stderr.metadata().is_ok_and(|m| m.len() > LIMIT);
        if cancellation.is_cancelled() || started.elapsed() > timeout || oversized {
            // SAFETY: process_group(0) gave this live child its own group; its ID is positive.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.wait();
            return Err(io::Error::new(
                if oversized {
                    io::ErrorKind::InvalidData
                } else if cancellation.is_cancelled() {
                    io::ErrorKind::Interrupted
                } else {
                    io::ErrorKind::TimedOut
                },
                "tool operation cancelled, timed out, or exceeded its output limit",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if stdout.metadata()?.len() > LIMIT || stderr.metadata()?.len() > LIMIT {
        return Err(io::Error::other("tool output exceeded 4 MiB"));
    }
    stdout.rewind()?;
    stderr.rewind()?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    stdout.take(LIMIT).read_to_end(&mut out)?;
    stderr.take(LIMIT).read_to_end(&mut err)?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "tool failed: {}",
            String::from_utf8_lossy(&err).trim()
        )));
    }
    Ok(Output {
        status,
        stdout: out,
        stderr: err,
    })
}
