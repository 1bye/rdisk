//! APFS discovery and allocation measurement with portable fallbacks.

use super::{Allocation, Bytes, Cancellation, DiscoveryEntry, EntryKind, Identity};
use crate::profile::Profile;
use rayon::prelude::*;
use std::{
    ffi::{CStr, CString, OsStr},
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::Path,
    sync::Mutex,
};

const COMMON: u32 = libc::ATTR_CMN_RETURNED_ATTRS
    | libc::ATTR_CMN_NAME
    | libc::ATTR_CMN_DEVID
    | libc::ATTR_CMN_OBJTYPE
    | libc::ATTR_CMN_FILEID;
const FILE: u32 = libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_ALLOCSIZE;
const DIRECTORY_FLAGS: i32 = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
// Darwin's vtype values from sys/vnode.h.
const REGULAR: u32 = 1;
const DIRECTORY: u32 = 2;
const SYMLINK: u32 = 5;
const SF_FIRMLINK: u32 = 0x0080_0000;
const ATTR_CMN_ERROR: u32 = 0x2000_0000; // sys/attr.h
const DISCOVERY: u32 = COMMON | ATTR_CMN_ERROR | libc::ATTR_CMN_CHGTIME | libc::ATTR_CMN_FLAGS;
const SPLIT_DEPTH: usize = 2;
const MIN_PARALLEL_CHILDREN: usize = 16;
const DIRECTORY_BATCH: usize = 128;

#[derive(Clone, Copy)]
struct Split<'a> {
    gate: &'a Mutex<()>,
    depth: usize,
}

fn open_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(DIRECTORY_FLAGS)
        .open(path)
}

pub(crate) fn is_apfs(path: &Path) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the NUL-terminated path and writable statfs buffer outlive the call.
    if unsafe { libc::statfs(path.as_ptr(), filesystem.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: successful statfs initializes the filesystem record.
    apfs_type(&unsafe { filesystem.assume_init() })
}

fn apfs(dir: &File) -> io::Result<bool> {
    let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: dir owns a valid descriptor and filesystem points to writable storage.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful fstatfs initialized the output.
    let filesystem = unsafe { filesystem.assume_init() };
    Ok(apfs_type(&filesystem))
}

fn apfs_type(filesystem: &libc::statfs) -> bool {
    filesystem
        .f_fstypename
        .starts_with(&b"apfs\0".map(|byte| byte as libc::c_char))
}

pub(super) fn measure(
    path: &Path,
    cancel: &Cancellation,
    profile: &Profile,
    gate: Option<&Mutex<()>>,
) -> io::Result<Bytes> {
    let _span = profile.span(6, path);
    let dir = open_directory(path)?;
    if !apfs(&dir)? {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "bulk sizing requires APFS",
        ));
    }
    let mut allocation = Allocation::new(dir.metadata()?.dev());
    let mut entries = 1;
    let split = gate
        .filter(|_| rayon::current_thread_index().is_some() && rayon::current_num_threads() > 1)
        .map(|gate| Split {
            gate,
            depth: SPLIT_DEPTH,
        });
    visit(&dir, cancel, &mut allocation, &mut entries, split)?;
    profile.entries(1, entries);
    profile.entries(9, entries);
    profile.entries(5, allocation.files.len() as u64);
    Ok(allocation.bytes())
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "incomplete bulk file attributes",
    )
}

fn field<const N: usize>(record: &[u8], offset: usize) -> io::Result<[u8; N]> {
    record
        .get(offset..offset + N)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(invalid)
}

fn integer(record: &[u8], offset: usize) -> io::Result<u32> {
    Ok(u32::from_ne_bytes(field(record, offset)?))
}

fn records(
    dir: &File,
    cancel: &Cancellation,
    common: u32,
    directory: u32,
    file: u32,
    mut read_record: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: common,
        volattr: 0,
        dirattr: directory,
        fileattr: file,
        forkattr: 0,
    };
    let mut aligned = vec![0_u64; 4096];
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
        }
        // SAFETY: dir is open and both pointers are valid writable buffers for the call.
        let count = unsafe {
            libc::getattrlistbulk(
                dir.as_raw_fd(),
                (&raw mut attributes).cast(),
                aligned.as_mut_ptr().cast(),
                size_of_val(aligned.as_slice()),
                0,
            )
        };
        if count == 0 {
            return Ok(());
        }
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the initialized u64 buffer remains borrowed and bytes have alignment 1.
        let mut rest = unsafe {
            std::slice::from_raw_parts(
                aligned.as_ptr().cast::<u8>(),
                size_of_val(aligned.as_slice()),
            )
        };
        for _ in 0..count {
            if cancel.is_cancelled() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
            }
            let len = integer(rest, 0)? as usize;
            let (record, next) = rest.split_at_checked(len).ok_or_else(invalid)?;
            rest = next;
            read_record(record)?;
        }
    }
}

