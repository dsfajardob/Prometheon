#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    fs::Metadata,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use flow_contracts::FieldValidationError;
use tokio::{fs::OpenOptions, io::AsyncWriteExt, process::Command};

const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

/// Result of inspecting a local filesystem directory for Project workspace linking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderInspection {
    pub canonical_path: PathBuf,
    pub is_writable_on_disk: bool,
    pub git_branch: Option<String>,
}

/// Checks OS-level directory write permission metadata without touching the filesystem.
#[must_use]
pub fn is_metadata_writable(metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (metadata.permissions().mode() & 0o222) != 0
    }

    #[cfg(not(unix))]
    {
        !metadata.permissions().readonly()
    }
}

/// Parses a Git `HEAD` file body into an active branch name or short commit hash.
#[must_use]
pub fn parse_git_head_content(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
        let branch_trimmed = branch.trim();
        return if branch_trimmed.is_empty() {
            None
        } else {
            Some(branch_trimmed.to_owned())
        };
    }

    if let Some(other_ref) = trimmed.strip_prefix("ref:") {
        let ref_trimmed = other_ref.trim();
        return if ref_trimmed.is_empty() {
            None
        } else {
            Some(ref_trimmed.to_owned())
        };
    }

    let short_hash: String = trimmed.chars().take(7).collect();
    if short_hash.is_empty() {
        None
    } else {
        Some(short_hash)
    }
}

/// Lightweight Git branch detection for a single directory without spawning subprocesses
/// or walking ancestor directories.
pub async fn detect_git_branch_in_dir(entry_path: &Path) -> Option<String> {
    let dot_git = entry_path.join(".git");
    let Ok(dot_git_meta) = tokio::fs::metadata(&dot_git).await else {
        return None;
    };

    let head_path = if dot_git_meta.is_dir() {
        dot_git.join("HEAD")
    } else if dot_git_meta.is_file() {
        let Ok(dot_git_body) = tokio::fs::read_to_string(&dot_git).await else {
            return None;
        };
        let gitdir_raw = dot_git_body.trim().strip_prefix("gitdir:")?;
        let gitdir_trimmed = gitdir_raw.trim();
        if gitdir_trimmed.is_empty() {
            return None;
        }
        let gitdir = Path::new(gitdir_trimmed);
        if gitdir.is_absolute() {
            gitdir.join("HEAD")
        } else {
            entry_path.join(gitdir).join("HEAD")
        }
    } else {
        return None;
    };

    let Ok(head_body) = tokio::fs::read_to_string(&head_path).await else {
        return None;
    };
    parse_git_head_content(&head_body)
}

/// Detects the current Git branch for `dir` (walking ancestors for `.git`) using file reads only.
pub async fn detect_git_branch_readonly(dir: &Path) -> Option<String> {
    for ancestor in dir.ancestors() {
        if let Some(branch) = detect_git_branch_in_dir(ancestor).await {
            return Some(branch);
        }
    }
    None
}

async fn validate_directory_path(
    raw_path: &Path,
    field: &str,
) -> Result<(PathBuf, Metadata), FieldValidationError> {
    let is_blank = raw_path.as_os_str().is_empty()
        || raw_path.to_str().is_some_and(|text| text.trim().is_empty());
    if is_blank {
        return Err(FieldValidationError {
            field: field.to_owned(),
            code: "invalid_directory".to_owned(),
            message: "Folder path is required".to_owned(),
        });
    }

    let canonical_path =
        tokio::fs::canonicalize(raw_path)
            .await
            .map_err(|err| FieldValidationError {
                field: field.to_owned(),
                code: "invalid_directory".to_owned(),
                message: format!(
                    "Directory '{}' does not exist or cannot be accessed: {err}",
                    raw_path.display()
                ),
            })?;

    let metadata =
        tokio::fs::metadata(&canonical_path)
            .await
            .map_err(|err| FieldValidationError {
                field: field.to_owned(),
                code: "invalid_directory".to_owned(),
                message: format!(
                    "Cannot read metadata for directory '{}': {err}",
                    canonical_path.display()
                ),
            })?;

    if !metadata.is_dir() {
        return Err(FieldValidationError {
            field: field.to_owned(),
            code: "invalid_directory".to_owned(),
            message: format!("Path '{}' is not a directory", canonical_path.display()),
        });
    }

    Ok((canonical_path, metadata))
}

