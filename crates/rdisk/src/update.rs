//! Self-update: `rdisk update` and a once-a-day "update available" notice.
//!
//! Releases are described by `<base>/latest.json`:
//! `{"version":"0.2.0","targets":{"aarch64-apple-darwin":{"url":"…","sha256":"…"}}}`.
//! Downloads go through the system `curl`, are verified with SHA-256, and replace the
//! running binary with an atomic rename in its own directory.

use std::{
    env, fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const DEFAULT_BASE: &str = "https://rdisk.1bye.dev/dl";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;

#[derive(serde::Deserialize)]
struct Manifest {
    version: String,
    targets: std::collections::BTreeMap<String, Asset>,
}

#[derive(serde::Deserialize)]
struct Asset {
    url: String,
    sha256: String,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct CheckCache {
    checked_at: u64,
    latest: Option<String>,
}

fn base_url() -> String {
    env::var("RDISK_UPDATE_URL").unwrap_or_else(|_| DEFAULT_BASE.to_owned())
}

fn target() -> Option<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        _ => None,
    }
}

fn fetch_manifest(timeout_secs: u32) -> Result<Manifest, Box<dyn std::error::Error>> {
    let url = format!("{}/latest.json", base_url());
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", &timeout_secs.to_string(), &url])
        .output()?;
    if !output.status.success() {
        return Err(format!("could not fetch {url}").into());
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("invalid release manifest at {url}: {error}").into())
}

fn parse(version: &str) -> Vec<u64> {
    version
        .trim_start_matches('v')
        .split(['.', '-'])
        .map_while(|part| part.parse().ok())
        .collect()
}

fn is_newer(candidate: &str, current: &str) -> bool {
    parse(candidate) > parse(current)
}

fn managed_by_package_manager(exe: &Path) -> bool {
    let path = exe.to_string_lossy();
    path.contains("/Cellar/") || path.contains("/.cargo/bin/")
}

/// `rdisk update [--check]`.
pub fn run(args: &[std::ffi::OsString]) -> Result<(), Box<dyn std::error::Error>> {
    let check_only = match args {
        [] => false,
        [flag] if flag == "--check" => true,
        _ => return Err("usage: rdisk update [--check]".into()),
    };
    let target = target().ok_or("self-update is available for macOS builds only")?;
    let manifest = fetch_manifest(20)?;
    write_cache(Some(manifest.version.clone()));
    if !is_newer(&manifest.version, CURRENT) {
        println!("rdisk {CURRENT} is up to date");
        return Ok(());
    }
    if check_only {
        println!(
            "rdisk {} is available (installed: {CURRENT}). Run: rdisk update",
            manifest.version
        );
        return Ok(());
    }
    let exe = fs::canonicalize(env::current_exe()?)?;
    if managed_by_package_manager(&exe) {
        return Err(format!(
            "{} is managed by a package manager; update it there (brew upgrade rdisk / cargo install)",
            exe.display()
        )
        .into());
    }
    let asset = manifest
        .targets
        .get(target)
        .ok_or_else(|| format!("release {} has no build for {target}", manifest.version))?;
    eprintln!(
        "Updating rdisk {CURRENT} → {} ({target})...",
        manifest.version
    );
    install(asset, &exe)?;
    println!("rdisk updated to {}", manifest.version);
    Ok(())
}

fn install(asset: &Asset, exe: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let dir = exe.parent().ok_or("binary has no parent directory")?;
    let work = TempDir::new(dir)?;
    let archive = work.0.join("rdisk.tar.gz");
    let status = Command::new("curl")
        .args(["-fsSL", "--max-time", "300", "-o"])
        .arg(&archive)
        .arg(&asset.url)
        .status()?;
    if !status.success() {
        return Err(format!("download failed: {}", asset.url).into());
    }
    let digest = Command::new("shasum")
        .args(["-a", "256"])
        .arg(&archive)
        .output()?;
    let actual = String::from_utf8_lossy(&digest.stdout);
    let actual = actual.split_whitespace().next().unwrap_or_default();
    if !digest.status.success() || !actual.eq_ignore_ascii_case(asset.sha256.trim()) {
        return Err(format!(
            "checksum mismatch (expected {}, got {actual})",
            asset.sha256
        )
        .into());
    }
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&work.0)
        .status()?;
    let staged = work.0.join("rdisk");
    if !status.success() || !staged.is_file() {
        return Err("release archive did not contain rdisk".into());
    }
    let probe = Command::new(&staged).arg("--version").output()?;
    if !probe.status.success() {
        return Err("downloaded binary failed to run".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    }
    fs::rename(&staged, exe)?;
    Ok(())
}

/// A scratch directory next to the binary, so the final rename stays on one filesystem.
struct TempDir(PathBuf);

impl TempDir {
    fn new(parent: &Path) -> io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = parent.join(format!(".rdisk-update-{}-{nanos}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cache_path() -> Option<PathBuf> {
    let home = env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/rdisk/update-check.json"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn read_cache() -> CheckCache {
    cache_path()
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_cache(latest: Option<String>) {
    let Some(path) = cache_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let cache = CheckCache {
        checked_at: now(),
        latest,
    };
    if let Ok(bytes) = serde_json::to_vec(&cache) {
        let _ = fs::write(path, bytes);
    }
}

/// Background check started before a command runs; `finish` prints a notice afterwards.
pub struct Notice(Option<mpsc::Receiver<Option<String>>>, Option<String>);

/// Starts the daily check when it is due. Disabled by `RDISK_NO_UPDATE_CHECK`, in CI,
/// and when stderr is not a terminal (agents and scripts never see the notice).
pub fn start() -> Notice {
    if env::var_os("RDISK_NO_UPDATE_CHECK").is_some()
        || env::var_os("CI").is_some()
        || !io::stderr().is_terminal()
        || target().is_none()
    {
        return Notice(None, None);
    }
    let cache = read_cache();
    if now().saturating_sub(cache.checked_at) < CHECK_INTERVAL_SECS {
        return Notice(None, cache.latest);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(fetch_manifest(3).ok().map(|m| m.version));
    });
    Notice(Some(rx), cache.latest)
}

impl Notice {
    /// Prints a one-line notice on stderr when a newer release is known.
    pub fn finish(self) {
        let mut latest = self.1;
        if let Some(rx) = self.0 {
            match rx.recv_timeout(Duration::from_millis(400)) {
                Ok(fetched) => {
                    if fetched.is_some() {
                        latest = fetched;
                    }
                    write_cache(latest.clone());
                }
                Err(_) => return,
            }
        }
        if let Some(version) = latest.filter(|v| is_newer(v, CURRENT)) {
            eprintln!("\nrdisk {version} is available (installed: {CURRENT}). Run: rdisk update");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("v1.0.0", "0.99.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
    }
}
