//! The Git commit identities the daemon has read, kept in memory only (IDENTITY-02): never
//! written to disk, to `FLOW_DATA_DIR` or to a workspace store. Git is read at boot (global),
//! when a folder is linked, at a launch, on `POST /api/git/identity/read` and for a merge; a
//! GET only looks ([`GitIdentityCache::peek`]) and marks a reading older than [`MAX_AGE`], or
//! never made, as stale. Values come from IDENTITY-01's probe; the app never writes Git config.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, FolderAccessMode, GitIdentity, GitIdentityReading, LinkedFolder,
    MissingGitIdentity, SessionId, session_runtime::SessionEvent,
};
use flow_engine::{differs_from_global, missing_git_identity};
use flow_git_cas::{IdentityEnv, read_global_identity_in, read_identity_in};
use tokio::time::Instant;

/// How long a reading counts as current.
pub const MAX_AGE: Duration = Duration::from_secs(60);
/// The longest one identity read may take; dropping it kills its git process.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Reads identities from Git. The daemon uses [`GitProbe`]; unit tests use fixed readings.
#[async_trait]
pub trait IdentityProbe: Send + Sync {
    async fn global(&self) -> ContractResult<Option<GitIdentityReading>>;
    async fn folder(&self, repo: &Path) -> ContractResult<Option<GitIdentityReading>>;
}

/// Reads with the `git` CLI. With `global_config` set (`DaemonConfig::git_config_global`), every
/// read uses that file as the global config, its folder as `HOME`, and no system config.
pub struct GitProbe {
    pub global_config: Option<PathBuf>,
}

impl GitProbe {
    fn env(&self) -> IdentityEnv {
        self.global_config
            .clone()
            .map_or(IdentityEnv::Process, |global_config| IdentityEnv::Sandbox {
                global_config,
            })
    }
}

#[async_trait]
impl IdentityProbe for GitProbe {
    async fn global(&self) -> ContractResult<Option<GitIdentityReading>> {
        read_global_identity_in(&self.env()).await
    }

    async fn folder(&self, repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
        read_identity_in(repo, &self.env()).await
    }
}

/// A reading as the cache has it; `stale` when older than [`MAX_AGE`], never made, or not
/// read again because Git could not be read; `read` when one was ever made, so a `None`
/// reading means Git has no identity rather than that nobody looked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedReading {
    pub reading: Option<GitIdentityReading>,
    pub stale: bool,
    pub read: bool,
}

/// Why a session cannot start in a writable Git folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchBlocker {
    /// Git has no identity there: the commands to copy.
    Missing(MissingGitIdentity),
    /// Git could not be read there (timeout, no git) and nothing was read before.
    Unreadable { folder_id: String, path: PathBuf },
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
}

/// Whether a session can write and commit in this folder.
fn writable_git(folder: &LinkedFolder) -> bool {
    folder.access == FolderAccessMode::ReadWrite
        && folder.is_writable_on_disk
        && folder.is_git_repo == Some(true)
}

