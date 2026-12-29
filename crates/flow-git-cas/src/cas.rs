use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use flow_contracts::{
    AssetHandle, AssetKind, AssetStore, Blake3Hash, ContractError, ContractResult, NodeId,
    traits::StoredBlob,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::debug;

const STREAM_BUFFER_BYTES: usize = 64 * 1024;
const HASH_OFFLOAD_THRESHOLD_BYTES: usize = 256 * 1024;
static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

/// Pure validation helper ensuring a `Blake3Hash` is exactly 64 lowercase ASCII hex characters.
///
/// Rejecting any other characters or lengths prevents path traversal when constructing CAS paths.
pub fn validate_blake3_hash(hash: &Blake3Hash) -> ContractResult<&str> {
    let raw = hash.as_str();
    if raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(raw)
    } else {
        Err(ContractError::InvalidInput(format!(
            "invalid BLAKE3 hash: expected 64 lowercase ASCII hex characters (got length {})",
            raw.len()
        )))
    }
}

/// Pure helper computing the relative sharded path `{h[0..2]}/{h[2..4]}/{hash}` for a validated hash.
fn sharded_blob_path(blobs_dir: &Path, hash: &Blake3Hash) -> ContractResult<PathBuf> {
    let valid = validate_blake3_hash(hash)?;
    let prefix_a = valid
        .get(0..2)
        .ok_or_else(|| ContractError::InvalidInput("BLAKE3 hash too short".to_owned()))?;
    let prefix_b = valid
        .get(2..4)
        .ok_or_else(|| ContractError::InvalidInput("BLAKE3 hash too short".to_owned()))?;
    Ok(blobs_dir.join(prefix_a).join(prefix_b).join(valid))
}

/// The hash `path` holds when it is a blob's own place in `blobs_dir`, else `None`.
fn blob_hash_at(blobs_dir: &Path, path: &Path) -> Option<Blake3Hash> {
    let hash = Blake3Hash::new(path.file_name()?.to_str()?.to_owned());
    let place = sharded_blob_path(blobs_dir, &hash).ok()?;
    (place == path).then_some(hash)
}

