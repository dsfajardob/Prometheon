//! `prometheon update` and `prometheon uninstall`, and what they may touch. The installers
//! (`scripts/install.sh --uninstall`, `scripts/install.ps1 -Uninstall`) hand uninstalling to this
//! binary, so the rules live here once: refuse while the data folder is in use; treat as the
//! install only the binary (links resolved), a `ui/` holding `index.html` and [`UI_MANIFEST_FILE`],
//! the leftovers of `update` and the installer's launcher naming this binary; delete in a data
//! folder only what Prometheon writes there, and only in one holding [`DATA_MARKER_FILE`] and
//! `state.db`; never follow a link out. A workspace's `.prometheon/` is never inside the data
//! folder, so it is out of reach.

use std::{
    ffi::OsStr,
    io::{BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use flow_contracts::PlatformServices;

use crate::{cli::UI_DIR_NAME, lock::data_dir_in_use};

/// Written by the daemon at its first start over a data folder: `--remove-data` deletes nothing
/// in a folder without it.
pub const DATA_MARKER_FILE: &str = ".prometheon-data";
/// Written into the `ui/` the installers and `update` put beside the binary.
pub const UI_MANIFEST_FILE: &str = ".prometheon-ui";
/// Where `update` unpacks, beside the binary.
const STAGING_DIR: &str = ".prometheon-update";
/// Beside the binary: the name of the `<name>.old` the last `update` kept. Only that file is a
/// leftover of ours; any other `.old` stays.
const OLD_RECORD_FILE: &str = ".prometheon-previous";
/// Top-level entries Prometheon writes in a data folder, besides every name starting with
/// `state.db` or `.writer.lock` (the index, its side files, migration backups and the locks).
const DATA_ENTRIES: &[&str] = &[
    DATA_MARKER_FILE,
    "agents",
    "flows",
    "flow-templates",
    "session-templates",
    "asset-templates",
    "harnesses",
    "settings.json",
    "catalog.json",
    "environment.json",
    "library-sources.json",
];
const DATA_PREFIXES: &[&str] = &["state.db", crate::lock::LOCK_FILE_NAME];
/// The first word of `--version` (clap's command name in `main.rs`).
const VERSION_PREFIX: &str = "flow-daemon ";
/// How long the unpacked binary may take to print its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);
const MANIFEST_TEXT: &str =
    "Installed by Prometheon: `prometheon uninstall` removes this folder.\n";

/// The marker file of a Prometheon data folder.
#[must_use]
pub fn data_marker_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DATA_MARKER_FILE)
}

/// Whether a start over `data_dir` may mark it: it does not exist yet, it is empty, or it is the
/// default data folder, the OS folder of `platform` ([`flow_harnesses::platform_data_dir`]
/// without `FLOW_DATA_DIR`, which names a folder by hand like `--data-dir`). A folder that
/// already holds other things is never marked, so `--remove-data` refuses there.
#[must_use]
pub fn may_mark_data_dir(data_dir: &Path, platform: &dyn PlatformServices) -> bool {
    let default = flow_harnesses::platform_data_dir(platform, |_| None);
    let fresh = match std::fs::read_dir(data_dir) {
        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        Ok(mut entries) => entries.next().is_none(),
    };
    // A default folder that is a link may point at anyone's folder: only `fresh` marks it. The
    // default path itself is checked, as `<default>/` given here would follow the link.
    fresh || default.is_some_and(|default| default == data_dir && !is_link(&default))
}

