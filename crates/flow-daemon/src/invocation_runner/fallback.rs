//! Fallback target selection, cut-run patch saving/reset, stuck-retry hints,
//! limit-hit recording, and limit-hold waiting.

use flow_contracts::{
    catalog::LoginProbeStatus,
    harness::{AdapterErrorClass as Class, HarnessDetection, LoginState},
    session_runtime::*,
    *,
};
use flow_engine::{
    fallback::{
        FallbackAction, FallbackChoice, FallbackContext, FallbackHarnessFacts, FallbackNeeds,
        FallbackSignal, LimitWhy, decide_fallback_action, limit_why_for,
    },
    invocation_rules::effective_tool_grants,
};
use flow_git_cas::GitWorktreeDriver;
use tokio::time::Instant;

use crate::{
    WorkspaceStore,
    limit_holds::{LimitHoldScheduler, Resume},
};

use super::{
    Failure, InvocationRequest, InvocationRunner,
    telemetry::{Trace, emit, scoped_inv_ev},
};

/// Result of waiting on a limit hold when no fallback target is available.
pub(super) enum HoldOutcome {
    Stop,
    Cancelled(String),
    Continue,
}

/// Points a stuck invocation's one retry at a fresh conversation, told why the last try stopped.
pub(super) fn retry_with_hint(inv: &mut AgentInvocation, stuck: Option<&StuckDetails>) {
    let calls: Vec<String> = stuck
        .map_or(&[][..], |s| s.repeated_calls.as_slice())
        .iter()
        .map(|c| format!("{} {} ({}x)", c.name, c.summary, c.count))
        .collect();
    let why = match stuck.map(|s| s.reason) {
        Some(StuckReason::Silence) => "it stayed silent for too long".to_owned(),
        Some(StuckReason::RepeatedCalls) | None => format!(
            "it repeated the same tool calls without progress: {}",
            calls.join("; ")
        ),
    };
    inv.prompt = format!(
        "{}\n\nYour previous try was stopped because {why}. Its changes were saved aside and \
         the folder may be back where it started. Do not repeat that; take a different approach.",
        inv.prompt
    );
    let prompt = &inv.prompt;
    inv.stdin_prompt = inv.stdin_prompt.as_ref().map(|_| prompt.clone());
    inv.conversation = ConversationMode::Fresh;
    (inv.resume_session_id, inv.fork_session) = (None, None);
}

/// Which target a picked entry is, by its CLI: the one the work was meant for, or one of its
/// fallbacks. `None` for a CLI outside both.
fn choice_of(
    meant: &FallbackEntry,
    fallbacks: &[FallbackEntry],
    entry: &FallbackEntry,
) -> Option<FallbackChoice> {
    if entry.harness_id == meant.harness_id {
        return Some(FallbackChoice::Primary);
    }
    (fallbacks.iter())
        .position(|f| f.harness_id == entry.harness_id)
        .map(FallbackChoice::Entry)
}

/// Where the work runs across moves: the target it was meant for, the CLIs held or cut so far,
/// and what the last move recorded.
pub(super) struct Moves {
    pub(super) meant: FallbackEntry,
    pub(super) current: FallbackChoice,
    pub(super) held: Vec<(HarnessId, LimitWhy)>,
    /// The meant CLI was already held when the work was about to start.
    pub(super) starting: bool,
    pub(super) count: usize,
    pub(super) reason: Option<Class>,
    pub(super) patch: Option<String>,
    /// Patches of earlier cut tries that a later patch replaced, oldest first.
    pub(super) previous_patches: Vec<String>,
    /// The daemon's detected CLIs, read once when a move is first weighed.
    pub(super) detected: Option<Vec<HarnessDetection>>,
}

