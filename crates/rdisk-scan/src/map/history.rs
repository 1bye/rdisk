//! Device-relative FSEvents history for reopening a map after the app has exited.

use super::{Changes, Cursor, DATA, excluded, is_cache_file, protected};
use crate::Cancellation;
use objc2_core_foundation::{CFArray, CFRunLoop, CFString};
use objc2_core_services::{
    ConstFSEventStreamRef, FSEventStreamContext, FSEventStreamCreateRelativeToDevice,
    FSEventStreamInvalidate, FSEventStreamRelease, FSEventStreamStart, FSEventStreamStop,
    FSEventsCopyUUIDForDevice, FSEventsGetCurrentEventId, kFSEventStreamCreateFlagFileEvents,
    kFSEventStreamCreateFlagNoDefer, kFSEventStreamCreateFlagWatchRoot,
    kFSEventStreamEventFlagEventIdsWrapped, kFSEventStreamEventFlagHistoryDone,
    kFSEventStreamEventFlagItemCreated, kFSEventStreamEventFlagItemIsDir,
    kFSEventStreamEventFlagItemRemoved, kFSEventStreamEventFlagItemRenamed,
    kFSEventStreamEventFlagKernelDropped, kFSEventStreamEventFlagMount,
    kFSEventStreamEventFlagMustScanSubDirs, kFSEventStreamEventFlagRootChanged,
    kFSEventStreamEventFlagUnmount, kFSEventStreamEventFlagUserDropped,
};
use std::{
    ffi::{CStr, CString, OsStr, c_char, c_void},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::NonNull,
    slice,
    time::{Duration, Instant},
};

const MAX_CHANGES: usize = 100_000;

struct History {
    mount: PathBuf,
    root: PathBuf,
    changes: Changes,
    cache_dir: Option<PathBuf>,
    events: usize,
    done: bool,
    lost: bool,
}

pub(super) fn read(
    root: &Path,
    device: u64,
    previous: Option<&Cursor>,
    cache_dir: Option<&Path>,
    cancellation: &Cancellation,
) -> (Option<Cursor>, Option<Changes>) {
    let Some((mount, cursor)) = checkpoint(root, device) else {
        return (None, None);
    };
    let changes = previous
        .filter(|old| old.volume == cursor.volume && old.id <= cursor.id)
        .and_then(|old| {
            events(
                root,
                mount,
                device as libc::dev_t,
                old.id,
                cache_dir,
                cancellation,
            )
        });
    (Some(cursor), changes)
}

