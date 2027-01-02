//! The installed data packs of one kind (D-091) and the reads of a pack's source. It knows no
//! kind: the caller names the kind's folder in the app's data folder (`languages`, next
//! `themes`), checks the pack's id and decides which files a pack holds.
//!
//! - **A read** opens first and checks what it opened. It never goes through a link at the end
//!   of a path (the folder or the file named, not the folders above it, nor the store's own
//!   folder, which is the app's like the data folder around it), reads only a regular
//!   file (a FIFO or a device is refused without blocking) and reads at most a cap of bytes,
//!   all from the one handle it checked. A folder is opened once and its files are opened inside
//!   it, never through a link, so a folder swapped after it was opened is never followed. Off
//!   Unix, where there is no `openat`, the folder is checked again after each read instead.
//! - **An install** writes the bytes it is given and the install record into a staged folder
//!   beside the packs (`.staging-<uuid>`), syncs it and renames it to `<id>/`: a pack is whole or
//!   absent. A pack it replaces is moved aside first (`.replaced-<uuid>-<id>`) and deleted after.
//!   It never copies a file: what it writes is only what the caller checked.
//! - **A removal** moves the folder aside (`.removed-<uuid>`), then deletes it.
//! - **A write the process did not finish** (it stopped between two steps) is put back by
//!   [`PackStore::writing`], at start and before each write: a staged or removed folder is
//!   deleted, and a pack moved aside comes back when its replacement never arrived.
//!
//! [`PackStore::writing`] takes the one lock of every write; the caller holds it across its own
//! look at what is installed, so two installs never both pass a count or a replace check.

use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use flow_contracts::{PACK_INSTALL_RECORD_FILE, PackInstallRecord};
use serde::{Serialize, de::DeserializeOwned};

use crate::storage_compat::{create_private_dirs, make_file_private};

/// The most bytes of an install record the core reads back.
const RECORD_MAX_BYTES: usize = 4 * 1024;
/// Maximum folder nesting depth walked or written inside a pack tree.
const MAX_TREE_DEPTH: usize = 16;
/// The store's own folders, beside the packs: their names start with a dot, a pack's never does.
const STAGING: &str = ".staging-";
const REPLACED: &str = ".replaced-";
const REMOVED: &str = ".removed-";

/// Why a file or a folder cannot be read. It never carries what the file holds.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadProblem {
    NotAbsolute,
    Link,
    /// Missing, not a file (or not a folder), or an I/O error, in a few words.
    Unreadable(String),
    TooLarge {
        bytes: u64,
    },
}

impl ReadProblem {
    /// One sentence about `what` (a path the user picked, or a file name of an installed pack).
    #[must_use]
    pub fn sentence(&self, what: &str) -> String {
        match self {
            Self::NotAbsolute => format!("{what} is not an absolute path."),
            Self::Link => format!("{what} is a link; pick what it points to."),
            Self::Unreadable(why) => format!("{what} cannot be read: {why}."),
            Self::TooLarge { bytes } => format!("{what} is too large ({bytes} bytes)."),
        }
    }
}

fn unreadable(why: impl ToString) -> ReadProblem {
    ReadProblem::Unreadable(why.to_string())
}

/// Whether `name` is one plain path component: not empty, `.`, `..` or holding a separator.
fn plain(name: &str) -> bool {
    Path::new(name).file_name() == Some(OsStr::new(name))
}

/// Whether `id` may name a pack's folder: a plain name that is not one of the store's own.
fn pack_id(id: &str) -> bool {
    plain(id) && !id.starts_with('.')
}

/// Whether `rel` is a safe relative `/`-separated path inside a pack tree (plain, non-hidden
/// components, bounded depth, no `..`, no backslashes, no leading or trailing `/`).
#[must_use]
pub(crate) fn is_safe_tree_rel_path(rel: &str) -> bool {
    tree_components(rel).is_some()
}

/// Splits a safe relative `/`-separated path inside a pack tree into plain, non-hidden components.
fn tree_components(rel: &str) -> Option<Vec<&str>> {
    if rel.is_empty() || rel.contains('\\') || rel.starts_with('/') || rel.ends_with('/') {
        return None;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() > MAX_TREE_DEPTH {
        return None;
    }
    parts
        .iter()
        .all(|part| plain(part) && !part.starts_with('.'))
        .then_some(parts)
}

/// What is at `path`, a link not followed: (is a link, is a folder).
fn seen(path: &Path) -> Option<(bool, bool)> {
    let meta = fs::symlink_metadata(path).ok()?;
    Some((meta.file_type().is_symlink(), meta.is_dir()))
}

/// Why an open that does not follow a link failed, in the words of a look at what is there
/// (`seen`). `O_NOFOLLOW` refuses a link with `ELOOP`: that is a link, even when it is gone by
/// the time anyone looks.
fn not_opened(err: &io::Error, seen: Option<(bool, bool)>, folder: bool) -> ReadProblem {
    if os::refused_link(err) {
        return ReadProblem::Link;
    }
    match seen {
        Some((true, _)) => ReadProblem::Link,
        Some((false, is_dir)) if is_dir != folder => unreadable(if folder {
            "it is not a folder"
        } else {
            "it is not a file"
        }),
        Some((false, _)) | None => unreadable(err),
    }
}

/// Reads an opened file through its own handle: a regular file of at most `max` bytes.
fn read_opened(file: fs::File, max: usize) -> Result<Vec<u8>, ReadProblem> {
    let meta = file.metadata().map_err(unreadable)?;
    if meta.file_type().is_symlink() {
        return Err(ReadProblem::Link);
    }
    if !meta.is_file() {
        return Err(unreadable("it is not a file"));
    }
    let cap = u64::try_from(max).unwrap_or(u64::MAX);
    if meta.len() > cap {
        return Err(ReadProblem::TooLarge { bytes: meta.len() });
    }
    let mut bytes = Vec::new();
    (file.take(cap.saturating_add(1)).read_to_end(&mut bytes)).map_err(unreadable)?;
    if bytes.len() > max {
        let bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        return Err(ReadProblem::TooLarge { bytes });
    }
    Ok(bytes)
}

fn read_path(path: &Path, max: usize, follow: bool) -> Result<Vec<u8>, ReadProblem> {
    match os::open_file(path, follow) {
        Ok(file) => read_opened(file, max),
        Err(err) if follow => Err(unreadable(err)),
        Err(err) => Err(not_opened(&err, seen(path), false)),
    }
}

/// Reads a file the user picked, at most `max` bytes. Refused: a relative path, a link, not a
/// regular file, or more than `max` bytes.
///
/// # Errors
/// The [`ReadProblem`].
pub fn read_source_file(path: &Path, max: usize) -> Result<Vec<u8>, ReadProblem> {
    if !path.is_absolute() {
        return Err(ReadProblem::NotAbsolute);
    }
    read_path(path, max, false)
}

/// Reads a file named as a reference, not as pack content (`language check --english`): the
/// path may be relative and a link is followed; the rest of [`read_source_file`] holds.
///
/// # Errors
/// The [`ReadProblem`].
pub fn read_reference_file(path: &Path, max: usize) -> Result<Vec<u8>, ReadProblem> {
    read_path(path, max, true)
}

/// Opens a folder the user picked: an absolute path to a folder that is not a link.
///
/// # Errors
/// The [`ReadProblem`].
pub fn open_source_folder(path: &Path) -> Result<Folder, ReadProblem> {
    if !path.is_absolute() {
        return Err(ReadProblem::NotAbsolute);
    }
    Folder::open(path, false)
}

/// One file or symlink discovered by [`Folder::walk`] inside an opened folder handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    /// Relative `/`-separated path inside the root folder.
    pub path: String,
    /// File bytes (`Vec::new()` when `link` is true).
    pub bytes: Vec<u8>,
    /// True when the entry is a symlink; links are never followed.
    pub link: bool,
}