impl Moves {
    /// Reads the workspace's active limit holds.
    pub(super) async fn new(store: &WorkspaceStore, plan: &InvocationPlan) -> Self {
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT harness_id, why FROM limit_events WHERE active = 1",
        )
        .fetch_all(store.db().pool())
        .await;
        let held = (rows.unwrap_or_default().into_iter())
            .map(|(harness, why)| {
                let why = match why.as_str() {
                    "outage" => LimitWhy::Outage,
                    "login_gone" => LimitWhy::LoginGone,
                    _ => LimitWhy::Quota,
                };
                (HarnessId::new(harness), why)
            })
            .collect();
        let snap = &plan.agent_snapshot;
        Self {
            meant: FallbackEntry {
                harness_id: snap.provider.clone(),
                model: snap.model.clone(),
                effort: snap.effort.clone(),
            },
            current: FallbackChoice::Primary,
            held,
            starting: false,
            count: 0,
            reason: None,
            patch: None,
            previous_patches: Vec::new(),
            detected: None,
        }
    }

    /// Makes `patch`, when there is one, the latest patch, keeping the one it replaces.
    pub(super) fn keep_patch(&mut self, patch: Option<String>) {
        if let Some(old) = patch.and_then(|new| self.patch.replace(new)) {
            self.previous_patches.push(old);
        }
    }

    /// Fails before anything starts when the meant CLI is held, so a held CLI (in a trial too)
    /// is reported and never started.
    pub(super) fn held_at_start(&mut self, plan: &InvocationPlan) -> Result<(), Failure> {
        let provider = &plan.agent_snapshot.provider;
        let Some((_, why)) = self.held.iter().find(|(h, _)| h == provider) else {
            return Ok(());
        };
        self.starting = true;
        let (class, what) = match why {
            LimitWhy::Quota => (Class::RateLimit, "its quota is used up"),
            LimitWhy::Outage => (Class::LocalServerUnreachable, "it is unreachable"),
            LimitWhy::LoginGone => (Class::RateLimit, "its sign-in is gone"),
        };
        let msg = format!("{provider} is held because {what}: nothing was started.");
        Err((class, msg))
    }
}

/// Saves what a cut run changed since `start_ref` (commits, edits, new files) as a code_diff
/// patch artifact in the workspace store, then resets the folder to `start_ref` only when it is
/// a checkout Prometheon manages: a user's own folder is never reset. Nothing is reset when the
/// patch could not be kept.
pub(super) async fn cut_back(store: &WorkspaceStore, plan: &InvocationPlan) -> Option<String> {
    let start = plan.start_ref.as_deref()?;
    let dir = &plan.invocation.working_dir;
    let patch = match GitWorktreeDriver::patch_since(dir, start).await {
        Ok(patch) => patch,
        Err(err) => {
            tracing::warn!(error = %err, "cut-run patch not read; folder left as is");
            return None;
        }
    };
    let mut id = None;
    if let Some(bytes) = patch {
        let name = format!("{}.cut.patch", plan.invocation_id);
        let record = ArtifactRecord {
            id: format!("art_{}", uuid::Uuid::new_v4().simple()),
            session_id: plan
                .session_id
                .clone()
                .unwrap_or_else(|| SessionId(String::new())),
            turn_id: plan
                .turn_id
                .clone()
                .unwrap_or_else(|| TurnId(String::new())),
            card_id: plan.card_id.clone(),
            chat_id: None,
            invocation_id: Some(plan.invocation_id.clone()),
            producer: plan.node_id.to_string(),
            iteration: plan.iteration,
            relative_path: name.clone(),
            name,
            artifact_type: ArtifactType::CodeDiff,
            mime: "text/x-diff".to_owned(),
            blake3_hash: Blake3Hash::new(String::new()),
            size_bytes: 0,
            created_at_utc_ms: now_utc_ms(),
        };
        let (db, assets) = (store.db(), &store.paths().assets);
        let text = String::from_utf8_lossy(&bytes);
        match db.store_text_with_64k_offload(assets, record, &text).await {
            Ok(stored) => id = Some(stored.record.id),
            Err(err) => {
                tracing::warn!(error = %err, "cut-run patch not stored; folder left as is");
                return None;
            }
        }
    }
    let root = &store.paths().root;
    if let Err(err) = GitWorktreeDriver::reset_managed_to(dir, start, root).await {
        tracing::debug!(error = %err, "folder not reset after a cut run");
    }
    id
}

impl InvocationRunner {
    /// Records quota/outage hits for the Plans page and active limit holds when an attempt ran.
    pub(super) async fn record_limit_hit(
        &self,
        (store, events): (&WorkspaceStore, &dyn EventStore),
        req: &InvocationRequest,
        (class, tried_at, starting): (Class, i64, bool),
        trace: &mut Trace,
    ) {
        if starting {
            return;
        }
        let cut_on = &req.plan.agent_snapshot.provider;
        let found = limit_why_for(class);
        let why = found.filter(|_| req.publish_node_events);
        // The hit as the CLI reported it, for the Plans page (FTR-METER): a quota limit
        // of an attempt that ran, whoever started it. A server that did not answer is
        // no limit.
        if let Some(LimitWhy::Quota) = found {
            let hit = ProviderLimitEvent {
                harness_id: cut_on.clone(),
                window_key: trace.limit_window.take(),
                message: Some("quota".to_owned()),
                resets_at_utc_ms: trace.reset_at,
                hit_at_utc_ms: now_utc_ms(),
                invocation_id: Some(req.plan.invocation_id.clone()),
                session_id: req.plan.session_id.clone(),
                tokens_before: None,
            };
            match crate::plans_db::record_limit(store.db().pool(), &hit).await {
                Ok(()) => self
                    .holds
                    .iter()
                    .for_each(LimitHoldScheduler::plans_changed),
                Err(err) => {
                    tracing::warn!(error = %err, "limit hit not kept for the Plans page");
                }
            }
        }
        if let (Some(holds), Some(why)) = (&self.holds, why) {
            let reset = trace.reset_at.take();
            holds
                .record_hit(store, &req.plan.agent_id, cut_on, why, tried_at, reset)
                .await;
            if let Some(sid) = &req.plan.session_id {
                let ev = SessionEvent::LimitHit {
                    harness_id: cut_on.clone(),
                    reset_at_utc_ms: reset,
                    detail: Some(format!("{why:?}").to_lowercase()),
                };
                let _ = emit(events, scoped_inv_ev(sid, &req.plan, ev)).await;
            }
        }
    }

