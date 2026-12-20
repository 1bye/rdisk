//! System-SSH transport with protocol negotiation and optional target-matched agent upload.

mod config;

pub use config::{ConfiguredHost, configured_hosts};
use rdisk_model::{PROTOCOL_VERSION, Request, Response};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Supported upload targets; Linux agents must be built with musl.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    /// Apple Silicon macOS.
    MacArm64,
    /// Intel macOS.
    MacX64,
    /// Linux AArch64, statically linked.
    LinuxArm64,
    /// Linux x86-64, statically linked.
    LinuxX64,
}

impl Target {
    /// Conventional Rust target triple used by the packaging script.
    pub fn triple(self) -> &'static str {
        match self {
            Self::MacArm64 => "aarch64-apple-darwin",
            Self::MacX64 => "x86_64-apple-darwin",
            Self::LinuxArm64 => "aarch64-unknown-linux-musl",
            Self::LinuxX64 => "x86_64-unknown-linux-musl",
        }
    }
    /// Native platform, if this build runs on a supported architecture.
    pub fn native() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => Some(Self::MacArm64),
            ("macos", "x86_64") => Some(Self::MacX64),
            ("linux", "aarch64") => Some(Self::LinuxArm64),
            ("linux", "x86_64") => Some(Self::LinuxX64),
            _ => None,
        }
    }
}

/// Explicit upload policy and local, prebuilt binaries. No host receives an unrequested build.
#[derive(Clone, Debug, Default)]
pub struct Agents {
    /// Target-to-binary mapping. An absent target produces an actionable error.
    pub binaries: BTreeMap<Target, PathBuf>,
    /// Whether a missing or outdated remote agent may be replaced.
    pub upload: bool,
}

/// Owns an SSH child, its protocol pipes, and process cleanup on cancellation/drop.
#[derive(Debug)]
pub struct Remote {
    child: Arc<Mutex<Child>>,
    input: Arc<Mutex<ChildStdin>>,
    output: BufReader<ChildStdout>,
    undo_available: bool,
}

/// Interrupt handle usable while another worker is blocked reading SSH output.
#[derive(Clone, Debug)]
pub struct Interrupt {
    child: Arc<Mutex<Child>>,
    input: Arc<Mutex<ChildStdin>>,
}

impl Interrupt {
    /// Asks the agent to stop its active scan while keeping the connection available.
    ///
    /// # Errors
    /// Returns a pipe or serialization error.
    pub fn request_cancel(&self) -> io::Result<()> {
        send(&self.input, &Request::Cancel)
    }

    /// Stops SSH immediately; the owning transport reaps the child.
    pub fn cancel(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

fn send(input: &Mutex<ChildStdin>, request: &Request) -> io::Result<()> {
    let mut input = input
        .lock()
        .map_err(|_| io::Error::other("agent input poisoned"))?;
    serde_json::to_writer(&mut *input, request)?;
    input.write_all(b"\n")?;
    input.flush()
}

fn ssh(host: &str) -> io::Result<Command> {
    if host.is_empty()
        || host.starts_with('-')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@:[]".contains(&b))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "use an SSH host alias or user@host without shell syntax",
        ));
    }
    let mut command = Command::new("ssh");
    command.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=10",
        "-o",
        "ServerAliveCountMax=2",
        "--",
        host,
    ]);
    Ok(command)
}

/// Observable stages of [`Remote::connect_with`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectStage {
    /// The host was reached but has no matching agent; uploading this many bytes.
    Installing {
        /// Size of the agent binary being uploaded.
        bytes: u64,
    },
}

impl Remote {
    /// Connects using the user's SSH configuration and negotiates the exact agent version.
    ///
    /// # Errors
    /// Returns connection, protocol mismatch, unsupported target, or upload failures.
    pub fn connect(host: &str, agents: &Agents) -> io::Result<Self> {
        Self::connect_with(host, agents, |_| {})
    }

