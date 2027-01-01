//! Pure session, turn, gate, and board-card domain transition helpers (zero Tokio/SQLite/I/O).

use std::collections::{BTreeSet, HashMap};

use flow_contracts::{
    ActivityLevel, AgentId, AgentProfile, AgentRuntimeConfig, BoardColumn, CardId,
    CreateSessionTurnInput, GateId, GateKind, OpenGate, Session, SessionCard, SessionFolderBinding,
    SessionId, SessionStatus, SessionTurn, TokenUsage, TurnActivityItem, TurnAgentExecution,
    TurnId, TurnStatus, generate_prefixed_ulid,
};
use flow_engine::{
    mask_json_text,
    usage_rules::{StepRun, agent_step_figures},
};

/// What review comments are about: a card, or a step in one round (CHANGES-04D). A card's id
/// stands for its card, so a card's callers pass `&CardId` as they did.
#[derive(Clone, Copy, Debug)]
pub enum CommentSubject<'a> {
    Card(&'a CardId),
    Step { turn_id: &'a TurnId, round: u32 },
}

impl<'a> From<&'a CardId> for CommentSubject<'a> {
    fn from(card_id: &'a CardId) -> Self {
        Self::Card(card_id)
    }
}

impl<'a> CommentSubject<'a> {
    /// The `card_id`, `turn_id` and `round` the subject's rows hold, matched by
    /// `card_id = ?2 AND turn_id IS ?3 AND round IS ?4`: a step's comment holds `card_id = ''`,
    /// a card's no turn and no round.
    pub(super) fn columns(self) -> (&'a str, Option<&'a str>, Option<i64>) {
        match self {
            Self::Card(card_id) => (card_id.as_str(), None, None),
            Self::Step { turn_id, round } => ("", Some(turn_id.as_str()), Some(i64::from(round))),
        }
    }
}

/// Whether the user finished the session: it is completed and carries when they did.
#[must_use]
pub fn finished_by_user(session: &Session) -> bool {
    session.status == SessionStatus::Completed && session.finished_by_user_at_utc_ms.is_some()
}

/// Whether the session is driven (launched from a flow) and its status is one the driver sets
/// when it ends a session or waits between rounds, or a pause the user asked for (kept until
/// it resumes). A later write that recomputes the status keeps it unless the user explicitly
/// reopens the session; a session run by hand always recomputes.
#[must_use]
pub const fn keeps_ended_status(session: &Session) -> bool {
    if session.launch_snapshot.is_none() {
        return false;
    }
    match session.status {
        SessionStatus::Completed
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Stopped
        | SessionStatus::Cancelled
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::BetweenRounds
        | SessionStatus::Failed => true,
        SessionStatus::Paused | SessionStatus::Pausing => session.pause_reason.is_some(),
        SessionStatus::Running | SessionStatus::NeedsYou => false,
    }
}

/// Why an `ApproveCard` gate naming a card no longer holds `session`: its card was deleted or
/// is no longer in Human Review.
#[must_use]
pub fn card_gate_closed_by(session: &Session, gate: &OpenGate) -> Option<&'static str> {
    if gate.kind != GateKind::ApproveCard {
        return None;
    }
    let id = gate.card_id.as_ref()?;
    match session.cards.iter().find(|c| &c.id == id) {
        None => Some("Closed: its card was deleted"),
        Some(c) if c.column != BoardColumn::HumanReview => {
            Some("Closed: its card left Human Review")
        }
        Some(_) => None,
    }
}

/// Why `gate` no longer waits for a decision although its row is open: its session ended,
/// its turn was deleted, or (for a card review gate) its card is gone or left Human Review.
/// `None` while it still holds the session.
#[must_use]
pub fn gate_closed_by(session: &Session, gate: &OpenGate) -> Option<&'static str> {
    let ended = match session.status {
        SessionStatus::Completed
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Cancelled
        | SessionStatus::Failed => true,
        SessionStatus::Running
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Paused
        | SessionStatus::Pausing
        | SessionStatus::BetweenRounds => false,
    };
    // A review node's gate closes with its own run, which the driver tells the store
    // (`close_run_gates`): never because its turn's status changed.
    let turn_gone =
        (gate.turn_id.as_ref()).is_some_and(|id| !session.turns.iter().any(|t| &t.id == id));
    if ended {
        Some("Closed: the session ended")
    } else if turn_gone {
        Some("Closed: its turn was deleted")
    } else {
        card_gate_closed_by(session, gate)
    }
}