    /// Waits on the limit-hold scheduler when a work invocation hits a limit with no fallback left.
    pub(super) async fn wait_on_limit_hold(
        &self,
        store: &WorkspaceStore,
        req: &mut InvocationRequest,
        moves: &mut Moves,
        trace: &mut Trace,
        (why, class): (Option<LimitWhy>, Class),
        clock: &mut Instant,
    ) -> HoldOutcome {
        let work = why.is_some() && req.plan.kind == InvocationKind::Work;
        let Some(holds) = self.holds.as_ref().filter(|_| work) else {
            return HoldOutcome::Stop;
        };
        let waited = Instant::now();
        // Held, the run does no work: its live time stops until it goes on, as its record's.
        let live = store.db().event_store();
        live.note_held(&req.plan.invocation_id, true, now_utc_ms());
        let resume = holds
            .wait(
                store,
                &req.plan.invocation_id,
                &req.plan.agent_id,
                &req.plan.agent_snapshot.provider,
                &req.cancel,
            )
            .await;
        live.note_held(&req.plan.invocation_id, false, now_utc_ms());
        // The hold is never work, whether the run goes on or is cancelled while held.
        *clock += waited.elapsed();
        match resume {
            None => {
                return HoldOutcome::Cancelled("Cancelled while waiting for its CLI.".to_owned());
            }
            Some(Resume::Primary) => {}
            Some(Resume::Switch(entry)) => {
                moves.reason = Some(class);
                moves.count = moves.count.saturating_add(1);
                let fallbacks = (req.plan.agent_snapshot.fallbacks.as_ref())
                    .map_or(&[][..], FallbackList::entries);
                moves.current = choice_of(&moves.meant, fallbacks, &entry).unwrap_or(moves.current);
                (trace.session_id, trace.billing) = (None, None);
                self.switch_to(&mut req.plan, entry);
            }
        }
        moves.keep_patch(cut_back(store, &req.plan).await);
        HoldOutcome::Continue
    }

    /// What the fallback rules know about one harness. Without `detected`, a registered harness
    /// counts as installed and its sign-in as unknown.
    fn facts(
        &self,
        id: &HarnessId,
        held: &[(HarnessId, LimitWhy)],
        detected: Option<&[HarnessDetection]>,
    ) -> FallbackHarnessFacts {
        let backend = self.harnesses.get(id);
        let found = detected.map(|all| all.iter().find(|d| &d.harness_id == id));
        let login = match found.flatten().map(|d| d.login) {
            Some(LoginState::SignedIn) => LoginProbeStatus::LoggedIn,
            Some(LoginState::SignedOut) => LoginProbeStatus::LoggedOut,
            Some(LoginState::Unknown) | None => LoginProbeStatus::Unknown,
        };
        let installed = found.is_none_or(|d| d.is_some_and(|d| d.installed));
        FallbackHarnessFacts {
            harness_id: id.clone(),
            capabilities: (backend.as_ref()).map_or_default(|b| b.harness_capabilities()),
            models: (self.harnesses.descriptor(id)).map_or_default(|d| d.models),
            installed: installed && backend.is_some(),
            login,
            held: held.iter().find(|(h, _)| h == id).map(|(_, why)| *why),
        }
    }