/// Writes the data folder's marker when `allowed` and nothing has that name yet; an existing
/// marker stays (the daemon, at start).
///
/// # Errors
/// The marker cannot be written.
pub fn ensure_data_marker(data_dir: &Path, allowed: bool) -> std::io::Result<()> {
    let path = data_marker_path(data_dir);
    if !allowed || std::fs::symlink_metadata(&path).is_ok() {
        return Ok(());
    }
    std::fs::write(
        &path,
        "Prometheon app data. `prometheon uninstall --remove-data` deletes what Prometheon wrote here.\n",
    )
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// A `ui/` folder is the install's only when it holds `index.html` and the manifest.
#[must_use]
pub fn is_installed_ui(ui: &Path) -> bool {
    !is_link(ui) && ui.join("index.html").is_file() && ui.join(UI_MANIFEST_FILE).is_file()
}

fn io(context: &str) -> impl Fn(std::io::Error) -> String + '_ {
    move |err| format!("{context}: {err}")
}

/// The binary as installed, links resolved, and its folder.
fn installed_binary() -> Result<(PathBuf, PathBuf), String> {
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(io("Cannot find this binary; nothing was changed"))?;
    let dir = exe
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or("Cannot find this binary's folder; nothing was changed.")?
        .to_path_buf();
    Ok((exe, dir))
}

/// Removes one entry and never what a link points at.
fn remove_entry(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))
    }
}

fn refuse_in_use(data_dir: &Path, nothing: &str) -> Result<(), String> {
    if data_dir_in_use(data_dir) {
        return Err(format!(
            "Prometheon is running over '{}': quit it or run `prometheon stop` first; nothing was {nothing}.",
            data_dir.display()
        ));
    }
    Ok(())
}

/// The launcher an installer wrote in `<prefix>/bin` for `<prefix>/lib/prometheon`, when the
/// path it runs is this binary.
fn installer_launcher(exe: &Path, dir: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "prometheon.cmd"
    } else {
        "prometheon"
    };
    let launcher = dir.parent()?.parent()?.join("bin").join(name);
    let text = std::fs::read_to_string(&launcher).ok()?;
    // A Windows path may hold an apostrophe but never a double quote.
    let quotes: &[char] = if cfg!(windows) { &['"'] } else { &['\'', '"'] };
    let runs = text.split(quotes).nth(1)?;
    (!is_link(&launcher) && std::fs::canonicalize(runs).ok()? == exe).then_some(launcher)
}

/// The writer lock's files and the marker: removed after `uninstall` lets the lock go.
fn late_entry(path: &Path) -> bool {
    let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
    name.starts_with(crate::lock::LOCK_FILE_NAME) || name == DATA_MARKER_FILE
}

/// What `--remove-data` deletes (the marker last) and what it leaves in `data_dir`.
fn data_plan(data_dir: &Path, install_dir: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let refuse = |why: &str| format!("'{}' {why}; nothing was removed.", data_dir.display());
    if is_link(data_dir) {
        return Err(refuse("is a link: pass the folder it points at"));
    }
    let marked = std::fs::symlink_metadata(data_marker_path(data_dir)).is_ok_and(|m| m.is_file());
    let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    if !marked || !exists(&data_dir.join("state.db")) || install_dir.starts_with(&canonical) {
        return Err(refuse("is not a Prometheon data folder"));
    }
    let (mut ours, mut left) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(data_dir).map_err(io("Cannot read the data folder"))? {
        let path = entry.map_err(io("Cannot read the data folder"))?.path();
        let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
        let file = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file());
        let indexed = file && DATA_PREFIXES.iter().any(|p| name.starts_with(p));
        if DATA_ENTRIES.contains(&name) || indexed {
            ours.push(path);
        } else {
            left.push(path);
        }
    }
    // The writer lock's files and the marker go last, after the lock this command holds is let go.
    ours.sort_by_key(|path| {
        (
            late_entry(path),
            path.ends_with(DATA_MARKER_FILE),
            path.clone(),
        )
    });
    left.sort();
    Ok((ours, left))
}

fn confirm(yes: bool) -> Result<(), String> {
    if yes {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err("Nothing was removed: no terminal can confirm, so pass --yes.".to_owned());
    }
    let _ = write!(std::io::stderr(), "Type yes to continue: ");
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    if answer.trim() != "yes" {
        return Err("Cancelled; nothing was removed.".to_owned());
    }
    Ok(())
}

