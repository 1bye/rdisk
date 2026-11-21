//! Journal-before-move and anchored, no-replace renames protect recoverability.

use rdisk_model::{Bytes, CleanReport, Identity, Skipped};
use rustix::fs::{self as unix, AtFlags, Mode, OFlags, RenameFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

/// A reversible Trash move, persisted before the filesystem operation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrashEntry {
    /// Exact original location.
    pub original: PathBuf,
    /// Unique destination in the OS Trash.
    pub trashed: PathBuf,
    /// Original device and inode; rename may change the ctime.
    pub identity: Identity,
    /// Freedesktop metadata, when the destination uses the Linux Trash protocol.
    #[serde(default)]
    pub info: Option<PathBuf>,
}

/// Durable owner of reversible moves. Entries survive application and SSH restarts.
#[derive(Debug)]
pub struct Journal {
    path: PathBuf,
    trash: PathBuf,
    entries: Vec<TrashEntry>,
    lock: Option<File>,
}

impl Journal {
    pub(crate) fn open(path: PathBuf, trash: PathBuf) -> io::Result<Self> {
        let path = resolve_parent(&path)?;
        let trash = resolve_parent(&trash)?;
        let entries = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            path,
            trash,
            entries,
            lock: None,
        })
    }

    pub(crate) fn has_entries(&self) -> bool {
        !self.entries.is_empty()
    }

    pub(crate) fn protects(&self, path: &Path) -> bool {
        self.path.starts_with(path) || self.trash.starts_with(path)
    }

    pub(crate) fn prepare(&mut self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
            open_directory(parent)?;
        }
        if self.lock.is_none() {
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .custom_flags(libc::O_NOFOLLOW)
                .mode(0o600)
                .open(self.path.with_extension("lock"))?;
            unix::flock(&lock, unix::FlockOperation::NonBlockingLockExclusive)?;
            self.entries = match fs::read(&self.path) {
                Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
                Err(error) => return Err(error),
            };
            self.lock = Some(lock);
        }
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        let temporary = self.path.with_extension(format!("{}.tmp", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(&self.entries)?)?;
        file.sync_all()?;
        fs::rename(&temporary, &self.path)?;
        if let Some(parent) = self.path.parent() {
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    }

    pub(crate) fn trash(&mut self, path: &Path, identity: Identity) -> io::Result<Bytes> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("cannot trash filesystem root"))?;
        let trash = self.trash_directory(path, identity.device)?;
        // Re-measure before moving so mount points and special files cannot slip in.
        let bytes = rdisk_scan::measure(path, &rdisk_scan::Cancellation::default())?;
        let destination = trash.join(format!(
            "rdisk-{}-{}",
            Uuid::new_v4(),
            name.to_string_lossy().chars().take(32).collect::<String>()
        ));
        let entry = TrashEntry {
            original: path.into(),
            trashed: destination.clone(),
            identity,
            info: trash_info_path(&trash, &destination),
        };
        self.entries.push(entry.clone());
        self.save()?;
        if let Some(info) = entry.info {
            write_trash_info(&info, path)?;
        }
        rename_checked(path, &destination, identity)?;
        Ok(bytes)
    }

    pub(crate) fn undo(&mut self) -> io::Result<CleanReport> {
        self.prepare()?;
        let mut report = CleanReport {
            restored: true,
            ..CleanReport::default()
        };
        let mut keep = Vec::new();
        for entry in self.entries.iter().rev() {
            let result = (|| -> io::Result<bool> {
                let expected = self.trash_directory(&entry.original, entry.identity.device)?;
                if entry.trashed.parent() != Some(expected.as_path()) {
                    return Err(io::Error::other("invalid Trash journal destination"));
                }
                if entry.info != trash_info_path(&expected, &entry.trashed) {
                    return Err(io::Error::other("invalid Trash metadata destination"));
                }
                // A prepared move may have been interrupted before the rename.
                if !entry.trashed.try_exists()? && entry.original.try_exists()? {
                    return Ok(false);
                }
                rename_checked(&entry.trashed, &entry.original, entry.identity)?;
                Ok(true)
            })();
            match result {
                Ok(true) => {
                    if let Some(info) = &entry.info {
                        let _ = fs::remove_file(info);
                    }
                    report.completed.push(entry.original.clone());
                }
                Ok(false) => {}
                Err(error) => {
                    report.skipped.push(Skipped {
                        path: entry.original.clone(),
                        reason: format!("Undo: {error}"),
                    });
                    keep.push(entry.clone());
                }
            }
        }
        keep.reverse();
        self.entries = keep;
        self.save()?;
        report.undo_available = self.has_entries();
        Ok(report)
    }

    fn trash_directory(&self, source: &Path, device: u64) -> io::Result<PathBuf> {
        let mut ancestor = self.trash.as_path();
        let trash_device = loop {
            match fs::symlink_metadata(ancestor) {
                Ok(metadata) => break metadata.dev(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    ancestor = ancestor.parent().ok_or(error)?;
                }
                Err(error) => return Err(self.trash_error(error)),
            }
        };
        if trash_device == device {
            fs::create_dir_all(&self.trash)
                .and_then(|()| open_directory(&self.trash).map(drop))
                .map_err(|error| self.trash_error(error))?;
            return Ok(self.trash.clone());
        }
        let mut mount = source
            .parent()
            .ok_or_else(|| io::Error::other("source has no parent"))?
            .to_path_buf();
        while let Some(parent) = mount.parent() {
            if fs::metadata(parent)?.dev() != device {
                break;
            }
            mount = parent.into();
        }
        // SAFETY: geteuid takes no pointers and has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let root = if cfg!(target_os = "macos") {
            let parent = mount.join(".Trashes");
            match fs::DirBuilder::new().mode(0o1777).create(&parent) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            open_directory(&parent)?;
            parent.join(uid.to_string())
        } else {
            mount.join(format!(".Trash-{uid}"))
        };
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)?;
        open_directory(&root)?;
        let trash = if cfg!(target_os = "macos") {
            root
        } else {
            root.join("files")
        };
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&trash)?;
        open_directory(&trash)?;
        Ok(trash)
    }

    fn trash_error(&self, error: io::Error) -> io::Error {
        let path = self.trash.display();
        let message = if cfg!(target_os = "macos")
            && self.trash.file_name().is_some_and(|name| name == ".Trash")
            && error.kind() == io::ErrorKind::PermissionDenied
        {
            format!(
                "{} Grant Full Disk Access to rdisk in System Settings. ({path})",
                crate::MACOS_TRASH_ACCESS_DENIED
            )
        } else {
            format!("Cannot open Trash at {path}. {error}")
        };
        io::Error::new(error.kind(), message)
    }
}