    /// The target the work moves to after `class` cut it, or `None` when it stays (it was no
    /// limit, a judge waits, nothing usable is left, or the moves are spent). A run stuck again
    /// moves without holding its CLI; a judge never moves for it. A flow node runs its own
    /// prepared command line through the bridge, so it never moves here.
    pub(super) fn next_target(
        &self,
        req: &InvocationRequest,
        moves: &mut Moves,
        class: Class,
    ) -> Option<(FallbackChoice, FallbackEntry)> {
        let (plan, snap) = (&req.plan, &req.plan.agent_snapshot);
        let fallbacks = snap
            .fallbacks
            .as_ref()
            .map_or(&[][..], FallbackList::entries);
        let signal = if std::mem::take(&mut moves.starting) {
            FallbackSignal::Starting {
                window_input_pct: None,
            }
        } else if class == Class::Stuck {
            FallbackSignal::Stuck
        } else {
            let why = limit_why_for(class)?;
            moves.held.push((snap.provider.clone(), why));
            FallbackSignal::Failed(class)
        };
        let cap = match plan.kind {
            InvocationKind::Consult => 1,
            InvocationKind::Work => fallbacks.len(),
        };
        if !req.publish_node_events || moves.count >= cap {
            return None;
        }
        let ids =
            std::iter::once(&moves.meant.harness_id).chain(fallbacks.iter().map(|e| &e.harness_id));
        let detected = moves.detected.as_deref();
        let facts: Vec<_> = ids
            .map(|id| self.facts(id, &moves.held, detected))
            .collect();
        let ctx = FallbackContext {
            primary_harness: &moves.meant.harness_id,
            fallbacks,
            current: moves.current,
            output_kind: (plan.expected_output).unwrap_or_else(|| snap.output_contract.kind()),
            fallback_when_judging: snap.fallback_when_judging,
            needs: FallbackNeeds {
                shell: plan.invocation.permissions.shell,
                agent_tools: !effective_tool_grants(plan.kind, &plan.grants)
                    .tools
                    .is_empty(),
                mcp_servers: !plan.invocation.mcp_servers.is_empty(),
            },
            harnesses: &facts,
        };
        match decide_fallback_action(&ctx, signal) {
            FallbackAction::Switch { to, .. } => {
                let entry = match to {
                    FallbackChoice::Primary => moves.meant.clone(),
                    FallbackChoice::Entry(i) => fallbacks.get(i)?.clone(),
                };
                Some((to, entry))
            }
            FallbackAction::Continue | FallbackAction::Hold { .. } => None,
        }
    }

    /// Points the plan at `entry`: its harness, model and effort, in a fresh CLI conversation
    /// (a session id of one CLI means nothing to another).
    pub(super) fn switch_to(&self, plan: &mut InvocationPlan, entry: FallbackEntry) {
        let snap = &mut plan.agent_snapshot;
        if let Some(backend) = self.harnesses.get(&entry.harness_id) {
            snap.harness_class = backend.class_name().to_owned();
        }
        snap.provider = entry.harness_id;
        snap.model.clone_from(&entry.model);
        snap.effort.clone_from(&entry.effort);
        let inv = &mut plan.invocation;
        inv.model = Some(entry.model).filter(|m| !m.is_empty());
        inv.effort = entry.effort;
        inv.conversation = ConversationMode::Fresh;
        (inv.resume_session_id, inv.fork_session) = (None, None);
    }

    /// A held run that waited on the same CLI comes back with its CLI session: it resumes that
    /// session on the files as they were when the CLI can, otherwise it starts again cleanly
    /// from `start_ref` (its changes kept as a patch).
    pub(super) async fn resume_or_restart(
        &self,
        store: &WorkspaceStore,
        req: &mut InvocationRequest,
        moves: &mut Moves,
    ) {
        let inv = &req.plan.invocation;
        if inv.resume_session_id.is_none()
            || !matches!(inv.conversation, ConversationMode::Resume { .. })
        {
            return;
        }
        let backend = self.harnesses.get(&req.plan.agent_snapshot.provider);
        let caps = backend.map_or_default(|b| b.harness_capabilities());
        if caps.session_resume || caps.resume {
            return;
        }
        moves.patch = cut_back(store, &req.plan).await;
        let inv = &mut req.plan.invocation;
        inv.conversation = ConversationMode::Fresh;
        (inv.resume_session_id, inv.fork_session) = (None, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_picked_while_waiting_becomes_the_current_target() {
        let entry = |harness: &str| FallbackEntry {
            harness_id: HarnessId::new(harness),
            model: "m".to_owned(),
            effort: None,
        };
        let (meant, fallbacks) = (entry("A"), [entry("B"), entry("C")]);
        assert_eq!(
            choice_of(&meant, &fallbacks, &entry("C")),
            Some(FallbackChoice::Entry(1))
        );
        assert_eq!(
            choice_of(&meant, &fallbacks, &entry("A")),
            Some(FallbackChoice::Primary)
        );
        assert_eq!(choice_of(&meant, &fallbacks, &entry("D")), None);
    }
}