    /// Like [`Remote::connect`], reporting an agent upload before it starts.
    ///
    /// # Errors
    /// Returns connection, protocol mismatch, unsupported target, or upload failures.
    pub fn connect_with(
        host: &str,
        agents: &Agents,
        stage: impl Fn(ConnectStage),
    ) -> io::Result<Self> {
        if let Ok(remote) = Self::launch(host) {
            return Ok(remote);
        }
        if !agents.upload {
            return Err(io::Error::other(
                "install a matching rdisk-agent on the host, or enable agent upload",
            ));
        }
        let output = ssh(host)?.arg("uname -s; uname -m").output()?;
        if !output.status.success() {
            return Err(io::Error::other("cannot identify remote OS/architecture"));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines();
        let target = match (lines.next(), lines.next()) {
            (Some("Darwin"), Some("arm64")) => Target::MacArm64,
            (Some("Darwin"), Some("x86_64")) => Target::MacX64,
            (Some("Linux"), Some("aarch64")) => Target::LinuxArm64,
            (Some("Linux"), Some("x86_64")) => Target::LinuxX64,
            _ => return Err(io::Error::other("unsupported remote OS/architecture")),
        };
        let binary = agents.binaries.get(&target).ok_or_else(|| {
            io::Error::other(format!(
                "build rdisk-agent for {} and put it in agents/{}/rdisk-agent",
                target.triple(),
                target.triple()
            ))
        })?;
        let mut file = fs::File::open(binary)?;
        stage(ConnectStage::Installing {
            bytes: file.metadata()?.len(),
        });
        let mut child=ssh(host)?.arg("umask 077; d=\"$HOME/.local/share/rdisk/bin\"; mkdir -p \"$d\" || exit; p=$(mktemp \"$d/.agent.XXXXXXXX\") || exit; trap 'rm -f \"$p\"' EXIT; cat > \"$p\" && chmod 700 \"$p\" && mv -f \"$p\" \"$d/rdisk-agent\"").stdin(Stdio::piped()).spawn()?;
        let result = (|| -> io::Result<()> {
            let mut input = child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("upload pipe missing"))?;
            io::copy(&mut file, &mut input)?;
            drop(input);
            if !child.wait()?.success() {
                return Err(io::Error::other("agent upload failed"));
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result?;
        Self::launch(host)
    }

    fn launch(host: &str) -> io::Result<Self> {
        let child=ssh(host)?.arg("if [ -x \"$HOME/.local/share/rdisk/bin/rdisk-agent\" ]; then exec \"$HOME/.local/share/rdisk/bin/rdisk-agent\" --serve; else exec rdisk-agent --serve; fi").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
        Self::handshake(child)
    }

    fn handshake(mut child: Child) -> io::Result<Self> {
        let input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("agent stdin missing"))?;
        let output = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("agent stdout missing"))?,
        );
        let mut remote = Self {
            child: Arc::new(Mutex::new(child)),
            input: Arc::new(Mutex::new(input)),
            output,
            undo_available: false,
        };
        let flags = rustix::fs::fcntl_getfl(remote.output.get_ref())?;
        rustix::fs::fcntl_setfl(
            remote.output.get_ref(),
            flags | rustix::fs::OFlags::NONBLOCK,
        )?;
        remote.send(&Request::Hello)?;
        match remote.receive()? {
            Response::Hello {
                protocol, version, ..
            } if protocol == PROTOCOL_VERSION && version == env!("CARGO_PKG_VERSION") => {}
            _ => return Err(io::Error::other("remote agent protocol/version mismatch")),
        }
        if !matches!(remote.receive()?, Response::Ready) {
            return Err(io::Error::other("invalid handshake terminator"));
        }
        Ok(remote)
    }

    /// Sends one request. Call receive until Ready or Error before starting another.
    ///
    /// # Errors
    /// Returns serialization, SSH pipe, or flush errors.
    pub fn send(&mut self, request: &Request) -> io::Result<()> {
        send(&self.input, request)
    }

    /// Reads a bounded response frame from the agent.
    ///
    /// # Errors
    /// Returns EOF, oversized frame, transport, malformed protocol, or a 30-second frame timeout.
    pub fn receive(&mut self) -> io::Result<Response> {
        let timeout = Duration::from_secs(30);
        let mut response = self.receive_with_timeout(timeout)?;
        if matches!(response, Response::MapFragment { .. }) {
            let mut json = String::new();
            loop {
                let Response::MapFragment { text, last } = response else {
                    return Err(io::Error::other("incomplete remote map snapshot"));
                };
                if json.len() + text.len() > 256 * 1024 * 1024 {
                    return Err(io::Error::other("remote map snapshot exceeds 256 MiB"));
                }
                json.push_str(&text);
                if last {
                    break;
                }
                response = self.receive_with_timeout(timeout)?;
            }
            response = serde_json::from_str(&json)?;
            if !matches!(response, Response::Map(rdisk_model::MapEvent::Snapshot(_))) {
                return Err(io::Error::other("invalid remote map snapshot"));
            }
        }
        match &response {
            Response::Hello { undo_available, .. } => self.undo_available = *undo_available,
            Response::Clean(report) => self.undo_available = report.undo_available,
            _ => {}
        }
        Ok(response)
    }

