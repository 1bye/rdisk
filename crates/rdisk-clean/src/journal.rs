//! Journal-before-move and no-replace restores protect recoverability.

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
    /// Private staging path used by the macOS Trash API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<PathBuf>,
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
        self.path.starts_with(path)
            || self.trash.starts_with(path)
            || self.entries.iter().any(|entry| {
                entry
                    .staged
                    .as_ref()
                    .is_some_and(|staged| staged.starts_with(path) || path.starts_with(staged))
            })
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

    pub(crate) fn save(&self) -> io::Result<()> {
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

    pub(crate) fn reserve_trash(
        &mut self,
        items: &[rdisk_model::Item],
    ) -> io::Result<Vec<Option<TrashEntry>>> {
        let mut reservations = vec![None; items.len()];
        #[cfg(target_os = "macos")]
        let native_device = self.native_trash_device()?;
        #[cfg(not(target_os = "macos"))]
        let native_device = None;
        if let Some(device) = native_device.or_else(|| self.trash_device().ok()) {
            let start = self.entries.len();
            for (item, reservation) in items.iter().zip(&mut reservations) {
                if item.identity.device == device
                    && item.action == rdisk_model::CleanAction::Trash
                    && let Some(name) = item.path.file_name()
                {
                    #[cfg(target_os = "macos")]
                    let entry = if native_device.is_some() {
                        self.native_entry(&item.path, item.identity, name)
                    } else {
                        Self::directory_entry(&self.trash, &item.path, item.identity, name)
                    };
                    #[cfg(not(target_os = "macos"))]
                    let entry = Self::directory_entry(&self.trash, &item.path, item.identity, name);
                    self.entries.push(entry.clone());
                    *reservation = Some(entry);
                }
            }
            if self.entries.len() != start
                && let Err(error) = self.save()
            {
                self.entries.truncate(start);
                return Err(error);
            }
        }
        Ok(reservations)
    }

    pub(crate) fn discard_reservation(&mut self, entry: &TrashEntry) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|candidate| candidate.trashed != entry.trashed);
        self.entries.len() != before
    }

    pub(crate) fn trash(
        &mut self,
        path: &Path,
        identity: Identity,
        reservation: Option<&TrashEntry>,
    ) -> io::Result<Bytes> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("cannot trash filesystem root"))?;
        // Re-measure before moving so mount points and special files cannot slip in.
        let bytes = rdisk_scan::measure(path, &rdisk_scan::Cancellation::default());
        if bytes.is_err()
            && let Some(entry) = reservation
            && self.discard_reservation(entry)
        {
            self.save()?;
        }
        let bytes = bytes?;
        #[cfg(target_os = "macos")]
        if let Some(entry) = reservation.filter(|entry| entry.staged.is_some()) {
            self.trash_native(entry)?;
            return Ok(bytes);
        } else if reservation.is_none() && self.native_trash_device()? == Some(identity.device) {
            let entry = self.native_entry(path, identity, name);
            self.entries.push(entry.clone());
            self.save()?;
            self.trash_native(&entry)?;
            return Ok(bytes);
        }
        let trash = self
            .trash_directory(path, identity.device)
            .and_then(|trash| {
                if reservation.is_some_and(|entry| entry.trashed.parent() != Some(trash.as_path()))
                {
                    return Err(io::Error::other("Trash location changed during cleanup"));
                }
                Ok(trash)
            });
        if trash.is_err()
            && let Some(entry) = reservation
            && self.discard_reservation(entry)
        {
            self.save()?;
        }
        let trash = trash?;
        let prepared;
        let entry = if let Some(entry) = reservation {
            entry
        } else {
            prepared = Self::directory_entry(&trash, path, identity, name);
            self.entries.push(prepared.clone());
            self.save()?;
            &prepared
        };
        if let Some(info) = &entry.info {
            write_trash_info(info, path)?;
        }
        rename_checked(path, &entry.trashed, identity)?;
        Ok(bytes)
    }

    fn directory_entry(
        trash: &Path,
        path: &Path,
        identity: Identity,
        name: &std::ffi::OsStr,
    ) -> TrashEntry {
        let destination = trash.join(format!(
            "rdisk-{}-{}",
            Uuid::new_v4(),
            name.to_string_lossy().chars().take(32).collect::<String>()
        ));
        TrashEntry {
            original: path.into(),
            identity,
            info: trash_info_path(trash, &destination),
            trashed: destination,
            staged: None,
        }
    }

    #[cfg(target_os = "macos")]
    fn native_trash_device(&self) -> io::Result<Option<u64>> {
        let home = objc2::rc::autoreleasepool(|_| objc2_foundation::NSHomeDirectory().to_string());
        let home = fs::canonicalize(home)?;
        if self.trash != home.join(".Trash") {
            return Ok(None);
        }

        let state_device = fs::metadata(
            self.path
                .parent()
                .ok_or_else(|| io::Error::other("journal has no parent"))?,
        )?
        .dev();
        Ok((fs::metadata(home)?.dev() == state_device).then_some(state_device))
    }

    #[cfg(target_os = "macos")]
    fn native_entry(&self, path: &Path, identity: Identity, name: &std::ffi::OsStr) -> TrashEntry {
        // Persist both names before moving. The UUID makes the Trash name predictable if rdisk exits during the OS call.
        let name = format!(
            "rdisk-trash-{}-{}",
            Uuid::new_v4(),
            name.to_string_lossy().chars().take(32).collect::<String>()
        );
        let staged = self.path.with_file_name(&name);
        let destination = self.trash.join(&name);
        TrashEntry {
            original: path.into(),
            trashed: destination.clone(),
            identity,
            info: None,
            staged: Some(staged.clone()),
        }
    }

    #[cfg(target_os = "macos")]
    fn trash_native(&mut self, entry: &TrashEntry) -> io::Result<()> {
        let staged = entry
            .staged
            .as_deref()
            .ok_or_else(|| io::Error::other("native Trash move has no staging path"))?;
        rename_checked(&entry.original, staged, entry.identity)?;
        match macos_trash_item(staged) {
            Ok(actual) => {
                if actual != entry.trashed
                    && let Some(saved_entry) = self
                        .entries
                        .iter_mut()
                        .find(|saved| saved.trashed == entry.trashed)
                {
                    saved_entry.trashed = actual;
                    self.save()?;
                }
                Ok(())
            }
            Err(error) => {
                rename_checked(staged, &entry.original, entry.identity).map_err(|restore| {
                    io::Error::other(format!("{error}. Original could not be restored: {restore}. Use Undo to recover the staged item."))
                })?;
                self.discard_reservation(entry);
                self.save()?;
                Err(error)
            }
        }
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
                #[cfg(target_os = "macos")]
                if let Some(staged) = &entry.staged {
                    return self.undo_native(entry, staged);
                }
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

    #[cfg(target_os = "macos")]
    fn undo_native(&self, entry: &TrashEntry, staged: &Path) -> io::Result<bool> {
        if staged.parent() != self.path.parent()
            || !staged
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("rdisk-trash-"))
            || entry.trashed.parent() != Some(self.trash.as_path())
            || entry.info.is_some()
        {
            return Err(io::Error::other("invalid native Trash journal entry"));
        }
        if staged.try_exists()? {
            rename_checked(staged, &entry.original, entry.identity)?;
            return Ok(true);
        }
        if !entry.trashed.try_exists()? && entry.original.try_exists()? {
            return Ok(false);
        }

        let parent = open_directory(
            entry
                .original
                .parent()
                .ok_or_else(|| io::Error::other("original has no parent"))?,
        )?;
        let name = entry
            .original
            .file_name()
            .ok_or_else(|| io::Error::other("original has no name"))?;
        // macOS grants access to the individual item, while opening its Trash parent can be denied.
        rename_at_checked(
            unix::CWD,
            &entry.trashed,
            &parent,
            Path::new(name),
            entry.identity,
        )?;
        unix::fsync(&parent)?;
        Ok(true)
    }

    fn trash_device(&self) -> io::Result<u64> {
        let mut ancestor = self.trash.as_path();
        loop {
            match fs::symlink_metadata(ancestor) {
                Ok(metadata) => return Ok(metadata.dev()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    ancestor = ancestor.parent().ok_or(error)?;
                }
                Err(error) => return Err(self.trash_error(error)),
            }
        }
    }

    fn trash_directory(&self, source: &Path, device: u64) -> io::Result<PathBuf> {
        if self.trash_device()? == device {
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

pub(crate) fn resolve_parent(path: &Path) -> io::Result<PathBuf> {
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

#[cfg(target_os = "macos")]
fn macos_trash_item(path: &Path) -> io::Result<PathBuf> {
    use objc2_foundation::{NSFileManager, NSURL};
    use std::{
        ffi::{CStr, CString, OsStr},
        os::unix::ffi::OsStrExt,
        ptr::NonNull,
    };

    let is_directory = fs::symlink_metadata(path)?.is_dir();
    let path = CString::new(path.as_os_str().as_bytes())?;
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: path is a live, NUL-terminated filesystem representation.
        let url = unsafe {
            NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
                NonNull::from(path.as_bytes_with_nul()).cast(),
                is_directory,
                None,
            )
        };
        let mut resulting_url = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting_url))
            .map_err(|error| io::Error::other(error.to_string()))?;
        let resulting_url = resulting_url
            .ok_or_else(|| io::Error::other("macOS did not return a Trash location"))?;
        // SAFETY: the file URL owns the NUL-terminated representation during the copy.
        let path = unsafe { CStr::from_ptr(resulting_url.fileSystemRepresentation().as_ptr()) };
        Ok(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
    })
}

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
    rename_at_checked(
        &source_parent,
        Path::new(source_name),
        &destination_parent,
        Path::new(destination_name),
        identity,
    )?;
    unix::fsync(&source_parent)?;
    unix::fsync(&destination_parent)?;
    Ok(())
}