fn utc_ms(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Pure helper extracting a safe fallback filename from a source path.
fn extract_filename(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map_or_else(|| "blob".to_owned(), str::to_owned)
}

/// Filesystem-backed Content-Addressed Storage (CAS) using BLAKE3 digests and CoW materialization.
#[derive(Clone, Debug)]
pub struct FsAssetStore {
    root_dir: PathBuf,
}

impl FsAssetStore {
    /// Creates a new `FsAssetStore` rooted directly at `assets_dir` (for example,
    /// `WorkspacePaths::of(workspace_root).assets`, i.e. `<workspace>/.prometheon/assets`).
    ///
    /// Blobs are stored under `{assets_dir}/blobs/{h[0..2]}/{h[2..4]}/{hash}` and temporary
    /// staging files under `{assets_dir}/tmp/`.
    #[must_use]
    pub fn new(assets_dir: impl AsRef<Path>) -> Self {
        Self {
            root_dir: assets_dir.as_ref().to_path_buf(),
        }
    }

    /// Returns the asset store root directory (e.g., `<workspace>/.prometheon/assets`).
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn blobs_dir(&self) -> PathBuf {
        self.root_dir.join("blobs")
    }

    fn tmp_dir(&self) -> PathBuf {
        self.root_dir.join("tmp")
    }

    fn next_staging_path(&self) -> PathBuf {
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos());
        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        self.tmp_dir()
            .join(format!("stage-{pid}-{nanos}-{seq}.tmp"))
    }

    fn is_staging_file_name(name: &str) -> bool {
        name.starts_with("stage-") && name.ends_with(".tmp")
    }

    /// Returns `true` when `assets/tmp/` holds at least one regular `stage-*.tmp` file older than
    /// `grace_ms` at `now_utc_ms` (strictly read-only).
    pub async fn has_stale_staging(&self, now_utc_ms: i64, grace_ms: i64) -> ContractResult<bool> {
        let mut entries = match tokio::fs::read_dir(self.tmp_dir()).await {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(ContractError::Io(err)),
        };
        while let Some(entry) = entries.next_entry().await? {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !Self::is_staging_file_name(&name) {
                continue;
            }
            let Ok(meta) = tokio::fs::symlink_metadata(entry.path()).await else {
                continue;
            };
            if meta.file_type().is_file()
                && let Ok(modified) = meta.modified()
                && now_utc_ms.saturating_sub(utc_ms(modified)) >= grace_ms
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Removes orphaned `assets/tmp/stage-*.tmp` regular files whose modification time is at least
    /// `grace_ms` older than `now_utc_ms`. Never follows symlinks or deletes fresh staging files.
    pub async fn sweep_stale_staging(
        &self,
        now_utc_ms: i64,
        grace_ms: i64,
    ) -> ContractResult<usize> {
        let mut entries = match tokio::fs::read_dir(self.tmp_dir()).await {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(ContractError::Io(err)),
        };
        let mut removed = 0_usize;
        while let Some(entry) = entries.next_entry().await? {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !Self::is_staging_file_name(&name) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = tokio::fs::symlink_metadata(&path).await else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if now_utc_ms.saturating_sub(utc_ms(modified)) >= grace_ms {
                cleanup_file_force(&path).await;
                if !tokio::fs::try_exists(&path).await.unwrap_or(true) {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    /// Copies `source` into a staging file while hashing it and installs it as a blob; with a
    /// `limit`, the copy stops with an error once more than `limit` bytes were read.
    async fn store_stream(
        &self,
        mut source: tokio::fs::File,
        limit: Option<u64>,
    ) -> ContractResult<(Blake3Hash, u64)> {
        tokio::fs::create_dir_all(self.tmp_dir()).await?;

        let staging_path = self.next_staging_path();
        let mut staging = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging_path)
            .await?;

        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0_u8; STREAM_BUFFER_BYTES];
        let mut size_bytes: u64 = 0;

        let stream_result: ContractResult<()> = async {
            loop {
                let bytes_read = source.read(&mut buf).await?;
                if bytes_read == 0 {
                    break;
                }
                let chunk = buf
                    .get(..bytes_read)
                    .ok_or_else(|| ContractError::Cas("read length exceeded buffer".to_owned()))?;
                let delta = u64::try_from(bytes_read)
                    .map_err(|e| ContractError::Cas(format!("size conversion overflow: {e}")))?;
                size_bytes = size_bytes.saturating_add(delta);
                if let Some(max) = limit
                    && size_bytes > max
                {
                    return Err(ContractError::InvalidInput(format!(
                        "the file grew past the limit of {max} bytes while it was read"
                    )));
                }
                hasher.update(chunk);
                staging.write_all(chunk).await?;
            }
            staging.flush().await?;
            staging.sync_all().await?;
            Ok(())
        }
        .await;

        drop(staging);

        if let Err(err) = stream_result {
            cleanup_file_force(&staging_path).await;
            return Err(err);
        }

        let hash = Blake3Hash::new(hasher.finalize().to_hex().to_string());
        self.install_staging_blob(&staging_path, &hash).await?;
        Ok((hash, size_bytes))
    }

    async fn install_staging_blob(
        &self,
        staging_path: &Path,
        hash: &Blake3Hash,
    ) -> ContractResult<()> {
        let final_path = sharded_blob_path(&self.blobs_dir(), hash)?;

        if tokio::fs::try_exists(&final_path).await? {
            cleanup_file_force(staging_path).await;
            touch_blob(&final_path).await;
            return Ok(());
        }

        if let Err(err) = set_blob_readonly(staging_path).await {
            cleanup_file_force(staging_path).await;
            return Err(err);
        }

        if let Some(parent) = final_path.parent()
            && let Err(err) = tokio::fs::create_dir_all(parent).await
        {
            cleanup_file_force(staging_path).await;
            return Err(ContractError::Io(err));
        }

        match tokio::fs::rename(staging_path, &final_path).await {
            Ok(()) => {
                debug!(hash = %hash, path = %final_path.display(), "installed immutable CAS blob");
                Ok(())
            }
            Err(err) => {
                let already_present = err.kind() == std::io::ErrorKind::AlreadyExists
                    || tokio::fs::try_exists(&final_path).await.unwrap_or(false);
                cleanup_file_force(staging_path).await;
                if already_present {
                    touch_blob(&final_path).await;
                    Ok(())
                } else {
                    Err(ContractError::Io(err))
                }
            }
        }
    }
}

/// A blob stored again counts as written now, so a blob sweep's grace starts over and a blob
/// just reused is never removed before its new reference is recorded (RETENTION-05). Only a
/// plain file is touched; a blob that cannot be touched keeps its time.
async fn touch_blob(path: &Path) {
    let path = path.to_path_buf();
    let touched = tokio::task::spawn_blocking(move || {
        if !std::fs::symlink_metadata(&path)?.file_type().is_file() {
            return Ok(());
        }
        let mut open = std::fs::OpenOptions::new();
        // A blob is read-only: Windows needs the right to change its times, Unix the owner.
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::access_mode(&mut open, 0x0100);
        #[cfg(not(windows))]
        open.read(true);
        open.open(&path)?.set_modified(SystemTime::now())
    })
    .await;
    if !matches!(touched, Ok(Ok(()))) {
        tracing::warn!(?touched, "a stored-again blob keeps its old time");
    }
}

/// The file opened is a plain file of the size seen, and on Unix the very file seen (same device
/// and inode), so a link put in its place between the look and the open is never read.
fn is_same_plain_file(seen: &std::fs::Metadata, opened: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::MetadataExt;
        seen.dev() == opened.dev() && seen.ino() == opened.ino()
    };
    #[cfg(not(unix))]
    let same = true;
    same && opened.is_file() && opened.len() == seen.len()
}

#[cfg(unix)]
async fn set_blob_readonly(path: &Path) -> ContractResult<()> {
    use std::os::unix::fs::PermissionsExt;
    let perms = std::fs::Permissions::from_mode(0o444);
    tokio::fs::set_permissions(path, perms).await?;
    Ok(())
}

#[cfg(not(unix))]
async fn set_blob_readonly(path: &Path) -> ContractResult<()> {
    let mut perms = tokio::fs::metadata(path).await?.permissions();
    perms.set_readonly(true);
    tokio::fs::set_permissions(path, perms).await?;
    Ok(())
}

#[cfg(unix)]
async fn set_file_writable(path: &Path) -> ContractResult<()> {
    use std::os::unix::fs::PermissionsExt;
    let perms = std::fs::Permissions::from_mode(0o644);
    tokio::fs::set_permissions(path, perms).await?;
    Ok(())
}

#[cfg(not(unix))]
async fn set_file_writable(path: &Path) -> ContractResult<()> {
    let mut perms = tokio::fs::metadata(path).await?.permissions();
    perms.set_readonly(false);
    tokio::fs::set_permissions(path, perms).await?;
    Ok(())
}

async fn cleanup_file_force(path: &Path) {
    if let Ok(meta) = tokio::fs::symlink_metadata(path).await {
        if !meta.file_type().is_symlink() {
            let _ = set_file_writable(path).await;
        }
        let _ = tokio::fs::remove_file(path).await;
    }
}

#[async_trait]
impl AssetStore for FsAssetStore {
    async fn put_file(
        &self,
        path: &Path,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        let source = tokio::fs::File::open(path).await?;
        let (hash, size_bytes) = self.store_stream(source, None).await?;
        Ok(AssetHandle {
            hash,
            kind,
            mime: mime.to_owned(),
            size_bytes,
            filename: extract_filename(path),
            producer_node: producer.clone(),
        })
    }

    /// Looks at `source_path` once without following a link, opens it once, keeps the open
    /// file only when it is that same plain file, and stops the copy past `max_bytes`.
    async fn put_file_bounded(
        &self,
        source_path: &Path,
        max_bytes: u64,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        let seen = tokio::fs::symlink_metadata(source_path).await?;
        if !seen.file_type().is_file() {
            return Err(ContractError::InvalidInput(format!(
                "'{}' is not a plain file",
                source_path.display()
            )));
        }
        if seen.len() > max_bytes {
            return Err(ContractError::InvalidInput(format!(
                "'{}' has {} bytes, more than the limit of {max_bytes}",
                source_path.display(),
                seen.len()
            )));
        }
        let source = tokio::fs::File::open(source_path).await?;
        if !is_same_plain_file(&seen, &source.metadata().await?) {
            return Err(ContractError::InvalidInput(format!(
                "'{}' changed while it was opened",
                source_path.display()
            )));
        }
        let (hash, size_bytes) = self.store_stream(source, Some(max_bytes)).await?;
        Ok(AssetHandle {
            hash,
            kind,
            mime: mime.to_owned(),
            size_bytes,
            filename: extract_filename(source_path),
            producer_node: producer.clone(),
        })
    }

    async fn put_bytes(
        &self,
        bytes: &[u8],
        filename: &str,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        let digest = if bytes.len() > HASH_OFFLOAD_THRESHOLD_BYTES {
            let owned = bytes.to_vec();
            tokio::task::spawn_blocking(move || blake3::hash(&owned))
                .await
                .map_err(|err| ContractError::Cas(format!("blake3 hash task failed: {err}")))?
        } else {
            blake3::hash(bytes)
        };
        let hash = Blake3Hash::new(digest.to_hex().to_string());
        let size_bytes = u64::try_from(bytes.len())
            .map_err(|e| ContractError::Cas(format!("size conversion overflow: {e}")))?;
        let final_path = sharded_blob_path(&self.blobs_dir(), &hash)?;

        if tokio::fs::try_exists(&final_path).await? {
            touch_blob(&final_path).await;
        } else {
            tokio::fs::create_dir_all(self.tmp_dir()).await?;
            let staging_path = self.next_staging_path();
            let mut staging = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staging_path)
                .await?;

            let write_result: ContractResult<()> = async {
                staging.write_all(bytes).await?;
                staging.flush().await?;
                staging.sync_all().await?;
                Ok(())
            }
            .await;

            drop(staging);

            if let Err(err) = write_result {
                cleanup_file_force(&staging_path).await;
                return Err(err);
            }

            self.install_staging_blob(&staging_path, &hash).await?;
        }

        let clean_name = if filename.is_empty() {
            "blob".to_owned()
        } else {
            filename.to_owned()
        };

        Ok(AssetHandle {
            hash,
            kind,
            mime: mime.to_owned(),
            size_bytes,
            filename: clean_name,
            producer_node: producer.clone(),
        })
    }

    async fn open_read(&self, hash: &Blake3Hash) -> ContractResult<tokio::fs::File> {
        let valid = validate_blake3_hash(hash)?;
        let path = sharded_blob_path(&self.blobs_dir(), hash)?;
        tokio::fs::File::open(&path).await.map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ContractError::Cas(format!("asset blob not found: {valid}"))
            } else {
                ContractError::Io(err)
            }
        })
    }

    fn blob_path(&self, hash: &Blake3Hash) -> ContractResult<PathBuf> {
        let valid = validate_blake3_hash(hash)?;
        let path = sharded_blob_path(&self.blobs_dir(), hash)?;
        if !path.is_file() {
            return Err(ContractError::Cas(format!("asset blob not found: {valid}")));
        }
        Ok(path)
    }

    async fn materialize(&self, hash: &Blake3Hash, dest_path: &Path) -> ContractResult<()> {
        let valid = validate_blake3_hash(hash)?;
        let blob = sharded_blob_path(&self.blobs_dir(), hash)?;
        let meta = tokio::fs::metadata(&blob).await.map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ContractError::Cas(format!("asset blob not found: {valid}"))
            } else {
                ContractError::Io(err)
            }
        })?;
        if !meta.is_file() {
            return Err(ContractError::Cas(format!(
                "asset blob path is not a regular file: {valid}"
            )));
        }

        if let Some(parent) = dest_path.parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent).await?;
        }

        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos());
        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_dst = dest_path.with_file_name(format!(".materialize-{pid}-{nanos}-{seq}.tmp"));

        let src = blob;
        let dst = dest_path.to_path_buf();
        let tmp = tmp_dst.clone();
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let result = (|| -> std::io::Result<()> {
                let _ = reflink_copy::reflink_or_copy(&src, &tmp)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
                }
                #[cfg(not(unix))]
                {
                    let mut perms = std::fs::metadata(&tmp)?.permissions();
                    perms.set_readonly(false);
                    std::fs::set_permissions(&tmp, perms)?;
                }
                // Open with write access so Windows `FlushFileBuffers` (`sync_all`) succeeds
                // without `ERROR_ACCESS_DENIED` (no create/truncate; `&tmp` was just made writable).
                let file = std::fs::OpenOptions::new().write(true).open(&tmp)?;
                file.sync_all()?;
                drop(file);
                match std::fs::rename(&tmp, &dst) {
                    Ok(()) => {}
                    #[cfg(windows)]
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::AlreadyExists
                                | std::io::ErrorKind::PermissionDenied
                        ) =>
                    {
                        if let Ok(existing) = std::fs::symlink_metadata(&dst)
                            && !existing.file_type().is_symlink()
                        {
                            let mut perms = existing.permissions();
                            perms.set_readonly(false);
                            let _ = std::fs::set_permissions(&dst, perms);
                        }
                        std::fs::remove_file(&dst)?;
                        std::fs::rename(&tmp, &dst)?;
                    }
                    Err(err) => return Err(err),
                }
                #[cfg(unix)]
                if let Some(parent) = dst.parent()
                    && !parent.as_os_str().is_empty()
                    && let Ok(dir) = std::fs::File::open(parent)
                {
                    let _ = dir.sync_all();
                }
                Ok(())
            })();
            if result.is_err() {
                if let Ok(meta) = std::fs::symlink_metadata(&tmp)
                    && !meta.file_type().is_symlink()
                {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ =
                            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644));
                    }
                    #[cfg(not(unix))]
                    {
                        let mut perms = meta.permissions();
                        perms.set_readonly(false);
                        let _ = std::fs::set_permissions(&tmp, perms);
                    }
                }
                let _ = std::fs::remove_file(&tmp);
            }
            result
        })
        .await
        .map_err(|err| ContractError::Cas(format!("materialize join error: {err}")))??;

        Ok(())
    }

    /// Walks only the two shard levels under `blobs/`, never into a linked folder, and keeps a
    /// plain file only where its name is a hash that belongs at that place.
    async fn list_blobs(&self) -> ContractResult<Vec<StoredBlob>> {
        let blobs_dir = self.blobs_dir();
        let mut found = Vec::new();
        let mut dirs = vec![(blobs_dir.clone(), 0_u8)];
        while let Some((dir, depth)) = dirs.pop() {
            let mut entries = match tokio::fs::read_dir(&dir).await {
                Ok(entries) => entries,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(ContractError::Io(err)),
            };
            while let Some(entry) = entries.next_entry().await? {
                let path = entry.path();
                // Gone since the folder was read: a blob deleted meanwhile.
                let Ok(meta) = tokio::fs::symlink_metadata(&path).await else {
                    continue;
                };
                if depth < 2 && meta.is_dir() {
                    dirs.push((path, depth + 1));
                } else if depth == 2
                    && meta.is_file()
                    && let Some(hash) = blob_hash_at(&blobs_dir, &path)
                {
                    found.push(StoredBlob {
                        hash,
                        size_bytes: meta.len(),
                        modified_at_utc_ms: utc_ms(meta.modified()?),
                    });
                }
            }
        }
        found.sort_by(|a, b| a.hash.as_str().cmp(b.hash.as_str()));
        Ok(found)
    }

    /// Unlinks the blob's file once its shard folders prove to be real folders of the store and
    /// the file a plain file; the read-only bit is cleared first where the OS refuses to unlink
    /// a read-only file (Windows).
    async fn delete_blob(&self, hash: &Blake3Hash) -> ContractResult<bool> {
        let path = sharded_blob_path(&self.blobs_dir(), hash)?;
        let refused = || {
            ContractError::InvalidInput(format!(
                "'{}' is not a plain blob file inside the asset store; nothing was deleted",
                path.display()
            ))
        };
        let real = |dir: PathBuf| async move {
            match tokio::fs::canonicalize(dir).await {
                Ok(real) => Ok(Some(real)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(ContractError::Io(err)),
            }
        };
        let shard = path.parent().map(Path::to_path_buf).ok_or_else(refused)?;
        let (Some(blobs_real), Some(shard_real)) =
            (real(self.blobs_dir()).await?, real(shard).await?)
        else {
            return Ok(false);
        };
        let expected = sharded_blob_path(&blobs_real, hash)?;
        if expected.parent() != Some(shard_real.as_path()) {
            return Err(refused());
        }
        let meta = match tokio::fs::symlink_metadata(&path).await {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(ContractError::Io(err)),
        };
        if !meta.file_type().is_file() {
            return Err(refused());
        }
        #[cfg(not(unix))]
        set_file_writable(&path).await?;
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(ContractError::Io(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    async fn blob_count(store: &FsAssetStore) -> usize {
        let mut count = 0;
        let mut dirs = vec![store.blobs_dir(), store.tmp_dir()];
        while let Some(dir) = dirs.pop() {
            let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
                continue;
            };
            while let Ok(Some(entry)) = entries.next_entry().await {
                match entry.file_type().await {
                    Ok(kind) if kind.is_dir() => dirs.push(entry.path()),
                    Ok(_) => count += 1,
                    Err(_) => {}
                }
            }
        }
        count
    }

    #[tokio::test]
    async fn put_file_bounded_keeps_only_a_plain_file_within_the_limit() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let store = FsAssetStore::new(dir.path().join("assets"));
        let file = dir.path().join("hero.png");
        let bytes = b"ten bytes!";
        tokio::fs::write(&file, bytes).await?;
        tokio::fs::create_dir(dir.path().join("folder")).await?;
        let mut cases = vec![
            (file.clone(), 10, true),
            (file.clone(), 9, false),
            (dir.path().join("folder"), 10, false),
            (dir.path().join("missing.png"), 10, false),
        ];
        #[cfg(unix)]
        {
            let link = dir.path().join("link.png");
            std::os::unix::fs::symlink(&file, &link)?;
            cases.push((link, 10, false));
        }
        let node = NodeId::from("artist");
        for (path, max_bytes, kept) in &cases {
            let put = store
                .put_file_bounded(path, *max_bytes, AssetKind::Image, "image/png", &node)
                .await;
            assert_eq!(put.is_ok(), *kept, "{} at {max_bytes}", path.display());
            if let Ok(handle) = put {
                assert_eq!(handle.hash.as_str(), blake3::hash(bytes).to_hex().as_str());
                assert_eq!(
                    (handle.size_bytes, handle.filename.as_str()),
                    (10, "hero.png")
                );
                assert_eq!(
                    tokio::fs::read(store.blob_path(&handle.hash)?).await?,
                    bytes
                );
            }
        }
        assert_eq!(blob_count(&store).await, 1, "a refused file leaves nothing");

        // `put_file` behaves as before: the same blob, and it still reads through a link.
        let plain = store
            .put_file(&file, AssetKind::Image, "image/png", &node)
            .await?;
        assert_eq!(plain.hash.as_str(), blake3::hash(bytes).to_hex().as_str());
        #[cfg(unix)]
        {
            let linked = store
                .put_file(
                    &dir.path().join("link.png"),
                    AssetKind::Image,
                    "image/png",
                    &node,
                )
                .await?;
            assert_eq!(
                (linked.hash, linked.filename.as_str()),
                (plain.hash, "link.png")
            );
        }
        assert_eq!(blob_count(&store).await, 1);
        Ok(())
    }

    #[tokio::test]
    async fn a_copy_stops_with_an_error_once_it_passes_the_limit() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let store = FsAssetStore::new(dir.path().join("assets"));
        let file = dir.path().join("grown.bin");
        tokio::fs::write(&file, vec![7_u8; STREAM_BUFFER_BYTES + 5]).await?;
        let limit = u64::try_from(STREAM_BUFFER_BYTES)?;
        for (limit, kept) in [(Some(limit), false), (Some(limit + 5), true), (None, true)] {
            let source = tokio::fs::File::open(&file).await?;
            let stored = store.store_stream(source, limit).await;
            assert_eq!(stored.is_ok(), kept, "limit {limit:?}");
        }
        assert_eq!(
            blob_count(&store).await,
            1,
            "the stopped copy left no staging file"
        );
        Ok(())
    }

    #[tokio::test]
    async fn materialize_replaces_existing_file_atomically_and_leaves_no_temp_files() -> TestResult
    {
        let dir = tempfile::TempDir::new()?;
        let store = FsAssetStore::new(dir.path().join("assets"));
        let node = NodeId::from("mat");
        let payload = vec![0x5a_u8; HASH_OFFLOAD_THRESHOLD_BYTES + 4096];
        let handle = store
            .put_bytes(
                &payload,
                "large.bin",
                AssetKind::Log,
                "application/octet-stream",
                &node,
            )
            .await?;
        let out_dir = dir.path().join("out");
        tokio::fs::create_dir_all(&out_dir).await?;
        let dest = out_dir.join("target.bin");
        tokio::fs::write(&dest, b"previous-contents").await?;

        store.materialize(&handle.hash, &dest).await?;
        assert_eq!(tokio::fs::read(&dest).await?, payload);
        let leftovers: Vec<_> = std::fs::read_dir(&out_dir)?
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "leftover materialize temps: {leftovers:?}"
        );

        // Missing hash must leave existing destination untouched.
        let missing = Blake3Hash::new("0".repeat(64));
        assert!(store.materialize(&missing, &dest).await.is_err());
        assert_eq!(tokio::fs::read(&dest).await?, payload);
        Ok(())
    }

    #[tokio::test]
    async fn sweep_stale_staging_removes_only_expired_staging_files() -> TestResult {
        let dir = tempfile::TempDir::new()?;
        let store = FsAssetStore::new(dir.path().join("assets"));
        let tmp_dir = store.tmp_dir();
        tokio::fs::create_dir_all(&tmp_dir).await?;

        let stale = tmp_dir.join("stage-1-1-0.tmp");
        let fresh = tmp_dir.join("stage-1-2-1.tmp");
        let unrelated = tmp_dir.join("keep.txt");
        tokio::fs::write(&stale, b"stale").await?;
        tokio::fs::write(&fresh, b"fresh").await?;
        tokio::fs::write(&unrelated, b"keep").await?;

        let two_hours = std::time::Duration::from_hours(2);
        let old_time = SystemTime::now()
            .checked_sub(two_hours)
            .unwrap_or(UNIX_EPOCH);
        std::fs::File::open(&stale)?.set_modified(old_time)?;

        let now = utc_ms(SystemTime::now());
        let grace = 3_600_000_i64;
        assert!(store.has_stale_staging(now, grace).await?);
        let removed = store.sweep_stale_staging(now, grace).await?;
        assert_eq!(removed, 1);
        assert!(!stale.exists(), "expired staging file must be removed");
        assert!(fresh.exists(), "fresh staging file must stay");
        assert!(unrelated.exists(), "unrelated file must stay");
        assert!(!store.has_stale_staging(now, grace).await?);
        Ok(())
    }
}