fn entry_name(record: &[u8]) -> io::Result<&CStr> {
    let offset = usize::try_from(i32::from_ne_bytes(field(record, 24)?)).map_err(|_| invalid())?;
    let start = 24usize.checked_add(offset).ok_or_else(invalid)?;
    let length = integer(record, 28)? as usize;
    let end = start.checked_add(length).ok_or_else(invalid)?;
    let name = CStr::from_bytes_with_nul(record.get(start..end).ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let bytes = name.to_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(invalid());
    }
    Ok(name)
}

pub(crate) fn discover(
    path: &Path,
    device: u64,
    cancel: &Cancellation,
) -> io::Result<Vec<DiscoveryEntry>> {
    let dir = open_directory(path)?;
    let mut entries = Vec::new();
    records(
        &dir,
        cancel,
        DISCOVERY,
        libc::ATTR_DIR_MOUNTSTATUS,
        0,
        |record| {
            // Darwin inserts ATTR_CMN_ERROR (and omits metadata) for failed entries.
            if integer(record, 4)? != (DISCOVERY & !ATTR_CMN_ERROR)
                || u64::from(integer(record, 32)?) != device
            {
                return Err(invalid());
            }
            let kind = match integer(record, 36)? {
                REGULAR => EntryKind::File,
                DIRECTORY => {
                    if integer(record, 12)? != libc::ATTR_DIR_MOUNTSTATUS
                        || integer(record, 68)? & libc::DIR_MNTSTATUS_MNTPOINT != 0
                        || integer(record, 56)? & SF_FIRMLINK != 0
                    {
                        return Err(invalid());
                    }
                    EntryKind::Directory
                }
                _ => EntryKind::Other,
            };
            let seconds = i64::from_ne_bytes(field(record, 40)?);
            let nanos = i64::from_ne_bytes(field(record, 48)?);
            let inode = u64::from_ne_bytes(field(record, 60)?);
            if inode == 0 || !(0..1_000_000_000).contains(&nanos) {
                return Err(invalid());
            }
            entries.push(DiscoveryEntry {
                name: OsStr::from_bytes(entry_name(record)?.to_bytes()).to_owned(),
                kind: Ok(kind),
                identity: Some(Identity {
                    device,
                    inode,
                    changed_ns: i128::from(seconds) * 1_000_000_000 + i128::from(nanos),
                }),
            });
            Ok(())
        },
    )?;
    Ok(entries)
}

pub(crate) fn map_entries(
    path: &Path,
    device: u64,
    cancel: &Cancellation,
    mut accept: impl FnMut(crate::map::Entry) -> io::Result<()>,
) -> io::Result<()> {
    use crate::map::{Entry, Stamp};
    use rdisk_model::MapKind;

    const MAP: u32 =
        COMMON | libc::ATTR_CMN_MODTIME | libc::ATTR_CMN_CHGTIME | libc::ATTR_CMN_FLAGS;
    let dir = open_directory(path)?;
    if dir.metadata()?.dev() != device {
        return Ok(());
    }
    records(
        &dir,
        cancel,
        MAP,
        libc::ATTR_DIR_MOUNTSTATUS | libc::ATTR_DIR_ALLOCSIZE,
        FILE,
        |record| {
            let same_device = u64::from(integer(record, 32)?) == device;
            if !same_device {
                return Ok(());
            }
            let attributes = integer(record, 4)?;
            if attributes != MAP {
                return Err(invalid());
            }
            let inode = u64::from_ne_bytes(field(record, 76)?);
            let kind = integer(record, 36)?;
            let (kind, bytes, links) = match kind {
                REGULAR if integer(record, 16)? == FILE => (
                    MapKind::File,
                    u64::try_from(i64::from_ne_bytes(field(record, 88)?)).map_err(|_| invalid())?,
                    u64::from(integer(record, 84)?),
                ),
                DIRECTORY => {
                    if integer(record, 72)? & SF_FIRMLINK != 0 {
                        return Ok(());
                    }
                    let returned = integer(record, 12)?;
                    let mount_status = returned & libc::ATTR_DIR_MOUNTSTATUS != 0;
                    if mount_status && integer(record, 84)? & libc::DIR_MNTSTATUS_MNTPOINT != 0 {
                        return Ok(());
                    }
                    let bytes = if returned & libc::ATTR_DIR_ALLOCSIZE != 0 {
                        let offset = if mount_status { 88 } else { 84 };
                        u64::try_from(i64::from_ne_bytes(field(record, offset)?))
                            .map_err(|_| invalid())?
                    } else {
                        0
                    };
                    (MapKind::Directory, bytes, 0)
                }
                REGULAR => return Err(invalid()),
                _ => return Ok(()),
            };
            accept(Entry {
                name: OsStr::from_bytes(entry_name(record)?.to_bytes()).to_owned(),
                device,
                kind,
                bytes,
                links,
                stamp: Stamp {
                    inode,
                    modified: i64::from_ne_bytes(field(record, 40)?),
                    modified_ns: i64::from_ne_bytes(field(record, 48)?),
                    changed: i64::from_ne_bytes(field(record, 56)?),
                    changed_ns: i64::from_ne_bytes(field(record, 64)?),
                },
            })
        },
    )
}