/// A kind of direct entry inside an opened folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryKind {
    File,
    Dir,
    Link,
    Other,
}

/// A folder opened once, whose files are read through it.
#[derive(Debug)]
pub struct Folder {
    #[cfg(unix)]
    handle: fs::File,
    #[cfg(not(unix))]
    path: PathBuf,
}

/// Unix: the folder's handle, and its files opened from it.
#[cfg(unix)]
impl Folder {
    /// The folder at `path`; a link at its end is followed only when `follow`.
    fn open(path: &Path, follow: bool) -> Result<Self, ReadProblem> {
        match os::open_dir(path, follow) {
            Ok(handle) => Ok(Self { handle }),
            Err(err) if follow => Err(unreadable(err)),
            Err(err) => Err(not_opened(&err, seen(path), true)),
        }
    }

    fn open_child(&self, name: &str) -> Result<Self, ReadProblem> {
        let opened = os::open_in(&self.handle, name, true).map(|handle| Self { handle });
        opened.map_err(|err| not_opened(&err, os::seen_in(&self.handle, name), true))
    }

    fn open_child_if_present(&self, name: &str) -> Result<Option<Self>, ReadProblem> {
        match os::open_in(&self.handle, name, true) {
            Ok(handle) => Ok(Some(Self { handle })),
            Err(err) => {
                let target = os::seen_in(&self.handle, name);
                if !os::refused_link(&err)
                    && target.is_none()
                    && err.kind() == io::ErrorKind::NotFound
                {
                    Ok(None)
                } else {
                    Err(not_opened(&err, target, true))
                }
            }
        }
    }

    fn open_file(&self, name: &str) -> Result<fs::File, ReadProblem> {
        let opened = os::open_in(&self.handle, name, false);
        opened.map_err(|err| not_opened(&err, os::seen_in(&self.handle, name), false))
    }

    fn open_file_if_present(&self, name: &str) -> Result<Option<fs::File>, ReadProblem> {
        match os::open_in(&self.handle, name, false) {
            Ok(file) => Ok(Some(file)),
            Err(err) => {
                let target = os::seen_in(&self.handle, name);
                if !os::refused_link(&err)
                    && target.is_none()
                    && err.kind() == io::ErrorKind::NotFound
                {
                    Ok(None)
                } else {
                    Err(not_opened(&err, target, false))
                }
            }
        }
    }

    fn list_entries(&self) -> Result<Vec<(String, EntryKind)>, ReadProblem> {
        os::list_in(&self.handle).map_err(unreadable)
    }

    /// What was read came through the handle: nothing to check again.
    fn still_there(&self) -> Result<(), ReadProblem> {
        Ok(())
    }
}

/// Elsewhere: the folder's path, checked again after each read.
#[cfg(not(unix))]
impl Folder {
    /// The folder at `path`; a link at its end is followed (resolved once) only when `follow`.
    fn open(path: &Path, follow: bool) -> Result<Self, ReadProblem> {
        let path = if follow {
            fs::canonicalize(path).map_err(unreadable)?
        } else {
            path.to_owned()
        };
        let folder = Self { path };
        folder.still_there()?;
        Ok(folder)
    }

    fn open_child(&self, name: &str) -> Result<Self, ReadProblem> {
        self.still_there()?;
        Self::open(&self.path.join(name), false)
    }

    fn open_child_if_present(&self, name: &str) -> Result<Option<Self>, ReadProblem> {
        self.still_there()?;
        let path = self.path.join(name);
        match seen(&path) {
            None => Ok(None),
            Some((true, _)) => Err(ReadProblem::Link),
            Some((false, false)) => Err(unreadable("it is not a folder")),
            Some((false, true)) => Self::open(&path, false).map(Some),
        }
    }

    fn open_file(&self, name: &str) -> Result<fs::File, ReadProblem> {
        let path = self.path.join(name);
        os::open_file(&path, false).map_err(|err| not_opened(&err, seen(&path), false))
    }

