//! Bounded discovery of ELF files for sequential boot execution.
//!
//! This is a boot policy, not a shell or a scheduler. It visits directories
//! on one immutable volume and recognizes file content, never test names or
//! expected output. The caller chooses paths or a directory to discover.
//! Unsupported entries are counted; allocation/I/O failures are not success.

use alloc::vec::Vec;

use crate::fs::ext4_file::{ReadOnlyVolume, MAX_PATH};
use crate::fs::ext4_ro::{BlockRead, FsError};

pub const MAX_DIRECTORIES: usize = 64;
pub const MAX_PROGRAMS: usize = 128;
pub const MAX_ENTRIES: usize = 4096;
pub const MAX_DEPTH: usize = 4;

/// Discovery evidence. Reaching a limit always sets `limited`; it is not a
/// claim that the rest of the volume was scanned. `first_error` retains an
/// actual refused path and error while allowing independent entries to run.
#[derive(Debug)]
pub struct Discovery {
    pub programs: Vec<Vec<u8>>,
    pub directories: usize,
    pub entries: usize,
    pub non_elf: usize,
    pub refused: usize,
    pub limited: bool,
    pub skipped_directories: usize,
    pub first_error: Option<(Vec<u8>, FsError)>,
}

fn push<T>(list: &mut Vec<T>, item: T) -> Result<(), FsError> {
    list.try_reserve(1).map_err(|_| FsError::NoMemory)?;
    list.push(item);
    Ok(())
}

fn child_path(parent: &[u8], name: &[u8]) -> Result<Vec<u8>, FsError> {
    if name.is_empty() || name == b"." || name == b".." || name.contains(&0) || name.contains(&b'/')
    {
        return Err(FsError::InvalidPath("invalid child component"));
    }
    let separator = usize::from(parent != b"/");
    let length = parent
        .len()
        .checked_add(separator)
        .and_then(|n| n.checked_add(name.len()))
        .ok_or(FsError::Overflow)?;
    if length > MAX_PATH {
        return Err(FsError::InvalidPath("child path too long"));
    }
    let mut path = Vec::new();
    path.try_reserve_exact(length)
        .map_err(|_| FsError::NoMemory)?;
    path.extend_from_slice(parent);
    if separator != 0 {
        path.push(b'/');
    }
    path.extend_from_slice(name);
    Ok(path)
}

impl Discovery {
    fn refuse(&mut self, path: Vec<u8>, error: FsError) {
        self.refused += 1;
        if self.first_error.is_none() {
            self.first_error = Some((path, error));
        }
    }
}

/// Scan from `/` in bounded breadth-first order. No symlink is followed.
/// Directory inode identities are visited once, preventing corrupt cycles or
/// directory aliases from making discovery unbounded. Only four magic bytes
/// are read here; full ELF validation belongs to the common loader.
pub fn discover<D: BlockRead>(volume: &mut ReadOnlyVolume<D>) -> Result<Discovery, FsError> {
    discover_from(volume, b"/", true)
}

/// Select only direct files of a configured directory. Child directories are
/// deliberately outside this selection, not silently recursively executed.
pub fn discover_directory<D: BlockRead>(
    volume: &mut ReadOnlyVolume<D>,
    directory: &[u8],
) -> Result<Discovery, FsError> {
    discover_from(volume, directory, false)
}

/// Check only explicitly selected names under the release's LTP directory.
pub fn discover_ltp<'a, D: BlockRead>(
    volume: &mut ReadOnlyVolume<D>,
    root: &[u8],
    names: impl Iterator<Item = &'a [u8]>,
) -> Result<Discovery, FsError> {
    let directory = child_path(
        &child_path(&child_path(root, b"ltp")?, b"testcases")?,
        b"bin",
    )?;
    let dir = volume.lookup(&directory)?;
    if !dir.is_directory() {
        return Err(FsError::NotDirectory);
    }
    let mut result = Discovery {
        programs: Vec::new(),
        directories: 1,
        entries: 0,
        non_elf: 0,
        refused: 0,
        limited: false,
        skipped_directories: 0,
        first_error: None,
    };
    for name in names {
        let path = child_path(&directory, name)?;
        result.entries += 1;
        match volume.lookup(&path) {
            Ok(node) if node.is_regular() => {
                let mut magic = [0; 4];
                match volume.read_at(&node, 0, &mut magic) {
                    Ok(4) if magic == *b"\x7fELF" => push(&mut result.programs, path)?,
                    Ok(_) => result.non_elf += 1,
                    Err(error) => result.refuse(path, error),
                }
            }
            Ok(_) => result.refuse(
                path,
                FsError::Unsupported("selected LTP entry is not a file"),
            ),
            Err(error) => result.refuse(path, error),
        }
    }
    Ok(result)
}