fn visit(
    dir: &File,
    cancel: &Cancellation,
    allocation: &mut Allocation,
    entries: &mut u64,
    split: Option<Split<'_>>,
) -> io::Result<()> {
    let mut children = Vec::new();
    records(dir, cancel, COMMON, 0, FILE, |record| {
        // Length, five returned attribute bitmaps, then fields in Darwin packing order.
        if integer(record, 4)? != COMMON || integer(record, 12)? != 0 {
            return Err(invalid());
        }
        if u64::from(integer(record, 32)?) != allocation.device {
            return Err(invalid());
        }
        let kind = integer(record, 36)?;
        let inode = u64::from_ne_bytes(field(record, 40)?);
        *entries += 1;
        match kind {
            REGULAR => {
                if integer(record, 16)? != FILE {
                    return Err(invalid());
                }
                let links = integer(record, 48)?;
                let bytes =
                    u64::try_from(i64::from_ne_bytes(field(record, 52)?)).map_err(|_| invalid())?;
                if links == 0 || inode == 0 || !bytes.is_multiple_of(512) {
                    return Err(invalid());
                }
                allocation.file(inode, u64::from(links), bytes);
            }
            DIRECTORY => {
                let name = entry_name(record)?;
                if let Some(split) = split {
                    children.push((name.to_owned(), inode));
                    if children.len() == DIRECTORY_BATCH {
                        visit_children(dir, &children, cancel, allocation, entries, split)?;
                        children.clear();
                    }
                } else {
                    let child = open_child(dir, name, inode, allocation.device)?;
                    visit(&child, cancel, allocation, entries, None)?;
                }
            }
            SYMLINK => {}
            _ => return Err(invalid()),
        }
        Ok(())
    })?;
    if let Some(split) = split {
        visit_children(dir, &children, cancel, allocation, entries, split)?;
    }
    Ok(())
}

fn open_child(dir: &File, name: &CStr, inode: u64, device: u64) -> io::Result<File> {
    // SAFETY: the parent fd and NUL-terminated single component are valid.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | DIRECTORY_FLAGS,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new, exclusively owned fd.
    let child = unsafe { File::from_raw_fd(fd) };
    let metadata = child.metadata()?;
    if metadata.dev() != device || metadata.ino() != inode {
        return Err(invalid());
    }
    Ok(child)
}