/// Deterministically derives [`SessionStatus`] from turn and board-card states:
/// - Any turn in `WaitingForYou` or any card in `HumanReview` / `Blocked` -> `NeedsYou`
/// - Else any turn in `Failed` -> `Failed`
/// - Else any turn in `Running` -> `Running`
/// - Else if `!turns.is_empty()` and all turns are `Done` or `Skipped` -> `Completed`
/// - Else `Paused`
#[must_use]
pub fn compute_session_status(turns: &[SessionTurn], cards: &[SessionCard]) -> SessionStatus {
    let needs_you = turns
        .iter()
        .any(|turn| turn.status == TurnStatus::WaitingForYou)
        || cards
            .iter()
            .any(|card| matches!(card.column, BoardColumn::HumanReview | BoardColumn::Blocked));
    if needs_you {
        return SessionStatus::NeedsYou;
    }

    if turns.iter().any(|turn| turn.status == TurnStatus::Failed) {
        return SessionStatus::Failed;
    }

    if turns.iter().any(|turn| turn.status == TurnStatus::Running) {
        return SessionStatus::Running;
    }

    if !turns.is_empty()
        && turns
            .iter()
            .all(|turn| matches!(turn.status, TurnStatus::Done | TurnStatus::Skipped))
    {
        return SessionStatus::Completed;
    }

    SessionStatus::Paused
}

/// Builds a new [`SessionTurn`] from a [`CreateSessionTurnInput`], optionally enriching agent
/// roles and model labels from known [`AgentProfile`]s.
#[must_use]
pub fn build_session_turn(
    session_id: &SessionId,
    order_index: u32,
    input: CreateSessionTurnInput,
    agents_by_name_lower: &HashMap<String, AgentProfile>,
) -> SessionTurn {
    let agents = input
        .agent_names
        .into_iter()
        .map(|raw_name| {
            let trimmed_name = raw_name.trim().to_owned();
            let matched = agents_by_name_lower.get(&trimmed_name.to_lowercase());
            let (agent_id, agent_role, model_label) = match matched {
                Some(profile) => {
                    let model = match &profile.runtime {
                        AgentRuntimeConfig::CliHarness { model, .. } => model.clone(),
                        AgentRuntimeConfig::CustomProgram { .. } => "CustomProgram".to_owned(),
                    };
                    (Some(profile.id.clone()), profile.role.clone(), model)
                }
                None => (None, "Agent".to_owned(), "Default".to_owned()),
            };

            TurnAgentExecution {
                agent_id,
                agent_name: trimmed_name,
                agent_role,
                model_label,
                status: TurnStatus::Pending,
                duration_ms: 0,
                tokens: TokenUsage {
                    input_tokens: 0,
                    output_tokens: 0,
                },
                cached_tokens: 0,
                note: None,
                consult_targets: Vec::new(),
                incomplete_metrics: false,
                reported_tokens: None,
                override_audit: None,
                failure: None,
            }
        })
        .collect();

    SessionTurn {
        id: TurnId::generate(),
        session_id: session_id.clone(),
        order_index,
        round: input.round,
        title: input.title.trim().to_owned(),
        requires: input.requires,
        output_spec: input.output_spec,
        human_gate: input.human_gate,
        loop_label: input
            .loop_label
            .map(|label| label.trim().to_owned())
            .filter(|label| !label.is_empty()),
        status: TurnStatus::Pending,
        started_at_utc_ms: None,
        ended_at_utc_ms: None,
        duration_ms: 0,
        tokens: TokenUsage {
            input_tokens: 0,
            output_tokens: 0,
        },
        agents,
        outputs: Vec::new(),
        conversation: Vec::new(),
        activity: Vec::new(),
        step_id: None,
        stopped_by: None,
        spec_checks: None,
        spec_unchecked: None,
        card_progress: None,
        failure: None,
    }
}