    /// Recoverability advertised by the current agent handshake or latest clean response.
    pub fn undo_available(&self) -> bool {
        self.undo_available
    }

    fn receive_with_timeout(&mut self, timeout: Duration) -> io::Result<Response> {
        let started = Instant::now();
        let mut line = Vec::new();
        loop {
            let remaining = 16_777_217u64.saturating_sub(line.len() as u64);
            let result = self
                .output
                .by_ref()
                .take(remaining)
                .read_until(b'\n', &mut line);
            if line.len() > 16_777_216 {
                return Err(io::Error::other("remote response exceeds 16 MiB"));
            }
            if line.last() == Some(&b'\n') {
                return serde_json::from_slice(&line).map_err(io::Error::other);
            }
            match result {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "remote agent disconnected during a frame",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
            if started.elapsed() > timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "remote agent response timed out",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Interrupts the active remote process and reaps SSH; reconnect before further use.
    pub fn cancel(&mut self) {
        self.interrupt_handle().cancel();
        if let Ok(mut child) = self.child.lock() {
            let _ = child.wait();
        }
    }

    /// Returns an interrupt handle independent of the protocol stream borrow.
    pub fn interrupt_handle(&self) -> Interrupt {
        Interrupt {
            child: Arc::clone(&self.child),
            input: Arc::clone(&self.input),
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_shell_syntax_in_ssh_destinations() {
        for host in [
            "",
            "-oProxyCommand=evil",
            "host;touch /tmp/evil",
            "host$(id)",
            "host name",
        ] {
            assert!(ssh(host).is_err(), "accepted {host:?}");
        }
        let command = ssh("user@my-host").expect("SSH alias");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(*args.last().expect("destination"), "user@my-host");
        assert_eq!(args[args.len() - 2], "--");
    }

    #[test]
    fn negotiates_version_and_reaps_an_interrupted_transport() {
        let script = format!(
            "read request; printf '%s\\n' '{}' '{}'; exec cat",
            serde_json::to_string(&Response::Hello {
                protocol: PROTOCOL_VERSION,
                version: env!("CARGO_PKG_VERSION").into(),
                undo_available: false,
            })
            .expect("hello"),
            serde_json::to_string(&Response::Ready).expect("ready")
        );
        let child = Command::new("sh")
            .arg("-c")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("fixture peer");
        let mut remote = Remote::handshake(child).expect("matching handshake");
        remote.interrupt_handle().cancel();
        assert!(
            remote.receive().is_err(),
            "interrupted peer must close its pipe"
        );
    }

    #[test]
    fn refuses_an_incompatible_agent() {
        let child=Command::new("sh").args(["-c","read request; printf '%s\\n' '{\"response\":\"hello\",\"data\":{\"protocol\":999,\"version\":\"0\"}}'"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("fixture peer");
        assert!(Remote::handshake(child).is_err());
    }

    #[test]
    fn partial_utf8_frames_survive_and_idle_peers_time_out() {
        let hello = serde_json::to_string(&Response::Hello {
            protocol: PROTOCOL_VERSION,
            version: env!("CARGO_PKG_VERSION").into(),
            undo_available: false,
        })
        .expect("hello");
        let ready = serde_json::to_string(&Response::Ready).expect("ready");
        let script = format!(
            "read request; printf '%s\\n' '{hello}' '{ready}'; read request; printf '%s' '{{\"response\":\"error\",\"data\":\"'; printf '\\342'; sleep 0.03; printf '\\230\\203\"}}\\n'; exec cat"
        );
        let child = Command::new("sh")
            .arg("-c")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("fixture peer");
        let mut remote = Remote::handshake(child).expect("handshake");
        remote.send(&Request::Results).expect("request");
        assert!(
            matches!(remote.receive().expect("split UTF-8 frame"),Response::Error(text) if text=="☃")
        );
        let error = remote
            .receive_with_timeout(Duration::from_millis(20))
            .expect_err("idle peer timeout");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }
}