fn checkpoint(root: &Path, device: u64) -> Option<(PathBuf, Cursor)> {
    let path = CString::new(root.as_os_str().as_bytes()).ok()?;
    let mut status = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the path is NUL-terminated and status is writable.
    if unsafe { libc::statfs(path.as_ptr(), status.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statfs succeeded and initialized the status and NUL-terminated mount name.
    let status = unsafe { status.assume_init() };
    // SAFETY: statfs stores a NUL-terminated mount path in this array.
    let mount = unsafe { CStr::from_ptr(status.f_mntonname.as_ptr()) };
    let mount = PathBuf::from(OsStr::from_bytes(mount.to_bytes()));
    let device = device as libc::dev_t;
    // SAFETY: device is the mounted root's identifier from Unix metadata.
    let uuid = unsafe { FSEventsCopyUUIDForDevice(device) }?;
    let volume = objc2_core_foundation::CFUUID::new_string(None, Some(&uuid))?.to_string();
    // SAFETY: reads the host event watermark without borrowing any process state.
    let id = unsafe { FSEventsGetCurrentEventId() };
    (id != 0 && id != u64::MAX).then_some((mount, Cursor { volume, id }))
}

#[allow(deprecated)] // A private, synchronous run loop keeps the callback on this worker.
fn events(
    root: &Path,
    mount: PathBuf,
    device: libc::dev_t,
    id: u64,
    cache_dir: Option<&Path>,
    cancellation: &Cancellation,
) -> Option<Changes> {
    use objc2_core_services::FSEventStreamScheduleWithRunLoop;
    let watch = root
        .strip_prefix(&mount)
        .or_else(|error| {
            if mount == Path::new(DATA) {
                root.strip_prefix("/")
            } else {
                Err(error)
            }
        })
        .ok()?
        .to_str()?;
    let watch = CFString::from_str(if watch.is_empty() { "." } else { watch });
    let paths = CFArray::from_objects(&[&*watch]);
    let mut history = History {
        mount,
        root: root.into(),
        changes: Changes::default(),
        cache_dir: cache_dir.map(Path::to_owned),
        events: 0,
        done: false,
        lost: false,
    };
    let mut context = FSEventStreamContext {
        version: 0,
        info: (&raw mut history).cast(),
        retain: None,
        release: None,
        copyDescription: None,
    };
    let run_loop = CFRunLoop::current()?;
    let mode = CFString::from_str("rdisk.map.history");
    // SAFETY: the context outlives the stream and all callbacks run on this thread in this mode.
    unsafe {
        let stream = FSEventStreamCreateRelativeToDevice(
            None,
            Some(receive),
            &raw mut context,
            device,
            paths.as_opaque(),
            id,
            0.05,
            kFSEventStreamCreateFlagFileEvents
                | kFSEventStreamCreateFlagWatchRoot
                | kFSEventStreamCreateFlagNoDefer,
        );
        if stream.is_null() {
            return None;
        }
        FSEventStreamScheduleWithRunLoop(stream, &run_loop, &mode);
        if FSEventStreamStart(stream) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !history.done
                && !history.lost
                && !cancellation.is_cancelled()
                && Instant::now() < deadline
            {
                CFRunLoop::run_in_mode(Some(&mode), 0.05, true);
            }
            // HistoryDone can precede delivery of newly buffered live changes.
            if history.done && !history.lost && !cancellation.is_cancelled() {
                CFRunLoop::run_in_mode(Some(&mode), 0.10, false);
            }
            FSEventStreamStop(stream);
        }
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
    }
    (history.done && !history.lost && !cancellation.is_cancelled()).then_some(history.changes)
}

unsafe extern "C-unwind" fn receive(
    _: ConstFSEventStreamRef,
    info: *mut c_void,
    count: usize,
    paths: NonNull<c_void>,
    flags: NonNull<u32>,
    _: NonNull<u64>,
) {
    // SAFETY: the stream borrows our live context, with no concurrent callbacks.
    let history = unsafe { &mut *info.cast::<History>() };
    // SAFETY: without UseCFTypes, CoreServices supplies count C string pointers and flags.
    let paths = unsafe { slice::from_raw_parts(paths.cast::<*const c_char>().as_ptr(), count) };
    // SAFETY: the flags array contains one entry per event.
    let flags = unsafe { slice::from_raw_parts(flags.as_ptr(), count) };
    for (&path, &flag) in paths.iter().zip(flags) {
        // SAFETY: CoreServices supplies a NUL-terminated path for each flag word.
        let path = unsafe { CStr::from_ptr(path) };
        if !history.record(Path::new(OsStr::from_bytes(path.to_bytes())), flag) {
            history.lost = true;
            return;
        }
    }
}

impl History {
    fn record(&mut self, event: &Path, flag: u32) -> bool {
        let lost = kFSEventStreamEventFlagUserDropped
            | kFSEventStreamEventFlagKernelDropped
            | kFSEventStreamEventFlagEventIdsWrapped
            | kFSEventStreamEventFlagRootChanged;
        if flag & lost != 0 {
            return false;
        }
        if flag & kFSEventStreamEventFlagHistoryDone != 0 {
            self.done = true;
            return true;
        }

        let relative = event
            .strip_prefix(&self.mount)
            .or_else(|_| event.strip_prefix("/"))
            .unwrap_or(event);
        let mut path = self.mount.join(relative);
        if !path.starts_with(&self.root) && self.mount == Path::new(DATA) {
            path = Path::new("/").join(relative);
        }
        let recursive = flag
            & (kFSEventStreamEventFlagMustScanSubDirs
                | kFSEventStreamEventFlagMount
                | kFSEventStreamEventFlagUnmount)
            != 0;
        if !path.starts_with(&self.root) {
            return !self.root.starts_with(&path) || !recursive;
        }
        if self.cache_dir.as_deref() == path.parent() && path.file_name().is_some_and(is_cache_file)
        {
            return true;
        }
        let membership = kFSEventStreamEventFlagItemCreated
            | kFSEventStreamEventFlagItemRemoved
            | kFSEventStreamEventFlagItemRenamed
            | kFSEventStreamEventFlagMount
            | kFSEventStreamEventFlagUnmount;
        // Read protected directory attributes from the parent listing, as on a cold map.
        if let Some(protected) = path
            .ancestors()
            .take_while(|ancestor| *ancestor != self.root)
            .find(|ancestor| excluded(ancestor) || protected(ancestor))
        {
            if !excluded(protected)
                && (path == protected || path.parent() == Some(protected) && flag & membership != 0)
                && let Some(parent) = protected.parent()
            {
                self.changes.mark(
                    parent
                        .strip_prefix(&self.root)
                        .expect("event on mapped root"),
                    false,
                );
            }
            return true;
        }

        self.events += 1;
        if self.events > MAX_CHANGES {
            return false;
        }
        let relative = path.strip_prefix(&self.root).expect("event on mapped root");
        if recursive || flag == 0 || flag & kFSEventStreamEventFlagItemIsDir != 0 {
            self.changes.mark(relative, recursive);
            if flag & membership != 0
                && let Some(parent) = relative.parent()
            {
                self.changes.mark(parent, false);
            }
        } else {
            self.changes
                .mark(relative.parent().unwrap_or(relative), false);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_scoped_invalidations_from_lost_history() {
        let mut history = History {
            mount: PathBuf::from(DATA),
            root: Path::new(DATA).join("private/tmp/map"),
            changes: Changes::default(),
            cache_dir: None,
            events: 0,
            done: false,
            lost: false,
        };
        assert!(history.record(
            Path::new("private/tmp/map/a"),
            kFSEventStreamEventFlagMustScanSubDirs,
        ));
        assert!(history.changes.children[OsStr::new("a")].recursive);
        assert!(!history.changes.direct);
        assert!(!history.record(
            Path::new("/"),
            kFSEventStreamEventFlagMustScanSubDirs | kFSEventStreamEventFlagKernelDropped,
        ));
    }
}
