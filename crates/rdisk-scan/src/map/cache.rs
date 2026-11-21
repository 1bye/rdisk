//! Atomic map caches with a bounded display prefix and a binary directory payload.

use super::{
    Cursor, DEPTH, Stamp, WIDTH, cancelled,
    measurement::{Directory, Link, Totals},
};
use crate::Cancellation;
use rdisk_model::{Bytes, MapKind, MapNode, Skipped};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::DirBuilderExt,
    },
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAGIC: &[u8; 8] = b"RDMAP002";
// Bound recursion when reading a corrupt cache.
const MAX_DEPTH: usize = 1024;

#[derive(Serialize, Deserialize)]
pub(super) struct Header {
    pub(super) root: PathBuf,
    pub(super) device: u64,
    pub(super) stamp: Stamp,
    pub(super) birth: Option<SystemTime>,
    pub(super) cursor: Option<Cursor>,
    pub(super) warnings: Vec<Skipped>,
}

pub(super) fn path(scan_cache: &Path, root: &Path) -> PathBuf {
    let hash = root
        .as_os_str()
        .as_bytes()
        .iter()
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        });
    scan_cache.with_file_name(format!("map-{hash:016x}.bin"))
}

pub(super) fn open(path: &Path) -> io::Result<(Header, MapNode, BufReader<File>)> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut prefix = [0; 24];
    reader.read_exact(&mut prefix)?;
    if &prefix[..8] != MAGIC {
        return Err(invalid());
    }
    let metadata_len = u64::from_le_bytes(prefix[8..16].try_into().map_err(|_| invalid())?);
    let display_len = u64::from_le_bytes(prefix[16..].try_into().map_err(|_| invalid())?);
    let len = metadata_len.checked_add(display_len).ok_or_else(invalid)?;
    if len >= size.saturating_sub(prefix.len() as u64) {
        return Err(invalid());
    }
    let len = usize::try_from(len).map_err(|_| invalid())?;
    let mut data = vec![0; len];
    reader.read_exact(&mut data)?;
    let (header, display) = data.split_at(metadata_len as usize);
    let header = serde_json::from_slice(header)?;
    let mut decoder = Decoder(display);
    let display = decoder.display(DEPTH)?;
    if !decoder.0.is_empty() || display.kind != MapKind::Directory {
        return Err(invalid());
    }
    Ok((header, display, reader))
}

pub(super) fn load(
    reader: &mut BufReader<File>,
    cancellation: &Cancellation,
) -> io::Result<Directory> {
    let mut payload = Vec::new();
    reader.read_to_end(&mut payload)?;
    let mut decoder = Decoder(&payload);
    let directory = decoder.directory(cancellation, 0)?;
    if !decoder.0.is_empty() {
        return Err(invalid());
    }
    Ok(directory)
}