// st_dev is signed on macOS and u64 on Linux.
#[cfg_attr(target_os = "linux", allow(clippy::unnecessary_cast))]
fn rename_at_checked(
    source_parent: impl std::os::fd::AsFd,
    source: &Path,
    destination_parent: impl std::os::fd::AsFd,
    destination: &Path,
    identity: Identity,
) -> io::Result<()> {
    let stat = unix::statat(&source_parent, source, AtFlags::SYMLINK_NOFOLLOW)?;
    if stat.st_dev as u64 != identity.device
        || stat.st_ino != identity.inode
        || unix::FileType::from_raw_mode(stat.st_mode) == unix::FileType::Symlink
    {
        return Err(io::Error::other("filesystem identity changed"));
    }
    unix::renameat_with(
        source_parent,
        source,
        destination_parent,
        destination,
        RenameFlags::NOREPLACE,
    )?;
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn undo_recovers_an_item_staged_before_an_interrupted_native_trash_move() {
        let fixture = tempfile::tempdir().expect("fixture directory");
        let root = fs::canonicalize(fixture.path()).expect("canonical fixture directory");
        let original = root.join("cache");
        fs::write(&original, "disposable cache").expect("fixture contents");
        let metadata = fs::metadata(&original).expect("fixture identity");
        let identity = Identity {
            device: metadata.dev(),
            inode: metadata.ino(),
            changed_ns: 0,
        };
        let journal_path = root.join("state/undo.json");
        let trash = root.join("trash");
        let staged = journal_path.with_file_name("rdisk-trash-interrupted-cache");

        {
            let mut journal = Journal::open(journal_path.clone(), trash.clone()).expect("journal");
            journal.prepare().expect("prepare journal");
            journal.entries.push(TrashEntry {
                original: original.clone(),
                trashed: trash.join(staged.file_name().expect("staging name")),
                identity,
                info: None,
                staged: Some(staged.clone()),
            });
            journal.save().expect("persist the prepared move");
            rename_checked(&original, &staged, identity).expect("stage cache");
        }

        let mut journal = Journal::open(journal_path, trash).expect("reopen journal");
        assert!(journal.protects(&staged));
        let report = journal.undo().expect("restore staged cache");
        assert_eq!(report.completed.as_slice(), std::slice::from_ref(&original));
        assert!(!report.undo_available && report.skipped.is_empty());
        assert_eq!(
            fs::read_to_string(original).expect("restored cache"),
            "disposable cache"
        );
        assert!(!staged.exists());
    }
}