/// Applies a [`TurnStatus`] transition to a [`SessionTurn`], updating timestamps, elapsed
/// duration, and per-agent statuses consistently. An agent's time is never the step's: it is
/// its own runs' ([`own_agent_figures`]). A turn or agent that is not `Failed` after it keeps
/// no failure: one that runs again, or succeeded on a retry, carries no earlier one.
pub fn apply_turn_status_transition(turn: &mut SessionTurn, new_status: TurnStatus, now_ms: i64) {
    turn.status = new_status;

    match new_status {
        TurnStatus::Pending => {
            for agent in &mut turn.agents {
                agent.status = TurnStatus::Pending;
            }
        }
        TurnStatus::Running => {
            if turn.started_at_utc_ms.is_none() {
                turn.started_at_utc_ms = Some(now_ms);
            }
            for agent in &mut turn.agents {
                if matches!(
                    agent.status,
                    TurnStatus::Pending | TurnStatus::WaitingForYou
                ) {
                    agent.status = TurnStatus::Running;
                }
            }
        }
        TurnStatus::WaitingForYou => {
            if turn.started_at_utc_ms.is_none() {
                turn.started_at_utc_ms = Some(now_ms);
            }
            for agent in &mut turn.agents {
                if matches!(agent.status, TurnStatus::Pending | TurnStatus::Running) {
                    agent.status = TurnStatus::WaitingForYou;
                }
            }
        }
        TurnStatus::Done | TurnStatus::Skipped | TurnStatus::Failed => {
            turn.ended_at_utc_ms = Some(now_ms);
            if let Some(started_ms) = turn.started_at_utc_ms {
                let elapsed = now_ms.saturating_sub(started_ms);
                turn.duration_ms = u64::try_from(elapsed).unwrap_or(0);
            }
            for agent in &mut turn.agents {
                agent.status = new_status;
            }
        }
    }
    if new_status != TurnStatus::Failed {
        turn.failure = None;
    }
    for agent in &mut turn.agents {
        if agent.status != TurnStatus::Failed {
            agent.failure = None;
        }
    }
}

/// Each agent of `turn` that ran in it takes its own time and tokens from its runs there
/// (FINDINGS #42): those of `runs` (the turn's, as [`crate::WorkspaceDb::step_runs`] reads them)
/// that started since the turn did in this round, its latest try of each piece of work
/// ([`flow_engine::usage_rules::agent_step_figures`]), never the step's wall time or every
/// attempt's tokens. The turn's own tokens are what all its runs spent, and stay so. Returns
/// the agents that got figures: one with no run recorded there (or no id) keeps its own.
pub fn own_agent_figures(turn: &mut SessionTurn, runs: &[StepRun]) -> BTreeSet<AgentId> {
    let since = turn.started_at_utc_ms;
    let in_round: Vec<StepRun> = (runs.iter())
        .filter(|r| since.is_none_or(|at| r.started_at_utc_ms >= at))
        .cloned()
        .collect();
    let figures = agent_step_figures(&in_round);
    for agent in &mut turn.agents {
        let own = agent.agent_id.as_ref().and_then(|id| figures.get(id));
        if let Some(own) = own {
            agent.duration_ms = own.duration_ms;
            agent.tokens = own.tokens;
            agent.reported_tokens = own.reported;
        }
    }
    figures.into_keys().collect()
}

/// An agent of a failed turn that never started did not fail: it goes back to `Pending` (it has
/// not started; a retry of the step runs it) with no time of its own. `started` are the agents
/// some invocation of the turn ran (its writers, checker and consults alike); an agent with no
/// id cannot be told apart and keeps the turn's status. Any other turn is left as it is.
pub fn unstarted_agents_not_failed(turn: &mut SessionTurn, started: &BTreeSet<AgentId>) {
    if turn.status != TurnStatus::Failed {
        return;
    }
    for agent in &mut turn.agents {
        let never_ran = agent
            .agent_id
            .as_ref()
            .is_some_and(|id| !started.contains(id));
        if never_ran && agent.status == TurnStatus::Failed {
            agent.status = TurnStatus::Pending;
            agent.duration_ms = 0;
        }
    }
}