fn discover_from<D: BlockRead>(
    volume: &mut ReadOnlyVolume<D>,
    directory: &[u8],
    recursive: bool,
) -> Result<Discovery, FsError> {
    let mut result = Discovery {
        programs: Vec::new(),
        directories: 0,
        entries: 0,
        non_elf: 0,
        refused: 0,
        limited: false,
        skipped_directories: 0,
        first_error: None,
    };
    let root = volume.lookup(directory)?;
    if !root.is_directory() {
        return Err(FsError::NotDirectory);
    }
    let mut pending = Vec::new();
    let mut root_path = Vec::new();
    root_path
        .try_reserve_exact(directory.len())
        .map_err(|_| FsError::NoMemory)?;
    root_path.extend_from_slice(directory);
    push(&mut pending, (root_path, root, 0usize))?;
    let mut visited = Vec::new();
    push(&mut visited, root.number())?;
    while !pending.is_empty() {
        // At most MAX_DIRECTORIES entries exist. Breadth-first order avoids
        // spending the entire scan on one deep subtree before its siblings.
        let (path, node, depth) = pending.remove(0);
        let entries = match volume.read_dir(&node) {
            Ok(entries) => entries,
            Err(error) => {
                result.refuse(path, error);
                continue;
            }
        };
        result.directories += 1;
        for entry in entries {
            if entry.name() == b"." || entry.name() == b".." {
                continue;
            }
            if result.entries == MAX_ENTRIES {
                result.limited = true;
                break;
            }
            result.entries += 1;
            let child = child_path(&path, entry.name())?;
            let node = match volume.lookup(&child) {
                Ok(node) => node,
                Err(error) => {
                    result.refuse(child, error);
                    continue;
                }
            };
            if node.is_directory() {
                if !recursive {
                    result.skipped_directories += 1;
                    continue;
                }
                if visited.contains(&node.number()) {
                    continue;
                }
                if depth == MAX_DEPTH || visited.len() == MAX_DIRECTORIES {
                    result.limited = true;
                    continue;
                }
                push(&mut visited, node.number())?;
                push(&mut pending, (child, node, depth + 1))?;
            } else if node.is_regular() {
                let mut magic = [0u8; 4];
                match volume.read_at(&node, 0, &mut magic) {
                    Ok(4) if magic == *b"\x7fELF" => {
                        if result.programs.len() == MAX_PROGRAMS {
                            result.limited = true;
                        } else {
                            push(&mut result.programs, child)?;
                        }
                    }
                    Ok(_) => result.non_elf += 1,
                    Err(error) => result.refuse(child, error),
                }
            }
        }
        if result.entries == MAX_ENTRIES {
            result.limited = true;
            break;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_paths_keep_raw_bytes_and_root_separator() {
        assert_eq!(child_path(b"/", b"file").unwrap(), b"/file");
        assert_eq!(
            child_path(b"/dir", &[0xff, b'a']).unwrap(),
            &[b'/', b'd', b'i', b'r', b'/', 0xff, b'a']
        );
    }

    #[test]
    fn invalid_components_and_long_paths_are_refused() {
        for name in [&b""[..], b".", b"..", b"a/b", b"a\0b"] {
            assert!(child_path(b"/", name).is_err());
        }
        let parent = alloc::vec![b'a'; MAX_PATH];
        assert!(child_path(&parent, b"b").is_err());
    }
}