fn visit_children(
    dir: &File,
    children: &[(CString, u64)],
    cancel: &Cancellation,
    allocation: &mut Allocation,
    entries: &mut u64,
    split: Split<'_>,
) -> io::Result<()> {
    let wide = children.len() >= MIN_PARALLEL_CHILDREN;
    // Keep concurrent candidates from occupying the shared pool with nested batches.
    let permit = if wide {
        split.gate.try_lock().ok()
    } else {
        None
    };
    let Some(_permit) = permit else {
        let deeper = (!wide && split.depth > 1).then_some(Split {
            depth: split.depth - 1,
            ..split
        });
        for (name, inode) in children {
            let child = open_child(dir, name, *inode, allocation.device)?;
            visit(&child, cancel, allocation, entries, deeper)?;
        }
        return Ok(());
    };
    let device = allocation.device;
    let partials = children
        .par_chunks(4)
        .map(|chunk| {
            let mut partial = Allocation::new(device);
            let mut count = 0;
            for (name, inode) in chunk {
                let child = open_child(dir, name, *inode, device)?;
                visit(&child, cancel, &mut partial, &mut count, None)?;
            }
            Ok((partial, count))
        })
        .collect::<io::Result<Vec<_>>>()?;
    // Count a hardlinked inode only after all of its in-tree links have been merged.
    for (partial, count) in partials {
        *entries += count;
        allocation.single_bytes = allocation.single_bytes.saturating_add(partial.single_bytes);
        for (key, (bytes, links, count)) in partial.files {
            let entry = allocation.files.entry(key).or_insert((bytes, links, 0));
            entry.0 = entry.0.min(bytes);
            entry.1 = entry.1.max(links);
            entry.2 = entry.2.saturating_add(count);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn apfs_discovery_preserves_entry_kinds_and_identities() {
        use std::{fs, os::unix::ffi::OsStrExt};

        let tree = tempfile::tempdir().expect("fixture");
        let root = tree.path();
        if !is_apfs(root) {
            return;
        }
        fs::create_dir(root.join("source")).expect("directory");
        fs::write(root.join("marker"), "fixture").expect("file");
        fs::hard_link(root.join("marker"), root.join("hardlink")).expect("hardlink");
        std::os::unix::fs::symlink(root.join("source"), root.join("symlink")).expect("symlink");
        // APFS can reject non-UTF-8 names, so identity parity is tested for the names it accepts.
        let long_name = [b'a'; 200];
        fs::write(root.join(OsStr::from_bytes(&long_name)), "fixture").expect("long filename");
        let device = fs::metadata(root).expect("root metadata").dev();
        let entries = discover(root, device, &Cancellation::default()).expect("APFS discovery");
        assert_eq!(entries.len(), 5);
        for entry in entries {
            let metadata = fs::symlink_metadata(root.join(entry.name)).expect("portable metadata");
            assert!(entry.kind.expect("kind") == EntryKind::from(metadata.file_type()));
            assert_eq!(entry.identity, Some(super::super::identity(&metadata)));
        }
        assert!(discover(root, device.wrapping_add(1), &Cancellation::default()).is_err());
    }

    #[test]
    fn apfs_bulk_matches_portable_accounting() {
        let tree = tempfile::tempdir().expect("fixture");
        let root = tree.path().join("output");
        std::fs::create_dir(&root).expect("output");
        for index in 0..750 {
            std::fs::write(root.join(format!("file-{index:04}")), b"allocated").expect("file");
        }
        std::fs::hard_link(root.join("file-0000"), root.join("inside")).expect("internal link");
        std::fs::hard_link(root.join("file-0001"), tree.path().join("outside"))
            .expect("external link");
        std::os::unix::fs::symlink(tree.path(), root.join("symlink")).expect("symlink");
        let mut sparse = File::create(root.join("sparse")).expect("sparse file");
        sparse
            .seek(SeekFrom::Start(1024 * 1024))
            .expect("sparse seek");
        sparse.write_all(b"x").expect("sparse tail");
        let cancel = Cancellation::default();
        let profile = Profile::new(true);
        let bulk = match measure(&root, &cancel, &profile, None) {
            Err(error) if error.kind() == io::ErrorKind::Unsupported => return,
            result => result.expect("bulk reader must be used on APFS"),
        };
        assert_eq!(
            bulk,
            super::super::measure(&root, &cancel).expect("portable")
        );
        assert_eq!(profile.entry_count(9), 754);
    }

    #[test]
    fn parallel_apfs_accounts_for_links_across_jobs_and_batches() {
        use std::fs;

        let tree = tempfile::tempdir().expect("fixture");
        let root = tree.path().join("output");
        fs::create_dir(&root).expect("output");
        if !is_apfs(&root) {
            return;
        }
        let subtree = |index: usize| root.join(format!("{index:04}"));
        for index in 0..DIRECTORY_BATCH + MIN_PARALLEL_CHILDREN {
            let directory = subtree(index);
            fs::create_dir(&directory).expect("subtree");
            fs::write(directory.join("data"), [1; 8192]).expect("file");
        }
        fs::hard_link(subtree(0).join("data"), subtree(32).join("link")).expect("shared link");
        fs::hard_link(
            subtree(0).join("data"),
            subtree(DIRECTORY_BATCH).join("link"),
        )
        .expect("cross-batch link");
        fs::hard_link(subtree(1).join("data"), subtree(33).join("link")).expect("shared link");
        fs::hard_link(subtree(1).join("data"), tree.path().join("outside")).expect("external link");
        std::os::unix::fs::symlink(tree.path(), subtree(36).join("symlink")).expect("symlink");

        let cancel = Cancellation::default();
        let serial = Profile::new(true);
        let parallel = Profile::new(true);
        let expected = measure(&root, &cancel, &serial, None).expect("serial bulk");
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .expect("workers");
        let gate = Mutex::new(());
        let measured = pool
            .install(|| measure(&root, &cancel, &parallel, Some(&gate)))
            .expect("parallel bulk");
        assert_eq!(expected, measured);
        assert_eq!(
            expected,
            super::super::measure(&root, &cancel).expect("portable")
        );
        assert_eq!(serial.entry_count(9), parallel.entry_count(9));
        let _permit = gate.lock().expect("another split");
        let fallback = pool
            .install(|| measure(&root, &cancel, &parallel, Some(&gate)))
            .expect("busy gate");
        assert_eq!(expected, fallback);
    }
}