/// An agent of a done turn that never ran in it (a per-card step whose cards all went to
/// another agent) did not finish anything: it reads `Skipped`, with no time of its own, not
/// `Done` with the step's. `started` as for [`unstarted_agents_not_failed`]; an agent with no
/// id, or one that spent tokens, keeps `Done`. Any other turn is left as it is.
pub fn unstarted_agents_skipped(turn: &mut SessionTurn, started: &BTreeSet<AgentId>) {
    if turn.status != TurnStatus::Done {
        return;
    }
    for agent in &mut turn.agents {
        let never_ran = agent
            .agent_id
            .as_ref()
            .is_some_and(|id| !started.contains(id));
        let spent = agent.tokens.input_tokens > 0 || agent.tokens.output_tokens > 0;
        if never_ran && !spent && agent.status == TurnStatus::Done {
            agent.status = TurnStatus::Skipped;
            agent.duration_ms = 0;
        }
    }
}

/// Finds the next actionable (`Pending`, `WaitingForYou`, or `Running`) [`TurnId`] after
/// `after_idx`, wrapping around to earlier turns if needed.
#[must_use]
pub fn find_next_active_turn_id(turns: &[SessionTurn], after_idx: usize) -> Option<TurnId> {
    let tail = turns.get(after_idx.saturating_add(1)..).unwrap_or(&[]);
    let head = turns.get(..after_idx).unwrap_or(&[]);

    tail.iter()
        .chain(head.iter())
        .find(|turn| {
            matches!(
                turn.status,
                TurnStatus::Pending | TurnStatus::WaitingForYou | TurnStatus::Running
            )
        })
        .map(|turn| turn.id.clone())
}

/// Creates a new [`TurnActivityItem`] stamped with `timestamp_utc_ms`, saying no level: a
/// screen reads one from its words.
#[must_use]
pub fn make_turn_activity_item(text: String, timestamp_utc_ms: i64) -> TurnActivityItem {
    TurnActivityItem {
        id: generate_prefixed_ulid("act"),
        text,
        timestamp_utc_ms,
        level: None,
    }
}

/// Creates a new [`TurnActivityItem`] that says how it reads (`level`), for a writer that knows.
#[must_use]
pub fn make_activity_item_at(
    level: ActivityLevel,
    text: String,
    timestamp_utc_ms: i64,
) -> TurnActivityItem {
    TurnActivityItem {
        level: Some(level),
        ..make_turn_activity_item(text, timestamp_utc_ms)
    }
}

/// The number of a `C-<n>` card code.
fn card_code_number(code: &str) -> Option<u32> {
    code.strip_prefix("C-")?.parse::<u32>().ok()
}

/// The highest `C-<n>` code among `cards` (0 when none).
pub(super) fn highest_card_code(cards: &[SessionCard]) -> u32 {
    (cards.iter())
        .filter_map(|card| card_code_number(&card.code))
        .max()
        .unwrap_or(0)
}

/// Generates the next sequential board card code (`C-1`, `C-2`, ...) above every code the
/// session holds and above `issued`, the highest it ever issued
/// (`WorkspaceDb::card_code_high`): a deleted card's code is never issued again, so a new
/// card never gets the branch a deleted one left. A code whose branch a card of `sid` has
/// ([`card_with_branch_of`], a typed `C 5` for `C-5`) is skipped.
#[must_use]
pub fn next_card_code(sid: &SessionId, cards: &[SessionCard], issued: u32) -> String {
    let max_suffix = highest_card_code(cards).max(issued);

    let mut candidate_num = max_suffix.saturating_add(1).max(1);
    loop {
        let candidate = format!("C-{candidate_num}");
        if card_with_branch_of(sid, cards, &candidate).is_none() {
            return candidate;
        }
        candidate_num = candidate_num.saturating_add(1);
    }
}

/// The card of session `sid` on `cards` whose branch is the one `code` makes, compared without
/// case (a file system that ignores case keeps one of the two): two such cards would share one
/// branch. `None` when `code` makes no branch.
#[must_use]
pub fn card_with_branch_of<'a>(
    sid: &SessionId,
    cards: &'a [SessionCard],
    code: &str,
) -> Option<&'a SessionCard> {
    let branch = flow_contracts::card_branch_name(sid, code)?.to_ascii_lowercase();
    let same = |c: &&SessionCard| {
        flow_contracts::card_branch_name(sid, &c.code)
            .is_some_and(|b| b.eq_ignore_ascii_case(&branch))
    };
    cards.iter().find(same)
}

