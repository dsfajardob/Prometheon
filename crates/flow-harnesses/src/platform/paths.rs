#![forbid(unsafe_code)]
//! Where the app keeps its settings and definitions, and quick checks on folders and programs.
//! The data folder rule is the one the daemon starts with (FTR-STORE): `--data-dir` or
//! `FLOW_DATA_DIR`, else the OS data home. Nothing here starts a process.

use std::{
    ffi::{OsStr, OsString},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// The folder under the OS data home that holds Prometheon's app data: the desktop app's
/// identifier (`identifier` in `crates/flow-tauri/tauri.conf.json`), so the standalone daemon and
/// the desktop app share one data folder.
pub const DATA_HOME_DIR_NAME: &str = "dev.prometheon.flow";

/// The variable that names the data folder, as `--data-dir` does.
pub const DATA_DIR_ENV: &str = "FLOW_DATA_DIR";

/// The default data folder on `os` (`std::env::consts::OS`), read from the environment through
/// `env`: Application Support on macOS, `%APPDATA%` on Windows and the XDG data home elsewhere.
/// `None` when the variables it needs are unset or not absolute.
#[must_use]
pub fn data_home_for(os: &str, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name: &str| {
        env(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let base = match os {
        "macos" => var("HOME")?.join("Library").join("Application Support"),
        "windows" => var("APPDATA")?,
        _ => var("XDG_DATA_HOME").or_else(|| var("HOME").map(|home| home.join(".local/share")))?,
    };
    Some(base.join(DATA_HOME_DIR_NAME))
}

/// The data folder on `os` when no `--data-dir` was given: [`DATA_DIR_ENV`] when it is set and
/// not empty, else [`data_home_for`].
#[must_use]
pub fn resolve_data_dir(os: &str, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let named = env(DATA_DIR_ENV).filter(|dir| !dir.is_empty());
    named.map(PathBuf::from).or_else(|| data_home_for(os, env))
}

/// [`data_home_for`] on this computer.
#[must_use]
pub fn os_data_dir() -> Option<PathBuf> {
    data_home_for(std::env::consts::OS, |name| std::env::var_os(name))
}

/// Whether files can be created in `dir`: one empty file is created in it and removed again.
///
/// # Errors
/// `dir` cannot be read, or the probe failed for another reason than a refusal.
pub fn is_writable_dir(dir: &Path) -> std::io::Result<bool> {
    static PROBES: AtomicU64 = AtomicU64::new(0);
    if !std::fs::metadata(dir)?.is_dir() {
        return Ok(false);
    }
    let n = PROBES.fetch_add(1, Ordering::Relaxed);
    let probe = dir.join(format!(
        ".prometheon-write-probe-{}-{n}",
        std::process::id()
    ));
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe);
    match created.map(drop) {
        Ok(()) => std::fs::remove_file(&probe).map(|()| true),
        Err(err)
            if [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem]
                .contains(&err.kind()) =>
        {
            Ok(false)
        }
        Err(err) => Err(err),
    }
}

/// Whether `path` is a file this computer can run as a program: an execute bit on Unix, a
/// program extension on Windows.
///
/// # Errors
/// `path` cannot be read.
pub fn is_executable(path: &Path) -> std::io::Result<bool> {
    let meta = std::fs::metadata(path)?;
    #[cfg(unix)]
    let runnable = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runnable = has_windows_program_extension(path);
    Ok(meta.is_file() && runnable)
}

/// Whether the user may create files in `path`, asked of the OS without creating anything:
/// `access(2)` on Unix, the read-only flag of `metadata` elsewhere.
#[must_use]
pub fn may_write(path: &Path, metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        let _ = metadata;
        rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        !metadata.permissions().readonly()
    }
}

/// The space left for the user on the disk that holds `path`, in MiB; `None` where the OS
/// does not say.
#[must_use]
pub fn free_space_mb(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let stats = rustix::fs::statvfs(path).ok()?;
        Some(stats.f_bavail.saturating_mul(stats.f_frsize) / (1024 * 1024))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// The rule Windows starts programs by: the name ends in `.exe`, `.com`, `.bat` or `.cmd`.
#[must_use]
pub fn has_windows_program_extension(path: &Path) -> bool {
    let ext = path.extension().and_then(OsStr::to_str);
    ext.is_some_and(|ext| {
        ["exe", "com", "bat", "cmd"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// The first program called `name` in the folders of `path_var` (a `PATH` value). Only looked
/// up: nothing is started or installed.
#[must_use]
pub fn find_on_path(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let mut candidates = std::env::split_paths(path_var?).map(|dir| dir.join(name));
    candidates.find(|candidate| is_executable(candidate).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.into())
    }

    #[test]
    fn the_data_folder_follows_the_override_then_each_os_home() {
        let home = [
            ("HOME", "/home/u"),
            ("APPDATA", r"C:\Users\u\AppData\Roaming"),
        ];
        let dir = |os: &str, extra: &[(&str, &str)]| {
            let vars: Vec<_> = home.iter().chain(extra).copied().collect();
            resolve_data_dir(os, env(&vars))
        };
        let mac = PathBuf::from("/home/u/Library/Application Support").join(DATA_HOME_DIR_NAME);
        assert_eq!(dir("macos", &[]), Some(mac));
        let xdg = PathBuf::from("/home/u/.local/share").join(DATA_HOME_DIR_NAME);
        assert_eq!(dir("linux", &[]), Some(xdg));
        let set_xdg = dir("linux", &[("XDG_DATA_HOME", "/x")]);
        assert_eq!(set_xdg, Some(PathBuf::from("/x").join(DATA_HOME_DIR_NAME)));
        assert_eq!(
            dir("linux", &[("XDG_DATA_HOME", "relative")]),
            dir("linux", &[])
        );
        // `APPDATA` is absolute only on Windows, so its folder is checked through the rule.
        let windows = data_home_for("windows", env(&[("APPDATA", "/appdata")]));
        assert_eq!(
            windows,
            Some(PathBuf::from("/appdata").join(DATA_HOME_DIR_NAME))
        );
        assert_eq!(data_home_for("windows", env(&[("HOME", "/home/u")])), None);
        for os in ["macos", "linux", "windows"] {
            let chosen = dir(os, &[(DATA_DIR_ENV, "/chosen")]);
            assert_eq!(chosen, Some(PathBuf::from("/chosen")), "{os}");
            assert_eq!(
                dir(os, &[(DATA_DIR_ENV, "")]),
                data_home_for(os, env(&home))
            );
        }
        assert_eq!(resolve_data_dir("macos", env(&[])), None);
    }

    #[test]
    fn folders_and_programs_are_probed_without_starting_anything()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        assert!(is_writable_dir(dir.path())?);
        assert_eq!(
            std::fs::read_dir(dir.path())?.count(),
            0,
            "the probe file is removed"
        );
        let file = dir.path().join("tool");
        std::fs::write(&file, "#!/bin/sh\n")?;
        assert!(!is_writable_dir(&file)?);
        assert!(is_writable_dir(&dir.path().join("missing")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(!is_executable(&file)?);
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
            assert!(is_executable(&file)?);
            let path_var = std::env::join_paths([dir.path().join("none"), dir.path().into()])?;
            assert_eq!(find_on_path("tool", Some(&path_var)), Some(file.clone()));
        }
        assert!(!is_executable(dir.path())?);
        assert_eq!(find_on_path("absent", Some(dir.path().as_os_str())), None);
        assert_eq!(find_on_path("tool", None), None);
        for (name, runs) in [
            ("a.EXE", true),
            ("b.cmd", true),
            ("c.bat", true),
            ("d.sh", false),
        ] {
            assert_eq!(
                has_windows_program_extension(Path::new(name)),
                runs,
                "{name}"
            );
        }
        Ok(())
    }
}
