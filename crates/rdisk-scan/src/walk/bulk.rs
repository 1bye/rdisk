//! APFS allocation measurement. Callers retry with portable metadata on any error.

use super::{Allocation, Bytes, Cancellation};
use crate::profile::Profile;
use std::{
    ffi::CStr,
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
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

pub(super) fn measure(path: &Path, cancel: &Cancellation, profile: &Profile) -> io::Result<Bytes> {
    let _span = profile.span(6, path);
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(DIRECTORY_FLAGS)
        .open(path)?;
    let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: dir owns a valid descriptor and filesystem points to writable storage.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful fstatfs initialized the output.
    let filesystem = unsafe { filesystem.assume_init() };
    if !filesystem
        .f_fstypename
        .starts_with(&b"apfs\0".map(|byte| byte as libc::c_char))
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "bulk sizing requires APFS",
        ));
    }
    let mut allocation = Allocation::new(dir.metadata()?.dev());
    let mut entries = 1;
    visit(&dir, cancel, &mut allocation, &mut entries)?;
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

fn visit(
    dir: &File,
    cancel: &Cancellation,
    allocation: &mut Allocation,
    entries: &mut u64,
) -> io::Result<()> {
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: COMMON,
        volattr: 0,
        dirattr: 0,
        fileattr: FILE,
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
                    let bytes = u64::try_from(i64::from_ne_bytes(field(record, 52)?))
                        .map_err(|_| invalid())?;
                    if links == 0 || inode == 0 || !bytes.is_multiple_of(512) {
                        return Err(invalid());
                    }
                    allocation.file(inode, u64::from(links), bytes);
                }
                DIRECTORY => {
                    let offset = usize::try_from(i32::from_ne_bytes(field(record, 24)?))
                        .map_err(|_| invalid())?;
                    let start = 24usize.checked_add(offset).ok_or_else(invalid)?;
                    let length = integer(record, 28)? as usize;
                    let end = start.checked_add(length).ok_or_else(invalid)?;
                    let name =
                        CStr::from_bytes_with_nul(record.get(start..end).ok_or_else(invalid)?)
                            .map_err(|_| invalid())?;
                    let bytes = name.to_bytes();
                    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/')
                    {
                        return Err(invalid());
                    }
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
                    if metadata.dev() != allocation.device || metadata.ino() != inode {
                        return Err(invalid());
                    }
                    visit(&child, cancel, allocation, entries)?;
                }
                SYMLINK => {}
                _ => return Err(invalid()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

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
        let bulk = match measure(&root, &cancel, &profile) {
            Err(error) if error.kind() == io::ErrorKind::Unsupported => return,
            result => result.expect("bulk reader must be used on APFS"),
        };
        assert_eq!(
            bulk,
            super::super::measure(&root, &cancel).expect("portable")
        );
        assert_eq!(profile.entry_count(9), 754);
    }
}