/// `code`, or when another card has its branch ([`card_with_branch_of`]) the first
/// `<code>-<n>` (`n` from 2) whose branch is free: a card an agent syncs is renamed, never
/// refused.
#[must_use]
pub fn free_card_code(sid: &SessionId, cards: &[SessionCard], code: String) -> String {
    if card_with_branch_of(sid, cards, &code).is_none() {
        return code;
    }
    let mut n: u32 = 2;
    loop {
        let candidate = format!("{code}-{n}");
        if card_with_branch_of(sid, cards, &candidate).is_none() {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}

/// The JSON a session is stored as: without what a read derives (active nodes, each turn's
/// card progress, each card's round-selection mark), whoever filled it on the copy written.
pub(super) fn stored_session_json(session: &Session) -> serde_json::Result<String> {
    let mut stored = session.clone();
    stored.active_nodes = None;
    for turn in &mut stored.turns {
        turn.card_progress = None;
    }
    for card in &mut stored.cards {
        card.chosen_for_round = None;
    }
    serde_json::to_string(&stored).map(|raw| mask_json_text(&raw).into_owned())
}

pub(super) fn apply_session_folder_bindings(
    session: &mut Session,
    bindings: Option<Vec<SessionFolderBinding>>,
) {
    match bindings {
        Some(list) if !list.is_empty() => session.folder_bindings = Some(list),
        Some(_) | None if session.folder_bindings.is_some() => {
            session.folder_bindings = Some(Vec::new());
        }
        Some(_) | None => {}
    }
}

/// Where the answers to a turn's failed step checks are kept: a gate id no gate has, so they
/// never answer a real gate.
#[must_use]
pub fn check_answer_gate(turn_id: &TurnId) -> GateId {
    GateId::new(format!("chk_{turn_id}"))
}

/// What a turn says when a person asked to run a check that could not run once more.
pub const RETRY_THE_CHECK: &str = "Retry the check";

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        ActiveNodeState, AgentId, CardSize, HarnessId, InvocationBudgets, NodeId, OutputContract,
        OutputKind, SessionCard, ToolPermissions, TurnCardProgress, TurnOutputRequirement,
        TurnOutputSpec, harness::AdapterErrorClass,
    };

    use super::*;

    fn sample_card(session_id: &SessionId, code: &str, column: BoardColumn) -> SessionCard {
        SessionCard {
            owner_tag: None,
            column_entered_at_utc_ms: None,
            keep_unfinished_branch: None,
            taken_back_delivery_id: None,
            later: None,
            preselected: None,
            auto_approved: None,
            qa_passed: None,
            qa_not_passed_flag: None,
            id: CardId::generate(),
            session_id: session_id.clone(),
            code: code.to_owned(),
            title: format!("Task {code}"),
            brief: String::new(),
            acceptance_criteria: None,
            column,
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: Vec::new(),
            depends_on_codes: Vec::new(),
            assigned_agent_name: None,
            author_name: "User".to_owned(),
            round: 1,
            iteration: 1,
            max_iterations: 3,
            size: CardSize::M,
            branch_name: None,
            commits_count: 0,
            branch_gone: None,
            passed_qa_first_try: false,
            sent_back_count: 0,
            total_tokens: 0,
            updated_at_utc_ms: 2_000,
            stopped_by: None,
            conflict_retry_used: None,
            folder_commits: None,
            kind: None,
            related_card_ids: None,
            chosen_for_round: Some(true),
            chat_draft: None,
            pending_chat_return: None,
        }
    }

    fn sample_output_spec() -> TurnOutputSpec {
        TurnOutputSpec {
            requirement: TurnOutputRequirement::Optional,
            expected_kind: Some(OutputKind::Text),
            description: String::new(),
        }
    }

    fn sample_session(status: SessionStatus) -> Session {
        serde_json::from_value(serde_json::json!({
            "id": "ses_01JDOMAIN0000000000000001",
            "project_name": "P",
            "title": "S",
            "brief": "",
            "status": status,
            "yolo_enabled": false,
            "delivered_round": 0,
            "current_round": 1,
            "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName",
            "turns": [],
            "cards": [],
            "timeline": [],
            "assets": [],
            "created_at_utc_ms": 1,
            "updated_at_utc_ms": 1
        }))
        .unwrap_or_else(|e| panic!("sample session JSON must deserialize: {e}"))
    }

    #[test]
    fn turn_lifecycle_and_next_active_turn_wrap_around_cleanly() {
        let sid = SessionId::generate();
        let mut profiles = HashMap::new();
        profiles.insert(
            "architect".to_owned(),
            AgentProfile {
                id: AgentId::from("agt_arch"),
                project_id: None,
                name: "Architect".to_owned(),
                role: "System Designer".to_owned(),
                avatar_cas_hash: None,
                runtime: AgentRuntimeConfig::CliHarness {
                    provider: HarnessId::new("claude"),
                    model: "claude-sonnet".to_owned(),
                    effort: None,
                    system_prompt: String::new(),
                    main_prompt: String::new(),
                    tools: ToolPermissions {
                        read: true,
                        edit: false,
                        shell: false,
                        web: false,
                        library_item_ids: Vec::new(),
                    },
                    asset_worker: None,
                },
                output_contract: OutputContract::Text {
                    expected_files: Vec::new(),
                },
                budgets: InvocationBudgets {
                    timeout_secs: NonZeroU32::MIN,
                    max_turns: None,
                    max_consults: None,
                },
                ui_meta: None,
                loop_guard: None,
                created_at_utc_ms: 1,
                updated_at_utc_ms: 1,
                archived_at_utc_ms: None,
                deleted_at_utc_ms: None,
            },
        );
        let mut turn = build_session_turn(
            &sid,
            0,
            CreateSessionTurnInput {
                title: "  Plan  ".to_owned(),
                round: 1,
                requires: String::new(),
                output_spec: sample_output_spec(),
                human_gate: false,
                loop_label: Some("  ".to_owned()),
                agent_names: vec![" Architect ".to_owned(), "Ghost".to_owned()],
            },
            &profiles,
        );
        assert_eq!(turn.title, "Plan");
        assert_eq!(turn.loop_label, None);
        assert_eq!(turn.agents[0].agent_role, "System Designer");
        assert_eq!(turn.agents[0].model_label, "claude-sonnet");
        assert_eq!(turn.agents[1].agent_role, "Agent");

        apply_turn_status_transition(&mut turn, TurnStatus::Running, 1_000);
        assert_eq!(turn.started_at_utc_ms, Some(1_000));
        assert!(turn.agents.iter().all(|a| a.status == TurnStatus::Running));

        // The architect's own run took 1.2 s of the step's 2.5 s; the ghost has no run.
        let ran = [step_run("inv_1", "agt_arch", 1_100, 1_200, (0, 0))];
        let own = own_agent_figures(&mut turn, &ran);
        assert_eq!(own, BTreeSet::from([AgentId::from("agt_arch")]));
        apply_turn_status_transition(&mut turn, TurnStatus::Done, 3_500);
        assert_eq!(turn.ended_at_utc_ms, Some(3_500));
        assert_eq!(turn.duration_ms, 2_500);
        let times: Vec<u64> = turn.agents.iter().map(|a| a.duration_ms).collect();
        assert_eq!(
            times,
            [1_200, 0],
            "an agent's time is its own runs', never the step's"
        );

        // In a failed turn an agent that never started did not fail; one with no id keeps it.
        let mut failed = turn.clone();
        apply_turn_status_transition(&mut failed, TurnStatus::Running, 4_000);
        apply_turn_status_transition(&mut failed, TurnStatus::Failed, 5_000);
        let mut ran = failed.clone();
        unstarted_agents_not_failed(&mut failed, &BTreeSet::new());
        let first = (failed.agents[0].status, failed.agents[0].duration_ms);
        assert_eq!(first, (TurnStatus::Pending, 0));
        assert_eq!(failed.agents[1].status, TurnStatus::Failed);
        unstarted_agents_not_failed(&mut ran, &BTreeSet::from([AgentId::from("agt_arch")]));
        assert!(ran.agents.iter().all(|a| a.status == TurnStatus::Failed));

        // In a done turn an agent that never ran is skipped, with no time; one with no id, or
        // one that ran, keeps Done.
        let mut done = turn.clone();
        unstarted_agents_skipped(&mut done, &BTreeSet::new());
        let got: Vec<_> = (done.agents.iter())
            .map(|a| (a.status, a.duration_ms))
            .collect();
        assert_eq!(got, [(TurnStatus::Skipped, 0), (TurnStatus::Done, 0)]);
        let mut ran_all = turn.clone();
        unstarted_agents_skipped(&mut ran_all, &BTreeSet::from([AgentId::from("agt_arch")]));
        assert!(ran_all.agents.iter().all(|a| a.status == TurnStatus::Done));

        let mut t_waiting = turn.clone();
        t_waiting.id = TurnId::generate();
        t_waiting.status = TurnStatus::WaitingForYou;
        let mut t_done = turn.clone();
        t_done.id = TurnId::generate();
        t_done.status = TurnStatus::Done;
        let turns = [t_waiting.clone(), turn, t_done];
        assert_eq!(find_next_active_turn_id(&turns, 1), Some(t_waiting.id));
    }

    fn step_run(id: &str, agent: &str, at: i64, ms: u64, tokens: (u64, u64)) -> StepRun {
        StepRun {
            invocation_id: id.to_owned(),
            agent_id: AgentId::from(agent),
            node_id: NodeId::from(format!("node-{agent}")),
            card_id: None,
            iteration: 1,
            kind: None,
            succeeded: true,
            error_class: None,
            started_at_utc_ms: at,
            duration_ms: ms,
            tokens: TokenUsage {
                input_tokens: tokens.0,
                output_tokens: tokens.1,
            },
            reported: None,
        }
    }

    #[test]
    fn each_agent_takes_its_own_time_and_its_latest_tries_tokens_from_its_runs_this_round() {
        let sid = SessionId::new("ses_01JDOMAIN0000000000000002".to_owned());
        let input = CreateSessionTurnInput {
            title: "Build".to_owned(),
            round: 1,
            requires: String::new(),
            output_spec: sample_output_spec(),
            human_gate: false,
            loop_label: None,
            agent_names: vec![
                "Writer".to_owned(),
                "Reviewer".to_owned(),
                "Ghost".to_owned(),
            ],
        };
        let mut turn = build_session_turn(&sid, 0, input, &HashMap::new());
        turn.agents[0].agent_id = Some(AgentId::from("agt_writer"));
        turn.agents[1].agent_id = Some(AgentId::from("agt_reviewer"));
        turn.tokens = TokenUsage {
            input_tokens: 9_999,
            output_tokens: 999,
        };
        apply_turn_status_transition(&mut turn, TurnStatus::Running, 10_000);
        // A round before this one left the writer waiting for answers (its try would go on);
        // the reviewer failed once and ran again.
        let mut old = step_run("inv_old", "agt_writer", 1_000, 50_000, (5_000, 500));
        (old.succeeded, old.error_class) = (false, Some(AdapterErrorClass::Cancelled));
        let mut failed = step_run("inv_r1", "agt_reviewer", 10_500, 6_000, (900, 90));
        (failed.succeeded, failed.error_class) = (false, Some(AdapterErrorClass::InternalError));
        let mut retry = step_run("inv_r2", "agt_reviewer", 20_000, 3_000, (300, 30));
        retry.reported = Some(flow_contracts::ReportedTokens {
            input_tokens: Some(300),
            output_tokens: Some(30),
            cached_tokens: None,
        });
        let runs = [
            old,
            step_run("inv_w", "agt_writer", 10_100, 2_000, (100, 10)),
            failed,
            retry.clone(),
        ];
        let own = own_agent_figures(&mut turn, &runs);
        let ids = ["agt_writer", "agt_reviewer"].map(AgentId::from);
        assert_eq!(own, BTreeSet::from(ids));
        apply_turn_status_transition(&mut turn, TurnStatus::Done, 30_000);
        let got: Vec<_> = (turn.agents.iter())
            .map(|a| (a.duration_ms, a.tokens.input_tokens, a.tokens.output_tokens))
            .collect();
        assert_eq!(got, [(2_000, 100, 10), (3_000, 300, 30), (0, 0, 0)]);
        assert_eq!(turn.agents[1].reported_tokens, retry.reported);
        assert_eq!(turn.agents[0].reported_tokens, None);
        assert_eq!(
            turn.duration_ms, 20_000,
            "the step's own time is its wall time"
        );
        assert_eq!(
            turn.tokens.input_tokens, 9_999,
            "the step keeps what all its runs spent"
        );
    }

    #[test]
    fn card_code_generation_respects_issued_high_water_and_branch_collisions() {
        let sid = SessionId::new("ses_01JDOMAIN0000000000000001".to_owned());
        let cards = vec![
            sample_card(&sid, "C-1", BoardColumn::Backlog),
            // Space normalizes to the same branch suffix as C-4 on case-insensitive FS.
            sample_card(&sid, "c 4", BoardColumn::InProgress),
        ];
        assert_eq!(next_card_code(&sid, &cards, 0), "C-2");
        assert_eq!(next_card_code(&sid, &cards, 3), "C-5");
        assert!(card_with_branch_of(&sid, &cards, "C-4").is_some());
        assert_eq!(free_card_code(&sid, &cards, "C-1".to_owned()), "C-1-2");
        assert_eq!(free_card_code(&sid, &cards, "C-9".to_owned()), "C-9");
    }

    #[test]
    fn gate_closed_by_and_stored_session_json_enforce_invariants() {
        let mut session = sample_session(SessionStatus::Running);
        let card = sample_card(&session.id, "C-1", BoardColumn::InProgress);
        let missing_card_id = CardId::generate();
        let card_id = card.id.clone();
        session.cards.push(card);

        let mk_gate = |kind: GateKind, turn_id: Option<TurnId>, cid: Option<CardId>| OpenGate {
            gate_id: GateId::new("gat_1"),
            session_id: session.id.clone(),
            kind,
            version: NonZeroU32::MIN,
            prompt: String::new(),
            turn_id,
            card_id: cid,
            node_id: None,
            opened_at_utc_ms: 1,
            closed_note: None,
            run_id: None,
            sends_back: None,
        };

        assert_eq!(
            gate_closed_by(
                &session,
                &mk_gate(GateKind::ApproveCard, None, Some(card_id))
            ),
            Some("Closed: its card left Human Review")
        );
        assert_eq!(
            gate_closed_by(
                &session,
                &mk_gate(GateKind::ApproveCard, None, Some(missing_card_id))
            ),
            Some("Closed: its card was deleted")
        );
        assert_eq!(
            gate_closed_by(
                &session,
                &mk_gate(GateKind::NodeHumanReview, Some(TurnId::generate()), None)
            ),
            Some("Closed: its turn was deleted")
        );

        session.status = SessionStatus::Completed;
        session.finished_by_user_at_utc_ms = Some(42);
        assert!(finished_by_user(&session));
        assert_eq!(
            gate_closed_by(&session, &mk_gate(GateKind::NodeHumanReview, None, None)),
            Some("Closed: the session ended")
        );

        // Derived fields are stripped from stored JSON while secrets are masked.
        session.active_nodes = Some(vec![ActiveNodeState {
            node_id: NodeId::from("n1"),
            card_ids: Vec::new(),
            active_count: 1,
        }]);
        session.brief = format!("key {}sk-{}", "", "a1".repeat(12));
        let mut t = build_session_turn(
            &session.id,
            0,
            CreateSessionTurnInput {
                title: "Step".to_owned(),
                round: 1,
                requires: String::new(),
                output_spec: sample_output_spec(),
                human_gate: false,
                loop_label: None,
                agent_names: Vec::new(),
            },
            &HashMap::new(),
        );
        t.card_progress = Some(TurnCardProgress {
            moved_on: 1,
            selected: 2,
        });
        session.turns.push(t);
        let raw = stored_session_json(&session).unwrap_or_default();
        assert!(!raw.contains("active_nodes"));
        assert!(!raw.contains("card_progress"));
        assert!(!raw.contains("chosen_for_round"));
        assert!(!raw.contains(&"a1".repeat(12)));

        let turn_id = TurnId::new("trn_abc");
        assert_eq!(check_answer_gate(&turn_id), GateId::new("chk_trn_abc"));
        let step_subj = CommentSubject::Step {
            turn_id: &turn_id,
            round: 2,
        };
        assert_eq!(step_subj.columns(), ("", Some("trn_abc"), Some(2)));
    }
}