pub(super) fn save(
    path: &Path,
    header: &Header,
    display: &MapNode,
    tree: &Directory,
    cancellation: &Cancellation,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("map cache has no parent"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let mut file = tempfile::Builder::new()
        .prefix(".rdisk-map-cache-")
        .tempfile_in(parent)?;
    let header = serde_json::to_vec(header)?;
    let mut encoder = Encoder(Vec::new());
    encoder.display(display);
    file.write_all(MAGIC)?;
    file.write_all(&(header.len() as u64).to_le_bytes())?;
    file.write_all(&(encoder.0.len() as u64).to_le_bytes())?;
    file.write_all(&header)?;
    file.write_all(&encoder.0)?;
    encoder.0.clear();
    encoder.directory(tree, cancellation)?;
    file.write_all(&encoder.0)?;
    cancelled(cancellation)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

struct Encoder(Vec<u8>);

impl Encoder {
    fn unsigned(&mut self, mut value: u64) {
        while value >= 128 {
            self.0.push(value as u8 | 128);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    fn signed(&mut self, value: i64) {
        self.unsigned(((value as u64) << 1) ^ ((value >> 63) as u64));
    }

    fn name(&mut self, name: &OsStr) {
        let name = name.as_bytes();
        self.unsigned(name.len() as u64);
        self.0.extend_from_slice(name);
    }

    fn totals(&mut self, totals: Totals) {
        self.unsigned(totals.bytes);
        self.unsigned(totals.files);
        self.signed(totals.modified);
    }

    fn display(&mut self, node: &MapNode) {
        match node.kind {
            MapKind::Directory | MapKind::File => {
                self.unsigned(u64::from(node.kind == MapKind::File));
                self.name(OsStr::new(&node.name));
            }
            MapKind::More(count) => self.unsigned(count.saturating_add(1)),
        }
        self.totals(node.into());
        self.unsigned(node.children.len() as u64);
        for child in &node.children {
            self.display(child);
        }
    }

    fn directory(&mut self, node: &Directory, cancellation: &Cancellation) -> io::Result<()> {
        cancelled(cancellation)?;
        self.name(&node.name);
        self.unsigned(node.stamp.inode);
        self.signed(node.stamp.modified);
        self.signed(node.stamp.modified_ns);
        self.signed(node.stamp.changed);
        self.signed(node.stamp.changed_ns);
        self.totals(node.own);
        self.totals(node.total);
        self.0
            .push(u8::from(node.has_links) | (u8::from(node.has_warnings) << 1));
        self.name(OsStr::new(node.warning.as_deref().unwrap_or_default()));
        self.unsigned(node.ranked_files.len() as u64);
        for file in &node.ranked_files {
            self.display(file);
        }
        self.unsigned(node.inodes.len() as u64);
        let mut previous = 0;
        for &inode in &node.inodes {
            self.unsigned(inode - previous);
            previous = inode;
        }
        self.unsigned(node.links.len() as u64);
        for link in &node.links {
            self.unsigned(link.inode);
            self.name(&link.name);
            self.unsigned(link.bytes);
            self.signed(link.modified);
            self.signed(link.changed);
            self.signed(link.changed_ns);
            self.unsigned(link.count);
            self.0.push(u8::from(link.owned));
        }
        self.unsigned(node.children.len() as u64);
        for child in &node.children {
            self.directory(child, cancellation)?;
        }
        Ok(())
    }
}

struct Decoder<'a>(&'a [u8]);

impl<'a> Decoder<'a> {
    fn byte(&mut self) -> io::Result<u8> {
        let (&value, rest) = self.0.split_first().ok_or_else(invalid)?;
        self.0 = rest;
        Ok(value)
    }

    fn unsigned(&mut self) -> io::Result<u64> {
        let mut value = 0;
        for shift in (0..=63).step_by(7) {
            let byte = self.byte()?;
            if shift == 63 && byte > 1 {
                return Err(invalid());
            }
            value |= u64::from(byte & 127) << shift;
            if byte < 128 {
                return Ok(value);
            }
        }
        Err(invalid())
    }

    fn signed(&mut self) -> io::Result<i64> {
        let value = self.unsigned()?;
        Ok((value >> 1) as i64 ^ -((value & 1) as i64))
    }

    fn len(&mut self, min_bytes: usize) -> io::Result<usize> {
        let len = usize::try_from(self.unsigned()?).map_err(|_| invalid())?;
        if len > self.0.len() / min_bytes {
            return Err(invalid());
        }
        Ok(len)
    }

    fn name(&mut self) -> io::Result<&'a [u8]> {
        let len = self.len(1)?;
        let (name, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(name)
    }

    fn totals(&mut self) -> io::Result<Totals> {
        Ok(Totals {
            bytes: self.unsigned()?,
            files: self.unsigned()?,
            modified: self.signed()?,
        })
    }

    fn display(&mut self, remaining: usize) -> io::Result<MapNode> {
        let tag = self.unsigned()?;
        let (kind, name) = if tag < 2 {
            let kind = if tag == 0 {
                MapKind::Directory
            } else {
                MapKind::File
            };
            (
                kind,
                String::from_utf8(self.name()?.to_vec()).map_err(|_| invalid())?,
            )
        } else {
            let count = tag - 1;
            (MapKind::More(count), format!("{count} more"))
        };
        let totals = self.totals()?;
        let count = self.len(5)?;
        if count > WIDTH + 1 || count > 0 && (remaining == 0 || kind != MapKind::Directory) {
            return Err(invalid());
        }
        let mut children = Vec::with_capacity(count);
        for _ in 0..count {
            children.push(self.display(remaining - 1)?);
        }
        Ok(MapNode {
            name,
            kind,
            bytes: Bytes(totals.bytes),
            files: totals.files,
            modified: totals.modified,
            children,
        })
    }

    fn directory(&mut self, cancellation: &Cancellation, depth: usize) -> io::Result<Directory> {
        cancelled(cancellation)?;
        if depth > MAX_DEPTH {
            return Err(invalid());
        }
        let name = std::ffi::OsString::from_vec(self.name()?.to_vec());
        if depth > 0
            && (name.is_empty()
                || name == "."
                || name == ".."
                || name.as_bytes().contains(&b'/')
                || name.as_bytes().contains(&0))
        {
            return Err(invalid());
        }
        let stamp = Stamp {
            inode: self.unsigned()?,
            modified: self.signed()?,
            modified_ns: self.signed()?,
            changed: self.signed()?,
            changed_ns: self.signed()?,
        };
        let own = self.totals()?;
        let total = self.totals()?;
        let flags = self.byte()?;
        let warning = self.name()?;
        let warning = if warning.is_empty() {
            None
        } else {
            Some(String::from_utf8(warning.to_vec()).map_err(|_| invalid())?)
        };
        let count = self.len(4)?;
        if count > WIDTH + 1 {
            return Err(invalid());
        }
        let mut ranked_files = Vec::with_capacity(count);
        for _ in 0..count {
            let node = self.display(0)?;
            if node.kind == MapKind::Directory {
                return Err(invalid());
            }
            ranked_files.push(node);
        }
        let count = self.len(1)?;
        let mut inodes = Vec::with_capacity(count.min(4096));
        let mut previous = 0u64;
        for _ in 0..count {
            previous = previous.checked_add(self.unsigned()?).ok_or_else(invalid)?;
            inodes.push(previous);
        }
        let count = self.len(8)?;
        let mut links = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            links.push(Link {
                inode: self.unsigned()?,
                name: std::ffi::OsString::from_vec(self.name()?.to_vec()),
                bytes: self.unsigned()?,
                modified: self.signed()?,
                changed: self.signed()?,
                changed_ns: self.signed()?,
                count: self.unsigned()?,
                owned: self.byte()? != 0,
            });
        }
        let count = self.len(17)?;
        let mut children = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            children.push(self.directory(cancellation, depth + 1)?);
        }
        Ok(Directory {
            name,
            stamp,
            own,
            total,
            ranked_files,
            inodes,
            links,
            children,
            has_links: flags & 1 != 0,
            warning,
            has_warnings: flags & 2 != 0,
        })
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid disk map cache")
}
