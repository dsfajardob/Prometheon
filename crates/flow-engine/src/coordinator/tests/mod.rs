mod breakpoints;
mod conversation;
mod execution;
mod loops;
mod session_controls;

#[cfg(test)]
mod harness {
    use std::{
        collections::{BTreeMap, BTreeSet},
        ffi::OsStr,
        num::NonZeroU32,
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
    };

    use async_trait::async_trait;
    use flow_contracts::{
        AssetHandle, AssetKind, AssetStore, Blake3Hash, ContractError, ContractResult, EdgeKind,
        FlowEdge, FlowNode, GitSnapshot, HarnessAdapter, HarnessOutcome, HarnessRequest, NodeId,
        NodeKind, NodePosition, PortId, QuotaStatus, RawLogChunk, RunEvent, RunEventSink, RunId,
        TokenUsage, WorktreeDriver, default_ports_for_kind,
    };
    use tokio::sync::{Mutex, mpsc};
    use tokio_util::sync::CancellationToken;

    pub(super) type TestResult = Result<(), Box<dyn std::error::Error>>;

    // -----------------------------------------------------------------------
    // Deterministic in-memory mock adapters
    // -----------------------------------------------------------------------

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(super) struct AcquireCall {
        pub(super) run_id: RunId,
        pub(super) node_id: NodeId,
        pub(super) base_ref: String,
        pub(super) exclusive_handoff: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(super) struct RollbackCall {
        pub(super) worktree: PathBuf,
        pub(super) hidden_ref: String,
    }

    pub(super) struct MockWorktreeDriver {
        pub(super) root: PathBuf,
        pub(super) fail_checkpoint_on_ref: Option<String>,
        pub(super) fail_publish_on_branch: Option<String>,
        pub(super) checkpoint_overrides: Mutex<BTreeMap<String, (String, String)>>,
        pub(super) acquires: Mutex<Vec<AcquireCall>>,
        pub(super) checkpoints: Mutex<Vec<(PathBuf, String)>>,
        pub(super) rollbacks: Mutex<Vec<RollbackCall>>,
        pub(super) releases: Mutex<Vec<(RunId, NodeId)>>,
        pub(super) published_branches: Mutex<Vec<(String, String)>>,
        pub(super) deleted_branches: Mutex<Vec<(String, String)>>,
        pub(super) active_leases: Mutex<BTreeSet<(RunId, NodeId)>>,
    }

    impl MockWorktreeDriver {
        pub(super) fn new(root: PathBuf) -> Self {
            Self {
                root,
                fail_checkpoint_on_ref: None,
                fail_publish_on_branch: None,
                checkpoint_overrides: Mutex::new(BTreeMap::new()),
                acquires: Mutex::new(Vec::new()),
                checkpoints: Mutex::new(Vec::new()),
                rollbacks: Mutex::new(Vec::new()),
                releases: Mutex::new(Vec::new()),
                published_branches: Mutex::new(Vec::new()),
                deleted_branches: Mutex::new(Vec::new()),
                active_leases: Mutex::new(BTreeSet::new()),
            }
        }
    }

    #[async_trait]
    impl WorktreeDriver for MockWorktreeDriver {
        async fn acquire(
            &self,
            run_id: &RunId,
            node_id: &NodeId,
            base: &GitSnapshot,
            dest: &Path,
            exclusive_handoff: bool,
        ) -> ContractResult<PathBuf> {
            let wt_path = dest.to_path_buf();
            tokio::fs::create_dir_all(&wt_path).await?;
            self.acquires.lock().await.push(AcquireCall {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                base_ref: base.hidden_ref.clone(),
                exclusive_handoff,
            });
            self.active_leases
                .lock()
                .await
                .insert((run_id.clone(), node_id.clone()));
            Ok(wt_path)
        }

        async fn checkpoint(
            &self,
            worktree: &Path,
            hidden_ref: &str,
        ) -> ContractResult<GitSnapshot> {
            if self.fail_checkpoint_on_ref.as_deref() == Some(hidden_ref) {
                return Err(ContractError::Git(format!(
                    "simulated checkpoint failure for {hidden_ref}"
                )));
            }
            self.checkpoints
                .lock()
                .await
                .push((worktree.to_path_buf(), hidden_ref.to_owned()));
            let (commit_sha, out_ref) = self
                .checkpoint_overrides
                .lock()
                .await
                .get(hidden_ref)
                .cloned()
                .unwrap_or_else(|| (format!("sha:{hidden_ref}"), hidden_ref.to_owned()));
            Ok(GitSnapshot {
                repo_root: self.root.clone(),
                commit_sha,
                hidden_ref: out_ref,
                diff_asset: None,
                folder_heads: None,
            })
        }

        async fn rollback(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<()> {
            self.rollbacks.lock().await.push(RollbackCall {
                worktree: worktree.to_path_buf(),
                hidden_ref: hidden_ref.to_owned(),
            });
            Ok(())
        }

        async fn release(&self, run_id: &RunId, node_id: &NodeId) -> ContractResult<()> {
            self.releases
                .lock()
                .await
                .push((run_id.clone(), node_id.clone()));
            self.active_leases
                .lock()
                .await
                .remove(&(run_id.clone(), node_id.clone()));
            Ok(())
        }

        async fn prune_expired_leases(&self) -> ContractResult<()> {
            Ok(())
        }

        async fn publish_branch(
            &self,
            _workspace_root: &Path,
            branch_name: &str,
            commit_sha: &str,
        ) -> ContractResult<()> {
            if self.fail_publish_on_branch.as_deref() == Some(branch_name) {
                return Err(ContractError::Git(format!(
                    "failed to publish branch '{branch_name}': already exists"
                )));
            }
            self.published_branches
                .lock()
                .await
                .push((branch_name.to_owned(), commit_sha.to_owned()));
            Ok(())
        }

        async fn delete_branch(
            &self,
            _workspace_root: &Path,
            branch_name: &str,
            expected_commit_sha: &str,
        ) -> ContractResult<()> {
            self.deleted_branches
                .lock()
                .await
                .push((branch_name.to_owned(), expected_commit_sha.to_owned()));
            Ok(())
        }
    }

    pub(super) struct MockAssetStore {
        pub(super) blobs_dir: PathBuf,
        blobs: Mutex<BTreeMap<Blake3Hash, Vec<u8>>>,
        materialized: Mutex<Vec<(Blake3Hash, PathBuf)>>,
        next_id: AtomicUsize,
    }

    impl MockAssetStore {
        pub(super) fn new(blobs_dir: PathBuf) -> Self {
            Self {
                blobs_dir,
                blobs: Mutex::new(BTreeMap::new()),
                materialized: Mutex::new(Vec::new()),
                next_id: AtomicUsize::new(1),
            }
        }
    }

    #[async_trait]
    impl AssetStore for MockAssetStore {
        async fn put_file(
            &self,
            path: &Path,
            kind: AssetKind,
            mime: &str,
            producer: &NodeId,
        ) -> ContractResult<AssetHandle> {
            let bytes = tokio::fs::read(path).await?;
            let filename = path
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or("file.bin");
            self.put_bytes(&bytes, filename, kind, mime, producer).await
        }

        async fn put_bytes(
            &self,
            bytes: &[u8],
            filename: &str,
            kind: AssetKind,
            mime: &str,
            producer: &NodeId,
        ) -> ContractResult<AssetHandle> {
            let seq = self.next_id.fetch_add(1, Ordering::SeqCst);
            let hash = Blake3Hash::new(format!("mockhash_{seq:08}"));
            tokio::fs::create_dir_all(&self.blobs_dir).await?;
            let blob_path = self.blobs_dir.join(hash.as_str());
            tokio::fs::write(&blob_path, bytes).await?;
            self.blobs.lock().await.insert(hash.clone(), bytes.to_vec());
            Ok(AssetHandle {
                hash,
                kind,
                mime: mime.to_owned(),
                size_bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                filename: filename.to_owned(),
                producer_node: producer.clone(),
            })
        }

        async fn open_read(&self, hash: &Blake3Hash) -> ContractResult<tokio::fs::File> {
            let path = self.blob_path(hash)?;
            Ok(tokio::fs::File::open(path).await?)
        }

        fn blob_path(&self, hash: &Blake3Hash) -> ContractResult<PathBuf> {
            Ok(self.blobs_dir.join(hash.as_str()))
        }

        async fn materialize(&self, hash: &Blake3Hash, dest_path: &Path) -> ContractResult<()> {
            let maybe_bytes = self.blobs.lock().await.get(hash).cloned();
            let Some(bytes) = maybe_bytes else {
                return Err(ContractError::Cas(format!("missing blob {hash}")));
            };
            if let Some(parent) = dest_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(dest_path, &bytes).await?;
            self.materialized
                .lock()
                .await
                .push((hash.clone(), dest_path.to_path_buf()));
            Ok(())
        }
    }

    pub(super) struct RecordingEventSink {
        pub(super) events: Mutex<Vec<RunEvent>>,
    }

    impl RecordingEventSink {
        pub(super) fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl RunEventSink for RecordingEventSink {
        async fn emit(&self, event: RunEvent) {
            self.events.lock().await.push(event);
        }
    }

    type HarnessFn = Box<
        dyn Fn(
                HarnessRequest,
                mpsc::Sender<RawLogChunk>,
                CancellationToken,
            )
                -> std::pin::Pin<Box<dyn Future<Output = ContractResult<HarnessOutcome>> + Send>>
            + Send
            + Sync,
    >;

    pub(super) struct ScriptedHarnessAdapter {
        handler: HarnessFn,
    }

    impl ScriptedHarnessAdapter {
        pub(super) fn new<F, Fut>(f: F) -> Self
        where
            F: Fn(HarnessRequest, mpsc::Sender<RawLogChunk>, CancellationToken) -> Fut
                + Send
                + Sync
                + 'static,
            Fut: Future<Output = ContractResult<HarnessOutcome>> + Send + 'static,
        {
            Self {
                handler: Box::new(move |req, tx, cancel| Box::pin(f(req, tx, cancel))),
            }
        }
    }

    #[async_trait]
    impl HarnessAdapter for ScriptedHarnessAdapter {
        async fn execute(
            &self,
            req: HarnessRequest,
            log_tx: mpsc::Sender<RawLogChunk>,
            cancel: CancellationToken,
        ) -> ContractResult<HarnessOutcome> {
            (self.handler)(req, log_tx, cancel).await
        }
    }

    // -----------------------------------------------------------------------
    // Graph builder helpers
    // -----------------------------------------------------------------------

    pub(super) fn nz(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN)
    }

    pub(super) fn make_node(id: &str, kind: NodeKind) -> FlowNode {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    }

    pub(super) fn make_harness(id: &str) -> FlowNode {
        make_node(
            id,
            NodeKind::Harness {
                cli_bin: "fake-cli".to_owned(),
                args_template: vec!["--json".to_owned()],
                prompt_template: "execute".to_owned(),
                output_globs: Vec::new(),
                agent_id: None,
                harness_id: None,
                env: None,
                scratch_files: None,
                stdin: None,
                static_vars: None,
            },
        )
    }

    pub(super) fn make_edge(
        id: &str,
        src_node: &str,
        src_port: &str,
        dst_node: &str,
        dst_port: &str,
        kind: EdgeKind,
    ) -> FlowEdge {
        FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(src_node),
            source_port: PortId::from(src_port),
            target_node: NodeId::from(dst_node),
            target_port: PortId::from(dst_port),
            kind,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    pub(super) fn base_workspace_snapshot(root: &Path) -> GitSnapshot {
        GitSnapshot {
            repo_root: root.to_path_buf(),
            commit_sha: "base_commit_0".to_owned(),
            hidden_ref: "refs/heads/main".to_owned(),
            diff_asset: None,
            folder_heads: None,
        }
    }

    pub(super) fn ok_outcome(json: serde_json::Value) -> HarnessOutcome {
        HarnessOutcome {
            exit_code: 0,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            stdout_json: Some(json),
            stdout_text: String::new(),
            captured_files: Vec::new(),
        }
    }
}