fn trash_info_path(trash: &Path, destination: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "linux") || trash.file_name() != Some(std::ffi::OsStr::new("files")) {
        return None;
    }
    let mut name = destination.file_name()?.to_os_string();
    name.push(".trashinfo");
    Some(trash.parent()?.join("info").join(name))
}

fn write_trash_info(info: &Path, source: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let parent = info
        .parent()
        .ok_or_else(|| io::Error::other("Trash metadata parent missing"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    open_directory(parent)?;
    let mut path = String::new();
    for byte in source.as_os_str().as_bytes() {
        use std::fmt::Write;
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(byte) {
            path.push(char::from(*byte));
        } else {
            write!(path, "%{byte:02X}").map_err(io::Error::other)?;
        }
    }
    let now = time::OffsetDateTime::now_utc();
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(info)?;
    writeln!(
        file,
        "[Trash Info]\nPath={path}\nDeletionDate={:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )?;
    file.sync_all()
}

fn resolve_parent(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(io::Error::other("absolute state and Trash paths required"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("state path needs a parent"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("state path needs a filename"))?;
    let canonical = match fs::canonicalize(parent) {
        Ok(parent) => parent,
        Err(error) if error.kind() == io::ErrorKind::NotFound => resolve_parent(parent)?,
        Err(error) => return Err(error),
    };
    Ok(canonical.join(name))
}

fn open_directory(path: &Path) -> io::Result<std::os::fd::OwnedFd> {
    if !path.is_absolute() {
        return Err(io::Error::other("absolute path required"));
    }
    let mut fd = unix::open(
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                fd = unix::openat(
                    &fd,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )?
            }
            _ => return Err(io::Error::other("non-normal directory component")),
        }
    }
    Ok(fd)
}

// st_dev is signed on macOS and u64 on Linux.
#[cfg_attr(target_os = "linux", allow(clippy::unnecessary_cast))]
fn rename_checked(source: &Path, destination: &Path, identity: Identity) -> io::Result<()> {
    let source_parent = open_directory(
        source
            .parent()
            .ok_or_else(|| io::Error::other("source has no parent"))?,
    )?;
    let destination_parent = open_directory(
        destination
            .parent()
            .ok_or_else(|| io::Error::other("destination has no parent"))?,
    )?;
    let source_name = source
        .file_name()
        .ok_or_else(|| io::Error::other("source has no name"))?;
    let destination_name = destination
        .file_name()
        .ok_or_else(|| io::Error::other("destination has no name"))?;
    let stat = unix::statat(&source_parent, source_name, AtFlags::SYMLINK_NOFOLLOW)?;
    if stat.st_dev as u64 != identity.device
        || stat.st_ino != identity.inode
        || unix::FileType::from_raw_mode(stat.st_mode) == unix::FileType::Symlink
    {
        return Err(io::Error::other("filesystem identity changed"));
    }
    unix::renameat_with(
        &source_parent,
        source_name,
        &destination_parent,
        destination_name,
        RenameFlags::NOREPLACE,
    )?;
    unix::fsync(&source_parent)?;
    unix::fsync(&destination_parent)?;
    Ok(())
}