    fn open_file_if_present(&self, name: &str) -> Result<Option<fs::File>, ReadProblem> {
        let path = self.path.join(name);
        match os::open_file(&path, false) {
            Ok(file) => Ok(Some(file)),
            Err(err) => {
                let target = seen(&path);
                if !os::refused_link(&err)
                    && target.is_none()
                    && err.kind() == io::ErrorKind::NotFound
                {
                    Ok(None)
                } else {
                    Err(not_opened(&err, target, false))
                }
            }
        }
    }

    fn list_entries(&self) -> Result<Vec<(String, EntryKind)>, ReadProblem> {
        self.still_there()?;
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.path).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| unreadable("a file name is not UTF-8"))?;
            let meta = fs::symlink_metadata(entry.path()).map_err(unreadable)?;
            let kind = if meta.file_type().is_symlink() {
                EntryKind::Link
            } else if meta.is_dir() {
                EntryKind::Dir
            } else if meta.is_file() {
                EntryKind::File
            } else {
                EntryKind::Other
            };
            out.push((name, kind));
        }
        self.still_there()?;
        Ok(out)
    }

    fn still_there(&self) -> Result<(), ReadProblem> {
        match seen(&self.path) {
            Some((false, true)) => Ok(()),
            Some((true, _)) => Err(ReadProblem::Link),
            Some((false, false)) | None => Err(unreadable("it is not a folder")),
        }
    }
}

/// Size and count caps enforced while walking a pack folder tree.
#[derive(Clone, Copy)]
struct WalkLimits {
    max_entries: usize,
    max_file_bytes: usize,
    max_total_bytes: usize,
}

impl Folder {
    /// The folder `name` inside this one.
    fn child(&self, name: &str) -> Result<Self, ReadProblem> {
        if !plain(name) {
            return Err(unreadable("it is not a plain name"));
        }
        self.open_child(name)
    }

    /// The file `name` of this folder, read as [`read_source_file`] reads one.
    ///
    /// # Errors
    /// The [`ReadProblem`]; a name that is not a plain file name is unreadable.
    pub fn read(&self, name: &str, max: usize) -> Result<Vec<u8>, ReadProblem> {
        if !plain(name) {
            return Err(unreadable("it is not a plain file name"));
        }
        let bytes = read_opened(self.open_file(name)?, max)?;
        self.still_there()?;
        Ok(bytes)
    }

    /// Opens a subfolder at a relative `/`-separated path inside this folder, opening every
    /// component without following links.
    pub(crate) fn open_rel_dir(&self, rel: &str) -> Result<Self, ReadProblem> {
        let parts = tree_components(rel).ok_or_else(|| unreadable("it is not a safe path"))?;
        let mut current = self.child(parts[0])?;
        for &dir in &parts[1..] {
            current = current.child(dir)?;
        }
        Ok(current)
    }

    /// Lists direct entries in this folder, sorted by name, without following links.
    pub(crate) fn list_direct_entries(&self) -> Result<Vec<(String, EntryKind)>, ReadProblem> {
        let mut entries = self.list_entries()?;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(entries)
    }

    /// Reads a file at a relative `/`-separated path inside this folder if present, returning
    /// `Ok(None)` when the file or an intermediate folder does not exist, while still refusing
    /// symlinks, special files, unsafe paths, and oversized reads.
    pub(crate) fn read_rel_if_present(
        &self,
        rel: &str,
        max: usize,
    ) -> Result<Option<Vec<u8>>, ReadProblem> {
        let parts = tree_components(rel).ok_or_else(|| unreadable("it is not a safe path"))?;
        let (file, dirs) = parts
            .split_last()
            .ok_or_else(|| unreadable("it is not a safe path"))?;
        if dirs.is_empty() {
            let Some(handle) = self.open_file_if_present(file)? else {
                return Ok(None);
            };
            let bytes = read_opened(handle, max)?;
            self.still_there()?;
            return Ok(Some(bytes));
        }
        let Some(mut current) = self.open_child_if_present(dirs[0])? else {
            return Ok(None);
        };
        for &dir in &dirs[1..] {
            let Some(next) = current.open_child_if_present(dir)? else {
                return Ok(None);
            };
            current = next;
        }
        let Some(handle) = current.open_file_if_present(file)? else {
            return Ok(None);
        };
        let bytes = read_opened(handle, max)?;
        current.still_there()?;
        Ok(Some(bytes))
    }

    /// Reads a file at a relative `/`-separated path inside this folder, opening every
    /// intermediate directory without following links.
    ///
    /// # Errors
    /// The [`ReadProblem`]; a path with unsafe segments is unreadable.
    #[cfg(test)]
    pub fn read_rel(&self, rel: &str, max: usize) -> Result<Vec<u8>, ReadProblem> {
        let parts = tree_components(rel).ok_or_else(|| unreadable("it is not a safe path"))?;
        let (file, dirs) = parts
            .split_last()
            .ok_or_else(|| unreadable("it is not a safe path"))?;
        if dirs.is_empty() {
            return self.read(file, max);
        }
        let mut current = self.child(dirs[0])?;
        for &dir in &dirs[1..] {
            current = current.child(dir)?;
        }
        current.read(file, max)
    }

    /// Walks every file and symlink inside this already-opened folder handle without ever
    /// following links, bounding entry count, per-file size and total bytes read.
    ///
    /// # Errors
    /// [`ReadProblem::TooLarge`] when a file or the whole folder passes its byte cap;
    /// [`ReadProblem::Unreadable`] on a non-file/non-dir entry (such as a FIFO), excessive
    /// nesting, too many entries, or an I/O error.
    pub fn walk(
        &self,
        max_entries: usize,
        max_file_bytes: usize,
        max_total_bytes: usize,
    ) -> Result<Vec<FolderEntry>, ReadProblem> {
        self.walk_skipping_root(max_entries, max_file_bytes, max_total_bytes, &|_, _| false)
    }

