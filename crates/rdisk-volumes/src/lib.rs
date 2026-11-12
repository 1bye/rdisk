//! Mounted-volume discovery. DiskArbitration metadata is obtained through system diskutil.

use rdisk_model::{Bytes, Volume};
use std::{ffi::CString, io, path::Path};

/// Reads capacity and available bytes for the filesystem containing `path`.
///
/// # Errors
/// Returns invalid-path or operating-system statvfs errors.
// libc uses different counter widths on macOS and Linux.
#[cfg_attr(target_os = "linux", allow(clippy::unnecessary_cast))]
pub fn space(path: &Path) -> io::Result<(Bytes, Bytes)> {
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut status = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the NUL-terminated path and writable statvfs storage live through the call.
    if unsafe { libc::statvfs(path.as_ptr(), status.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful statvfs initialized the complete structure.
    let status = unsafe { status.assume_init() };
    Ok((
        Bytes((status.f_blocks as u64).saturating_mul(status.f_frsize)),
        Bytes((status.f_bavail as u64).saturating_mul(status.f_frsize)),
    ))
}

/// Enumerates mounted local and network volumes, retaining unknown medium status honestly.
///
/// # Errors
/// Returns failure to query the platform's mounted-volume inventory.
pub fn list() -> io::Result<Vec<Volume>> {
    platform::list()
}

#[cfg(target_os = "macos")]
mod platform {
    use plist::{Dictionary, Value};
    use rdisk_model::{Volume, VolumeKind};
    use std::{collections::BTreeSet, io, path::PathBuf, process::Command};

    fn query(args: &[&str]) -> io::Result<Value> {
        let output = Command::new("/usr/sbin/diskutil").args(args).output()?;
        if !output.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        Value::from_reader_xml(output.stdout.as_slice()).map_err(io::Error::other)
    }

    fn mounts(value: &Value, paths: &mut BTreeSet<PathBuf>) {
        if let Some(map) = value.as_dictionary() {
            if let Some(path) = map.get("MountPoint").and_then(Value::as_string) {
                paths.insert(path.into());
            }
            for child in map.values() {
                mounts(child, paths);
            }
        } else if let Some(array) = value.as_array() {
            for child in array {
                mounts(child, paths);
            }
        }
    }

    fn flag(map: &Dictionary, key: &str) -> bool {
        map.get(key).and_then(Value::as_boolean).unwrap_or(false)
    }

    pub(super) fn list() -> io::Result<Vec<Volume>> {
        let mut paths = BTreeSet::from([PathBuf::from("/")]);
        mounts(&query(&["list", "-plist"])?, &mut paths);
        // Network mounts are not included in diskutil list.
        if let Ok(entries) = std::fs::read_dir("/Volumes") {
            paths.extend(
                entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.is_dir() && !p.is_symlink()),
            );
        }
        let mut result = Vec::new();
        for path in paths {
            if path.starts_with("/System/Volumes")
                || path.starts_with("/Library/Developer/CoreSimulator")
                || path.starts_with("/private/var/run")
            {
                continue;
            }
            let Ok((capacity, free)) = super::space(&path) else {
                continue;
            };
            let info = path
                .to_str()
                .and_then(|p| query(&["info", "-plist", p]).ok());
            let map = info.as_ref().and_then(Value::as_dictionary);
            let name = map
                .and_then(|m| m.get("VolumeName"))
                .and_then(Value::as_string)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Macintosh HD".into())
                });
            let kind = map.map_or(VolumeKind::Network, |m| {
                if flag(m, "SolidState") {
                    VolumeKind::Ssd
                } else if m.contains_key("SolidState") {
                    VolumeKind::Hdd
                } else {
                    VolumeKind::Unknown
                }
            });
            let removable = map.is_some_and(|m| flag(m, "Removable") || flag(m, "RemovableMedia"));
            let external = map.is_none_or(|m| !flag(m, "Internal"));
            result.push(Volume {
                mount: path,
                name,
                kind,
                capacity,
                free,
                removable,
                external,
            });
        }
        Ok(result)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use rdisk_model::{Volume, VolumeKind};
    use std::{collections::BTreeSet, fs, io, path::PathBuf};

    fn unescape(value: &str) -> String {
        value
            .replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\")
    }

    pub(super) fn list() -> io::Result<Vec<Volume>> {
        let mounts = fs::read_to_string("/proc/self/mountinfo")?;
        let mut seen = BTreeSet::new();
        let mut result = Vec::new();
        for line in mounts.lines() {
            let Some((left, right)) = line.split_once(" - ") else {
                continue;
            };
            let fields: Vec<_> = left.split_whitespace().collect();
            let right: Vec<_> = right.split_whitespace().collect();
            if fields.len() < 5 || right.len() < 2 {
                continue;
            }
            let network = ["nfs", "nfs4", "cifs", "smb3", "fuse.sshfs"].contains(&right[0]);
            if !network
                && ![
                    "ext4", "ext3", "btrfs", "xfs", "zfs", "vfat", "exfat", "f2fs", "overlay",
                ]
                .contains(&right[0])
            {
                continue;
            }
            if !seen.insert(fields[2]) {
                continue;
            }
            let mount = PathBuf::from(unescape(fields[4]));
            let Ok((capacity, free)) = super::space(&mount) else {
                continue;
            };
            let block = fs::canonicalize(format!("/sys/dev/block/{}", fields[2])).ok();
            let medium = block.as_ref().and_then(|p| {
                fs::read_to_string(p.join("queue/rotational"))
                    .or_else(|_| {
                        fs::read_to_string(p.parent().unwrap_or(p).join("queue/rotational"))
                    })
                    .ok()
            });
            let kind = if network {
                VolumeKind::Network
            } else {
                match medium.as_deref().map(str::trim) {
                    Some("0") => VolumeKind::Ssd,
                    Some("1") => VolumeKind::Hdd,
                    _ => VolumeKind::Unknown,
                }
            };
            let removable = block
                .as_ref()
                .and_then(|p| {
                    fs::read_to_string(p.join("removable"))
                        .or_else(|_| fs::read_to_string(p.parent().unwrap_or(p).join("removable")))
                        .ok()
                })
                .is_some_and(|s| s.trim() == "1");
            result.push(Volume {
                name: mount
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Root filesystem".into()),
                mount,
                kind,
                capacity,
                free,
                removable,
                external: removable,
            });
        }
        Ok(result)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    pub(super) fn list() -> std::io::Result<Vec<rdisk_model::Volume>> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "rdisk supports macOS and Linux",
        ))
    }
}
