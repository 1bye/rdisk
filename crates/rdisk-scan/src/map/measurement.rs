//! Directory measurements are independent of which entries the map displays.

use super::{
    Changes, DEPTH, Entry, Stamp, WIDTH, basename, cancelled, entries, excluded, is_cache_file,
    protected,
};
use crate::Cancellation;
use rayon::prelude::*;
use rdisk_model::{Bytes, MapEvent, MapKind, MapNode, MapSnapshot, Skipped};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashSet},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

const BATCH: usize = 16;
const MAX_WARNINGS: usize = 100;

#[derive(Clone, Copy, Default)]
pub(super) struct Totals {
    pub(super) bytes: u64,
    pub(super) files: u64,
    pub(super) modified: i64,
}

impl Totals {
    fn add(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.files = self.files.saturating_add(other.files);
        self.modified = self.modified.max(other.modified);
    }

    fn node(self, name: String, kind: MapKind) -> MapNode {
        MapNode {
            name,
            kind,
            bytes: Bytes(self.bytes),
            files: self.files,
            modified: self.modified,
            children: Vec::new(),
        }
    }
}

impl From<&MapNode> for Totals {
    fn from(node: &MapNode) -> Self {
        Self {
            bytes: node.bytes.0,
            files: node.files,
            modified: node.modified,
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Link {
    pub(super) inode: u64,
    pub(super) name: OsString,
    pub(super) bytes: u64,
    pub(super) modified: i64,
    pub(super) changed: i64,
    pub(super) changed_ns: i64,
    pub(super) count: u64,
    pub(super) owned: bool,
}

impl Link {
    fn observation(&self) -> (u64, &OsString, u64, i64, i64, i64, u64) {
        (
            self.inode,
            &self.name,
            self.bytes,
            self.modified,
            self.changed,
            self.changed_ns,
            self.count,
        )
    }

    fn totals(&self) -> Totals {
        Totals {
            bytes: if self.owned { self.bytes } else { 0 },
            files: u64::from(self.owned),
            modified: self.modified,
        }
    }
}

#[derive(Default)]
pub(super) struct Directory {
    pub(super) name: OsString,
    pub(super) stamp: Stamp,
    pub(super) own: Totals,
    pub(super) total: Totals,
    pub(super) ranked_files: Vec<MapNode>,
    pub(super) inodes: Vec<u64>,
    pub(super) links: Vec<Link>,
    pub(super) children: Vec<Self>,
    pub(super) warning: Option<String>,
    pub(super) has_warnings: bool,
    pub(super) has_links: bool,
}

impl Directory {
    fn new(entry: &Entry) -> Self {
        let own = Totals {
            bytes: entry.bytes,
            modified: entry.stamp.modified,
            ..Totals::default()
        };
        Self {
            name: entry.name.clone(),
            stamp: entry.stamp,
            own,
            total: own,
            ranked_files: Vec::new(),
            inodes: Vec::new(),
            links: Vec::new(),
            children: Vec::new(),
            warning: None,
            has_warnings: false,
            has_links: false,
        }
    }

    fn recalculate(&mut self) {
        self.total = self.own;
        self.has_links = !self.links.is_empty();
        self.has_warnings = self.warning.is_some();
        for link in &self.links {
            self.total.add(link.totals());
        }
        for child in &self.children {
            self.total.add(child.total);
            self.has_links |= child.has_links;
            self.has_warnings |= child.has_warnings;
        }
    }

    pub(super) fn summarize(
        &mut self,
        seen: &mut HashSet<u64>,
        cancellation: &Cancellation,
    ) -> io::Result<()> {
        if self.has_links {
            cancelled(cancellation)?;
            // Use the same order on every scan, including parallel cold scans.
            for link in &mut self.links {
                link.owned = seen.insert(link.inode);
            }
            for child in &mut self.children {
                child.summarize(seen, cancellation)?;
            }
            self.recalculate();
        }
        Ok(())
    }

    pub(super) fn display(&self, remaining: usize) -> MapNode {
        let mut node = self
            .total
            .node(self.name.to_string_lossy().into_owned(), MapKind::Directory);
        if remaining > 0 {
            let mut largest = Largest::default();
            for file in &self.ranked_files {
                if let MapKind::More(count) = file.kind {
                    largest.omit(count, file.into());
                } else {
                    largest.push(file.clone());
                }
            }
            for link in &self.links {
                largest.push(
                    link.totals()
                        .node(link.name.to_string_lossy().into_owned(), MapKind::File),
                );
            }
            for (index, child) in self.children.iter().enumerate() {
                largest.rank(
                    child.total,
                    child.name.to_string_lossy().into_owned(),
                    Some(index),
                );
            }
            node.children = largest.finish(|index| self.children[index].display(remaining - 1));
        }
        node
    }

    fn warnings(&self, path: &mut PathBuf, warnings: &mut Vec<Skipped>) {
        if !self.has_warnings || warnings.len() >= MAX_WARNINGS {
            return;
        }
        if let Some(reason) = &self.warning {
            warnings.push(Skipped {
                path: path.to_string_lossy().as_ref().into(),
                reason: reason.clone(),
            });
        }
        for child in &self.children {
            if child.has_warnings {
                path.push(&child.name);
                child.warnings(path, warnings);
                path.pop();
            }
        }
    }

    fn removed_links(&self, found: &mut HashSet<u64>) {
        if self.has_links {
            found.extend(self.links.iter().map(|link| link.inode));
            for child in &self.children {
                child.removed_links(found);
            }
        }
    }

    fn aliases(
        &self,
        relative: &mut std::path::PathBuf,
        inodes: &HashSet<u64>,
        changes: &mut Changes,
    ) {
        let single = if inodes.len() <= 8 || inodes.len() < self.inodes.len() / 8 {
            inodes
                .iter()
                .any(|inode| self.inodes.binary_search(inode).is_ok())
        } else {
            self.inodes.iter().any(|inode| inodes.contains(inode))
        };
        if single || self.links.iter().any(|link| inodes.contains(&link.inode)) {
            changes.mark(relative, false);
        }

        for child in &self.children {
            relative.push(&child.name);
            child.aliases(relative, inodes, changes);
            relative.pop();
        }
    }
}

struct Ranked {
    node: MapNode,
    directory: Option<usize>,
}

impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.node
            .bytes
            .cmp(&other.node.bytes)
            .then_with(|| other.node.name.cmp(&self.node.name))
    }
}
impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Ranked {}

#[derive(Default)]
struct Largest {
    kept: BinaryHeap<Reverse<Ranked>>,
    more: Totals,
    omitted: u64,
}

impl Largest {
    fn omit(&mut self, count: u64, totals: Totals) {
        if self.omitted == 0 {
            self.more = totals;
        } else {
            self.more.add(totals);
        }
        self.omitted = self.omitted.saturating_add(count);
    }