fn list(lines: &mut Vec<String>, title: &str, paths: &[PathBuf]) {
    if !paths.is_empty() {
        lines.push(title.to_owned());
        lines.extend(paths.iter().map(|p| format!("  {}", p.display())));
    }
}

/// The binary goes first, so nothing else is removed when it cannot be. Unix deletes a running
/// program's file.
#[cfg(not(windows))]
fn remove_binary(exe: &Path, _folder: Option<&Path>) -> Result<Option<String>, String> {
    std::fs::remove_file(exe).map_err(io("Cannot remove this binary; nothing was removed"))?;
    Ok(None)
}

/// Windows cannot delete a running program's file, but can rename it: it is set aside, and a
/// detached `cmd` deletes it once this process has let it go (retrying for up to a minute), then
/// the installer's folder when `folder` names it and it is empty.
#[cfg(windows)]
fn remove_binary(exe: &Path, folder: Option<&Path>) -> Result<Option<String>, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let aside = exe.with_extension("removed");
    let _ = std::fs::remove_file(&aside);
    std::fs::rename(exe, &aside).map_err(io("Cannot remove this binary; nothing was removed"))?;
    let file = aside.display();
    let mut script = format!(
        "/d /c for /l %i in (1,1,60) do @(if exist \"{file}\" (del /f /q \"{file}\" >nul 2>&1 & if exist \"{file}\" ping -n 2 127.0.0.1 >nul))"
    );
    if let Some(folder) = folder {
        script.push_str(&format!(" & rmdir \"{}\" >nul 2>&1", folder.display()));
    }
    let scheduled = std::process::Command::new("cmd")
        .raw_arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok();
    Ok(Some(if scheduled {
        format!("Windows deletes '{file}' once this command has ended.")
    } else {
        format!("Delete '{file}' once this command has ended.")
    }))
}

/// What one `uninstall` removes: the binary first, then the rest of the install, then the data
/// folder's entries; `left` is listed as staying.
struct Removal {
    exe: PathBuf,
    dir: PathBuf,
    launcher: Option<PathBuf>,
    install: Vec<PathBuf>,
    data: Vec<PathBuf>,
    left: Vec<PathBuf>,
}

/// The `<name>.old` the last `update` recorded, when it is still a regular file.
fn recorded_old(exe: &Path, dir: &Path) -> Option<PathBuf> {
    let old = exe.with_extension("old");
    let name = old.file_name()?.to_str()?;
    let recorded = std::fs::read_to_string(dir.join(OLD_RECORD_FILE)).ok()?;
    let file = std::fs::symlink_metadata(&old).is_ok_and(|meta| meta.is_file());
    (file && recorded.trim() == name).then_some(old)
}

