//! Metadata-only traversal shared by discovery and cleanup revalidation.

use crate::Cancellation;
use rdisk_model::{Bytes, Identity};
use std::{
    collections::HashMap, fs, io, os::unix::fs::MetadataExt, path::Path, process::Command,
    time::UNIX_EPOCH,
};

/// Captures Unix identity, including change time rather than output modification time.
pub fn identity(metadata: &fs::Metadata) -> Identity {
    Identity {
        device: metadata.dev(),
        inode: metadata.ino(),
        changed_ns: i128::from(metadata.ctime()) * 1_000_000_000
            + i128::from(metadata.ctime_nsec()),
    }
}

/// Measures allocated file blocks, counting hardlinks only when all links are inside the match.
///
/// Symlinks are never followed. Mounted subtrees and special files are rejected.
/// Shared links outside a match conservatively contribute zero reclaimable bytes.
///
/// # Errors
/// Returns metadata, traversal, cancellation or unexpected-device errors.
pub fn measure(path: &Path, cancellation: &Cancellation) -> io::Result<Bytes> {
    let device = fs::symlink_metadata(path)?.dev();
    let mut files = HashMap::<(u64, u64), (u64, u64, u64)>::new();
    visit(path, cancellation, &mut |_, m| {
        if m.dev() != device {
            return Err(io::Error::other(
                "matched path contains a mounted filesystem",
            ));
        }
        if m.is_file() {
            let e = files.entry((m.dev(), m.ino())).or_insert((
                m.blocks().saturating_mul(512),
                m.nlink(),
                0,
            ));
            e.2 += 1;
        } else if !m.is_dir() && !m.file_type().is_symlink() {
            return Err(io::Error::other("matched path contains a special file"));
        }
        Ok(())
    })?;
    Ok(Bytes(
        files
            .into_values()
            .filter(|(_, links, count)| count >= links)
            .fold(0u64, |n, (bytes, _, _)| n.saturating_add(bytes)),
    ))
}

pub(crate) fn newest_activity(
    path: &Path,
    cancellation: &Cancellation,
    include_accessed: bool,
) -> io::Result<u64> {
    let mut newest = 0;
    visit(path, cancellation, &mut |_, m| {
        newest = newest.max(
            m.modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        );
        if include_accessed {
            newest = newest.max(
                m.accessed()?
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            );
        }
        Ok(())
    })?;
    Ok(newest)
}

fn visit(
    path: &Path,
    cancellation: &Cancellation,
    emit: &mut impl FnMut(&Path, &fs::Metadata) -> io::Result<()>,
) -> io::Result<()> {
    if cancellation.is_cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
    }
    let metadata = fs::symlink_metadata(path)?;
    emit(path, &metadata)?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            visit(&entry?.path(), cancellation, emit)?;
        }
    }
    Ok(())
}

/// Reads the newest source timestamp and latest Git commit, excluding generated directories.
///
/// Git hooks are not invoked. Unknown source activity leaves rebuild output unselected.
///
/// # Errors
/// Returns source-tree traversal or cancellation errors; unavailable Git is tolerated.
pub fn project_activity(project: &Path, cancellation: &Cancellation) -> io::Result<Option<u64>> {
    let mut newest = None;
    source_activity(project, cancellation, &mut newest)?;
    let output = if project.ancestors().any(|path| path.join(".git").exists()) {
        crate::command_output(
            Command::new("git")
                .args([
                    "--no-pager",
                    "--no-optional-locks",
                    "-c",
                    "core.fsmonitor=false",
                    "-C",
                ])
                .arg(project)
                .args(["log", "-1", "--format=%ct"]),
            cancellation,
            std::time::Duration::from_secs(4),
        )
        .ok()
    } else {
        None
    };
    let commit = output.and_then(|o| {
        String::from_utf8_lossy(&o.stdout)
            .trim()
            .parse::<u64>()
            .ok()
    });
    if let Some(time) = commit {
        newest = Some(newest.unwrap_or_default().max(time));
    }
    Ok(newest)
}

fn source_activity(
    directory: &Path,
    cancellation: &Cancellation,
    newest: &mut Option<u64>,
) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        if cancellation.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
        }
        let entry = entry?;
        let path = entry.path();
        let m = fs::symlink_metadata(&path)?;
        if m.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if m.is_dir() {
            let generated = [
                ".git",
                "node_modules",
                "target",
                ".next",
                ".nuxt",
                ".turbo",
                ".svelte-kit",
                ".parcel-cache",
                "dist",
                ".venv",
                "__pycache__",
                ".pytest_cache",
                ".mypy_cache",
                ".ruff_cache",
                ".tox",
                ".build",
                "build",
                "Pods",
                ".gradle",
                ".zig-cache",
                "zig-cache",
                "zig-out",
                "_build",
                "deps",
                ".dart_tool",
                ".terraform",
            ];
            if !generated.contains(&name.as_ref()) {
                source_activity(&path, cancellation, newest)?;
            }
        } else if m.is_file() {
            let time = m
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            *newest = Some(newest.unwrap_or_default().max(time));
        }
    }
    Ok(())
}