    fn rank(&mut self, totals: Totals, name: String, directory: Option<usize>) {
        self.keep(Ranked {
            node: totals.node(name, MapKind::Directory),
            directory,
        });
    }

    fn push(&mut self, node: MapNode) {
        self.keep(Ranked {
            node,
            directory: None,
        });
    }

    fn keep(&mut self, entry: Ranked) {
        let entry = Reverse(entry);
        let dropped = if self.kept.len() < WIDTH {
            self.kept.push(entry);
            return;
        } else if let Some(mut smallest) = self.kept.peek_mut()
            && entry < *smallest
        {
            std::mem::replace(&mut *smallest, entry)
        } else {
            entry
        };
        self.omit(1, (&dropped.0.node).into());
    }

    fn more(&self) -> Option<MapNode> {
        (self.omitted != 0).then(|| {
            self.more.node(
                format!("{} more", self.omitted),
                MapKind::More(self.omitted),
            )
        })
    }

    fn display(&self) -> Vec<MapNode> {
        let mut entries: Vec<_> = self.kept.iter().collect();
        entries.sort_unstable();
        entries
            .into_iter()
            .map(|entry| entry.0.node.clone())
            .chain(self.more())
            .collect()
    }

    fn finish(self, display: impl Fn(usize) -> MapNode) -> Vec<MapNode> {
        let more = self.more();
        self.kept
            .into_sorted_vec()
            .into_iter()
            .map(|entry| entry.0.directory.map_or_else(|| entry.0.node, &display))
            .chain(more)
            .collect()
    }
}

struct Progress {
    top: Largest,
    last: Instant,
}

pub(super) struct Walker<'a> {
    root: &'a Path,
    device: u64,
    used: Bytes,
    bulk: bool,
    cancellation: &'a Cancellation,
    emit: &'a (dyn Fn(MapEvent) + Sync),
    cache_dir: Option<&'a Path>,
    bytes: AtomicU64,
    files: AtomicU64,
    warned: Mutex<HashSet<PathBuf>>,
    progress: Mutex<Progress>,
    progress_links: Mutex<HashSet<u64>>,
    changed_links: Mutex<HashSet<u64>>,
    #[cfg(test)]
    pub(super) visited: Mutex<Vec<std::path::PathBuf>>,
}

