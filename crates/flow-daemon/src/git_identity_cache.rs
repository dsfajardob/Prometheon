//! The Git commit identities the daemon has read, kept in memory only (IDENTITY-02): never
//! written to disk, to `FLOW_DATA_DIR` or to a workspace store. The global identity is read
//! once before the daemon serves; a reading older than [`MAX_AGE`] is read again when asked
//! for, and a folder is read again when it is linked and on `POST /api/git/identity/read`.
//! Values come from IDENTITY-01's probe ([`DeliveryDriver::identity`]); the app never writes
//! Git config.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, DeliveryDriver, FolderAccessMode, GitIdentity,
    GitIdentityReading, LinkedFolder, MissingGitIdentity, SessionId, session_runtime::SessionEvent,
};
use flow_engine::{differs_from_global, missing_git_identity};
use flow_git_cas::GitDeliveryDriver;
use tokio::time::Instant;

/// How long a reading is used before it is read again.
pub const MAX_AGE: Duration = Duration::from_secs(60);
/// The longest one identity read may take; dropping it kills its git process.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Reads identities from Git. The daemon uses [`GitDeliveryDriver`]; tests use fixed readings.
#[async_trait]
pub trait IdentityProbe: Send + Sync {
    async fn global(&self) -> ContractResult<Option<GitIdentityReading>>;
    async fn folder(&self, repo: &Path) -> ContractResult<Option<GitIdentityReading>>;
}

#[async_trait]
impl IdentityProbe for GitDeliveryDriver {
    async fn global(&self) -> ContractResult<Option<GitIdentityReading>> {
        self.global_identity().await
    }

    async fn folder(&self, repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
        self.identity(repo).await
    }
}

/// A reading as the cache has it; `stale` when it could not be read again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedReading {
    pub reading: Option<GitIdentityReading>,
    pub stale: bool,
}

/// What a merge commits as, read fresh, and the notice to emit when it is not who the
/// session started as in that folder.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeIdentity {
    /// The caller attributes the merge to it and keeps `merged_as.source` with the delivery.
    pub merged_as: GitIdentityReading,
    /// `SessionEvent::GitIdentityChanged`, when the identity differs from `started_as`.
    pub changed: Option<SessionEvent>,
}

#[derive(Clone)]
struct Entry {
    reading: Option<GitIdentityReading>,
    read_at: Instant,
}

#[derive(Default)]
struct Inner {
    global: Option<Entry>,
    folders: HashMap<PathBuf, Entry>,
    /// Who each session started as, per linked folder.
    started_as: HashMap<(SessionId, String), GitIdentity>,
}

#[derive(Clone)]
pub struct GitIdentityCache {
    probe: Arc<dyn IdentityProbe>,
    inner: Arc<Mutex<Inner>>,
    max_age: Duration,
}

/// Whether a session can write and commit in this folder.
fn writable_git(folder: &LinkedFolder) -> bool {
    folder.access == FolderAccessMode::ReadWrite
        && folder.is_writable_on_disk
        && folder.is_git_repo == Some(true)
}

/// Single-quoted for a POSIX shell.
fn shell_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', r"'\''"))
}

/// The commands to copy into a terminal; the app never runs them.
fn copyable_commands(path: &Path) -> Vec<String> {
    let dir = shell_quote(&path.display().to_string());
    vec![
        format!("git -C {dir} config user.name '<your name>'"),
        format!("git -C {dir} config user.email '<your email>'"),
    ]
}