    /// Walks every file and symlink inside this already-opened folder handle without ever
    /// following links, skipping root-level regular files or directories for which
    /// `skip_root(name, is_dir)` returns `true`. Symlinks and non-file/non-dir entries are
    /// never skipped, and entries inside subdirectories are never skipped.
    ///
    /// # Errors
    /// [`ReadProblem::TooLarge`] when a file or the whole folder passes its byte cap;
    /// [`ReadProblem::Unreadable`] on a non-file/non-dir entry (such as a FIFO), excessive
    /// nesting, too many entries, or an I/O error.
    pub fn walk_skipping_root(
        &self,
        max_entries: usize,
        max_file_bytes: usize,
        max_total_bytes: usize,
        skip_root: &dyn Fn(&str, bool) -> bool,
    ) -> Result<Vec<FolderEntry>, ReadProblem> {
        let mut out = Vec::new();
        let mut total_bytes: usize = 0;
        let limits = WalkLimits {
            max_entries,
            max_file_bytes,
            max_total_bytes,
        };
        self.walk_into("", 0, limits, skip_root, &mut total_bytes, &mut out)?;
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn walk_into(
        &self,
        prefix: &str,
        depth: usize,
        limits: WalkLimits,
        skip_root: &dyn Fn(&str, bool) -> bool,
        total_bytes: &mut usize,
        out: &mut Vec<FolderEntry>,
    ) -> Result<(), ReadProblem> {
        if depth > MAX_TREE_DEPTH {
            return Err(unreadable("the folder is nested too deeply"));
        }
        let mut entries = self.list_entries()?;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in entries {
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            match kind {
                EntryKind::Link => {
                    if out.len() >= limits.max_entries {
                        return Err(unreadable("the folder holds too many files"));
                    }
                    out.push(FolderEntry {
                        path: rel,
                        bytes: Vec::new(),
                        link: true,
                    });
                }
                EntryKind::Dir => {
                    if depth == 0 && skip_root(&name, true) {
                        continue;
                    }
                    match self.open_child(&name) {
                        Ok(child) => {
                            child.walk_into(
                                &rel,
                                depth + 1,
                                limits,
                                skip_root,
                                total_bytes,
                                out,
                            )?;
                        }
                        Err(ReadProblem::Link) => {
                            // Swapped for a link between list and open: record as a link.
                            if out.len() >= limits.max_entries {
                                return Err(unreadable("the folder holds too many files"));
                            }
                            out.push(FolderEntry {
                                path: rel,
                                bytes: Vec::new(),
                                link: true,
                            });
                        }
                        Err(other) => return Err(other),
                    }
                }
                EntryKind::File => {
                    if depth == 0 && skip_root(&name, false) {
                        continue;
                    }
                    if out.len() >= limits.max_entries {
                        return Err(unreadable("the folder holds too many files"));
                    }
                    let remaining = limits.max_total_bytes.saturating_sub(*total_bytes);
                    let cap = limits.max_file_bytes.min(remaining);
                    match self.open_file(&name) {
                        Ok(file) => {
                            let bytes = match read_opened(file, cap) {
                                Ok(bytes) => bytes,
                                Err(ReadProblem::TooLarge { bytes }) => {
                                    let reported = if cap < limits.max_file_bytes {
                                        bytes.saturating_add(
                                            u64::try_from(*total_bytes).unwrap_or(u64::MAX),
                                        )
                                    } else {
                                        bytes
                                    };
                                    return Err(ReadProblem::TooLarge { bytes: reported });
                                }
                                Err(other) => return Err(other),
                            };
                            self.still_there()?;
                            *total_bytes = total_bytes.saturating_add(bytes.len());
                            out.push(FolderEntry {
                                path: rel,
                                bytes,
                                link: false,
                            });
                        }
                        Err(ReadProblem::Link) => {
                            out.push(FolderEntry {
                                path: rel,
                                bytes: Vec::new(),
                                link: true,
                            });
                        }
                        Err(other) => return Err(other),
                    }
                }
                EntryKind::Other => return Err(unreadable("it is not a file")),
            }
        }
        Ok(())
    }

    /// The pack's install record, read as `T`, when it reads.
    #[must_use]
    pub fn record_as<T: DeserializeOwned>(&self) -> Option<T> {
        let bytes = self.read(PACK_INSTALL_RECORD_FILE, RECORD_MAX_BYTES).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// The pack's install record, when it reads.
    #[must_use]
    pub fn record(&self) -> Option<PackInstallRecord> {
        self.record_as()
    }
}

/// Unix: opened with `O_NOFOLLOW` (unless a link is to be followed), a file with `O_NONBLOCK` so
/// a FIFO does not hang the open, and a folder's files by `openat` from its handle.
#[cfg(unix)]
mod os {
    use std::{fs::File, io, path::Path};

    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};

    use super::EntryKind;

    fn flags(folder: bool, follow: bool) -> OFlags {
        let kind = if folder {
            OFlags::DIRECTORY
        } else {
            OFlags::NONBLOCK
        };
        let link = if follow {
            OFlags::empty()
        } else {
            OFlags::NOFOLLOW
        };
        OFlags::RDONLY | OFlags::CLOEXEC | kind | link
    }

    pub fn open_file(path: &Path, follow: bool) -> io::Result<File> {
        Ok(File::from(rustix::fs::open(
            path,
            flags(false, follow),
            Mode::empty(),
        )?))
    }

    pub fn open_dir(path: &Path, follow: bool) -> io::Result<File> {
        Ok(File::from(rustix::fs::open(
            path,
            flags(true, follow),
            Mode::empty(),
        )?))
    }

    pub fn refused_link(err: &io::Error) -> bool {
        err.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error())
    }

    pub fn open_in(dir: &File, name: &str, folder: bool) -> io::Result<File> {
        Ok(File::from(openat(
            dir,
            name,
            flags(folder, false),
            Mode::empty(),
        )?))
    }