#[derive(Clone, Copy, Default)]
struct Visit<'a> {
    changes: Option<&'a Changes>,
    recursive: bool,
    validate: bool,
    track_links: bool,
    reconciling: bool,
}

impl Visit<'_> {
    fn child(&self, name: &std::ffi::OsStr) -> Self {
        Self {
            changes: self.changes.and_then(|node| node.children.get(name)),
            ..*self
        }
    }
}

impl<'a> Walker<'a> {
    pub(super) fn new(
        root: &'a Path,
        device: u64,
        used: Bytes,
        cache_dir: Option<&'a Path>,
        cancellation: &'a Cancellation,
        emit: &'a (dyn Fn(MapEvent) + Sync),
    ) -> Self {
        Self {
            root,
            device,
            used,
            cache_dir,
            cancellation,
            emit,
            #[cfg(target_os = "macos")]
            bulk: crate::walk::bulk::is_apfs(root),
            #[cfg(not(target_os = "macos"))]
            bulk: false,
            bytes: AtomicU64::new(0),
            files: AtomicU64::new(0),
            warned: Mutex::default(),
            progress: Mutex::new(Progress {
                top: Largest::default(),
                last: Instant::now(),
            }),
            progress_links: Mutex::default(),
            changed_links: Mutex::default(),
            #[cfg(test)]
            visited: Mutex::default(),
        }
    }

    pub(super) fn refresh(
        &self,
        entry: &Entry,
        previous: Option<Directory>,
        changes: Option<&Changes>,
    ) -> io::Result<Directory> {
        let track_links = previous.is_some() && changes.is_some();
        let mut directory = self.walk(
            self.root,
            entry,
            0,
            previous,
            Visit {
                changes,
                validate: changes.is_none(),
                track_links,
                ..Visit::default()
            },
        )?;
        let changed = std::mem::take(&mut *self.changed_links.lock().expect("changed inode lock"));
        if !changed.is_empty() {
            let mut aliases = Changes::default();
            directory.aliases(&mut Default::default(), &changed, &mut aliases);
            if !aliases.is_empty() {
                directory = self.walk(
                    self.root,
                    entry,
                    0,
                    Some(directory),
                    Visit {
                        changes: Some(&aliases),
                        reconciling: true,
                        ..Visit::default()
                    },
                )?;
            }
        }
        Ok(directory)
    }