fn plan_removal(
    exe: PathBuf,
    dir: PathBuf,
    data_dir: &Path,
    remove_data: bool,
) -> Result<Removal, String> {
    let launcher = installer_launcher(&exe, &dir);
    let mut install = Vec::new();
    for ui in [dir.join(UI_DIR_NAME), dir.join("ui.old")] {
        install.extend(is_installed_ui(&ui).then_some(ui));
    }
    install.extend(recorded_old(&exe, &dir));
    for ours in [dir.join(OLD_RECORD_FILE), dir.join(STAGING_DIR)] {
        install.extend(exists(&ours).then_some(ours));
    }
    install.extend(launcher.clone());
    let (data, left) = if remove_data {
        data_plan(data_dir, &dir)?
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(Removal {
        exe,
        dir,
        launcher,
        install,
        data,
        left,
    })
}

/// Removes what `removal` lists while holding the data folder's writer lock, so no Prometheon can
/// start over the folder in between; refuses when one holds it.
fn carry_out(removal: &Removal, data_dir: &Path) -> Result<String, String> {
    // A folder no Prometheon ever locked gets no lock file from this command, unless its data
    // is removed; then the lock file this command made goes too.
    let lock_path = data_dir.join(crate::lock::LOCK_FILE_NAME);
    let made_lock = !exists(&lock_path);
    let removes_data = !removal.data.is_empty();
    let lock = if exists(data_dir) && (!made_lock || removes_data) {
        match crate::lock::acquire_dir_lock(data_dir) {
            Ok(lock) => Some(lock),
            Err(crate::lock::DirLockError::AlreadyLocked { .. }) => {
                return Err(format!(
                    "Prometheon started over '{}' meanwhile: quit it or run `prometheon stop` first; nothing was removed.",
                    data_dir.display()
                ));
            }
            // Nothing in a kept data folder is touched, so a lock that cannot be taken there
            // (read-only, another user's) is no reason to stop.
            Err(crate::lock::DirLockError::Io { .. }) if !removes_data => None,
            Err(err @ crate::lock::DirLockError::Io { .. }) => {
                return Err(format!(
                    "Cannot lock the data folder ({err}); nothing was removed."
                ));
            }
        }
    } else {
        None
    };
    let folder = removal.launcher.as_ref().map(|_| removal.dir.as_path());
    let note = remove_binary(&removal.exe, folder)?;
    let mut failed = Vec::new();
    // A file already gone counts as removed (letting the lock go removes its owner file).
    let mut remove = |path: &PathBuf| match remove_entry(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            failed.push(format!("  {}: {err}", path.display()));
        }
        Ok(()) | Err(_) => {}
    };
    let (early, late): (Vec<&PathBuf>, Vec<&PathBuf>) =
        removal.data.iter().partition(|path| !late_entry(path));
    removal.install.iter().chain(early).for_each(&mut remove);
    drop(lock);
    late.into_iter().for_each(&mut remove);
    if made_lock && removes_data {
        remove(&lock_path);
    }
    if removal.launcher.is_some() {
        let _ = std::fs::remove_dir(&removal.dir);
    }
    if removes_data {
        let _ = std::fs::remove_dir(data_dir);
    }
    let mut lines = if failed.is_empty() {
        vec!["Prometheon is uninstalled.".to_owned()]
    } else {
        failed.insert(0, "These could not be removed:".to_owned());
        failed.push("Everything else listed above is gone.".to_owned());
        failed
    };
    let done = lines.len() == 1;
    lines.extend(note);
    let text = lines.join("\n");
    if done { Ok(text) } else { Err(text) }
}

/// `uninstall`: removes the install, and with `remove_data` what Prometheon wrote in the data
/// folder. It lists everything first and asks; without a terminal it needs `yes`.
///
/// # Errors
/// Running over the data folder (before the question or after it), a data folder that is not
/// Prometheon's, not confirmed, or a removal failed (the error then says what is gone).
pub fn uninstall(data_dir: &Path, remove_data: bool, yes: bool) -> Result<String, String> {
    refuse_in_use(data_dir, "removed")?;
    let (exe, dir) = installed_binary()?;
    let removal = plan_removal(exe, dir, data_dir, remove_data)?;
    let mut lines = Vec::new();
    list(
        &mut lines,
        "This removes:",
        &[std::slice::from_ref(&removal.exe), &removal.install].concat(),
    );
    list(&mut lines, "and in the data folder:", &removal.data);
    list(
        &mut lines,
        "These are not Prometheon's and stay:",
        &removal.left,
    );
    if !remove_data {
        lines.push(format!(
            "Your data in '{}' is kept (add --remove-data to delete it).",
            data_dir.display()
        ));
    }
    lines.push("Workspaces keep their .prometheon folders.".to_owned());
    let _ = writeln!(std::io::stderr(), "{}", lines.join("\n"));
    confirm(yes)?;
    carry_out(&removal, data_dir)
}