    pub fn seen_in(dir: &File, name: &str) -> Option<(bool, bool)> {
        let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        Some((kind == FileType::Symlink, kind == FileType::Directory))
    }

    pub fn list_in(dir: &File) -> io::Result<Vec<(String, EntryKind)>> {
        let iter_fd = openat(
            dir,
            ".",
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY,
            Mode::empty(),
        )?;
        let reader = Dir::new(iter_fd)?;
        let mut out = Vec::new();
        for entry in reader {
            let entry = entry?;
            let raw = entry.file_name();
            let name = raw
                .to_str()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 file name"))?;
            if name == "." || name == ".." {
                continue;
            }
            let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let kind = match FileType::from_raw_mode(stat.st_mode) {
                FileType::RegularFile => EntryKind::File,
                FileType::Directory => EntryKind::Dir,
                FileType::Symlink => EntryKind::Link,
                FileType::Fifo
                | FileType::CharacterDevice
                | FileType::BlockDevice
                | FileType::Socket
                | FileType::Unknown => EntryKind::Other,
            };
            out.push((name.to_owned(), kind));
        }
        Ok(out)
    }
}

/// Elsewhere: no `openat`. On Windows a link at the end of the path is opened as itself and
/// refused by its type.
#[cfg(not(unix))]
mod os {
    use std::{
        fs::{File, OpenOptions},
        io,
        path::Path,
    };

    pub fn open_file(path: &Path, follow: bool) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        if !follow {
            // FILE_FLAG_OPEN_REPARSE_POINT
            std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
        }
        #[cfg(not(windows))]
        let _ = follow;
        options.open(path)
    }

    pub const fn refused_link(_err: &io::Error) -> bool {
        false
    }
}

static WRITES: Mutex<()> = Mutex::new(());

/// The installed packs of one kind: `{FLOW_DATA_DIR}/<kind folder>/<id>/`.
#[derive(Clone, Debug)]
pub struct PackStore {
    root: PathBuf,
}

impl PackStore {
    #[must_use]
    pub fn new(data_dir: &Path, kind_folder: &str) -> Self {
        Self {
            root: data_dir.join(kind_folder),
        }
    }

    /// The folder of `id`. An id that is not a plain name, or starts with a dot, is refused here
    /// too, so a check a caller missed never reaches outside `<kind>/` or the store's own folders.
    fn dir(&self, id: &str) -> io::Result<PathBuf> {
        if pack_id(id) {
            Ok(self.root.join(id))
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, "not a pack id"))
        }
    }

    /// A new folder name beside the packs: `<prefix><uuid><suffix>`.
    fn aside(&self, prefix: &str, suffix: &str) -> PathBuf {
        let uuid = uuid::Uuid::new_v4();
        self.root.join(format!("{prefix}{uuid}{suffix}"))
    }

    /// Takes the lock of every write of every pack store, then puts back what a write the
    /// process did not finish left (it stopped between two steps): a staged or removed folder is
    /// deleted, and a pack moved aside for a replacement is renamed back when its replacement
    /// never arrived (else deleted). Hold the lock across a look at what is installed and the
    /// write that depends on it. The daemon also takes it once at start.
    pub fn writing(&self) -> MutexGuard<'static, ()> {
        let guard = crate::lock::lock_mutex(&WRITES);
        if let Err(err) = self.recover() {
            let root = self.root.display();
            tracing::warn!(error = %err, %root, "an unfinished pack write was not put back");
        }
        guard
    }

    /// See [`Self::writing`]: only folders the store names are touched, nothing when its folder is
    /// missing, and no write is under way while the lock is held.
    fn recover(&self) -> io::Result<()> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        let mut left: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| {
                [STAGING, REPLACED, REMOVED]
                    .iter()
                    .any(|p| name.starts_with(p))
            })
            .collect();
        left.sort();
        let mut recovered = Ok(());
        for name in left {
            let path = self.root.join(&name);
            let back = (replaced_id(&name).map(|id| self.root.join(id)))
                .filter(|target| fs::symlink_metadata(target).is_err());
            recovered = recovered.and(match back {
                Some(target) => fs::rename(&path, target),
                None => fs::remove_dir_all(&path),
            });
        }
        recovered
    }

    /// The installed ids, sorted: every folder that is not a link and whose name does not start
    /// with a dot (the store's own). The caller drops a name it would not accept.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut ids: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| !name.starts_with('.'))
            .collect();
        ids.sort();
        ids
    }

    /// Whether a pack folder with this id is there (a link is not one).
    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.dir(id)
            .is_ok_and(|dir| seen(&dir) == Some((false, true)))
    }

    /// The folder of an installed pack, opened once: its files are read through it. The store's
    /// own folder is followed if it is a link, as every write follows it; the pack's folder and
    /// its files never are.
    ///
    /// # Errors
    /// The [`ReadProblem`]; the store's folder or the pack's is missing, or the pack's is a link.
    pub fn open(&self, id: &str) -> Result<Folder, ReadProblem> {
        if !pack_id(id) {
            return Err(unreadable("it is not a pack id"));
        }
        Folder::open(&self.root, true)?.child(id)
    }

    /// Renames an already-written staging directory into `<id>/`, atomically replacing any
    /// existing pack and cleaning up on failure.
    fn place_staged(&self, id: &str, target: &Path, staged: &Path) -> io::Result<()> {
        step("staged");
        if fs::symlink_metadata(target).is_err() {
            fs::rename(staged, target)?;
            let _ = sync_dir(&self.root);
            return Ok(());
        }
        let replaced = self.aside(REPLACED, &format!("-{id}"));
        fs::rename(target, &replaced)?;
        step("moved aside");
        if let Err(err) = fs::rename(staged, target) {
            let _ = fs::rename(&replaced, target);
            return Err(err);
        }
        // Kept across a power loss too: `recover` would otherwise restore the old pack.
        let _ = sync_dir(&self.root);
        step("placed");
        let _ = fs::remove_dir_all(&replaced);
        Ok(())
    }

    /// Installs a pack in the place of any with this id: `files` (plain names and their bytes)
    /// and the record, written into a staged folder and renamed to `<id>/`. Hold
    /// [`Self::writing`].
    ///
    /// # Errors
    /// An id or a name that is not plain, or the I/O error; nothing is left half written.
    pub fn install(
        &self,
        id: &str,
        files: &[(&str, &[u8])],
        record: &PackInstallRecord,
    ) -> io::Result<()> {
        let target = self.dir(id)?;
        create_private_dirs(&self.root)?;
        let staged = self.aside(STAGING, "");
        let placed = write_staged(&staged, files, record)
            .and_then(|()| self.place_staged(id, &target, &staged));
        if placed.is_err() {
            let _ = fs::remove_dir_all(&staged);
        }
        placed
    }

    /// Installs a multi-file pack whose files may sit in nested folders (`assets/fonts/mono.woff2`)
    /// with a typed install record `R` written to `install.json`. Hold [`Self::writing`].
    ///
    /// # Errors
    /// An id or relative path that is not safe, duplicate paths, or the I/O error; nothing is
    /// left half written.
    pub fn install_tree<R: Serialize>(
        &self,
        id: &str,
        files: &[(&str, &[u8])],
        record: &R,
    ) -> io::Result<()> {
        let target = self.dir(id)?;
        create_private_dirs(&self.root)?;
        let staged = self.aside(STAGING, "");
        let placed = write_staged_tree(&staged, files, record)
            .and_then(|()| self.place_staged(id, &target, &staged));
        if placed.is_err() {
            let _ = fs::remove_dir_all(&staged);
        }
        placed
    }

    /// Removes a pack: its folder is moved aside, then deleted. False when none was there. Hold
    /// [`Self::writing`].
    ///
    /// # Errors
    /// An id that is not plain, or the I/O error.
    pub fn remove(&self, id: &str) -> io::Result<bool> {
        let target = self.dir(id)?;
        if !self.contains(id) {
            return Ok(false);
        }
        let removed = self.aside(REMOVED, "");
        fs::rename(target, &removed)?;
        let _ = sync_dir(&self.root);
        step("moved aside");
        fs::remove_dir_all(&removed)?;
        Ok(true)
    }
}