    pub(super) fn report_cached_warnings(&self, tree: &Directory) -> Vec<Skipped> {
        let mut warnings = Vec::new();
        tree.warnings(&mut self.root.to_owned(), &mut warnings);
        for warning in &warnings {
            self.warn(&warning.path, &warning.reason);
        }
        warnings
    }

    pub(super) fn warn(&self, path: &Path, error: impl std::fmt::Display) {
        let path: PathBuf = path.to_string_lossy().as_ref().into();
        let mut warned = self.warned.lock().expect("map warning lock");
        if warned.len() < MAX_WARNINGS && warned.insert(path.clone()) {
            drop(warned);
            (self.emit)(MapEvent::Warning(Skipped {
                path,
                reason: error.to_string(),
            }));
        }
    }

    fn publish(&self, top: Option<MapNode>) {
        let mut progress = self.progress.lock().expect("map progress lock");
        if let Some(top) = top {
            progress.top.push(top);
        }
        if progress.last.elapsed() < Duration::from_millis(250) || self.cancellation.is_cancelled()
        {
            return;
        }
        progress.last = Instant::now();
        let measured = Bytes(self.bytes.load(Relaxed));
        (self.emit)(MapEvent::Snapshot(MapSnapshot {
            root: self.root.into(),
            tree: MapNode {
                name: basename(self.root).to_string_lossy().into_owned(),
                kind: MapKind::Directory,
                bytes: measured,
                files: self.files.load(Relaxed),
                modified: 0,
                children: progress.top.display(),
            },
            measured,
            used: self.used,
            complete: false,
            cached: false,
        }));
    }

    fn add_progress(&self, bytes: u64, files: u64, visit: Visit<'_>) {
        if !visit.reconciling {
            self.bytes.fetch_add(bytes, Relaxed);
            self.files.fetch_add(files, Relaxed);
        }
    }

    fn walk(
        &self,
        path: &Path,
        entry: &Entry,
        depth: usize,
        old: Option<Directory>,
        mut visit: Visit<'_>,
    ) -> io::Result<Directory> {
        cancelled(self.cancellation)?;
        visit.recursive |= visit.changes.is_some_and(|change| change.recursive);
        let unchanged = old.as_ref().is_some_and(|old| entry.stamp == old.stamp);
        let direct = visit.recursive || visit.changes.is_some_and(|change| change.direct);
        let missing = visit.changes.is_some_and(|change| {
            old.as_ref().is_some_and(|old| {
                change.children.keys().any(|name| {
                    old.children
                        .binary_search_by(|child| child.name.cmp(name))
                        .is_err()
                })
            })
        });
        if unchanged && !direct && !missing {
            let mut old = old.expect("unchanged directory");
            if !visit.validate {
                if let Some(change) = visit.changes {
                    let mut index = 0;
                    while let Some(child) = old.children.get_mut(index) {
                        if change.children.contains_key(&child.name) {
                            let target = path.join(&child.name);
                            let observed = fs::symlink_metadata(&target).map(|metadata| {
                                Entry::portable(child.name.clone(), &metadata).filter(|entry| {
                                    entry.kind == MapKind::Directory && entry.device == self.device
                                })
                            });
                            match observed {
                                Ok(Some(entry)) => {
                                    let previous = std::mem::take(child);
                                    *child =
                                        self.child(path, &entry, depth + 1, Some(previous), visit)?;
                                }
                                Ok(None) => {
                                    self.record_removed(&old.children.remove(index), visit);
                                    continue;
                                }
                                Err(error) if vanished(&error) => {
                                    self.warn(&target, error);
                                    self.record_removed(&old.children.remove(index), visit);
                                    continue;
                                }
                                Err(error) => return Err(error),
                            }
                        } else {
                            self.add_progress(child.total.bytes, child.total.files, visit);
                        }
                        index += 1;
                    }
                    self.add_progress(old.own.bytes, old.own.files, visit);
                    old.recalculate();
                } else {
                    self.add_progress(old.total.bytes, old.total.files, visit);
                }
                return Ok(old);
            }
            // No journal can prove an in-place write absent. An empty leaf has
            // no file to validate, and its own stamp covers a new entry.
            if old.children.is_empty()
                && old.own.files == 0
                && old.links.is_empty()
                && old.warning.is_none()
            {
                self.add_progress(old.total.bytes, old.total.files, visit);
                return Ok(old);
            }
            return self.measure(path, entry, depth, Some(old), visit);
        }

        self.measure(path, entry, depth, old, visit)
    }

