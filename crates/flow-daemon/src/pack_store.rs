#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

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
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use flow_contracts::{PACK_INSTALL_RECORD_FILE, PackInstallRecord};

use crate::storage_compat::{create_private_dirs, make_file_private};

/// The most bytes of an install record the core reads back.
const RECORD_MAX_BYTES: usize = 4 * 1024;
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

    fn open_file(&self, name: &str) -> Result<fs::File, ReadProblem> {
        let opened = os::open_in(&self.handle, name, false);
        opened.map_err(|err| not_opened(&err, os::seen_in(&self.handle, name), false))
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

    fn open_file(&self, name: &str) -> Result<fs::File, ReadProblem> {
        let path = self.path.join(name);
        os::open_file(&path, false).map_err(|err| not_opened(&err, seen(&path), false))
    }

    fn still_there(&self) -> Result<(), ReadProblem> {
        match seen(&self.path) {
            Some((false, true)) => Ok(()),
            Some((true, _)) => Err(ReadProblem::Link),
            Some((false, false)) | None => Err(unreadable("it is not a folder")),
        }
    }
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

    /// The pack's install record, when it reads.
    #[must_use]
    pub fn record(&self) -> Option<PackInstallRecord> {
        let bytes = self.read(PACK_INSTALL_RECORD_FILE, RECORD_MAX_BYTES).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// Unix: opened with `O_NOFOLLOW` (unless a link is to be followed), a file with `O_NONBLOCK` so
/// a FIFO does not hang the open, and a folder's files by `openat` from its handle.
#[cfg(unix)]
mod os {
    use std::{fs::File, io, path::Path};

    use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};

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
        let guard = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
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
        let placed = write_staged(&staged, files, record).and_then(|()| {
            step("staged");
            if fs::symlink_metadata(&target).is_err() {
                fs::rename(&staged, &target)?;
                let _ = sync_dir(&self.root);
                return Ok(());
            }
            let replaced = self.aside(REPLACED, &format!("-{id}"));
            fs::rename(&target, &replaced)?;
            step("moved aside");
            if let Err(err) = fs::rename(&staged, &target) {
                let _ = fs::rename(&replaced, &target);
                return Err(err);
            }
            // Kept across a power loss too: `recover` would otherwise restore the old pack.
            let _ = sync_dir(&self.root);
            step("placed");
            let _ = fs::remove_dir_all(&replaced);
            Ok(())
        });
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
    use flow_contracts::Blake3Hash;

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
}