/// The id of a pack moved aside for its replacement: `.replaced-<uuid>-<id>`.
fn replaced_id(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(REPLACED)?;
    let id = rest.get(36..)?.strip_prefix('-')?;
    let uuid = uuid::Uuid::try_parse(rest.get(..36)?);
    (uuid.is_ok() && pack_id(id)).then_some(id)
}

fn write_staged(dir: &Path, files: &[(&str, &[u8])], record: &PackInstallRecord) -> io::Result<()> {
    create_private_dirs(dir)?;
    let record = serde_json::to_vec_pretty(record)?;
    let all = files.iter().copied();
    for (name, bytes) in all.chain([(PACK_INSTALL_RECORD_FILE, record.as_slice())]) {
        if !plain(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a file name",
            ));
        }
        let path = dir.join(name);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        make_file_private(&path)?;
    }
    sync_dir(dir)
}

fn write_staged_tree<R: Serialize>(
    dir: &Path,
    files: &[(&str, &[u8])],
    record: &R,
) -> io::Result<()> {
    create_private_dirs(dir)?;
    let record_bytes = serde_json::to_vec_pretty(record)?;
    let mut created_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for (rel, bytes) in files {
        if rel.eq_ignore_ascii_case(PACK_INSTALL_RECORD_FILE) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot overwrite install record",
            ));
        }
        let Some(parts) = tree_components(rel) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a safe relative file path",
            ));
        };
        let mut path = dir.to_path_buf();
        for part in &parts[..parts.len() - 1] {
            path.push(part);
            create_private_dirs(&path)?;
            created_dirs.insert(path.clone());
        }
        path.push(parts[parts.len() - 1]);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        make_file_private(&path)?;
    }
    let record_path = dir.join(PACK_INSTALL_RECORD_FILE);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&record_path)?;
    file.write_all(&record_bytes)?;
    file.sync_all()?;
    make_file_private(&record_path)?;
    for sub in created_dirs.iter().rev() {
        sync_dir(sub)?;
    }
    sync_dir(dir)
}

/// Makes what was written or renamed in `dir` durable (on Unix; elsewhere the system does).
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