impl GitIdentityCache {
    /// Reads the global identity before returning, so the first request finds it.
    pub async fn boot(probe: Arc<dyn IdentityProbe>) -> Self {
        let cache = Self {
            probe,
            inner: Arc::default(),
            max_age: MAX_AGE,
        };
        if let Err(err) = cache.refresh(None).await {
            tracing::warn!(error = %err, "the global Git identity could not be read");
        }
        cache
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn probe(&self, repo: Option<&Path>) -> ContractResult<Option<GitIdentityReading>> {
        let read = async {
            match repo {
                Some(repo) => self.probe.folder(repo).await,
                None => self.probe.global().await,
            }
        };
        tokio::time::timeout(READ_TIMEOUT, read)
            .await
            .map_err(|_| ContractError::Git("reading the Git identity took too long".to_owned()))?
    }

    /// Reads `repo` (the global identity for `None`) and keeps the reading.
    pub async fn refresh(&self, repo: Option<&Path>) -> ContractResult<Option<GitIdentityReading>> {
        let reading = self.probe(repo).await?;
        let entry = Entry {
            reading: reading.clone(),
            read_at: Instant::now(),
        };
        let mut inner = self.lock();
        match repo {
            Some(repo) => {
                inner.folders.insert(repo.to_path_buf(), entry);
            }
            None => inner.global = Some(entry),
        }
        Ok(reading)
    }

    /// The kept reading, read again when missing, older than [`MAX_AGE`] or `force`d; the old
    /// one marked stale when Git cannot be read.
    pub async fn read(&self, repo: Option<&Path>, force: bool) -> CachedReading {
        let kept = {
            let inner = self.lock();
            match repo {
                Some(repo) => inner.folders.get(repo).cloned(),
                None => inner.global.clone(),
            }
        };
        if let Some(entry) = kept
            .as_ref()
            .filter(|e| !force && e.read_at.elapsed() <= self.max_age)
        {
            return CachedReading {
                reading: entry.reading.clone(),
                stale: false,
            };
        }
        match self.refresh(repo).await {
            Ok(reading) => CachedReading {
                reading,
                stale: false,
            },
            Err(err) => {
                tracing::warn!(error = %err, "Git identity not read again");
                CachedReading {
                    reading: kept.and_then(|e| e.reading),
                    stale: true,
                }
            }
        }
    }

    /// Who a session starts as in each writable Git folder, or what blocks the start. A folder
    /// without an identity is read once more first, in case it was just set.
    pub async fn check_launch(
        &self,
        folders: &[&LinkedFolder],
    ) -> Result<Vec<(String, GitIdentity)>, Vec<MissingGitIdentity>> {
        let (mut started, mut missing) = (Vec::new(), Vec::new());
        for folder in folders.iter().filter(|f| writable_git(f)) {
            let mut reading = self.read(Some(&folder.path), false).await.reading;
            if reading.is_none() {
                reading = self.read(Some(&folder.path), true).await.reading;
            }
            match (
                missing_git_identity(&folder.id, &folder.path, reading.as_ref()),
                reading,
            ) {
                (Some(blocker), _) => missing.push(MissingGitIdentity {
                    commands: copyable_commands(&folder.path),
                    ..blocker
                }),
                (None, Some(reading)) => started.push((folder.id.clone(), reading.identity)),
                (None, None) => {}
            }
        }
        if missing.is_empty() {
            Ok(started)
        } else {
            Err(missing)
        }
    }

    /// Remembers, in memory, who `session` started as in each folder.
    pub fn record_started(&self, session: &SessionId, started: Vec<(String, GitIdentity)>) {
        let mut inner = self.lock();
        for (folder_id, identity) in started {
            inner
                .started_as
                .insert((session.clone(), folder_id), identity);
        }
    }

    /// The identity a merge into `repo` commits as, read fresh without touching the kept
    /// readings. Fails when Git has none: there is no fallback identity.
    pub async fn read_for_merge(
        &self,
        session: &SessionId,
        folder_id: &str,
        repo: &Path,
    ) -> ContractResult<MergeIdentity> {
        let merged_as = self.probe(Some(repo)).await?.ok_or_else(|| {
            ContractError::Git(format!(
                "missing Git identity: '{}' has no user.name and user.email to commit with",
                repo.display()
            ))
        })?;
        let started = self
            .lock()
            .started_as
            .get(&(session.clone(), folder_id.to_owned()))
            .cloned();
        let changed = started
            .filter(|s| differs_from_global(Some(&merged_as.identity), Some(s)))
            .map(|_| SessionEvent::GitIdentityChanged {
                folder_id: folder_id.to_owned(),
                source: merged_as.source,
            });
        Ok(MergeIdentity { merged_as, changed })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flow_contracts::GitIdentitySource;

    use super::*;

    /// Fixed readings by path (`""` is the global one); counts reads. Runs no git.
    #[derive(Default)]
    pub(crate) struct FakeProbe {
        pub readings: Mutex<HashMap<PathBuf, GitIdentityReading>>,
        pub reads: AtomicUsize,
    }

    impl FakeProbe {
        pub(crate) fn set(&self, path: &str, name: &str) {
            let reading = GitIdentityReading {
                identity: GitIdentity {
                    name: name.to_owned(),
                    email: format!("{}@example.invalid", name.to_lowercase()),
                },
                source: GitIdentitySource::Local,
                origin: None,
            };
            self.readings.lock().unwrap().insert(path.into(), reading);
        }

        fn get(&self, path: &Path) -> Option<GitIdentityReading> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.readings.lock().unwrap().get(path).cloned()
        }
    }

    #[async_trait]
    impl IdentityProbe for FakeProbe {
        async fn global(&self) -> ContractResult<Option<GitIdentityReading>> {
            Ok(self.get(Path::new("")))
        }

        async fn folder(&self, repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
            Ok(self.get(repo))
        }
    }

    fn folder(id: &str, access: FolderAccessMode, git: bool) -> LinkedFolder {
        LinkedFolder {
            id: id.to_owned(),
            path: PathBuf::from(format!("/r/{id}")),
            label: id.to_owned(),
            is_primary_output: false,
            access,
            is_writable_on_disk: true,
            git_branch: None,
            description: String::new(),
            default_target_branch: None,
            check_command: None,
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: Some(git),
            link_status: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn reads_at_boot_then_again_only_when_stale_or_forced() {
        let probe = Arc::new(FakeProbe::default());
        probe.set("", "Ada");
        let cache = GitIdentityCache::boot(probe.clone()).await;
        let reads = || probe.reads.load(Ordering::SeqCst);
        // (advance, force, reads after)
        let cases = [(0, false, 1), (59, false, 1), (2, false, 2), (0, true, 3)];
        for (secs, force, want) in cases {
            tokio::time::advance(Duration::from_secs(secs)).await;
            let got = cache.read(None, force).await;
            assert_eq!(got.reading.unwrap().identity.name, "Ada");
            assert_eq!(reads(), want, "after {secs}s force={force}");
        }
    }

    #[tokio::test]
    async fn blocks_writable_git_folders_without_identity_and_records_started_as() {
        let probe = Arc::new(FakeProbe::default());
        probe.set("/r/ok", "Ada");
        let cache = GitIdentityCache::boot(probe.clone()).await;
        let ok = folder("ok", FolderAccessMode::ReadWrite, true);
        let bare = folder("it's", FolderAccessMode::ReadWrite, true);
        let read_only = folder("ro", FolderAccessMode::ReadOnly, true);
        let plain = folder("plain", FolderAccessMode::ReadWrite, false);
        let missing = cache
            .check_launch(&[&ok, &bare, &read_only])
            .await
            .unwrap_err();
        assert_eq!(missing.len(), 1);
        assert_eq!(
            missing[0].commands[0],
            r"git -C '/r/it'\''s' config user.name '<your name>'"
        );
        let started = cache
            .check_launch(&[&ok, &read_only, &plain])
            .await
            .unwrap();
        assert_eq!(started.len(), 1);

        // The merge reads fresh, leaves the kept reading alone and notices the change.
        let session = SessionId::generate();
        cache.record_started(&session, started);
        let path = Path::new("/r/ok");
        for (name, changed) in [("Ada", false), ("Bob", true)] {
            probe.set("/r/ok", name);
            let merge = cache.read_for_merge(&session, "ok", path).await.unwrap();
            assert_eq!(merge.merged_as.identity.name, name);
            assert_eq!(merge.changed.is_some(), changed);
            let kept = cache.read(Some(path), false).await.reading.unwrap();
            assert_eq!(kept.identity.name, "Ada");
        }
        assert!(
            cache
                .read_for_merge(&session, "x", Path::new("/r/none"))
                .await
                .is_err()
        );
    }
}