/// Canonicalizes `raw_path`, verifies it is a directory, probes write capability without
/// leaving any files behind, and detects its current Git branch (if inside a Git repository).
pub async fn inspect_folder(raw_path: &Path) -> Result<FolderInspection, FieldValidationError> {
    inspect_folder_for_field(raw_path, "root_path").await
}

/// Same as [`inspect_folder`], mapping validation errors to the specified request `field`.
pub async fn inspect_folder_for_field(
    raw_path: &Path,
    field: &str,
) -> Result<FolderInspection, FieldValidationError> {
    let (canonical_path, metadata) = validate_directory_path(raw_path, field).await?;
    let is_writable_on_disk = probe_directory_writable(&canonical_path, &metadata).await;
    let git_branch = detect_git_branch(&canonical_path).await;

    Ok(FolderInspection {
        canonical_path,
        is_writable_on_disk,
        git_branch,
    })
}

/// Read-only equivalent of [`inspect_folder_for_field`] for GET routes: writes no probe file
/// and spawns no subprocesses.
pub async fn inspect_folder_readonly_for_field(
    raw_path: &Path,
    field: &str,
) -> Result<FolderInspection, FieldValidationError> {
    let (canonical_path, metadata) = validate_directory_path(raw_path, field).await?;
    let is_writable_on_disk = is_metadata_writable(&metadata);
    let git_branch = detect_git_branch_readonly(&canonical_path).await;

    Ok(FolderInspection {
        canonical_path,
        is_writable_on_disk,
        git_branch,
    })
}

/// Read-only equivalent of [`probe_existing_folder_status`] for GET routes: writes no probe file
/// and spawns no subprocesses.
pub async fn read_existing_folder_status(path: &Path) -> (bool, Option<String>) {
    let Ok(metadata) = tokio::fs::metadata(path).await else {
        return (false, None);
    };
    if !metadata.is_dir() {
        return (false, None);
    }

    let is_writable = is_metadata_writable(&metadata);
    let git_branch = detect_git_branch_readonly(path).await;
    (is_writable, git_branch)
}

/// Refreshes live `(is_writable_on_disk, git_branch)` for an already-linked directory without
/// failing if the folder was deleted or made read-only after creation.
pub async fn probe_existing_folder_status(path: &Path) -> (bool, Option<String>) {
    let Ok(metadata) = tokio::fs::metadata(path).await else {
        return (false, None);
    };
    if !metadata.is_dir() {
        return (false, None);
    }

    let is_writable = probe_directory_writable(path, &metadata).await;
    let git_branch = detect_git_branch(path).await;
    (is_writable, git_branch)
}

/// Probes whether `dir` can be written to by the current OS user without leaving any files behind.
async fn probe_directory_writable(dir: &Path, metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (metadata.permissions().mode() & 0o222) == 0 {
            return false;
        }
    }

    #[cfg(not(unix))]
    {
        let _ = metadata;
    }

    let probe_path = dir.join(format!(".prometheon_write_probe_{}", uuid::Uuid::new_v4()));
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)
        .await
    {
        Ok(file) => {
            drop(file);
            if let Err(err) = tokio::fs::remove_file(&probe_path).await {
                tracing::warn!(
                    path = %probe_path.display(),
                    error = %err,
                    "failed to remove temporary write-probe file"
                );
            }
            true
        }
        Err(_) => false,
    }
}

/// Detects the current Git branch for `dir` via `git -C <dir> rev-parse --abbrev-ref HEAD`.
/// Returns `None` cleanly for non-Git directories or when `git` is unavailable.
pub async fn detect_git_branch(dir: &Path) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");

    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }

    let output = match tokio::time::timeout(GIT_PROBE_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(_)) | Err(_) => return None,
    };

    if !output.status.success() {
        return None;
    }

    let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Atomically writes `markdown` to `{root_path}/docs/product-spec.md`, creating `docs/` if needed
