//! Active run queries, cancellation, WebSocket subscriptions, workspace eviction, and lease sweeps.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, AttemptEnd, CancelRunResponse,
    EphemeralEvent, EventStore, FlowGraph, HarnessId, NodeId, NodeKind, OutputContract, Project,
    ProjectFlowBinding, RunDetailsResponse, RunId, Session, SessionId, TrialRunView,
    WorkspacePaths, WorktreeDriver,
};
use flow_engine::{ProjectAgentChanges, RunAgentChanges, resolve_cli_choice};
use flow_git_cas::list_leases_for_run;

use crate::{
    db::WorkspaceDb,
    error::DaemonError,
    event_store::{CompletedInvocationStream, WorkspaceEventStore},
    folder_probe::probe_existing_workspace_folder,
    projects_routes::{build_project_from_parts, default_workspace_record},
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

use super::{ActiveRunHandle, CANCEL_WAIT_TIMEOUT_MS, RunManager, RunSubscription, StartRunError};

impl RunManager {
    /// Returns the workspace DB and optional session ID for a currently active run.
    pub async fn active_run_context(
        &self,
        run_id: &RunId,
    ) -> Option<(WorkspaceDb, Option<SessionId>)> {
        let reg = self.registry.read().await;
        reg.handles
            .get(run_id)
            .map(|h| (h.workspace_db.clone(), h.session_id.clone()))
    }

    /// The CLIs the runs going on now use: each with the run's session and the agent on it.
    pub async fn active_clis(&self) -> Vec<(HarnessId, Option<SessionId>, AgentId)> {
        let reg = self.registry.read().await;
        (reg.handles.values())
            .flat_map(|h| {
                (h.clis.iter())
                    .map(|(cli, agent)| (cli.clone(), h.session_id.clone(), agent.clone()))
            })
            .collect()
    }

    /// Returns the set of currently active run IDs managed by this daemon.
    pub async fn active_run_ids(&self) -> BTreeSet<RunId> {
        let reg = self.registry.read().await;
        reg.handles.keys().cloned().collect()
    }

    async fn find_store_with_run(
        &self,
        run_id: &RunId,
    ) -> Result<Option<Arc<WorkspaceStore>>, DaemonError> {
        let mut checked = BTreeSet::new();
        for store in self.workspaces.open_stores_snapshot().await {
            if store.db().run_exists(run_id).await? {
                return Ok(Some(store));
            }
            checked.insert(store.paths().workspace_root.clone());
        }

        for entry in self
            .daemon_db
            .list_workspaces()
            .await
            .map_err(|err| DaemonError::Database(err.to_string()))?
        {
            if let WorkspaceLookup::Open(store) = self.workspaces.lookup(&entry.root_path).await? {
                if !checked.insert(store.paths().workspace_root.clone()) {
                    continue;
                }
                if store.db().run_exists(run_id).await? {
                    return Ok(Some(store));
                }
            }
        }
        Ok(None)
    }

    /// Loads [`RunDetailsResponse`] for `run_id` from its workspace store.
    pub async fn get_run_details(
        &self,
        run_id: &RunId,
    ) -> Result<Option<RunDetailsResponse>, DaemonError> {
        let active_db = {
            let reg = self.registry.read().await;
            reg.handles
                .get(run_id)
                .filter(|h| h.active.load(Ordering::SeqCst))
                .map(|h| h.workspace_db.clone())
        };
        if let Some(db) = active_db {
            return db.get_run_details(run_id).await;
        }

        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(None);
        };
        store.db().get_run_details(run_id).await
    }

    /// Loads [`TrialRunView`] for `run_id` from its workspace store, or `None` when absent or not a trial.
    pub async fn get_trial_run_view(
        &self,
        run_id: &RunId,
    ) -> Result<Option<TrialRunView>, DaemonError> {
        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(None);
        };
        store.db().get_trial_run_view(run_id).await
    }

    /// The agent, CLI and model (empty: the CLI's default) of each agent node of `graph` in a
    /// run in `workspace_root`: the agent's own after the node's change, the project's changes
    /// and `session`'s change for the node, resolved as the run's binder resolves them. What a
    /// session's readers (its plan-limit hold, its estimates) say a node runs on is what runs.
    pub(crate) async fn node_clis(
        &self,
        workspace_root: &Path,
        graph: &FlowGraph,
        session: &BTreeMap<NodeId, AgentOverride>,
    ) -> Result<BTreeMap<NodeId, (AgentId, HarnessId, String)>, StartRunError> {
        let (agents, _) = self
            .resolve_workspace_project(workspace_root, false)
            .await?;
        let settings = WorkspacePaths::of(workspace_root).settings_file;
        let (all, rows) = super::library_injection::read_project_agent_changes(&settings).await;
        let changes = RunAgentChanges {
            project: ProjectAgentChanges {
                all_agents: all.as_ref(),
                by_agent: &rows,
            },
            session: Some(session),
        };
        let harnesses = flow_engine::descriptors_by_id(self.harness_registry.as_ref());
        let by_id: BTreeMap<&AgentId, &AgentProfile> = agents.iter().map(|p| (&p.id, p)).collect();
        let node_cli = |n: &flow_contracts::FlowNode| {
            let NodeKind::Agent {
                agent_id: Some(aid),
                overrides,
                ..
            } = &n.kind
            else {
                return None;
            };
            let AgentRuntimeConfig::CliHarness {
                provider,
                model,
                effort,
                ..
            } = &by_id.get(aid)?.runtime
            else {
                return None;
            };
            let layers = changes.layers(&n.id, Some(aid), overrides.as_ref());
            let base = (provider, Some(model.as_str()), effort.as_ref());
            let choice = resolve_cli_choice(base, &layers, &harnesses);
            let model = choice.model.unwrap_or_default();
            Some((n.id.clone(), (aid.clone(), choice.provider, model)))
        };
        Ok(graph.nodes.iter().filter_map(node_cli).collect())
    }

    /// [`Self::node_clis`] for `session`'s run graph and its changes (none without a launch
    /// snapshot).
    pub(crate) async fn session_node_clis(
        &self,
        workspace_root: &Path,
        session: &Session,
    ) -> Result<BTreeMap<NodeId, (AgentId, HarnessId, String)>, StartRunError> {
        let Some(snap) = session.launch_snapshot.as_ref() else {
            return Ok(BTreeMap::new());
        };
        let Ok(graph) = flow_engine::session_engine::run_graph::session_run_graph(snap) else {
            return Ok(BTreeMap::new());
        };
        let changes = (snap.node_overrides.iter().flatten())
            .map(|o| (o.node_id.clone(), o.changes.clone()))
            .collect();
        self.node_clis(workspace_root, &graph, &changes).await
    }

    /// The CLI and model of each agent a run in `workspace_root` can bind and the project's
    /// flow bindings, as a run start reads them: what an estimate of a run's cards needs.
    pub(crate) async fn agent_clis_and_bindings(
        &self,
        workspace_root: &Path,
    ) -> Result<(crate::session_estimates::AgentClis, Vec<ProjectFlowBinding>), StartRunError> {
        let (agents, project) = self
            .resolve_workspace_project(workspace_root, false)
            .await?;
        let cli = |p: AgentProfile| match p.runtime {
            AgentRuntimeConfig::CliHarness {
                provider, model, ..
            } => Some((p.id, (provider, model))),
            AgentRuntimeConfig::CustomProgram { .. } => None,
        };
        let bindings = project.map_or_default(|(_, bindings)| bindings);
        Ok((agents.into_iter().filter_map(cli).collect(), bindings))
    }

    /// [`Self::agent_clis_and_bindings`] with each agent of `session`'s nodes on the CLI and
    /// model the session's layers give it ([`Self::session_node_clis`]), as its runs start.
    pub(crate) async fn session_agent_clis_and_bindings(
        &self,
        workspace_root: &Path,
        session: &Session,
    ) -> Result<(crate::session_estimates::AgentClis, Vec<ProjectFlowBinding>), StartRunError> {
        let (mut clis, bindings) = self.agent_clis_and_bindings(workspace_root).await?;
        for (agent, cli, model) in self
            .session_node_clis(workspace_root, session)
            .await?
            .into_values()
        {
            clis.insert(agent, (cli, model));
        }
        Ok((clis, bindings))
    }

    /// The output contract of each agent a run in `workspace_root` can bind.
    pub(crate) async fn agent_contracts(
        &self,
        workspace_root: &Path,
    ) -> Result<BTreeMap<AgentId, OutputContract>, StartRunError> {
        let (agents, _) = self
            .resolve_workspace_project(workspace_root, false)
            .await?;
        Ok(agents
            .into_iter()
            .map(|p| (p.id, p.output_contract))
            .collect())
    }

    pub(super) async fn resolve_workspace_project(
        &self,
        workspace_root: &Path,
        probe_folders: bool,
    ) -> Result<
        (
            Vec<AgentProfile>,
            Option<(Project, Vec<ProjectFlowBinding>)>,
        ),
        StartRunError,
    > {
        let mut agents = self.daemon_db.list_agents().await?;
        let mut matched_entry = None;
        for entry in self.daemon_db.list_workspaces().await? {
            let matches = entry.root_path == workspace_root
                || tokio::fs::canonicalize(&entry.root_path)
                    .await
                    .is_ok_and(|c| c == workspace_root);
            if matches {
                matched_entry = Some(entry);
                break;
            }
        }
        let Some(mut entry) = matched_entry else {
            return Ok((agents, None));
        };
        entry.root_path = workspace_root.to_path_buf();

        let store_opt = match self.workspaces.lookup(workspace_root).await? {
            WorkspaceLookup::Open(store) => Some(store),
            WorkspaceLookup::Outdated(_) => {
                Some(self.workspaces.open(workspace_root).await.map_err(|err| {
                    StartRunError::WorkspaceOpen(workspace_root.to_path_buf(), err)
                })?)
            }
            WorkspaceLookup::Unavailable(u) => {
                return Err(StartRunError::Spec002(u.into_api_error()));
            }
            WorkspaceLookup::Uninitialized(_) => None,
        };
        let (record, bindings) = match &store_opt {
            Some(store) => (
                {
                    agents.extend(store.db().list_project_agents(&entry.id).await?);
                    store.db().get_workspace_project().await?
                },
                store.db().get_project_flow_bindings(&entry.id).await?,
            ),
            None => (None, Vec::new()),
        };
        let record = record.unwrap_or_else(|| {
            default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id)
        });
        let mut project = build_project_from_parts(entry, record, store_opt.is_some());
        if probe_folders {
            for folder in &mut project.linked_folders {
                probe_existing_workspace_folder(folder, &project.root_path).await;
            }
        }
        Ok((agents, Some((project, bindings))))
    }

    /// The session's step runs still going.
    pub async fn session_runs(&self, session_id: &SessionId) -> Vec<RunId> {
        let reg = self.registry.read().await;
        let ours = |h: &ActiveRunHandle| h.session_id.as_ref() == Some(session_id);
        let live = (reg.handles.iter()).filter(|(_, h)| ours(h) && h.active.load(Ordering::SeqCst));
        live.map(|(id, _)| id.clone()).collect()
    }

    /// Whether any run is going.
    pub async fn has_active_runs(&self) -> bool {
        let reg = self.registry.read().await;
        reg.handles
            .values()
            .any(|h| h.active.load(Ordering::SeqCst))
    }

    /// The live runs that belong to no session (plain flow runs and trial runs).
    pub async fn runs_outside_sessions(&self) -> Vec<RunId> {
        let reg = self.registry.read().await;
        let live = |h: &ActiveRunHandle| h.session_id.is_none() && h.active.load(Ordering::SeqCst);
        let ours = reg.handles.iter().filter(|(_, h)| live(h));
        ours.map(|(id, _)| id.clone()).collect()
    }

    /// Pauses a session's run: it starts no new node, and the nodes running finish.
    pub async fn drain_run(&self, run_id: &RunId) {
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            h.pause_drain.cancel();
        }
    }

    /// Stop now: cuts a session's run without waiting, marked so its unit runs again.
    pub async fn stop_run_now(&self, run_id: &RunId) {
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            h.stop_now.store(true, Ordering::SeqCst);
            h.cancel.cancel();
        }
    }

    /// How a session's run that came back cancelled ended when its unit runs again on its
    /// own: stop now cut it, or a pause drained it. `None` for any other end (a cancel
    /// through the API, a time or token limit). Read once after the run ended.
    pub async fn attempt_end(&self, run_id: &RunId) -> Option<AttemptEnd> {
        let mut reg = self.registry.write().await;
        match reg.handles.get(run_id) {
            Some(handle) => {
                handle.end_read.store(true, Ordering::SeqCst);
                handle.attempt_end()
            }
            None => reg.ended.remove(run_id),
        }
    }

    /// Fires an active run's cancel token without waiting; [`Self::cancel_run`] waits.
    pub async fn signal_cancel(&self, run_id: &RunId) {
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            h.cancel.cancel();
        }
    }

    /// Cancels an active run, waits briefly for process-tree termination & worktree release,
    /// and sweeps any lingering worktree leases for `run_id`.
    pub async fn cancel_run(&self, run_id: &RunId) -> Result<CancelRunResponse, DaemonError> {
        let active_entry = {
            let reg = self.registry.read().await;
            reg.handles
                .get(run_id)
                .filter(|h| h.active.load(Ordering::SeqCst))
                .map(|h| {
                    (
                        h.cancel.clone(),
                        h.done_rx.clone(),
                        h.workspace_db.clone(),
                        Arc::clone(&h.worktree_driver),
                    )
                })
        };

        let Some((cancel_token, mut done_rx, workspace_db, worktree_driver)) = active_entry else {
            let Some(store) = self.find_store_with_run(run_id).await? else {
                return Err(DaemonError::NotFound(format!("run '{run_id}' not found")));
            };
            let write_store = if store.is_writable() {
                store
            } else {
                self.workspaces.open(&store.paths().workspace_root).await?
            };
            sweep_leases_for_run(
                write_store.db(),
                write_store.worktree_driver().as_ref(),
                run_id,
            )
            .await;
            return Ok(CancelRunResponse {
                run_id: run_id.clone(),
                cancelled: false,
            });
        };

        cancel_token.cancel();

        let _ = tokio::time::timeout(
            Duration::from_millis(CANCEL_WAIT_TIMEOUT_MS),
            done_rx.wait_for(|finished| *finished),
        )
        .await;

        sweep_leases_for_run(&workspace_db, worktree_driver.as_ref(), run_id).await;

        Ok(CancelRunResponse {
            run_id: run_id.clone(),
            cancelled: true,
        })
    }

    /// Subscribes to a run's workspace [`WorkspaceEventStore`] before any replay watermark is read,
    /// supporting both active runs and finished runs across daemon restarts.
    pub async fn subscribe_run(
        &self,
        run_id: &RunId,
    ) -> Result<Option<RunSubscription>, DaemonError> {
        {
            let reg = self.registry.read().await;
            if let Some(handle) = reg.handles.get(run_id) {
                let event_store = Arc::clone(handle.workspace_db.event_store());
                let broadcast_rx = event_store.subscribe();
                let done_rx = handle
                    .active
                    .load(Ordering::SeqCst)
                    .then(|| handle.done_rx.clone());
                return Ok(Some(RunSubscription {
                    event_store,
                    broadcast_rx,
                    done_rx,
                }));
            }
        }

        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(None);
        };
        let event_store = Arc::clone(store.db().event_store());
        let broadcast_rx = event_store.subscribe();
        Ok(Some(RunSubscription {
            event_store,
            broadcast_rx,
            done_rx: None,
        }))
    }

    /// Resolves the [`WorkspaceEventStore`] for an active or persisted run.
    pub async fn event_store_for_run(
        &self,
        run_id: &RunId,
    ) -> Result<Option<Arc<WorkspaceEventStore>>, DaemonError> {
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            return Ok(Some(Arc::clone(h.workspace_db.event_store())));
        }
        Ok(self
            .find_store_with_run(run_id)
            .await?
            .map(|s| Arc::clone(s.db().event_store())))
    }

    /// Buffers an ephemeral invocation delta/log (`seq = 0`) in memory without writing DB `events`.
    pub async fn publish_invocation_ephemeral(
        &self,
        run_id: &RunId,
        mut event: EphemeralEvent,
    ) -> Result<bool, DaemonError> {
        event.run_id.get_or_insert_with(|| run_id.clone());
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            if event.session_id.is_none() {
                event.session_id.clone_from(&h.session_id);
            }
            h.workspace_db.event_store().publish_ephemeral(event);
            return Ok(true);
        }
        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(false);
        };
        store.db().event_store().publish_ephemeral(event);
        Ok(true)
    }

    /// Seals an active invocation stream, writing raw logs only to CAS `log_blob`.
    pub async fn finish_invocation_stream(
        &self,
        run_id: &RunId,
        invocation_id: &str,
        node_id: &NodeId,
    ) -> Result<Option<CompletedInvocationStream>, DaemonError> {
        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(None);
        };
        let raw_assets = store.asset_store().without_on_saved();
        store
            .db()
            .event_store()
            .finish_invocation_stream(invocation_id, Some((&raw_assets, node_id)))
            .await
            .map_err(DaemonError::Contract)
    }

    /// Evicts completed in-memory run handles belonging to `raw_root` so a removed workspace
    /// stops resolving runs immediately. Returns `Err(run_id)` without changing anything when a
    /// run for `raw_root` is currently active.
    pub async fn evict_workspace(&self, raw_root: &Path) -> Result<(), RunId> {
        let canonical = tokio::fs::canonicalize(raw_root)
            .await
            .unwrap_or_else(|_| raw_root.to_path_buf());
        let mut reg = self.registry.write().await;
        if let Some((active_id, _)) = reg.handles.iter().find(|(_, h)| {
            (h.workspace_root == raw_root || h.workspace_root == canonical)
                && h.active.load(Ordering::SeqCst)
        }) {
            return Err(active_id.clone());
        }
        reg.handles
            .retain(|_, h| h.workspace_root != raw_root && h.workspace_root != canonical);
        Ok(())
    }

    /// Cancels every currently active run and waits briefly for cleanup during daemon shutdown.
    pub async fn cancel_all_active(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let active_handles: Vec<_> = {
            let reg = self.registry.read().await;
            reg.handles
                .iter()
                .filter(|(_, handle)| handle.active.load(Ordering::SeqCst))
                .map(|(id, handle)| {
                    (
                        id.clone(),
                        handle.cancel.clone(),
                        handle.done_rx.clone(),
                        handle.workspace_db.clone(),
                        Arc::clone(&handle.worktree_driver),
                    )
                })
                .collect()
        };

        for (_, cancel, _, _, _) in &active_handles {
            cancel.cancel();
        }

        for (run_id, _, mut done_rx, workspace_db, worktree_driver) in active_handles {
            let _ = tokio::time::timeout(
                Duration::from_millis(CANCEL_WAIT_TIMEOUT_MS),
                done_rx.wait_for(|finished| *finished),
            )
            .await;
            sweep_leases_for_run(&workspace_db, worktree_driver.as_ref(), &run_id).await;
        }
    }
}

pub(super) async fn sweep_leases_for_run(
    db: &WorkspaceDb,
    worktree_driver: &dyn WorktreeDriver,
    run_id: &RunId,
) {
    match list_leases_for_run(db.pool(), run_id).await {
        Ok(leases) => {
            for lease in leases {
                if let Err(err) = worktree_driver.release(run_id, &lease.node_id).await {
                    tracing::warn!(
                        %run_id,
                        node_id = %lease.node_id,
                        error = %err,
                        "failed to release lingering worktree lease"
                    );
                }
            }
        }
        Err(err) => {
            tracing::warn!(
                %run_id,
                error = %err,
                "failed to query lingering worktree leases for run"
            );
        }
    }
}