    fn child(
        &self,
        parent: &Path,
        entry: &Entry,
        depth: usize,
        old: Option<Directory>,
        visit: Visit<'_>,
    ) -> io::Result<Directory> {
        let path = parent.join(&entry.name);
        let visit = visit.child(&entry.name);
        if protected(&path) {
            let mut skipped = Directory::new(entry);
            skipped.warning = Some("protected by macOS".into());
            skipped.has_warnings = true;
            self.warn(&path, "protected by macOS");
            return Ok(skipped);
        }
        match self.walk(&path, entry, depth, old, visit) {
            Err(error) if vanished(&error) => {
                self.warn(&path, &error);
                let mut skipped = Directory::new(entry);
                skipped.warning = Some(error.to_string());
                skipped.has_warnings = true;
                Ok(skipped)
            }
            Ok(child) => {
                if depth == 1 && !visit.reconciling {
                    self.publish(Some(child.display(1)));
                }
                Ok(child)
            }
            result => result,
        }
    }

    fn measure(
        &self,
        path: &Path,
        entry: &Entry,
        depth: usize,
        mut old: Option<Directory>,
        visit: Visit<'_>,
    ) -> io::Result<Directory> {
        #[cfg(test)]
        self.visited
            .lock()
            .expect("visited directories")
            .push(path.into());
        let mut directory = Directory::new(entry);
        let mut largest = Largest::default();
        let mut batch = Vec::with_capacity(BATCH);
        let mut previous = old
            .as_mut()
            .map(|old| {
                std::mem::take(&mut old.children)
                    .into_iter()
                    .map(|child| (child.name.clone(), child))
                    .collect::<std::collections::BTreeMap<_, _>>()
            })
            .unwrap_or_default();

        // A replacement can carry the same name but none of the old descendants.
        let visit = Visit {
            recursive: visit.recursive
                || old
                    .as_ref()
                    .is_some_and(|old| old.stamp.inode != entry.stamp.inode),
            ..visit
        };
        let mut files = 0u64;
        let mut bytes = 0u64;
        let mut records = 0usize;
        let result = entries(
            self.bulk,
            self.device,
            self.cancellation,
            path,
            |path, error| self.warn(path, error),
            &mut |child| {
                if child.device != self.device {
                    return Ok(());
                }
                if child.kind == MapKind::Directory {
                    if !excluded(&path.join(&child.name)) {
                        let old = previous.remove(&child.name);
                        batch.push((child, old));
                        if batch.len() == BATCH {
                            self.flush(path, depth, &mut batch, &mut directory, visit)?;
                        }
                    }
                    return Ok(());
                }
                if self.cache_dir == Some(path) && is_cache_file(&child.name) {
                    return Ok(());
                }

                let unique = child.links <= 1
                    || self
                        .progress_links
                        .lock()
                        .expect("progress inode lock")
                        .insert(child.stamp.inode);
                let totals = Totals {
                    bytes: if unique { child.bytes } else { 0 },
                    files: u64::from(unique),
                    modified: child.stamp.modified,
                };
                if child.links > 1 {
                    directory.links.push(Link {
                        inode: child.stamp.inode,
                        name: if depth < DEPTH {
                            child.name.clone()
                        } else {
                            OsString::new()
                        },
                        bytes: child.bytes,
                        modified: child.stamp.modified,
                        changed: child.stamp.changed,
                        changed_ns: child.stamp.changed_ns,
                        count: child.links,
                        owned: unique,
                    });
                } else {
                    directory.inodes.push(child.stamp.inode);
                    directory.own.add(totals);
                }
                if depth < DEPTH {
                    let file =
                        totals.node(child.name.to_string_lossy().into_owned(), MapKind::File);
                    if depth == 0 && !visit.reconciling {
                        self.publish(Some(file.clone()));
                    }
                    if child.links <= 1 {
                        largest.push(file);
                    }
                }
                files += totals.files;
                bytes = bytes.saturating_add(totals.bytes);
                records += 1;
                if records.is_multiple_of(512) {
                    self.add_progress(
                        std::mem::take(&mut bytes),
                        std::mem::take(&mut files),
                        visit,
                    );
                    if !visit.reconciling {
                        self.publish(None);
                    }
                }
                Ok(())
            },
        );
        self.add_progress(bytes.saturating_add(entry.bytes), files, visit);
        cancelled(self.cancellation)?;
        if let Err(error) = result {
            if error.kind() != io::ErrorKind::PermissionDenied {
                return Err(error);
            }
            self.warn(path, &error);
            directory.warning = Some(error.to_string());
        }
        self.flush(path, depth, &mut batch, &mut directory, visit)?;
        directory
            .children
            .sort_unstable_by(|a, b| a.name.cmp(&b.name));
        directory.inodes.sort_unstable();
        directory.links.sort_unstable();
        directory.ranked_files = largest.finish(|_| unreachable!("only file entries"));
        directory.recalculate();
        if visit.track_links {
            let old_links = old.as_ref().map_or(&[][..], |old| &old.links);
            if !old_links
                .iter()
                .map(Link::observation)
                .eq(directory.links.iter().map(Link::observation))
            {
                let mut changed = self.changed_links.lock().expect("changed inode lock");
                let new_links = &directory.links;
                changed.extend(
                    old_links
                        .iter()
                        .filter(|link| !matches_link(new_links, link))
                        .map(|link| link.inode),
                );
                changed.extend(
                    new_links
                        .iter()
                        .filter(|link| !matches_link(old_links, link))
                        .map(|link| link.inode),
                );
            }
            if !previous.is_empty() {
                let mut changed = self.changed_links.lock().expect("changed inode lock");
                for removed in previous.values() {
                    removed.removed_links(&mut changed);
                }
            }
        }
        if !visit.reconciling {
            self.publish(None);
        }
        Ok(directory)
    }