/// and staging through a sibling temp file before `rename`.
pub async fn atomic_write_spec_to_project(
    root_path: &Path,
    markdown: &str,
) -> Result<(PathBuf, u64), std::io::Error> {
    let docs_dir = root_path.join("docs");
    tokio::fs::create_dir_all(&docs_dir).await?;

    let dest_path = docs_dir.join("product-spec.md");
    let temp_path = docs_dir.join(format!(".product-spec.{}.tmp", uuid::Uuid::new_v4()));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .await?;

    if let Err(err) = file.write_all(markdown.as_bytes()).await {
        drop(file);
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(err);
    }

    if let Err(err) = file.sync_all().await {
        drop(file);
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(err);
    }

    drop(file);

    if let Err(err) = tokio::fs::rename(&temp_path, &dest_path).await {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(err);
    }

    let bytes_written = u64::try_from(markdown.len()).unwrap_or(u64::MAX);
    Ok((dest_path, bytes_written))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    async fn run_git(dir: &Path, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0");
        for key in ISOLATED_GIT_ENV_KEYS {
            cmd.env_remove(key);
        }
        let output = cmd.output().await?;
        if !output.status.success() {
            return Err(format!(
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        Ok(())
    }

    #[tokio::test]
    async fn inspect_writable_non_git_dir_leaves_zero_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let inspected = inspect_folder(tmp.path())
            .await
            .map_err(|err| err.message)?;

        assert_eq!(inspected.canonical_path, tokio::fs::canonicalize(tmp.path()).await?);
        assert!(inspected.is_writable_on_disk);
        assert_eq!(inspected.git_branch, None);

        let entries: Vec<_> = std::fs::read_dir(tmp.path())?.collect();
        assert!(entries.is_empty(), "write probe must leave zero files behind");
        Ok(())
    }

    #[tokio::test]
    async fn inspect_git_dir_detects_active_branch() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        run_git(tmp.path(), &["init"]).await?;
        run_git(tmp.path(), &["checkout", "-B", "feat/spec-002-probe"]).await?;
        tokio::fs::write(tmp.path().join("README.md"), "# Probe\n").await?;
        run_git(tmp.path(), &["add", "-A"]).await?;
        run_git(
            tmp.path(),
            &[
                "-c",
                "user.name=Prometheon Test",
                "-c",
                "user.email=test@prometheon.local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--no-verify",
                "-m",
                "init",
            ],
        )
        .await?;

        let inspected = inspect_folder(tmp.path())
            .await
            .map_err(|err| err.message)?;
        assert!(inspected.is_writable_on_disk);
        assert_eq!(inspected.git_branch.as_deref(), Some("feat/spec-002-probe"));
        Ok(())
    }

    #[tokio::test]
    async fn inspect_rejects_missing_path_and_regular_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let missing = tmp.path().join("does-not-exist");
        let missing_err = inspect_folder(&missing)
            .await
            .err()
            .ok_or("expected missing directory to fail")?;
        assert_eq!(missing_err.field, "root_path");
        assert_eq!(missing_err.code, "invalid_directory");

        let file_path = tmp.path().join("plain.txt");
        tokio::fs::write(&file_path, "hello").await?;
        let file_err = inspect_folder_for_field(&file_path, "linked_folders.0.path")
            .await
            .err()
            .ok_or("expected regular file to fail")?;
        assert_eq!(file_err.field, "linked_folders.0.path");
        assert_eq!(file_err.code, "invalid_directory");
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn inspect_detects_read_only_directory_without_error()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new()?;
        let ro_dir = tmp.path().join("readonly");
        tokio::fs::create_dir_all(&ro_dir).await?;
        std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555))?;

        let inspected_res = inspect_folder(&ro_dir).await;
        // Restore permissions before assertions so TempDir cleanup always succeeds.
        std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o755))?;

        let inspected = inspected_res.map_err(|err| err.message)?;
        assert!(!inspected.is_writable_on_disk);
        assert_eq!(inspected.git_branch, None);
        Ok(())
    }

    #[tokio::test]
    async fn atomic_write_spec_creates_docs_and_replaces_atomically()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let (path1, bytes1) = atomic_write_spec_to_project(tmp.path(), "# Spec v1\n").await?;
        assert_eq!(path1, tmp.path().join("docs").join("product-spec.md"));
        assert_eq!(bytes1, 10);
        assert_eq!(tokio::fs::read_to_string(&path1).await?, "# Spec v1\n");

        let (path2, bytes2) =
            atomic_write_spec_to_project(tmp.path(), "# Spec v2\nUpdated body.\n").await?;
        assert_eq!(path2, path1);
        assert_eq!(bytes2, 24);
        assert_eq!(
            tokio::fs::read_to_string(&path2).await?,
            "# Spec v2\nUpdated body.\n"
        );

        let docs_entries: Vec<_> = std::fs::read_dir(tmp.path().join("docs"))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(docs_entries.len(), 1, "no temporary files should remain in docs/");
        Ok(())
    }
}