impl GitIdentityCache {
    /// Reads the global identity before returning, so the first request finds it.
    pub async fn boot(probe: Arc<dyn IdentityProbe>) -> Self {
        let cache = Self {
            probe,
            inner: Arc::default(),
        };
        if let Err(err) = cache.refresh(None).await {
            tracing::warn!(error = %err, "the global Git identity could not be read");
        }
        cache
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn kept(&self, repo: Option<&Path>) -> Option<Entry> {
        let inner = self.lock();
        match repo {
            Some(repo) => inner.folders.get(repo).cloned(),
            None => inner.global.clone(),
        }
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

    /// The kept reading, without running git or changing anything.
    pub fn peek(&self, repo: Option<&Path>) -> CachedReading {
        let kept = self.kept(repo);
        CachedReading {
            stale: kept.as_ref().is_none_or(|e| e.read_at.elapsed() > MAX_AGE),
            read: kept.is_some(),
            reading: kept.and_then(|e| e.reading),
        }
    }

    /// Reads again; when Git cannot be read, the kept reading marked stale.
    pub async fn reread(&self, repo: Option<&Path>) -> CachedReading {
        match self.refresh(repo).await {
            Ok(reading) => CachedReading {
                reading,
                stale: false,
                read: true,
            },
            Err(err) => {
                tracing::warn!(error = %err, "Git identity not read again");
                let kept = self.kept(repo);
                CachedReading {
                    read: kept.is_some(),
                    reading: kept.and_then(|e| e.reading),
                    stale: true,
                }
            }
        }
    }

    /// Who a session starts as in each writable Git folder, or what blocks the start. A
    /// reading that is stale or has no identity is read again first.
    pub async fn check_launch(
        &self,
        folders: &[&LinkedFolder],
    ) -> Result<Vec<(String, GitIdentity)>, Vec<LaunchBlocker>> {
        let (mut started, mut blocked) = (Vec::new(), Vec::new());
        for folder in folders.iter().filter(|f| writable_git(f)) {
            let kept = self.peek(Some(&folder.path));
            let read = match kept.reading {
                Some(reading) if !kept.stale => Ok(Some(reading)),
                old => self.refresh(Some(&folder.path)).await.or_else(|err| {
                    tracing::warn!(error = %err, "Git identity not read at launch");
                    old.map(Some).ok_or(err)
                }),
            };
            match read {
                Ok(Some(reading)) => started.push((folder.id.clone(), reading.identity)),
                Ok(None) => {
                    if let Some(blocker) =
                        missing_git_identity(&folder.id, &folder.path, None, cfg!(windows))
                    {
                        blocked.push(LaunchBlocker::Missing(blocker));
                    }
                }
                Err(_) => blocked.push(LaunchBlocker::Unreadable {
                    folder_id: folder.id.clone(),
                    path: folder.path.clone(),
                }),
            }
        }
        if blocked.is_empty() {
            Ok(started)
        } else {
            Err(blocked)
        }
    }

    /// Remembers, in memory only, who `session` started as in each folder.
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
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flow_contracts::GitIdentitySource;

    use super::*;

    /// Fixed readings by path (`""` is the global one); a path in `broken` fails like a git
    /// timeout. Counts reads. Runs no git.
    #[derive(Default)]
    struct FakeProbe {
        readings: Mutex<HashMap<PathBuf, GitIdentityReading>>,
        broken: Mutex<Vec<PathBuf>>,
        reads: AtomicUsize,
    }

    impl FakeProbe {
        fn set(&self, path: &str, name: &str) {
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

        fn get(&self, path: &Path) -> ContractResult<Option<GitIdentityReading>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if self.broken.lock().unwrap().iter().any(|b| b == path) {
                return Err(ContractError::Git("git took too long".to_owned()));
            }
            Ok(self.readings.lock().unwrap().get(path).cloned())
        }
    }

    #[async_trait]
    impl IdentityProbe for FakeProbe {
        async fn global(&self) -> ContractResult<Option<GitIdentityReading>> {
            self.get(Path::new(""))
        }

        async fn folder(&self, repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
            self.get(repo)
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
    async fn peek_never_reads_git() {
        let probe = Arc::new(FakeProbe::default());
        probe.set("", "Ada");
        let cache = GitIdentityCache::boot(probe.clone()).await;
        // (advance, repo, stale, read, has reading): a minute after boot, and a folder never read.
        let cases = [
            (0, None, false, true, true),
            (61, None, true, true, true),
            (0, Some(Path::new("/r/new")), true, false, false),
        ];
        for (secs, repo, stale, read, has) in cases {
            tokio::time::advance(Duration::from_secs(secs)).await;
            let got = cache.peek(repo);
            assert_eq!(
                (got.stale, got.read, got.reading.is_some()),
                (stale, read, has),
                "{repo:?}"
            );
        }
        assert_eq!(probe.reads.load(Ordering::SeqCst), 1, "only the boot read");
        assert!(!cache.reread(None).await.stale);
        assert_eq!(probe.reads.load(Ordering::SeqCst), 2);
    }

    /// A global identity Git does not have stays known-missing once the reading is old: stale,
    /// but read, so the UI keeps warning instead of showing "not checked".
    #[tokio::test(start_paused = true)]
    async fn missing_global_identity_stays_missing_when_stale() {
        let cache = GitIdentityCache::boot(Arc::new(FakeProbe::default())).await;
        tokio::time::advance(Duration::from_secs(61)).await;
        let got = cache.peek(None);
        assert_eq!(
            (got.reading.is_none(), got.read, got.stale),
            (true, true, true)
        );
    }

    #[tokio::test]
    async fn launch_blocks_missing_or_unreadable_identity_and_merge_reads_fresh() {
        let probe = Arc::new(FakeProbe::default());
        probe.set("/r/ok", "Ada");
        probe.broken.lock().unwrap().push("/r/down".into());
        let cache = GitIdentityCache::boot(probe.clone()).await;
        let ok = folder("ok", FolderAccessMode::ReadWrite, true);
        let bare = folder("it's", FolderAccessMode::ReadWrite, true);
        let down = folder("down", FolderAccessMode::ReadWrite, true);
        let read_only = folder("ro", FolderAccessMode::ReadOnly, true);
        let plain = folder("plain", FolderAccessMode::ReadWrite, false);
        let blocked = cache
            .check_launch(&[&ok, &bare, &down, &read_only])
            .await
            .unwrap_err();
        let LaunchBlocker::Missing(missing) = &blocked[0] else {
            panic!("{blocked:?}")
        };
        assert_eq!(
            missing.commands[0],
            r"git -C '/r/it'\''s' config user.name '<your name>'"
        );
        assert!(
            matches!(&blocked[1], LaunchBlocker::Unreadable { folder_id, .. } if folder_id == "down")
        );
        assert_eq!(blocked.len(), 2);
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
            let kept = cache.peek(Some(path)).reading.unwrap();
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