    fn record_removed(&self, directory: &Directory, visit: Visit<'_>) {
        if visit.track_links && directory.has_links {
            directory.removed_links(&mut self.changed_links.lock().expect("changed inode lock"));
        }
    }

    fn flush(
        &self,
        path: &Path,
        depth: usize,
        batch: &mut Vec<(Entry, Option<Directory>)>,
        directory: &mut Directory,
        visit: Visit<'_>,
    ) -> io::Result<()> {
        let walk = |(entry, old): (Entry, Option<Directory>)| {
            self.child(path, &entry, depth + 1, old, visit)
        };
        if depth < 3 && batch.len() > 1 {
            batch.sort_by_key(|(entry, old)| {
                Reverse(old.as_ref().map_or(entry.bytes, |old| old.total.bytes))
            });
            let children = std::mem::replace(batch, Vec::with_capacity(BATCH));
            for child in children.into_par_iter().map(walk).collect::<Vec<_>>() {
                directory.children.push(child?);
            }
        } else {
            for child in batch.drain(..) {
                directory.children.push(walk(child)?);
            }
        }
        Ok(())
    }
}

fn matches_link(links: &[Link], needle: &Link) -> bool {
    links
        .binary_search_by(|link| link.observation().cmp(&needle.observation()))
        .is_ok()
}

fn vanished(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) || error.raw_os_error() == Some(libc::ELOOP)
}