/// Removes the staging folder on every way out of `update`.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Unpacks `archive` into `into` with the system `tar`, capturing what it prints. The path is
/// absolute, so GNU tar never reads a colon in it as `host:file`.
fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    let absolute = std::path::absolute(archive).map_err(io("Cannot read the archive's path"))?;
    let out = std::process::Command::new("tar")
        .arg("-xf")
        .arg(&absolute)
        .arg("-C")
        .arg(into)
        .stdin(Stdio::null())
        .output()
        .map_err(io("Cannot run tar; nothing was changed"))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(format!(
        "'{}' could not be unpacked ({}); nothing was changed.",
        archive.display(),
        said.lines().next().unwrap_or("tar failed").trim()
    ))
}

/// The version `program --version` reports, run with stdin closed and bounded in time.
async fn version_of(program: &Path) -> Option<String> {
    let mut command = tokio::process::Command::new(program);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(VERSION_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text.trim().strip_prefix(VERSION_PREFIX)?;
    (out.status.success() && version.starts_with(|c: char| c.is_ascii_digit()))
        .then(|| version.to_owned())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Swaps `new` in at `at`, the old one kept at `old`; on failure `at` is as it was.
fn swap_in(new: &Path, at: &Path, old: &Path) -> std::io::Result<()> {
    if exists(old) {
        remove_entry(old)?;
    }
    let had = exists(at);
    if had {
        std::fs::rename(at, old)?;
    }
    std::fs::rename(new, at).inspect_err(|_| {
        if had {
            let _ = std::fs::rename(old, at);
        }
    })
}

/// Puts `old` back at `at` after a later step failed.
fn roll_back(at: &Path, old: &Path) {
    if exists(old) {
        let _ = remove_entry(at);
        let _ = std::fs::rename(old, at);
    }
}

/// `update`: replaces this binary, and `ui/` when the archive holds one, from a release archive
/// on this computer; it never downloads. The new binary must run here and report a version. The
/// old binary and UI stay as `<name>.old` and `ui.old`; any failure puts both back.
///
/// # Errors
/// Running over `data_dir`, not a local archive, nothing runnable in it, a `ui/` beside the binary
/// that is not the installed one, or a swap failed (rolled back).
pub async fn update(archive: &Path, data_dir: &Path) -> Result<String, String> {
    let archive_owned = archive.to_path_buf();
    let data_dir_owned = data_dir.to_path_buf();
    let (exe, dir, staging, new_exe, name_display) = tokio::task::spawn_blocking(move || {
        if !archive_owned.is_file() {
            return Err(format!(
                "'{}' is not a file on this computer: `update` takes a downloaded release archive and never downloads one.",
                archive_owned.display()
            ));
        }
        refuse_in_use(&data_dir_owned, "changed")?;
        let (exe, dir) = installed_binary()?;
        let name = exe
            .file_name()
            .ok_or_else(|| "Cannot find this binary's name.".to_owned())?
            .to_os_string();
        let name_display = name.to_string_lossy().into_owned();
        let refuse =
            |why: String| format!("'{}' {why}; nothing was changed.", archive_owned.display());
        let staging = Staging(dir.join(STAGING_DIR));
        let _ = std::fs::remove_dir_all(&staging.0);
        std::fs::create_dir(&staging.0).map_err(io("Cannot unpack next to the binary"))?;
        unpack(&archive_owned, &staging.0)?;

        let new_exe = staging.0.join(&name);
        if !std::fs::symlink_metadata(&new_exe).is_ok_and(|meta| meta.is_file()) {
            return Err(refuse(format!("holds no `{name_display}`")));
        }
        make_executable(&new_exe).map_err(io("Cannot make the new binary executable"))?;
        Ok((exe, dir, staging, new_exe, name_display))
    })
    .await
    .map_err(|err| format!("Update preparation task failed: {err}"))??;

    let Some(version) = version_of(&new_exe).await else {
        let _ = tokio::task::spawn_blocking(move || drop(staging)).await;
        return Err(format!(
            "'{}' holds a `{name_display}` that does not run on this computer as Prometheon; nothing was changed.",
            archive.display()
        ));
    };

    let archive_owned = archive.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let _staging = staging;
        let refuse =
            |why: String| format!("'{}' {why}; nothing was changed.", archive_owned.display());
        let new_ui = _staging.0.join(UI_DIR_NAME);
        let new_ui = (!is_link(&new_ui) && new_ui.join("index.html").is_file()).then_some(new_ui);
        let ui = dir.join(UI_DIR_NAME);
        if new_ui.is_some() && exists(&ui) && !is_installed_ui(&ui) {
            return Err(refuse(format!(
                "has a UI, but '{}' is not the one Prometheon installed",
                ui.display()
            )));
        }

        // Only leftovers this command can prove are its own are replaced.
        let (old_exe, old_ui) = (exe.with_extension("old"), dir.join("ui.old"));
        let foreign_old = exists(&old_exe) && recorded_old(&exe, &dir).is_none();
        let foreign_ui = new_ui.is_some() && exists(&old_ui) && !is_installed_ui(&old_ui);
        if let Some(foreign) = [(foreign_old, &old_exe), (foreign_ui, &old_ui)]
            .into_iter()
            .find_map(|(foreign, path)| foreign.then_some(path))
        {
            return Err(refuse(format!(
                "would replace '{}', which no update of Prometheon kept: move it away first",
                foreign.display()
            )));
        }
        swap_in(&new_exe, &exe, &old_exe).map_err(io(
            "Cannot put the new binary in place; nothing was changed",
        ))?;
        if let Some(new_ui) = new_ui {
            let placed = std::fs::write(new_ui.join(UI_MANIFEST_FILE), MANIFEST_TEXT)
                .and_then(|()| swap_in(&new_ui, &ui, &old_ui));
            if let Err(err) = placed {
                roll_back(&exe, &old_exe);
                return Err(format!(
                    "Cannot put the new UI in place ({err}); the previous version is back."
                ));
            }
        }
        // The record is made anew, never written through a link planted in its place.
        if let Some(name) = old_exe.file_name() {
            let record = dir.join(OLD_RECORD_FILE);
            let _ = remove_entry(&record);
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&record)
                .and_then(|mut file| file.write_all(name.as_encoded_bytes()));
        }
        Ok(format!(
            "Updated to {version} from '{}'. Restart Prometheon to use it; the previous version is kept as '{}'.",
            archive_owned.display(),
            old_exe.display()
        ))
    })
    .await
    .map_err(|err| format!("Update swap task failed: {err}"))?
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{DaemonConfig, start_daemon_without_clis};

    /// A Prometheon that starts while `uninstall` waits for "yes" makes it refuse; the binary and
    /// the data folder stay.
    #[tokio::test]
    async fn a_daemon_started_during_the_question_stops_the_removal()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let (install, data) = (tmp.path().join("install"), tmp.path().join("data"));
        std::fs::create_dir_all(&install)?;
        let exe = install.join("prometheon");
        std::fs::write(&exe, "binary")?;
        let config = || DaemonConfig {
            data_dir: data.clone(),
            port: 0,
            ..DaemonConfig::default()
        };
        start_daemon_without_clis(config()).await?.shutdown().await;
        // The list is made and the question asked; then a daemon starts.
        let removal = plan_removal(exe.clone(), install, &data, true)?;
        assert!(removal.data.iter().any(|p| p.ends_with("state.db")));
        let daemon = start_daemon_without_clis(config()).await?;
        let refused = carry_out(&removal, &data);
        assert!(refused.is_err_and(|why| why.contains("meanwhile")));
        assert!(exe.is_file() && data.join("state.db").is_file());
        assert!(data_marker_path(&data).is_file());
        daemon.shutdown().await;
        Ok(())
    }
}