// A test stops an install or a removal after the step it names, as a crash would: the panic
// skips every later step and every clean-up.
#[cfg(test)]
thread_local! {
    static STOP_AFTER: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

#[cfg(test)]
fn step(done: &'static str) {
    assert!(
        STOP_AFTER.with(std::cell::Cell::get) != done,
        "stopped after: {done}"
    );
}

#[cfg(not(test))]
const fn step(_done: &'static str) {}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{Blake3Hash, ThemePackInstallRecord, ThemePackOrigin};

    fn record(n: i64) -> PackInstallRecord {
        PackInstallRecord {
            installed_at_utc_ms: n,
            confirmed_notice_hash: Blake3Hash::new("n"),
            content_hash: Blake3Hash::new("c"),
        }
    }

    fn read(store: &PackStore, id: &str, name: &str) -> Result<Vec<u8>, ReadProblem> {
        store.open(id)?.read(name, 10)
    }

    /// The names in the store's folder, sorted.
    fn left(store: &PackStore) -> io::Result<Vec<String>> {
        let mut names: Vec<String> = fs::read_dir(&store.root)?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        Ok(names)
    }

    #[test]
    fn reads_refuse_relative_paths_links_and_what_passes_the_cap() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("a.json");
        fs::write(&file, b"12345")?;
        assert_eq!(read_source_file(&file, 5).as_deref(), Ok(&b"12345"[..]));
        assert_eq!(
            read_source_file(&file, 4),
            Err(ReadProblem::TooLarge { bytes: 5 })
        );
        assert_eq!(
            read_source_file(Path::new("a.json"), 5),
            Err(ReadProblem::NotAbsolute)
        );
        assert!(matches!(
            open_source_folder(&file),
            Err(ReadProblem::Unreadable(_))
        ));
        assert!(matches!(
            read_source_file(dir.path(), 5),
            Err(ReadProblem::Unreadable(_))
        ));
        let folder =
            open_source_folder(dir.path()).map_err(|p| io::Error::other(p.sentence("")))?;
        assert_eq!(folder.read("a.json", 5).as_deref(), Ok(&b"12345"[..]));
        assert!(matches!(
            folder.read("../a.json", 5),
            Err(ReadProblem::Unreadable(_))
        ));
        #[cfg(unix)]
        {
            let link = dir.path().join("link.json");
            std::os::unix::fs::symlink(&file, &link)?;
            assert_eq!(read_source_file(&link, 5), Err(ReadProblem::Link));
            assert_eq!(folder.read("link.json", 5), Err(ReadProblem::Link));
            // A reference may be a link.
            assert_eq!(read_reference_file(&link, 5).as_deref(), Ok(&b"12345"[..]));
            let folder_link = dir.path().join("folder");
            std::os::unix::fs::symlink(dir.path(), &folder_link)?;
            assert_eq!(
                open_source_folder(&folder_link).err(),
                Some(ReadProblem::Link)
            );
        }
        Ok(())
    }

    /// The race of a check before an open: a folder opened, then swapped for a link to another
    /// folder, is still read from what was opened; a FIFO is refused without hanging.
    #[cfg(unix)]
    #[test]
    fn a_read_holds_to_what_it_opened_and_never_waits_on_a_fifo() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let (picked, moved, other) = (
            dir.path().join("picked"),
            dir.path().join("moved"),
            dir.path().join("other"),
        );
        fs::create_dir(&picked)?;
        fs::create_dir(&other)?;
        fs::write(picked.join("a.json"), b"mine")?;
        fs::write(other.join("a.json"), b"theirs")?;
        let folder = open_source_folder(&picked).map_err(|p| io::Error::other(p.sentence("")))?;
        fs::rename(&picked, &moved)?;
        std::os::unix::fs::symlink(&other, &picked)?;
        assert_eq!(folder.read("a.json", 10).as_deref(), Ok(&b"mine"[..]));
        assert_eq!(open_source_folder(&picked).err(), Some(ReadProblem::Link));

        let fifo = moved.join("fifo.json");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status()?;
        assert!(made.success());
        let refused = Err(unreadable("it is not a file"));
        assert_eq!(read_source_file(&fifo, 10), refused);
        assert_eq!(folder.read("fifo.json", 10), refused);
        Ok(())
    }

    #[test]
    fn an_install_is_staged_replaces_whole_and_leaves_nothing_aside() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let store = PackStore::new(data.path(), "packs");
        assert_eq!(store.ids(), Vec::<String>::new());
        store.install("es", &[("a.json", b"one"), ("b.json", b"two")], &record(1))?;
        store.install("es", &[("a.json", b"three")], &record(2))?;
        assert_eq!(store.ids(), ["es"]);
        assert_eq!(read(&store, "es", "a.json").as_deref(), Ok(&b"three"[..]));
        assert!(read(&store, "es", "b.json").is_err());
        assert_eq!(
            store.open("es").ok().and_then(|f| f.record()),
            Some(record(2))
        );
        // A name or an id that is not plain writes nothing.
        assert!(
            store
                .install("fr", &[("../x.json", b"x")], &record(3))
                .is_err()
        );
        for id in ["../fr", ".staging-x", "", "a/b"] {
            assert!(
                store.install(id, &[("a.json", b"x")], &record(3)).is_err(),
                "{id}"
            );
            assert!(store.remove(id).is_err() && store.open(id).is_err(), "{id}");
        }
        assert_eq!(left(&store)?, ["es"]);
        assert!(store.remove("es")?);
        assert!(!store.remove("es")?);
        assert_eq!(left(&store)?, Vec::<String>::new());
        Ok(())
    }

    /// The store's own folder is the app's: kept elsewhere and linked in, it is written and read
    /// alike. A pack's folder that is a link is still refused.
    #[cfg(unix)]
    #[test]
    fn a_linked_store_folder_is_written_and_read_alike() -> io::Result<()> {
        let (data, elsewhere) = (tempfile::tempdir()?, tempfile::tempdir()?);
        std::os::unix::fs::symlink(elsewhere.path(), data.path().join("packs"))?;
        let store = PackStore::new(data.path(), "packs");
        store.install("es", &[("a.json", b"one")], &record(1))?;
        assert!(elsewhere.path().join("es").is_dir());
        assert_eq!(read(&store, "es", "a.json").as_deref(), Ok(&b"one"[..]));
        assert_eq!(
            store.open("es").ok().and_then(|f| f.record()),
            Some(record(1))
        );
        std::os::unix::fs::symlink(elsewhere.path().join("es"), elsewhere.path().join("fr"))?;
        assert_eq!(store.open("fr").err(), Some(ReadProblem::Link));
        Ok(())
    }

    /// A write stopped between two of its steps: the next [`PackStore::writing`] leaves one whole
    /// pack, the old one until the new one was in place, and nothing of the store's own.
    #[test]
    fn a_write_stopped_between_two_steps_is_put_back_by_the_next_write() -> io::Result<()> {
        let stop = |store: &PackStore, after: &'static str, write: &dyn Fn(&PackStore)| {
            STOP_AFTER.with(|s| s.set(after));
            let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write(store)));
            STOP_AFTER.with(|s| s.set(""));
            assert!(crashed.is_err(), "{after}");
        };
        for (after, kept, vanished) in [
            ("staged", "one", false),
            ("moved aside", "one", true),
            ("placed", "two", false),
        ] {
            let data = tempfile::tempdir()?;
            let store = PackStore::new(data.path(), "packs");
            store.install("pt-BR", &[("a.json", b"one")], &record(1))?;
            stop(&store, after, &|store| {
                let _ = store.install("pt-BR", &[("a.json", b"two")], &record(2));
            });
            assert!(left(&store)?.len() > 1, "{after}");
            assert_eq!(store.ids().is_empty(), vanished, "{after}");
            drop(store.writing());
            assert_eq!(left(&store)?, ["pt-BR"], "{after}");
            assert_eq!(
                read(&store, "pt-BR", "a.json").as_deref(),
                Ok(kept.as_bytes()),
                "{after}"
            );
        }
        let data = tempfile::tempdir()?;
        let store = PackStore::new(data.path(), "packs");
        store.install("es", &[("a.json", b"one")], &record(1))?;
        stop(&store, "moved aside", &|store| {
            let _ = store.remove("es");
        });
        assert_eq!(left(&store)?.len(), 1);
        drop(store.writing());
        assert_eq!(left(&store)?, Vec::<String>::new());
        // Nothing to put back, and no store folder: nothing is made.
        drop(PackStore::new(data.path(), "none").writing());
        assert!(!data.path().join("none").exists());
        Ok(())
    }

    #[test]
    fn install_tree_and_walk_handle_nested_files_records_and_links() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let store = PackStore::new(data.path(), "themes");
        let rec = ThemePackInstallRecord {
            pack: record(42),
            origin: ThemePackOrigin::Dev,
            confirmed_raw_css_notice_hash: None,
        };
        store.install_tree(
            "kiln",
            &[
                ("prometheon-theme.json", b"{}"),
                ("assets/fonts/mono.woff2", b"wOF2"),
                ("assets/images/bg.png", b"png"),
            ],
            &rec,
        )?;
        let opened = store
            .open("kiln")
            .map_err(|p| io::Error::other(p.sentence("kiln")))?;
        assert_eq!(opened.record_as::<ThemePackInstallRecord>(), Some(rec));
        assert_eq!(
            opened.read_rel("assets/fonts/mono.woff2", 16).as_deref(),
            Ok(&b"wOF2"[..])
        );
        let walked = opened
            .walk(32, 4096, 8192)
            .map_err(|p| io::Error::other(p.sentence("kiln")))?;
        let paths: Vec<&str> = walked.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "assets/fonts/mono.woff2",
                "assets/images/bg.png",
                "install.json",
                "prometheon-theme.json"
            ]
        );
        // Unsafe paths and overwriting install.json are refused.
        for bad in [
            "../escape",
            "assets/../x",
            ".hidden",
            "install.json",
            "a\\b",
        ] {
            assert!(
                store
                    .install_tree("bad", &[(bad, b"x")], &record(1))
                    .is_err(),
                "{bad}"
            );
        }
        #[cfg(unix)]
        {
            let link = data.path().join("themes/kiln/assets/link.png");
            std::os::unix::fs::symlink(data.path().join("themes/kiln/install.json"), &link)?;
            let walked = store
                .open("kiln")
                .map_err(|p| io::Error::other(p.sentence("kiln")))?
                .walk(32, 4096, 8192)
                .map_err(|p| io::Error::other(p.sentence("kiln")))?;
            assert!(
                walked
                    .iter()
                    .any(|e| e.path == "assets/link.png" && e.link && e.bytes.is_empty())
            );
        }
        Ok(())
    }

    #[test]
    fn walk_skipping_root_skips_matching_root_entries_only_and_never_skips_links() -> io::Result<()>
    {
        let dir = tempfile::tempdir()?;
        fs::create_dir_all(dir.path().join(".git/objects"))?;
        fs::create_dir_all(dir.path().join("tools"))?;
        fs::create_dir_all(dir.path().join("assets/tools"))?;
        fs::write(dir.path().join("prometheon-theme.json"), b"{}")?;
        fs::write(dir.path().join("README.md"), b"root readme")?;
        fs::write(dir.path().join(".git/objects/big"), vec![b'x'; 2048])?;
        fs::write(dir.path().join("tools/gen.mjs"), b"console.log(1)")?;
        // Same names inside a subfolder must NOT be skipped.
        fs::write(dir.path().join("assets/README.md"), b"sub readme")?;
        fs::write(dir.path().join("assets/tools/gen.mjs"), b"sub tool")?;

        let folder =
            open_source_folder(dir.path()).map_err(|p| io::Error::other(p.sentence("repo")))?;
        // Tight byte cap (512 bytes) proves `.git/objects/big` (2048 bytes) is never read.
        let walked = folder
            .walk_skipping_root(16, 512, 512, &|name, is_dir| {
                if is_dir {
                    matches!(name, ".git" | "tools")
                } else {
                    name == "README.md"
                }
            })
            .map_err(|p| io::Error::other(p.sentence("repo")))?;
        let paths: Vec<&str> = walked.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "assets/README.md",
                "assets/tools/gen.mjs",
                "prometheon-theme.json",
            ]
        );

        #[cfg(unix)]
        {
            // A symlink at repo root with a skipped name must STILL be reported as a link.
            fs::remove_file(dir.path().join("README.md"))?;
            std::os::unix::fs::symlink(
                dir.path().join("prometheon-theme.json"),
                dir.path().join("README.md"),
            )?;
            let walked = folder
                .walk_skipping_root(16, 512, 512, &|name, is_dir| {
                    if is_dir {
                        matches!(name, ".git" | "tools")
                    } else {
                        name == "README.md"
                    }
                })
                .map_err(|p| io::Error::other(p.sentence("repo")))?;
            assert!(
                walked
                    .iter()
                    .any(|e| e.path == "README.md" && e.link && e.bytes.is_empty()),
                "{walked:?}"
            );
        }
        Ok(())
    }
}
