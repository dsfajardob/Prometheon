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
//! - **A read** of something the user picked takes an absolute path, refuses a link (the folder
//!   or the file named, not the folders above it) and reads at most a cap of bytes, so a file
//!   over the cap is refused without being read whole.
//! - **An install** writes the bytes it is given and the install record into a staged folder
//!   beside the packs (`.staging-<uuid>`), syncs it and renames it to `<id>/`: a pack is whole or
//!   absent. A pack it replaces is moved aside first and deleted after. It never copies a file:
//!   what it writes is only what the caller checked.
//! - **A removal** moves the folder aside, then deletes it.
//!
//! One lock ([`write_lock`]) serialises the writes; the caller holds it across its own look at
//! what is installed, so two installs never both pass a count or a replace check.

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

fn metadata_of(path: &Path) -> Result<fs::Metadata, ReadProblem> {
    let meta = fs::symlink_metadata(path).map_err(|e| ReadProblem::Unreadable(e.to_string()))?;
    if meta.file_type().is_symlink() {
        return Err(ReadProblem::Link);
    }
    Ok(meta)
}

/// Reads the file at `path`, at most `max` bytes. Refused: a link, not a plain file, or more
/// than `max` bytes.
///
/// # Errors
/// The [`ReadProblem`].
pub fn read_capped(path: &Path, max: usize) -> Result<Vec<u8>, ReadProblem> {
    let meta = metadata_of(path)?;
    if !meta.is_file() {
        return Err(ReadProblem::Unreadable("it is not a file".to_owned()));
    }
    let cap = u64::try_from(max).unwrap_or(u64::MAX);
    if meta.len() > cap {
        return Err(ReadProblem::TooLarge { bytes: meta.len() });
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(cap.saturating_add(1)).read_to_end(&mut bytes))
        .map_err(|e| ReadProblem::Unreadable(e.to_string()))?;
    if bytes.len() > max {
        let bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        return Err(ReadProblem::TooLarge { bytes });
    }
    Ok(bytes)
}

/// [`read_capped`] for a file the user picked: the path must be absolute.
///
/// # Errors
/// The [`ReadProblem`].
pub fn read_source_file(path: &Path, max: usize) -> Result<Vec<u8>, ReadProblem> {
    if !path.is_absolute() {
        return Err(ReadProblem::NotAbsolute);
    }
    read_capped(path, max)
}

/// Checks a folder the user picked: an absolute path to a folder that is not a link.
///
/// # Errors
/// The [`ReadProblem`].
pub fn check_source_folder(path: &Path) -> Result<(), ReadProblem> {
    if !path.is_absolute() {
        return Err(ReadProblem::NotAbsolute);
    }
    if metadata_of(path)?.is_dir() {
        Ok(())
    } else {
        Err(ReadProblem::Unreadable("it is not a folder".to_owned()))
    }
}

static WRITES: Mutex<()> = Mutex::new(());

/// Serialises every write of every pack store. Hold it across a look at what is installed and
/// the write that depends on it.
pub fn write_lock() -> MutexGuard<'static, ()> {
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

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

    fn dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    fn aside(&self, why: &str) -> PathBuf {
        self.root.join(format!(".{why}-{}", uuid::Uuid::new_v4()))
    }

    /// The installed ids, sorted: every folder that is not a link and whose name does not start
    /// with a dot (a staged or removed pack). The caller drops a name it would not accept.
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
        metadata_of(&self.dir(id)).is_ok_and(|meta| meta.is_dir())
    }

    /// One file of an installed pack, by [`read_capped`].
    ///
    /// # Errors
    /// The [`ReadProblem`].
    pub fn read(&self, id: &str, name: &str, max: usize) -> Result<Vec<u8>, ReadProblem> {
        read_capped(&self.dir(id).join(name), max)
    }

    /// The pack's install record, when it reads.
    #[must_use]
    pub fn record(&self, id: &str) -> Option<PackInstallRecord> {
        let bytes = self
            .read(id, PACK_INSTALL_RECORD_FILE, RECORD_MAX_BYTES)
            .ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Installs a pack in the place of any with this id: `files` (plain names and their bytes)
    /// and the record, written into a staged folder and renamed to `<id>/`.
    ///
    /// # Errors
    /// A name that is not a plain file name, or the I/O error; nothing is left half written.
    pub fn install(
        &self,
        id: &str,
        files: &[(&str, &[u8])],
        record: &PackInstallRecord,
    ) -> io::Result<()> {
        create_private_dirs(&self.root)?;
        let staged = self.aside("staging");
        let placed = write_staged(&staged, files, record).and_then(|()| {
            let target = self.dir(id);
            if fs::symlink_metadata(&target).is_err() {
                return fs::rename(&staged, &target);
            }
            let replaced = self.aside("replaced");
            fs::rename(&target, &replaced)?;
            if let Err(err) = fs::rename(&staged, &target) {
                let _ = fs::rename(&replaced, &target);
                return Err(err);
            }
            let _ = fs::remove_dir_all(&replaced);
            Ok(())
        });
        if placed.is_err() {
            let _ = fs::remove_dir_all(&staged);
        }
        placed
    }

    /// Removes a pack: its folder is moved aside, then deleted. False when none was there.
    ///
    /// # Errors
    /// The I/O error.
    pub fn remove(&self, id: &str) -> io::Result<bool> {
        if !self.contains(id) {
            return Ok(false);
        }
        let removed = self.aside("removed");
        fs::rename(self.dir(id), &removed)?;
        fs::remove_dir_all(&removed)?;
        Ok(true)
    }
}

fn write_staged(dir: &Path, files: &[(&str, &[u8])], record: &PackInstallRecord) -> io::Result<()> {
    create_private_dirs(dir)?;
    let record = serde_json::to_vec_pretty(record)?;
    let all = files.iter().copied();
    for (name, bytes) in all.chain([(PACK_INSTALL_RECORD_FILE, record.as_slice())]) {
        if Path::new(name).file_name() != Some(OsStr::new(name)) {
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
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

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
            check_source_folder(&file),
            Err(ReadProblem::Unreadable(_))
        ));
        #[cfg(unix)]
        {
            let link = dir.path().join("link.json");
            std::os::unix::fs::symlink(&file, &link)?;
            assert_eq!(read_source_file(&link, 5), Err(ReadProblem::Link));
            let folder_link = dir.path().join("folder");
            std::os::unix::fs::symlink(dir.path(), &folder_link)?;
            assert_eq!(check_source_folder(&folder_link), Err(ReadProblem::Link));
        }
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
        assert_eq!(store.read("es", "a.json", 10).as_deref(), Ok(&b"three"[..]));
        assert!(store.read("es", "b.json", 10).is_err());
        assert_eq!(store.record("es"), Some(record(2)));
        // A name that is not a plain file name writes nothing.
        assert!(
            store
                .install("fr", &[("../x.json", b"x")], &record(3))
                .is_err()
        );
        let left: Vec<_> = fs::read_dir(data.path().join("packs"))?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(left, ["es"]);
        assert!(store.remove("es")?);
        assert!(!store.remove("es")?);
        assert_eq!(fs::read_dir(data.path().join("packs"))?.count(), 0);
        Ok(())
    }
}
