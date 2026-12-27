#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    num::NonZeroU32,
};

use flow_contracts::{
    Actor, AgentProfile, AgentRuntimeConfig, AssetCatalogId, AssetHandle, AttemptEnd, Blake3Hash,
    BoardColumn, CardExecutionState, CardId, CreateSessionTurnInput, EventStore,
    FieldValidationError, GateDecision, GateDecisionRecord, GateId, GateKind, MAX_CHILD_DEPTH,
    MAX_CHILDREN_PER_SESSION, NewEvent, NodeId, OpenGate, ProjectId, ProjectSpecStatus,
    ReviewComment, ReviewCommentAnchorStatus, ReviewCommentId, ReviewCommentSide,
    ReviewCommentState, RunId, Session, SessionCard, SessionCheckpoint, SessionEvent,
    SessionFolderBinding, SessionId, SessionStatus, SessionTurn, SpecId, TokenUsage,
    TurnActivityItem, TurnAgentExecution, TurnId, TurnStatus, generate_prefixed_ulid, now_utc_ms,
    session_runtime::CutRunRecord,
};
pub use flow_engine::attention::WENT_ON_UNCHECKED;
use flow_engine::attention::check_failed;
use flow_engine::session_engine::lifecycle::is_ended;
use flow_engine::{mask_json_text, mask_secrets};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use crate::{
    db::{WorkspaceDb, asset_kind_to_str},
    error::DaemonError,
    event_store::WorkspaceEventStore,
    projects_db::project_spec_status_to_str,
};

/// Pure serialization of [`SessionStatus`] to its canonical SQLite text representation.
#[must_use]
pub const fn session_status_to_str(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Running => "Running",
        SessionStatus::NeedsYou => "NeedsYou",
        SessionStatus::Paused => "Paused",
        SessionStatus::BetweenRounds => "BetweenRounds",
        SessionStatus::Completed => "Completed",
        SessionStatus::Failed => "Failed",
        SessionStatus::Stopped => "Stopped",
        SessionStatus::StoppedAtLimit => "StoppedAtLimit",
        SessionStatus::Pausing => "Pausing",
        SessionStatus::Cancelled => "Cancelled",
        SessionStatus::BlockedNeedsYou => "BlockedNeedsYou",
    }
}

/// Pure parser from SQLite text representation to [`SessionStatus`].
pub fn session_status_from_str(raw: &str) -> Result<SessionStatus, DaemonError> {
    match raw {
        "Running" => Ok(SessionStatus::Running),
        "NeedsYou" => Ok(SessionStatus::NeedsYou),
        "Paused" => Ok(SessionStatus::Paused),
        "BetweenRounds" => Ok(SessionStatus::BetweenRounds),
        "Completed" => Ok(SessionStatus::Completed),
        "Failed" => Ok(SessionStatus::Failed),
        "Stopped" => Ok(SessionStatus::Stopped),
        "StoppedAtLimit" => Ok(SessionStatus::StoppedAtLimit),
        "Pausing" => Ok(SessionStatus::Pausing),
        "Cancelled" => Ok(SessionStatus::Cancelled),
        "BlockedNeedsYou" => Ok(SessionStatus::BlockedNeedsYou),
        other => Err(DaemonError::Database(format!(
            "unrecognized SessionStatus in database: '{other}'"
        ))),
    }
}

const fn review_comment_side_to_str(side: ReviewCommentSide) -> &'static str {
    match side {
        ReviewCommentSide::Old => "Old",
        ReviewCommentSide::New => "New",
    }
}

fn review_comment_side_from_str(raw: &str) -> Result<ReviewCommentSide, DaemonError> {
    match raw {
        "Old" => Ok(ReviewCommentSide::Old),
        "New" => Ok(ReviewCommentSide::New),
        other => Err(DaemonError::Database(format!(
            "unrecognized ReviewCommentSide in database: '{other}'"
        ))),
    }
}

const fn review_comment_state_to_str(state: ReviewCommentState) -> &'static str {
    match state {
        ReviewCommentState::Draft => "Draft",
        ReviewCommentState::Open => "Open",
        ReviewCommentState::Resolved => "Resolved",
    }
}

fn review_comment_state_from_str(raw: &str) -> Result<ReviewCommentState, DaemonError> {
    match raw {
        "Draft" => Ok(ReviewCommentState::Draft),
        "Open" => Ok(ReviewCommentState::Open),
        "Resolved" => Ok(ReviewCommentState::Resolved),
        other => Err(DaemonError::Database(format!(
            "unrecognized ReviewCommentState in database: '{other}'"
        ))),
    }
}

const fn review_comment_anchor_status_to_str(status: ReviewCommentAnchorStatus) -> &'static str {
    match status {
        ReviewCommentAnchorStatus::Anchored => "Anchored",
        ReviewCommentAnchorStatus::LineChanged => "LineChanged",
    }
}

fn review_comment_anchor_status_from_str(
    raw: &str,
) -> Result<ReviewCommentAnchorStatus, DaemonError> {
    match raw {
        "Anchored" => Ok(ReviewCommentAnchorStatus::Anchored),
        "LineChanged" => Ok(ReviewCommentAnchorStatus::LineChanged),
        other => Err(DaemonError::Database(format!(
            "unrecognized ReviewCommentAnchorStatus in database: '{other}'"
        ))),
    }
}

fn row_to_review_comment(row: &SqliteRow) -> Result<ReviewComment, DaemonError> {
    let start_line_raw: i64 = row.try_get("start_line")?;
    let end_line_raw: i64 = row.try_get("end_line")?;
    let start_line = u32::try_from(start_line_raw)
        .map_err(|_| DaemonError::Database(format!("invalid start_line: {start_line_raw}")))?;
    let end_line = u32::try_from(end_line_raw)
        .map_err(|_| DaemonError::Database(format!("invalid end_line: {end_line_raw}")))?;
    let side_raw: String = row.try_get("side")?;
    let state_raw: String = row.try_get("state")?;
    let anchor_raw: String = row.try_get("anchor_status")?;
    // A comment on a step's change holds `card_id = ''` (CHANGES-01B).
    let card_raw: String = row.try_get("card_id")?;
    let round = row
        .try_get::<Option<i64>, _>("round")?
        .map(|raw| {
            u32::try_from(raw).map_err(|_| DaemonError::Database(format!("invalid round: {raw}")))
        })
        .transpose()?;
    let asset_id: Option<String> = row.try_get("asset_id")?;
    let media_anchor_json: Option<String> = row.try_get("media_anchor_json")?;
    let media_anchor = media_anchor_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;
    Ok(ReviewComment {
        id: ReviewCommentId::new(row.try_get::<String, _>("id")?),
        session_id: SessionId::new(row.try_get::<String, _>("session_id")?),
        card_id: (!card_raw.is_empty()).then(|| CardId::new(card_raw)),
        turn_id: row
            .try_get::<Option<String>, _>("turn_id")?
            .map(TurnId::new),
        round,
        folder_id: row.try_get("folder_id")?,
        commit_sha: row.try_get("commit_sha")?,
        path: row.try_get("path")?,
        side: review_comment_side_from_str(&side_raw)?,
        start_line,
        end_line,
        line_text: row.try_get("line_text")?,
        body: row.try_get("body")?,
        state: review_comment_state_from_str(&state_raw)?,
        developer_answer: row.try_get("developer_answer")?,
        anchor_status: review_comment_anchor_status_from_str(&anchor_raw)?,
        created_at_ms: row.try_get("created_at_ms")?,
        updated_at_ms: row.try_get("updated_at_ms")?,
        asset_id: asset_id.map(AssetCatalogId::new),
        media_anchor,
    })
}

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
    fn columns(self) -> (&'a str, Option<&'a str>, Option<i64>) {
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
/// it resumes). A later
/// write that recomputes the status keeps it unless the user explicitly reopens the session;
/// a session run by hand always recomputes.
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
    }
}

/// Applies a [`TurnStatus`] transition to a [`SessionTurn`], updating timestamps, elapsed
/// duration, and per-agent statuses consistently.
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
                if agent.duration_ms == 0 {
                    agent.duration_ms = turn.duration_ms;
                }
            }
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

/// Creates a new [`TurnActivityItem`] stamped with `timestamp_utc_ms`.
#[must_use]
pub fn make_turn_activity_item(text: String, timestamp_utc_ms: i64) -> TurnActivityItem {
    TurnActivityItem {
        id: generate_prefixed_ulid("act"),
        text,
        timestamp_utc_ms,
    }
}

/// The number of a `C-<n>` card code.
fn card_code_number(code: &str) -> Option<u32> {
    code.strip_prefix("C-")?.parse::<u32>().ok()
}

/// The highest `C-<n>` code among `cards` (0 when none).
fn highest_card_code(cards: &[SessionCard]) -> u32 {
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
fn stored_session_json(session: &Session) -> serde_json::Result<String> {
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

fn row_to_session(
    row: &SqliteRow,
    project_override: Option<(&ProjectId, &str)>,
) -> Result<Session, DaemonError> {
    let session_json: String = row.try_get("session_json")?;
    let col_spec_id: Option<String> = row.try_get("spec_id")?;
    let col_spec_version: Option<i64> = row.try_get("spec_version")?;
    let col_snapshot: Option<String> = row.try_get("launch_snapshot_json")?;
    let col_first_version: Option<i64> = row.try_get("first_version_at_utc_ms")?;
    let mut session: Session = serde_json::from_str(&session_json)?;
    // Written once outside the session's JSON: the column is the record.
    session.first_version_at_utc_ms = col_first_version;
    // The archive and delete marks are their columns (step 65), never the JSON.
    let mark = |col: &str| row.try_get::<Option<i64>, _>(col).ok().flatten();
    session.archived_at_utc_ms = mark("archived_at_utc_ms");
    session.deleted_at_utc_ms = mark("deleted_at_utc_ms");
    // The launch snapshot is written once at insert; the column wins over later rewrites.
    if let Some(raw) = col_snapshot {
        session.launch_snapshot = Some(serde_json::from_str(&raw)?);
    }
    if session.spec_id.is_none()
        && let Some(raw_id) = col_spec_id
    {
        session.spec_id = Some(SpecId::new(raw_id));
    }
    if session.spec_version.is_none()
        && let Some(ver) = col_spec_version
    {
        session.spec_version = u32::try_from(ver).ok();
    }
    if let Some((pid, pname)) = project_override {
        session.project_id = Some(pid.clone());
        session.project_name = pname.to_owned();
    }
    Ok(session)
}

fn apply_session_folder_bindings(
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

/// The keyset of a page of sessions: those after the `(updated_at_utc_ms, id)` bound to `?1`
/// and `?2` in [`WorkspaceDb::list_sessions`] order (no bound: from the newest).
const PAGE_AFTER: &str =
    "WHERE (?1 IS NULL OR updated_at_utc_ms < ?1 OR (updated_at_utc_ms = ?1 AND id > ?2))";
/// The same page of top sessions only: none inside another.
const PAGE_AFTER_TOP: &str = "WHERE (?1 IS NULL OR updated_at_utc_ms < ?1 OR (updated_at_utc_ms = ?1 AND id > ?2)) \
     AND parent_session_id IS NULL";

/// The binds of a page of sessions: the keyset of the last one shown, and the limit.
type SessionPage = (Option<i64>, Option<String>, i64);

/// The sessions that have not ended: a failed one keeps its failed turn and is kept.
const NOT_ENDED: &str =
    "WHERE status NOT IN ('Completed', 'Stopped', 'StoppedAtLimit', 'Cancelled')";

impl WorkspaceDb {
    /// Names `branch` as the session's branch in `folder_id` (made from `target`) unless its
    /// binding names one already, and returns the name the binding holds. The binding keeps
    /// the target it was launched with: the one branch its deliveries go to (none when empty).
    pub async fn bind_session_branch(
        &self,
        session_id: &SessionId,
        folder_id: &str,
        target: &str,
        branch: &str,
    ) -> Result<String, DaemonError> {
        let held: String = sqlx::query_scalar(
            "INSERT INTO session_folders (session_id, folder_id, target_branch, session_branch)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(session_id, folder_id) DO UPDATE SET
             session_branch = COALESCE(session_folders.session_branch, excluded.session_branch),
             target_branch = COALESCE(session_folders.target_branch, excluded.target_branch)
             RETURNING session_branch",
        )
        .bind(session_id.as_str())
        .bind(folder_id)
        .bind(Some(target).filter(|t| !t.is_empty()))
        .bind(branch)
        .fetch_one(self.pool())
        .await?;
        Ok(held)
    }

    /// The latest attempt of the child session `parent`'s flow step started for its work
    /// `run_key` (`RunKey::to_string()`), and how many children `parent` started in all.
    pub async fn find_child_session(
        &self,
        parent: &SessionId,
        run_key: &str,
    ) -> Result<(Option<Session>, u32), DaemonError> {
        let (id, count): (Option<String>, i64) = sqlx::query_as(
            "SELECT (SELECT id FROM sessions WHERE parent_session_id = ?1 AND parent_run_key = ?2
             ORDER BY parent_attempt DESC LIMIT 1),
             (SELECT COUNT(*) FROM sessions WHERE parent_session_id = ?1)",
        )
        .bind(parent.as_str())
        .bind(run_key)
        .fetch_one(self.pool())
        .await?;
        let count = u32::try_from(count).unwrap_or(u32::MAX);
        match id {
            Some(id) => Ok((self.get_session(&SessionId::new(id), None).await?, count)),
            None => Ok((None, count)),
        }
    }

    /// The sessions `parent`'s flow steps started, oldest first, at most
    /// [`MAX_CHILDREN_PER_SESSION`]; with `live_only` only those that have not ended.
    pub async fn child_session_ids(
        &self,
        parent: &SessionId,
        live_only: bool,
    ) -> Result<Vec<SessionId>, DaemonError> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM sessions WHERE parent_session_id = ?1 AND (?2 = 0 OR status NOT IN
             ('Completed', 'Failed', 'Stopped', 'StoppedAtLimit', 'Cancelled'))
             ORDER BY created_at_utc_ms LIMIT ?3",
        )
        .bind(parent.as_str())
        .bind(live_only)
        .bind(i64::from(MAX_CHILDREN_PER_SESSION))
        .fetch_all(self.pool())
        .await?;
        Ok(ids.into_iter().map(SessionId::new).collect())
    }

    /// The tree of the top session `top`: it first, then the sessions inside it a level at a
    /// time, each level oldest first; at most [`MAX_CHILD_DEPTH`] levels below the top and
    /// [`MAX_CHILDREN_PER_SESSION`] sessions inside each one. Empty when `top` is gone.
    pub async fn session_tree(
        &self,
        top: &SessionId,
        project_override: Option<(&ProjectId, &str)>,
    ) -> Result<Vec<Session>, DaemonError> {
        let Some(first) = self.get_session(top, project_override).await? else {
            return Ok(Vec::new());
        };
        let (mut tree, mut level) = (vec![first], vec![top.clone()]);
        for _ in 0..MAX_CHILD_DEPTH {
            let mut below = Vec::new();
            for parent in &level {
                below.extend(self.child_session_ids(parent, false).await?);
            }
            for id in &below {
                tree.extend(self.get_session(id, project_override).await?);
            }
            if below.is_empty() {
                break;
            }
            level = below;
        }
        Ok(tree)
    }

    /// What `session` waits for the person on in the store: its open gates and its questions
    /// not answered yet; nothing once it ended.
    pub async fn count_waiting(&self, session: &Session) -> Result<u32, DaemonError> {
        if is_ended(session.status) {
            return Ok(0);
        }
        let gates = self.list_gates(Some(&session.id)).await?;
        let open =
            (gates.iter()).filter(|(gate, open)| *open && gate_closed_by(session, gate).is_none());
        let asked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_questions WHERE session_id = ?1 AND answered_by IS NULL",
        )
        .bind(session.id.as_str())
        .fetch_one(self.pool())
        .await?;
        let open = u32::try_from(open.count()).unwrap_or(u32::MAX);
        Ok(open.saturating_add(u32::try_from(asked).unwrap_or(0)))
    }

    /// Whether `parent`'s log already tells that its child `child` ended.
    pub async fn child_end_logged(
        &self,
        parent: &SessionId,
        child: &SessionId,
    ) -> Result<bool, DaemonError> {
        let found: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM events WHERE session_id = ?1
             AND kind = 'session.child_session_ended' AND instr(payload_json, ?2) > 0)",
        )
        .bind(parent.as_str())
        .bind(format!("\"{}\"", child.as_str()))
        .fetch_one(self.pool())
        .await?;
        Ok(found != 0)
    }

    /// Raises the round limit of the session's launch snapshot to `max_rounds` (never lowers
    /// it): the one change a snapshot takes after launch, when a completed session is reopened
    /// with one more round to fix a delivery conflict.
    pub async fn raise_snapshot_max_rounds(
        &self,
        session_id: &SessionId,
        max_rounds: NonZeroU32,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            "UPDATE sessions SET launch_snapshot_json =
             json_set(launch_snapshot_json, '$.max_rounds', ?2)
             WHERE id = ?1 AND launch_snapshot_json IS NOT NULL
             AND COALESCE(json_extract(launch_snapshot_json, '$.max_rounds'), 0) < ?2",
        )
        .bind(session_id.as_str())
        .bind(i64::from(max_rounds.get()))
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Records `at` as the session's first version unless one is recorded already, and says
    /// whether this call recorded it: set once, never changed after.
    pub async fn set_first_version(
        &self,
        session_id: &SessionId,
        at: i64,
    ) -> Result<bool, DaemonError> {
        let set = sqlx::query(
            "UPDATE sessions SET first_version_at_utc_ms = ?2
             WHERE id = ?1 AND first_version_at_utc_ms IS NULL",
        )
        .bind(session_id.as_str())
        .bind(at)
        .execute(self.pool())
        .await?;
        Ok(set.rows_affected() == 1)
    }

    /// The highest `C-<n>` card code the session ever held (kept across card deletes), 0 for
    /// none or an unknown session.
    pub async fn card_code_high(&self, session_id: &SessionId) -> Result<u32, DaemonError> {
        let high: Option<i64> =
            sqlx::query_scalar("SELECT card_code_high FROM sessions WHERE id = ?1")
                .bind(session_id.as_str())
                .fetch_optional(self.pool())
                .await?;
        Ok(high.and_then(|h| u32::try_from(h).ok()).unwrap_or(0))
    }

    /// Writes one attempt's checkpoint, replacing the row of the same key. A whole-step
    /// checkpoint is keyed with an empty `card_id`, never NULL.
    pub async fn save_checkpoint(&self, cp: &SessionCheckpoint) -> Result<(), DaemonError> {
        let mut conn = self.pool().acquire().await?;
        save_checkpoint_on(&mut conn, cp).await
    }

    /// Keeps a CLI run a stop cut, so the work can resume; keeping it again changes nothing.
    pub async fn save_cut_run(&self, cut: &CutRunRecord) -> Result<(), DaemonError> {
        let reason = serde_json::to_value(cut.cut_reason)?;
        let cli_session_id = cut.cli_session_id.as_deref().map(mask_secrets);
        sqlx::query(
            "INSERT OR IGNORE INTO cut_runs (session_id, run_id, node_id, attempt,
                cli_session_id, patch_asset_hash, cut_reason, cut_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(cut.session_id.as_str())
        .bind(cut.run_id.as_str())
        .bind(cut.node_id.as_str())
        .bind(i64::from(cut.attempt.get()))
        .bind(cli_session_id.as_deref())
        .bind(cut.patch_asset_hash.as_ref().map(Blake3Hash::as_str))
        .bind(reason.as_str().unwrap_or_default())
        .bind(cut.cut_at_utc_ms)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The cut runs of a session, oldest first.
    pub async fn list_cut_runs(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<CutRunRecord>, DaemonError> {
        let rows = sqlx::query(
            "SELECT run_id, node_id, attempt, cli_session_id, patch_asset_hash, cut_reason,
                cut_at_utc_ms FROM cut_runs WHERE session_id = ?1 ORDER BY rowid",
        )
        .bind(session_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| -> Result<CutRunRecord, DaemonError> {
                let attempt = u32::try_from(row.try_get::<i64, _>("attempt")?).unwrap_or(1);
                let reason = serde_json::Value::String(row.try_get("cut_reason")?);
                let hash: Option<String> = row.try_get("patch_asset_hash")?;
                Ok(CutRunRecord {
                    session_id: session_id.clone(),
                    run_id: RunId::new(row.try_get::<String, _>("run_id")?),
                    node_id: NodeId::new(row.try_get::<String, _>("node_id")?),
                    attempt: NonZeroU32::new(attempt).unwrap_or(NonZeroU32::MIN),
                    cli_session_id: row.try_get("cli_session_id")?,
                    patch_asset_hash: hash.map(Blake3Hash),
                    cut_reason: serde_json::from_value(reason)?,
                    cut_at_utc_ms: row.try_get("cut_at_utc_ms")?,
                })
            })
            .collect()
    }

    /// Every checkpoint of a session in the order its attempts started (so oldest attempt
    /// first within each unit).
    pub async fn list_checkpoints(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<SessionCheckpoint>, DaemonError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT checkpoint_json FROM session_checkpoints WHERE session_id = ?1
             ORDER BY rowid",
        )
        .bind(session_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|(raw,)| serde_json::from_str(raw).map_err(DaemonError::from))
            .collect()
    }

    /// Lists all persisted sessions in this workspace store ordered by `updated_at_utc_ms DESC`.
    pub async fn list_sessions(
        &self,
        project_override: Option<(&ProjectId, &str)>,
    ) -> Result<Vec<Session>, DaemonError> {
        self.read_sessions(project_override, "", None, true).await
    }

    /// At most `limit` sessions in the order of [`Self::list_sessions`], those after `after`
    /// (the `updated_at_utc_ms` and id of the last session a page showed); archived ones only
    /// with `include_archived`, left out before the limit.
    pub async fn list_sessions_page(
        &self,
        project_override: Option<(&ProjectId, &str)>,
        after: Option<(i64, String)>,
        limit: u32,
        top_only: bool,
        include_archived: bool,
    ) -> Result<Vec<Session>, DaemonError> {
        let page = (
            after.as_ref().map(|a| a.0),
            after.map(|a| a.1),
            i64::from(limit),
        );
        let filter = if top_only { PAGE_AFTER_TOP } else { PAGE_AFTER };
        self.read_sessions(project_override, filter, Some(page), include_archived)
            .await
    }

    /// At most `limit` runs of this store, the newest first, those after `after` (the start
    /// time and id of the last run a page showed).
    pub async fn list_runs_page(
        &self,
        after: Option<(i64, String)>,
        limit: u32,
    ) -> Result<Vec<flow_contracts::RunSummary>, DaemonError> {
        let rows = sqlx::query(
            "SELECT id, flow_id, status, started_at_ms, finished_at_ms, input_tokens, output_tokens
             FROM runs WHERE (?1 IS NULL OR started_at_ms < ?1 OR (started_at_ms = ?1 AND id > ?2))
             ORDER BY started_at_ms DESC, id ASC LIMIT ?3",
        )
        .bind(after.as_ref().map(|a| a.0))
        .bind(after.map(|a| a.1))
        .bind(i64::from(limit))
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(crate::db::row_to_run_summary).collect()
    }

    /// The sessions that have not ended, ordered as [`Self::list_sessions`]: a failed one is
    /// kept (it keeps its failed turn), a completed, stopped or cancelled one is never read.
    pub async fn list_sessions_waiting(
        &self,
        project_override: Option<(&ProjectId, &str)>,
    ) -> Result<Vec<Session>, DaemonError> {
        self.read_sessions(project_override, NOT_ENDED, None, true)
            .await
    }

    /// The sessions `filter` (a constant `WHERE` clause, or empty) keeps, with their folders;
    /// with `page`, the binds of [`PAGE_AFTER`] and at most its limit of them; archived ones only
    /// `with_archived`.
    async fn read_sessions(
        &self,
        project_override: Option<(&ProjectId, &str)>,
        filter: &'static str,
        page: Option<SessionPage>,
        with_archived: bool,
    ) -> Result<Vec<Session>, DaemonError> {
        let tail = if page.is_some() { "LIMIT ?3" } else { "" };
        // A deleted session waits in Recently Deleted: no list shows it.
        let live = if with_archived {
            "deleted_at_utc_ms IS NULL"
        } else {
            "deleted_at_utc_ms IS NULL AND archived_at_utc_ms IS NULL"
        };
        let filter = if filter.is_empty() {
            format!("WHERE {live}")
        } else {
            format!("{filter} AND {live}")
        };
        let ids = format!(
            "SELECT id FROM sessions {filter} ORDER BY updated_at_utc_ms DESC, id ASC {tail}"
        );
        let sql = format!(
            "SELECT session_json, spec_id, spec_version, launch_snapshot_json,
             first_version_at_utc_ms, archived_at_utc_ms, deleted_at_utc_ms
             FROM sessions {filter}
             ORDER BY updated_at_utc_ms DESC, id ASC {tail}"
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        let folder_sql = format!(
            "SELECT session_id, folder_id, target_branch, session_branch
             FROM session_folders WHERE session_id IN ({ids})
             ORDER BY session_id ASC, rowid ASC"
        );
        let mut folders = sqlx::query_as(sqlx::AssertSqlSafe(folder_sql));
        if let Some((ms, id, limit)) = page {
            query = query.bind(ms).bind(id.clone()).bind(limit);
            folders = folders.bind(ms).bind(id).bind(limit);
        }
        let rows = query.fetch_all(self.pool()).await?;
        let folder_rows: Vec<(String, String, Option<String>, Option<String>)> =
            folders.fetch_all(self.pool()).await?;

        let mut bindings_by_session: HashMap<String, Vec<SessionFolderBinding>> = HashMap::new();
        for (sid, folder_id, target_branch, session_branch) in folder_rows {
            bindings_by_session
                .entry(sid)
                .or_default()
                .push(SessionFolderBinding {
                    folder_id,
                    target_branch,
                    session_branch,
                });
        }

        let mut sessions = rows
            .iter()
            .map(|row| row_to_session(row, project_override))
            .collect::<Result<Vec<_>, _>>()?;
        for session in &mut sessions {
            let bindings = bindings_by_session.remove(session.id.as_str());
            apply_session_folder_bindings(session, bindings);
        }
        Ok(sessions)
    }

    /// Loads a [`Session`] by [`SessionId`], or `None` if absent or deleted.
    pub async fn get_session(
        &self,
        id: &SessionId,
        project_override: Option<(&ProjectId, &str)>,
    ) -> Result<Option<Session>, DaemonError> {
        self.read_session(id, project_override, false).await
    }

    /// The session `id` and every session inside it (`top_session_id`), deleted or not.
    pub async fn session_tree_with_deleted(
        &self,
        id: &SessionId,
    ) -> Result<Vec<Session>, DaemonError> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM sessions WHERE id = ?1 OR top_session_id = ?1 ORDER BY created_at_utc_ms",
        )
        .bind(id.as_str())
        .fetch_all(self.pool())
        .await?;
        let mut tree = Vec::with_capacity(ids.len());
        for one in ids {
            tree.extend(self.read_session(&SessionId::new(one), None, true).await?);
        }
        Ok(tree)
    }

    /// Sets (`Some`) or clears the archive mark (or with `deleted`, the soft-delete mark of a
    /// top session) of `id` and every session inside it; `false` when none changed. Nothing
    /// else changes: a restore gets back all they held.
    pub async fn set_session_mark(
        &self,
        id: &SessionId,
        deleted: bool,
        at: Option<i64>,
    ) -> Result<bool, DaemonError> {
        let sql = if deleted {
            "UPDATE sessions SET deleted_at_utc_ms = ?2 WHERE (id = ?1 OR top_session_id = ?1)
             AND (deleted_at_utc_ms IS NULL) = (?2 IS NOT NULL)
             AND EXISTS (SELECT 1 FROM sessions WHERE id = ?1 AND parent_session_id IS NULL)"
        } else {
            "UPDATE sessions SET archived_at_utc_ms = ?2
             WHERE (id = ?1 OR top_session_id = ?1) AND deleted_at_utc_ms IS NULL"
        };
        let done = sqlx::query(sql).bind(id.as_str()).bind(at);
        Ok(done.execute(self.pool()).await?.rows_affected() > 0)
    }

    /// The deleted top sessions: id, title and when each was deleted, the newest first.
    pub async fn list_deleted_sessions(
        &self,
    ) -> Result<Vec<(SessionId, String, i64)>, DaemonError> {
        let rows: Vec<(String, Option<String>, i64)> = sqlx::query_as(
            "SELECT id, json_extract(session_json, '$.title'), deleted_at_utc_ms FROM sessions
             WHERE deleted_at_utc_ms IS NOT NULL AND parent_session_id IS NULL
             ORDER BY deleted_at_utc_ms DESC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;
        let rows = rows.into_iter();
        Ok(rows
            .map(|(id, title, at)| (SessionId::new(id), title.unwrap_or_default(), at))
            .collect())
    }

    /// Keeps the branches chosen at the delete of the top session `id` for its purge (none
    /// clears them), in its row: the trash record.
    pub async fn set_purge_branches(
        &self,
        id: &SessionId,
        names: &[flow_contracts::ChosenBranch],
    ) -> Result<(), DaemonError> {
        let names = serde_json::to_string(names)?;
        sqlx::query(
            "UPDATE sessions SET session_json = CASE WHEN ?2 = '[]'
                THEN json_remove(session_json, '$.purge_branches')
                ELSE json_set(session_json, '$.purge_branches', json(?2)) END
             WHERE id = ?1",
        )
        .bind(id.as_str())
        .bind(names)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The branches [`Self::set_purge_branches`] kept for the session `id`; a value that does
    /// not read as (folder, branch) pairs is none, never all.
    pub async fn purge_branches(
        &self,
        id: &SessionId,
    ) -> Result<Vec<flow_contracts::ChosenBranch>, DaemonError> {
        let raw: Option<Option<String>> = sqlx::query_scalar(
            "SELECT json_extract(session_json, '$.purge_branches') FROM sessions WHERE id = ?1",
        )
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?;
        let raw = raw.flatten();
        Ok(raw
            .and_then(|r| serde_json::from_str(&r).ok())
            .unwrap_or_default())
    }

    /// The result branches every run of this store published.
    pub async fn list_run_result_branches(&self) -> Result<Vec<String>, DaemonError> {
        let names: Vec<Option<String>> = sqlx::query_scalar(
            "SELECT DISTINCT json_extract(b.value, '$.branch')
             FROM runs, json_each(runs.result_branches_json) AS b
             WHERE runs.result_branches_json IS NOT NULL",
        )
        .fetch_all(self.pool())
        .await?;
        Ok(names.into_iter().flatten().collect())
    }

    /// The archive and delete marks of every marked session, by id, for search hits.
    pub async fn session_marks(
        &self,
    ) -> Result<HashMap<String, (Option<i64>, Option<i64>)>, DaemonError> {
        let rows: Vec<(String, Option<i64>, Option<i64>)> = sqlx::query_as(
            "SELECT id, archived_at_utc_ms, deleted_at_utc_ms FROM sessions
             WHERE archived_at_utc_ms IS NOT NULL OR deleted_at_utc_ms IS NOT NULL",
        )
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(|(id, a, d)| (id, (a, d))).collect())
    }

    /// How many agent runs the sessions `ids` hold (every session's with `None`).
    pub async fn count_session_runs(&self, ids: Option<&[SessionId]>) -> Result<u32, DaemonError> {
        let list = ids.map(|ids| serde_json::to_string(&ids)).transpose()?;
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM invocations
             WHERE ?1 IS NULL OR session_id IN (SELECT value FROM json_each(?1))",
        )
        .bind(list)
        .fetch_one(self.pool())
        .await?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    async fn read_session(
        &self,
        id: &SessionId,
        project_override: Option<(&ProjectId, &str)>,
        with_deleted: bool,
    ) -> Result<Option<Session>, DaemonError> {
        let row = sqlx::query(
            "SELECT session_json, spec_id, spec_version, launch_snapshot_json,
             first_version_at_utc_ms, archived_at_utc_ms, deleted_at_utc_ms
             FROM sessions
             WHERE id = ?1 AND (?2 OR deleted_at_utc_ms IS NULL)",
        )
        .bind(id.as_str())
        .bind(with_deleted)
        .fetch_optional(self.pool())
        .await?;

        let Some(ref r) = row else {
            return Ok(None);
        };
        let mut session = row_to_session(r, project_override)?;
        let folder_rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT folder_id, target_branch, session_branch
             FROM session_folders WHERE session_id = ?1 ORDER BY rowid ASC",
        )
        .bind(id.as_str())
        .fetch_all(self.pool())
        .await?;
        let bindings = folder_rows
            .into_iter()
            .map(
                |(folder_id, target_branch, session_branch)| SessionFolderBinding {
                    folder_id,
                    target_branch,
                    session_branch,
                },
            )
            .collect();
        apply_session_folder_bindings(&mut session, Some(bindings));
        Ok(Some(session))
    }

    /// Inserts a new [`Session`] row (and any `session_folders` bindings) into SQLite.
    pub async fn create_session(&self, session: &Session) -> Result<Session, DaemonError> {
        self.create_launched_session(session, &[], false).await
    }

    /// Inserts a [`Session`] with its folder bindings, launch snapshot and the metadata rows of
    /// the blobs it was launched with, in one transaction: all of it or nothing. With
    /// `promote_spec`, the session's spec moves from draft to in progress in the same one.
    pub async fn create_launched_session(
        &self,
        session: &Session,
        assets: &[AssetHandle],
        promote_spec: bool,
    ) -> Result<Session, DaemonError> {
        let session_json = stored_session_json(session)?;
        let snapshot_json = session
            .launch_snapshot
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
            .map(|raw| mask_json_text(&raw).into_owned());
        // A child's link, repeated in columns: its events' path runs from the top to it.
        let link = session.child_of.as_ref();
        let path = link
            .map(|l| serde_json::to_string(&l.session_path))
            .transpose()?;
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "INSERT INTO sessions (
                id, status, session_json, spec_id, spec_version, created_at_utc_ms,
                updated_at_utc_ms, project_id, flow_id, launch_snapshot_json, card_code_high,
                parent_session_id, top_session_id, parent_run_key, parent_attempt, depth,
                session_path_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )
        .bind(session.id.as_str())
        .bind(session_status_to_str(session.status))
        .bind(&session_json)
        .bind(session.spec_id.as_ref().map(SpecId::as_str))
        .bind(session.spec_version.map(i64::from))
        .bind(session.created_at_utc_ms)
        .bind(session.updated_at_utc_ms)
        .bind(session.project_id.as_ref().map(ProjectId::as_str))
        .bind(session.flow_id.as_ref().map(flow_contracts::FlowId::as_str))
        .bind(snapshot_json)
        .bind(i64::from(highest_card_code(&session.cards)))
        .bind(link.map(|l| l.parent_session_id.as_str()))
        .bind(link.map(|l| l.top_session_id.as_str()))
        .bind(link.map(|l| l.parent_run_key.as_str()))
        .bind(link.map(|l| i64::from(l.attempt.get())))
        .bind(link.map(|l| i64::from(l.depth.get())))
        .bind(path)
        .execute(&mut *tx)
        .await?;

        for handle in assets {
            let filename = mask_secrets(&handle.filename);
            sqlx::query(
                "INSERT INTO assets (
                    hash, kind, mime, size_bytes, filename, producer_node, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(hash) DO NOTHING",
            )
            .bind(handle.hash.as_str())
            .bind(asset_kind_to_str(handle.kind))
            .bind(&handle.mime)
            .bind(i64::try_from(handle.size_bytes).unwrap_or(i64::MAX))
            .bind(filename.as_ref())
            .bind(handle.producer_node.as_str())
            .bind(session.created_at_utc_ms)
            .execute(&mut *tx)
            .await?;
        }

        for binding in session.folder_bindings.iter().flatten() {
            sqlx::query(
                "INSERT INTO session_folders (session_id, folder_id, target_branch, session_branch)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id, folder_id) DO UPDATE SET
                    target_branch = excluded.target_branch, session_branch = excluded.session_branch",
            )
            .bind(session.id.as_str())
            .bind(&binding.folder_id)
            .bind(binding.target_branch.as_deref())
            .bind(binding.session_branch.as_deref())
            .execute(&mut *tx)
            .await?;
        }
        if promote_spec && let Some(spec_id) = &session.spec_id {
            sqlx::query(
                "UPDATE project_specs SET status = ?1, updated_at_utc_ms = ?2
                 WHERE id = ?3 AND status = ?4",
            )
            .bind(project_spec_status_to_str(ProjectSpecStatus::InProgress))
            .bind(session.created_at_utc_ms)
            .bind(spec_id.as_str())
            .bind(project_spec_status_to_str(ProjectSpecStatus::Draft))
            .execute(&mut *tx)
            .await?;
        }
        if let Some(default_pins) = session
            .launch_snapshot
            .as_ref()
            .and_then(|snap| snap.flow.default_pins.as_deref())
        {
            crate::dashboard_db::init_default_pins_in_tx(
                &mut tx,
                &session.id,
                default_pins,
                session.created_at_utc_ms,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(session.clone())
    }

    /// Updates an existing [`Session`] row in SQLite, preserving `created_at_utc_ms`, if the
    /// row still has `read_version` (the `updated_at_utc_ms` it had when the caller read it).
    /// The written session gets a newer version. Returns `Ok(None)` if no session exists with
    /// `session.id`, and [`DaemonError::Conflict`] with the current version if another write
    /// came first.
    pub async fn update_session(
        &self,
        session: &Session,
        read_version: i64,
    ) -> Result<Option<Session>, DaemonError> {
        self.update_session_logged(session, read_version, Vec::new())
            .await
    }

    /// [`Self::update_session`] that appends `events` to the log in the same transaction: the
    /// session and its events are written together or not at all (a version conflict leaves no
    /// event behind). The events are broadcast after the commit.
    pub async fn update_session_logged(
        &self,
        session: &Session,
        read_version: i64,
        events: Vec<NewEvent>,
    ) -> Result<Option<Session>, DaemonError> {
        Box::pin(self.update_session_opening(session, read_version, events, None)).await
    }

    /// [`Self::update_session_logged`] that also records `gate`, a gate the driver opens, in
    /// the same transaction: the gate, the session and its events are written together or not
    /// at all (recording a gate again changes nothing).
    pub async fn update_session_opening(
        &self,
        session: &Session,
        read_version: i64,
        events: Vec<NewEvent>,
        gate: Option<&OpenGate>,
    ) -> Result<Option<Session>, DaemonError> {
        let log = self.event_store();
        let _writer = if events.is_empty() {
            None
        } else {
            Some(log.lock_writes().await)
        };
        let mut session = session.clone();
        session.updated_at_utc_ms = session
            .updated_at_utc_ms
            .max(read_version.saturating_add(1));
        let session_json = stored_session_json(&session)?;

        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let result = sqlx::query(
            "UPDATE sessions
             SET status = ?1,
                 session_json = ?2,
                 spec_id = ?3,
                 spec_version = ?4,
                 updated_at_utc_ms = ?5,
                 card_code_high = MAX(card_code_high, ?8)
             WHERE id = ?6 AND updated_at_utc_ms = ?7",
        )
        .bind(session_status_to_str(session.status))
        .bind(&session_json)
        .bind(session.spec_id.as_ref().map(SpecId::as_str))
        .bind(session.spec_version.map(i64::from))
        .bind(session.updated_at_utc_ms)
        .bind(session.id.as_str())
        .bind(read_version)
        .bind(i64::from(highest_card_code(&session.cards)))
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            drop(tx);
            let current: Option<i64> =
                sqlx::query_scalar("SELECT updated_at_utc_ms FROM sessions WHERE id = ?1")
                    .bind(session.id.as_str())
                    .fetch_optional(self.pool())
                    .await?;
            return match current {
                None => Ok(None),
                Some(current_version) => Err(DaemonError::Conflict {
                    message: format!(
                        "Session '{}' changed since it was read (current version {current_version})",
                        session.id
                    ),
                    current_version,
                }),
            };
        }
        let mut stored = Vec::with_capacity(events.len());
        for event in events {
            stored.push(WorkspaceEventStore::insert(&mut tx, event).await?);
        }
        if let Some(gate) = gate {
            insert_gate(&mut tx, gate).await?;
        }
        if close_stale_gates(&mut tx, &mut session).await? {
            let session_json = stored_session_json(&session)?;
            sqlx::query("UPDATE sessions SET status = ?1, session_json = ?2 WHERE id = ?3")
                .bind(session_status_to_str(session.status))
                .bind(&session_json)
                .bind(session.id.as_str())
                .execute(&mut *tx)
                .await?;
        }
        delete_removed_card_rows(&mut tx, &session).await?;
        tx.commit().await?;
        stored.iter().for_each(|event| log.announce(event));
        Ok(Some(session))
    }

    /// Marks every checkpoint left `running` whose run is not in `live` as failed with
    /// `reason`, and its turn, if still running, as failed: a stopped daemon's work is
    /// interrupted and waits for a retry. In a paused session the unit runs again on resume
    /// instead, and a session left pausing is paused.
    pub async fn fail_interrupted_checkpoints(
        &self,
        live: &HashSet<RunId>,
        reason: &str,
    ) -> Result<(), DaemonError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT checkpoint_json FROM session_checkpoints WHERE state = 'running'",
        )
        .fetch_all(self.pool())
        .await?;
        let now = now_utc_ms();
        let mut cps: BTreeMap<SessionId, Vec<SessionCheckpoint>> = BTreeMap::new();
        let mut live_sessions = BTreeSet::new();
        for (raw,) in rows {
            let cp: SessionCheckpoint = serde_json::from_str(&raw)?;
            if cp.run_id.as_ref().is_some_and(|id| live.contains(id)) {
                live_sessions.insert(cp.session_id);
            } else {
                cps.entry(cp.session_id.clone()).or_default().push(cp);
            }
        }
        // A session left pausing has no run left to wait for: it is paused.
        let pausing: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM sessions WHERE status = 'Pausing'")
                .fetch_all(self.pool())
                .await?;
        for (id,) in pausing {
            cps.entry(SessionId::new(id)).or_default();
        }
        for (sid, interrupted) in cps {
            let Some(mut session) = self.get_session(&sid, None).await? else {
                continue;
            };
            let read = session.updated_at_utc_ms;
            // A paused session runs the unit again on resume; a finished one skips its turn.
            let paused = session.pause_reason.is_some();
            let mut failed = BTreeSet::new();
            for mut cp in interrupted {
                cp.state = CardExecutionState::Failed;
                cp.error = Some(reason.to_owned());
                cp.ended_by = Some(AttemptEnd::Shutdown);
                cp.updated_at_utc_ms = now;
                self.save_checkpoint(&cp).await?;
                if paused {
                    self.save_checkpoint(&SessionCheckpoint {
                        attempt: cp.attempt.saturating_add(1),
                        state: CardExecutionState::Pending,
                        run_id: None,
                        output_validation: Vec::new(),
                        error: None,
                        verdict_approved: None,
                        ended_by: None,
                        ..cp.clone()
                    })
                    .await?;
                }
                failed.insert(cp.turn_id);
            }
            let to = match (paused, finished_by_user(&session)) {
                (true, _) => TurnStatus::Pending,
                (false, true) => TurnStatus::Skipped,
                (false, false) => TurnStatus::Failed,
            };
            let running =
                |t: &&mut SessionTurn| failed.contains(&t.id) && t.status == TurnStatus::Running;
            for turn in session.turns.iter_mut().filter(running) {
                apply_turn_status_transition(turn, to, now);
                let text = format!("Interrupted: {reason}");
                turn.activity.push(make_turn_activity_item(text, now));
            }
            let settle = session.status == SessionStatus::Pausing && !live_sessions.contains(&sid);
            if settle {
                (session.status, session.finishing_runs_count) = (SessionStatus::Paused, None);
            } else if !keeps_ended_status(&session) {
                session.status = compute_session_status(&session.turns, &session.cards);
            }
            session.updated_at_utc_ms = now;
            self.update_session(&session, read).await?;
            if let Some(reason) = session.pause_reason.filter(|_| settle) {
                let event = NewEvent::session(sid, None, SessionEvent::SessionPaused { reason });
                (self.event_store().append(event).await).map_err(DaemonError::from)?;
            }
        }
        Ok(())
    }

    /// Deletes a [`Session`], every session inside it (whose `top_session_id` it is) and every
    /// row of the store keyed by those sessions, their runs or their agent runs (bindings, files,
    /// handovers, runs, agent runs with their prompt parts, tool calls and events, gates,
    /// questions, chats, rounds…), in one transaction. Kept on purpose: its finished runs as day
    /// totals (`usage_kept`, the local day at `offset_minutes`) and the session's measures; a
    /// limit or trigger history row only loses its link to it. Returns `true` if the session's
    /// own row was removed.
    pub async fn delete_session(
        &self,
        id: &SessionId,
        offset_minutes: i32,
    ) -> Result<bool, DaemonError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        // The tree's sessions (`s`), their runs (`r`) and agent runs (`i`), read before
        // anything goes.
        for statement in [
            "CREATE TEMP TABLE IF NOT EXISTS purge_ids (kind TEXT NOT NULL, id TEXT NOT NULL)",
            "DELETE FROM temp.purge_ids",
            "INSERT INTO temp.purge_ids SELECT 's', id FROM sessions WHERE id = ?1 OR top_session_id = ?1",
        ] {
            sqlx::query(statement)
                .bind(id.as_str())
                .execute(&mut *tx)
                .await?;
        }
        const S: &str = "(SELECT id FROM temp.purge_ids WHERE kind = 's')";
        const R: &str = "(SELECT id FROM temp.purge_ids WHERE kind = 'r')";
        const I: &str = "(SELECT id FROM temp.purge_ids WHERE kind = 'i')";
        let runs = format!(
            "INSERT INTO temp.purge_ids SELECT DISTINCT 'r', run_id FROM (
             SELECT run_id FROM invocations WHERE session_id IN {S}
             UNION SELECT run_id FROM events WHERE session_id IN {S} OR top_session_id IN {S}
             UNION SELECT run_id FROM usage_records WHERE session_id IN {S}
             UNION SELECT run_id FROM prompt_parts WHERE session_id IN {S}
             UNION SELECT run_id FROM card_run_intervals WHERE session_id IN {S}
             UNION SELECT run_id FROM cut_runs WHERE session_id IN {S}
             UNION SELECT run_id FROM conversations WHERE session_id IN {S}
             UNION SELECT run_id FROM processes WHERE session_id IN {S}
             UNION SELECT run_id FROM test_runs WHERE session_id IN {S}
             UNION SELECT run_id FROM asset_catalog WHERE session_id IN {S}
             UNION SELECT run_id FROM asset_tries WHERE session_id IN {S}
             UNION SELECT run_id FROM picture_requests WHERE session_id IN {S}
             ) WHERE run_id IS NOT NULL"
        );
        // A row is the tree's when it names one of its sessions, or names none and one of its
        // runs or agent runs (`keys`): another session's row always stays.
        let own = |keys: &str| format!("(session_id IN {S} OR (session_id IS NULL AND ({keys})))");
        let by_run = own(&format!("run_id IN {R}"));
        let invocations = format!(
            "INSERT INTO temp.purge_ids SELECT DISTINCT 'i', inv FROM (
             SELECT id AS inv FROM invocations WHERE {by_run}
             UNION SELECT invocation_id FROM usage_records WHERE {by_run}
             UNION SELECT invocation_id FROM events WHERE {by_run}
             UNION SELECT invocation_id FROM prompt_parts WHERE {by_run}
             ) WHERE inv IS NOT NULL"
        );
        for statement in [runs, invocations] {
            sqlx::query(sqlx::AssertSqlSafe(statement))
                .execute(&mut *tx)
                .await?;
        }
        crate::usage_kept::keep_tree_usage(&mut tx, id, offset_minutes).await?;
        let handed: Vec<(String, String)> = sqlx::query_as(
            "DELETE FROM handovers
             WHERE ?1 IN (top_session_id, parent_session_id, child_session_id)
             RETURNING top_session_id, child_session_id",
        )
        .bind(id.as_str())
        .fetch_all(&mut *tx)
        .await?;
        let by_run_or_inv = own(&format!("run_id IN {R} OR invocation_id IN {I}"));
        let conversations = format!("(SELECT id FROM conversations WHERE {by_run})");
        let mut statements = vec![
            format!(
                "DELETE FROM agent_messages WHERE invocation_id IN {I} OR conversation_id IN {conversations}"
            ),
            format!("DELETE FROM conversations WHERE id IN {conversations}"),
            format!("DELETE FROM chat_messages WHERE invocation_id IN {I}"),
            format!(
                "DELETE FROM tool_calls WHERE invocation_id IN {I} OR consult_invocation_id IN {I}"
            ),
            format!(
                "DELETE FROM test_results WHERE test_run_id IN (SELECT id FROM test_runs WHERE {by_run})"
            ),
            format!("DELETE FROM user_questions WHERE session_id IN {S}"),
            format!("DELETE FROM events WHERE top_session_id IN {S} OR {by_run_or_inv}"),
            format!("DELETE FROM invocations WHERE id IN {I}"),
            format!("DELETE FROM runs WHERE id IN {R}"),
            format!("UPDATE provider_limit_events SET session_id = NULL WHERE session_id IN {S}"),
            format!(
                "UPDATE provider_limit_events SET invocation_id = NULL WHERE invocation_id IN {I}"
            ),
            format!("UPDATE plan_readings SET invocation_id = NULL WHERE invocation_id IN {I}"),
            format!("UPDATE trigger_runs SET session_id = NULL WHERE session_id IN {S}"),
            // Append-only while its session lives: the guard is lifted for this delete only.
            "DROP TRIGGER IF EXISTS session_gate_decisions_no_delete".to_owned(),
            format!("DELETE FROM session_gate_decisions WHERE session_id IN {S}"),
            "CREATE TRIGGER IF NOT EXISTS session_gate_decisions_no_delete
             BEFORE DELETE ON session_gate_decisions
             BEGIN
                 SELECT RAISE(ABORT, 'session_gate_decisions is append-only');
             END"
            .to_owned(),
        ];
        for table in ["invocation_usage", "run_processes", "sub_runs"] {
            statements.push(format!("DELETE FROM {table} WHERE invocation_id IN {I}"));
        }
        for table in ["node_runs", "worktree_leases"] {
            statements.push(format!("DELETE FROM {table} WHERE run_id IN {R}"));
        }
        for table in [
            "prompt_parts",
            "asset_catalog",
            "asset_tries",
            "picture_requests",
        ] {
            statements.push(format!("DELETE FROM {table} WHERE {by_run_or_inv}"));
        }
        let by_inv = own(&format!("invocation_id IN {I}"));
        statements.push(format!("DELETE FROM artifacts WHERE {by_inv}"));
        for table in ["card_run_intervals", "cut_runs", "processes", "test_runs"] {
            statements.push(format!("DELETE FROM {table} WHERE {by_run}"));
        }
        for table in [
            "session_folders",
            "card_file_views",
            "pending_candidate_swaps",
            "review_comments",
            "change_sets",
            "chats",
            "dashboard_points",
            "unpinned_kpis",
            "session_pins",
            "session_rounds",
            "session_timeline_spans",
            "session_checkpoints",
            "session_cost_limits",
            "session_gates",
            "recovery_notices",
            "deliveries",
        ] {
            statements.push(format!("DELETE FROM {table} WHERE session_id IN {S}"));
        }
        statements.push("DELETE FROM sessions WHERE top_session_id = ?1".to_owned());
        statements.push("DELETE FROM temp.purge_ids".to_owned());
        for statement in statements {
            let binds = statement.contains("?1");
            let mut query = sqlx::query(sqlx::AssertSqlSafe(statement));
            if binds {
                query = query.bind(id.as_str());
            }
            query.execute(&mut *tx).await?;
        }
        let result = sqlx::query("DELETE FROM sessions WHERE id = ?1")
            .bind(id.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.remove_handover_folders(id, &handed).await;
        Ok(result.rows_affected() > 0)
    }

    /// The viewed marks of a card's files in one linked folder: path to the patch hash seen.
    pub async fn card_file_views(
        &self,
        card_id: &CardId,
        folder_id: &str,
    ) -> Result<HashMap<String, String>, DaemonError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT path, patch_hash FROM card_file_views WHERE card_id = ?1 AND folder_id = ?2",
        )
        .bind(card_id.as_str())
        .bind(folder_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// Sets (with the patch hash seen) and clears viewed marks of a card's files in one linked
    /// folder, all in one transaction.
    pub async fn set_card_file_views(
        &self,
        session_id: &SessionId,
        card_id: &CardId,
        folder_id: &str,
        files: &[flow_contracts::ViewedFile],
    ) -> Result<(), DaemonError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        for file in files {
            sqlx::query(
                "DELETE FROM card_file_views WHERE card_id = ?1 AND folder_id = ?2 AND path = ?3",
            )
            .bind(card_id.as_str())
            .bind(folder_id)
            .bind(&file.path)
            .execute(&mut *tx)
            .await?;
            if file.viewed {
                sqlx::query(
                    "INSERT INTO card_file_views
                        (session_id, card_id, folder_id, path, patch_hash, viewed_at_utc_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .bind(session_id.as_str())
                .bind(card_id.as_str())
                .bind(folder_id)
                .bind(&file.path)
                .bind(file.patch_hash.as_str())
                .bind(now_utc_ms())
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// Lists the inline diff review comments of `subject` (a card, or a step in a round),
    /// ordered by path, line, and creation time. Read-only: takes no write lock.
    pub async fn list_review_comments(
        &self,
        session_id: &SessionId,
        subject: impl Into<CommentSubject<'_>>,
    ) -> Result<Vec<ReviewComment>, DaemonError> {
        let (card, turn, round) = subject.into().columns();
        let rows = sqlx::query(
            "SELECT id, session_id, card_id, turn_id, round, folder_id, commit_sha, path, side,
                    start_line, end_line, line_text, body, state, developer_answer,
                    anchor_status, created_at_ms, updated_at_ms, asset_id, media_anchor_json
             FROM review_comments
             WHERE session_id = ?1 AND card_id = ?2 AND turn_id IS ?3 AND round IS ?4
             ORDER BY path ASC, start_line ASC, created_at_ms ASC, id ASC",
        )
        .bind(session_id.as_str())
        .bind(card)
        .bind(turn)
        .bind(round)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_review_comment).collect()
    }

    /// Inserts a new inline diff review comment into `review_comments`.
    pub async fn insert_review_comment(&self, comment: &ReviewComment) -> Result<(), DaemonError> {
        let mut conn = self.pool().acquire().await?;
        insert_review_comment_on(&mut conn, comment).await
    }

    /// Inserts a new inline diff review comment if its subject (the card, or the step in the
    /// round) currently holds fewer than `max_per_card` comments, in one transaction. Returns
    /// `Ok(true)` when inserted and `Ok(false)` when the subject is already at the cap.
    pub async fn insert_review_comment_capped(
        &self,
        comment: &ReviewComment,
        max_per_card: u64,
    ) -> Result<bool, DaemonError> {
        // The count is read before the insert, so the write lock is taken first: a deferred
        // transaction that reads and then writes fails with SQLITE_BUSY_SNAPSHOT when another
        // writer (a running session) commits in between.
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM review_comments
             WHERE session_id = ?1 AND card_id = ?2 AND turn_id IS ?3 AND round IS ?4",
        )
        .bind(comment.session_id.as_str())
        .bind(comment.card_id.as_ref().map_or("", CardId::as_str))
        .bind(comment.turn_id.as_ref().map(TurnId::as_str))
        .bind(comment.round.map(i64::from))
        .fetch_one(&mut *tx)
        .await?;
        let count = u64::try_from(count)
            .map_err(|_| DaemonError::Database(format!("negative count: {count}")))?;
        if count >= max_per_card {
            return Ok(false);
        }
        insert_review_comment_on(&mut tx, comment).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Updates a review comment's `body` and/or `state`, returning the updated row or `None` if
    /// `subject` (a card, or a step in a round) has no comment `comment_id`.
    pub async fn update_review_comment(
        &self,
        session_id: &SessionId,
        subject: impl Into<CommentSubject<'_>>,
        comment_id: &ReviewCommentId,
        body: Option<&str>,
        state: Option<ReviewCommentState>,
        updated_at_ms: i64,
    ) -> Result<Option<ReviewComment>, DaemonError> {
        let (card, turn, round) = subject.into().columns();
        let masked_body = body.map(mask_secrets);
        let row = sqlx::query(
            "UPDATE review_comments
             SET body = COALESCE(?6, body),
                 state = COALESCE(?7, state),
                 updated_at_ms = ?8
             WHERE id = ?5 AND session_id = ?1 AND card_id = ?2 AND turn_id IS ?3 AND round IS ?4
             RETURNING id, session_id, card_id, turn_id, round, folder_id, commit_sha, path, side,
                       start_line, end_line, line_text, body, state, developer_answer,
                       anchor_status, created_at_ms, updated_at_ms, asset_id, media_anchor_json",
        )
        .bind(session_id.as_str())
        .bind(card)
        .bind(turn)
        .bind(round)
        .bind(comment_id.as_str())
        .bind(masked_body.as_deref())
        .bind(state.map(review_comment_state_to_str))
        .bind(updated_at_ms)
        .fetch_optional(self.pool())
        .await?;
        row.as_ref().map(row_to_review_comment).transpose()
    }

    /// Records the developer's answer on a review comment of `subject`. Returns `true` if a row
    /// was updated.
    pub async fn set_review_comment_answer(
        &self,
        session_id: &SessionId,
        subject: impl Into<CommentSubject<'_>>,
        comment_id: &ReviewCommentId,
        developer_answer: &str,
        updated_at_ms: i64,
    ) -> Result<bool, DaemonError> {
        let (card, turn, round) = subject.into().columns();
        let masked_answer = mask_secrets(developer_answer);
        let result = sqlx::query(
            "UPDATE review_comments
             SET developer_answer = ?6, updated_at_ms = ?7
             WHERE id = ?5 AND session_id = ?1 AND card_id = ?2 AND turn_id IS ?3 AND round IS ?4",
        )
        .bind(session_id.as_str())
        .bind(card)
        .bind(turn)
        .bind(round)
        .bind(comment_id.as_str())
        .bind(masked_answer.as_ref())
        .bind(updated_at_ms)
        .execute(self.pool())
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Deletes one inline review comment of `subject` (and any pending candidate swap linked to
    /// it). Returns `true` if a comment row was removed.
    pub async fn delete_review_comment(
        &self,
        session_id: &SessionId,
        subject: impl Into<CommentSubject<'_>>,
        comment_id: &ReviewCommentId,
    ) -> Result<bool, DaemonError> {
        let (card, turn, round) = subject.into().columns();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "DELETE FROM pending_candidate_swaps
             WHERE comment_id = ?1 AND session_id = ?2 AND card_id = ?3",
        )
        .bind(comment_id.as_str())
        .bind(session_id.as_str())
        .bind(card)
        .execute(&mut *tx)
        .await?;
        let result = sqlx::query(
            "DELETE FROM review_comments
             WHERE id = ?5 AND session_id = ?1 AND card_id = ?2 AND turn_id IS ?3 AND round IS ?4",
        )
        .bind(session_id.as_str())
        .bind(card)
        .bind(turn)
        .bind(round)
        .bind(comment_id.as_str())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(result.rows_affected() > 0)
    }

    /// Counts the [`ReviewCommentState::Open`] comments of `subject`. Read-only: takes no write
    /// lock.
    pub async fn count_open_review_comments(
        &self,
        session_id: &SessionId,
        subject: impl Into<CommentSubject<'_>>,
    ) -> Result<u64, DaemonError> {
        let (card, turn, round) = subject.into().columns();
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM review_comments
             WHERE session_id = ?1 AND card_id = ?2 AND turn_id IS ?3 AND round IS ?4
               AND state = 'Open'",
        )
        .bind(session_id.as_str())
        .bind(card)
        .bind(turn)
        .bind(round)
        .fetch_one(self.pool())
        .await?;
        u64::try_from(count).map_err(|_| DaemonError::Database(format!("negative count: {count}")))
    }

    /// Promotes every [`ReviewCommentState::Draft`] comment of `subject` to
    /// [`ReviewCommentState::Open`] in one SQL statement. Returns how many rows were promoted.
    pub async fn promote_draft_review_comments(
        &self,
        session_id: &SessionId,
        subject: impl Into<CommentSubject<'_>>,
        updated_at_ms: i64,
    ) -> Result<u64, DaemonError> {
        let mut conn = self.pool().acquire().await?;
        let subject = subject.into();
        promote_draft_review_comments_on(&mut conn, session_id.as_str(), subject, updated_at_ms)
            .await
    }

    /// Stores where each of `comments` now stands (its lines and anchor status), in one
    /// transaction; nothing else of a comment changes (CHANGES-04E).
    pub async fn store_review_comment_anchors(
        &self,
        comments: &[ReviewComment],
    ) -> Result<(), DaemonError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        for c in comments {
            sqlx::query(
                "UPDATE review_comments SET start_line = ?1, end_line = ?2, anchor_status = ?3
                 WHERE id = ?4 AND session_id = ?5",
            )
            .bind(i64::from(c.start_line))
            .bind(i64::from(c.end_line))
            .bind(review_comment_anchor_status_to_str(c.anchor_status))
            .bind(c.id.as_str())
            .bind(c.session_id.as_str())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Records a gate the driver opened; recording it again changes nothing.
    pub async fn open_gate(&self, gate: &OpenGate) -> Result<(), DaemonError> {
        let mut conn = self.pool().acquire().await?;
        insert_gate(&mut conn, gate).await
    }

    /// The gates of one session (of every session when `None`), oldest first, each with
    /// whether it is still open.
    pub async fn list_gates(
        &self,
        session_id: Option<&SessionId>,
    ) -> Result<Vec<(OpenGate, bool)>, DaemonError> {
        let rows: Vec<(String, bool)> = sqlx::query_as(
            "SELECT gate_json, is_open FROM session_gates
             WHERE ?1 IS NULL OR session_id = ?1 ORDER BY rowid",
        )
        .bind(session_id.map(SessionId::as_str))
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(|(raw, open)| Ok((serde_json::from_str(&raw)?, open)))
            .collect()
    }

    /// The gates whose row is still open of every session that has not ended, oldest first; a
    /// closed one is never read. One may no longer hold its session: see [`gate_closed_by`].
    pub async fn list_open_gates(&self) -> Result<Vec<OpenGate>, DaemonError> {
        let rows: Vec<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT gate_json FROM session_gates WHERE is_open = 1
             AND session_id IN (SELECT id FROM sessions {NOT_ENDED}) ORDER BY rowid"
        )))
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|(raw,)| serde_json::from_str(raw).map_err(DaemonError::from))
            .collect()
    }

    /// Every decision on the session's gates, oldest first.
    pub async fn list_gate_decisions(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<GateDecisionRecord>, DaemonError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT decision_json FROM session_gate_decisions WHERE session_id = ?1
             ORDER BY rowid",
        )
        .bind(session_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|(raw,)| serde_json::from_str(raw).map_err(DaemonError::from))
            .collect()
    }

    /// Hands the review gate `gate_id` to the run `run_id`, which replaces the interrupted run
    /// that opened it.
    pub async fn move_gate_to_run(
        &self,
        gate_id: &GateId,
        run_id: &RunId,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            "UPDATE session_gates SET gate_json = json_set(gate_json, '$.run_id', ?1)
             WHERE gate_id = ?2",
        )
        .bind(run_id.as_str())
        .bind(gate_id.as_str())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Closes, with `note`, the open review gates of the session that the run `run_id` waited
    /// at: the run ended without their decision.
    pub async fn close_run_gates(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        note: &str,
    ) -> Result<(), DaemonError> {
        let open = self.list_gates(Some(session_id)).await?.into_iter();
        let ours = open.filter(|(g, open)| *open && g.run_id.as_ref() == Some(run_id));
        for (gate, _) in ours {
            let closed = OpenGate {
                version: gate.version.saturating_add(1),
                closed_note: Some(note.to_owned()),
                ..gate
            };
            let gate_json = mask_json_text(&serde_json::to_string(&closed)?).into_owned();
            sqlx::query(
                "UPDATE session_gates SET version = ?1, is_open = 0, gate_json = ?2,
                    updated_at_utc_ms = ?3 WHERE gate_id = ?4 AND is_open = 1 AND version = ?5",
            )
            .bind(i64::from(closed.version.get()))
            .bind(gate_json)
            .bind(now_utc_ms())
            .bind(closed.gate_id.as_str())
            .bind(i64::from(gate.version.get()))
            .execute(self.pool())
            .await?;
        }
        Ok(())
    }

    /// Closes the gate `record` decides in one transaction, with its audit row, the `pending`
    /// checkpoints a send back starts, and—for a person's send back on a card gate—the promotion
    /// of that card's draft inline review comments to Open: only a gate still open at
    /// `record.version` closes (its version grows by one). When another write came first nothing
    /// is written and the gate is answered as it now stands, with whether it is open.
    pub async fn decide_gate(
        &self,
        record: &GateDecisionRecord,
        pending: &[SessionCheckpoint],
    ) -> Result<Option<(OpenGate, bool)>, DaemonError> {
        self.decide_gate_with(record, pending, None).await
    }

    /// As [`Self::decide_gate`]; on a gate with no card a person's send back promotes the drafts
    /// of `step` instead (CHANGES-04E).
    pub async fn decide_gate_with(
        &self,
        record: &GateDecisionRecord,
        pending: &[SessionCheckpoint],
        step: Option<CommentSubject<'_>>,
    ) -> Result<Option<(OpenGate, bool)>, DaemonError> {
        let version = record.version.saturating_add(1);
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        // Only the version changes in the stored gate: a run that took the gate over meanwhile
        // keeps it.
        let closed_card: Option<(Option<String>,)> = sqlx::query_as(
            "UPDATE session_gates SET version = ?1, is_open = 0,
                gate_json = json_set(gate_json, '$.version', ?1), updated_at_utc_ms = ?2
             WHERE gate_id = ?3 AND session_id = ?4 AND is_open = 1 AND version = ?5
             RETURNING card_id",
        )
        .bind(i64::from(version.get()))
        .bind(record.decided_at_utc_ms)
        .bind(record.gate_id.as_str())
        .bind(record.session_id.as_str())
        .bind(i64::from(record.version.get()))
        .fetch_optional(&mut *tx)
        .await?;
        let Some((card_id,)) = closed_card else {
            let now: Option<(String, bool)> =
                sqlx::query_as("SELECT gate_json, is_open FROM session_gates WHERE gate_id = ?1")
                    .bind(record.gate_id.as_str())
                    .fetch_optional(&mut *tx)
                    .await?;
            let (raw, open) = now.ok_or_else(|| {
                DaemonError::NotFound(format!("Gate '{}' not found", record.gate_id))
            })?;
            return Ok(Some((serde_json::from_str(&raw)?, open)));
        };
        let decision_json = mask_json_text(&serde_json::to_string(record)?).into_owned();
        sqlx::query(
            "INSERT INTO session_gate_decisions (gate_id, session_id, version, decision_json,
                decided_at_utc_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(record.gate_id.as_str())
        .bind(record.session_id.as_str())
        .bind(i64::from(record.version.get()))
        .bind(decision_json)
        .bind(record.decided_at_utc_ms)
        .execute(&mut *tx)
        .await?;
        for cp in pending {
            save_checkpoint_on(&mut tx, cp).await?;
        }
        // Only a person's send back releases the person's drafts; the system's own leaves them.
        let card_id = card_id.filter(|id| !id.is_empty()).map(CardId::new);
        let drafts = card_id.as_ref().map(CommentSubject::Card).or(step);
        if matches!(record.decision, GateDecision::SendBack { .. })
            && record.by == Actor::User
            && let Some(subject) = drafts
        {
            promote_draft_review_comments_on(
                &mut tx,
                record.session_id.as_str(),
                subject,
                record.decided_at_utc_ms,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(None)
    }

    /// The person's answers to the escalations of the turn's failed step checks, oldest first.
    pub async fn check_answers(
        &self,
        session_id: &SessionId,
        turn_id: &TurnId,
    ) -> Result<Vec<GateDecisionRecord>, DaemonError> {
        let gate = check_answer_gate(turn_id);
        let all = self.list_gate_decisions(session_id).await?.into_iter();
        Ok(all.filter(|d| d.gate_id == gate).collect())
    }

    /// Stores an answer to a failed step check (append-only, with its time), with the `pending`
    /// checkpoints a revise starts, in one transaction. `false` when an answer of that version
    /// is already stored (someone answered first): nothing is written.
    pub async fn record_check_answer(
        &self,
        record: &GateDecisionRecord,
        pending: &[SessionCheckpoint],
    ) -> Result<bool, DaemonError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let decision_json = mask_json_text(&serde_json::to_string(record)?).into_owned();
        let added = sqlx::query(
            "INSERT OR IGNORE INTO session_gate_decisions (gate_id, session_id, version,
                decision_json, decided_at_utc_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(record.gate_id.as_str())
        .bind(record.session_id.as_str())
        .bind(i64::from(record.version.get()))
        .bind(decision_json)
        .bind(record.decided_at_utc_ms)
        .execute(&mut *tx)
        .await?;
        if added.rows_affected() == 0 {
            return Ok(false);
        }
        for cp in pending {
            save_checkpoint_on(&mut tx, cp).await?;
        }
        tx.commit().await?;
        Ok(true)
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

/// Records a gate on `conn`, inside a caller's transaction or on its own; recording it again
/// changes nothing.
async fn insert_gate(conn: &mut SqliteConnection, gate: &OpenGate) -> Result<(), DaemonError> {
    let gate_json = mask_json_text(&serde_json::to_string(gate)?).into_owned();
    sqlx::query(
        "INSERT OR IGNORE INTO session_gates (gate_id, session_id, kind, version, turn_id,
            card_id, node_id, gate_json, updated_at_utc_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(gate.gate_id.as_str())
    .bind(gate.session_id.as_str())
    .bind(
        serde_json::to_value(gate.kind)?
            .as_str()
            .unwrap_or_default(),
    )
    .bind(i64::from(gate.version.get()))
    .bind(gate.turn_id.as_ref().map(TurnId::as_str))
    .bind(gate.card_id.as_ref().map(CardId::as_str))
    .bind(gate.node_id.as_ref().map(NodeId::as_str))
    .bind(gate_json)
    .bind(gate.opened_at_utc_ms)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Closes the open gates of `session` that no longer hold it (its turn was deleted, its card
/// left Human Review or was deleted, or the session ended), each with a note of why, so
/// "Needs you" drops them and a decision on one answers 409. When closing a card's gate leaves
/// its turn with no open gate, releases the turn and session status from waiting on it (`true`
/// when `session` changed).
async fn close_stale_gates(
    conn: &mut SqliteConnection,
    session: &mut Session,
) -> Result<bool, DaemonError> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT gate_json FROM session_gates WHERE session_id = ?1 AND is_open = 1")
            .bind(session.id.as_str())
            .fetch_all(&mut *conn)
            .await?;
    let mut closed_card_turns = BTreeSet::new();
    let mut closed_cards = BTreeSet::new();
    let mut open_turns = BTreeSet::new();
    for (raw,) in rows {
        let gate: OpenGate = serde_json::from_str(&raw)?;
        let Some(note) = gate_closed_by(session, &gate) else {
            if let Some(turn_id) = gate.turn_id {
                open_turns.insert(turn_id);
            }
            continue;
        };
        if gate.kind == GateKind::ApproveCard
            && let Some(card_id) = gate.card_id.clone()
        {
            closed_cards.insert(card_id);
            if let Some(turn_id) = gate.turn_id.clone() {
                closed_card_turns.insert(turn_id);
            }
        }
        let closed = OpenGate {
            version: gate.version.saturating_add(1),
            closed_note: Some(note.to_owned()),
            ..gate
        };
        let gate_json = mask_json_text(&serde_json::to_string(&closed)?).into_owned();
        sqlx::query(
            "UPDATE session_gates SET version = ?1, is_open = 0, gate_json = ?2,
                updated_at_utc_ms = ?3 WHERE gate_id = ?4 AND is_open = 1",
        )
        .bind(i64::from(closed.version.get()))
        .bind(gate_json)
        .bind(session.updated_at_utc_ms)
        .bind(closed.gate_id.as_str())
        .execute(&mut *conn)
        .await?;
    }
    let ended = matches!(
        session.status,
        SessionStatus::Completed
            | SessionStatus::Stopped
            | SessionStatus::StoppedAtLimit
            | SessionStatus::Cancelled
            | SessionStatus::Failed
    );
    if ended || (closed_card_turns.is_empty() && closed_cards.is_empty()) {
        return Ok(false);
    }
    let mut changed = false;
    if let Some(blocked) = &mut session.blocked_by {
        let before = blocked.len();
        blocked.retain(|id| {
            !closed_cards.contains(id)
                || session.cards.iter().any(|c| {
                    &c.id == id && !matches!(c.column, BoardColumn::Backlog | BoardColumn::Done)
                })
        });
        changed |= blocked.len() != before;
        if blocked.is_empty() {
            session.blocked_by = None;
        }
    }
    let driving = session.pause_reason.is_none()
        && session.status != SessionStatus::Pausing
        && session.launch_snapshot.is_some()
        && !finished_by_user(session);
    let released_to = if driving {
        TurnStatus::Running
    } else {
        TurnStatus::Pending
    };
    for turn in &mut session.turns {
        if closed_card_turns.contains(&turn.id)
            && !open_turns.contains(&turn.id)
            && turn.status == TurnStatus::WaitingForYou
            && check_failed(turn).is_none()
        {
            apply_turn_status_transition(turn, released_to, session.updated_at_utc_ms);
            changed = true;
        }
    }
    let held = session.pause_reason.is_some()
        || session.status == SessionStatus::Pausing
        || finished_by_user(session);
    if !held {
        let computed = compute_session_status(&session.turns, &session.cards);
        let blocked = session.blocked_by.as_ref().is_some_and(|b| !b.is_empty());
        let next = if blocked {
            SessionStatus::BlockedNeedsYou
        } else if session.launch_snapshot.is_some() && computed == SessionStatus::Completed {
            SessionStatus::Running
        } else {
            computed
        };
        if next != session.status {
            session.status = next;
            changed = true;
        }
    }
    if changed {
        let active = [
            TurnStatus::Pending,
            TurnStatus::Running,
            TurnStatus::WaitingForYou,
        ];
        session.active_turn_id = session
            .turns
            .iter()
            .find(|t| active.contains(&t.status))
            .map(|t| t.id.clone());
    }
    Ok(changed)
}

/// Inserts one review comment on `conn`, inside a caller's transaction or on its own. A comment
/// without exactly one subject (a card, or a step in a round) is refused with the field named.
async fn insert_review_comment_on(
    conn: &mut SqliteConnection,
    comment: &ReviewComment,
) -> Result<(), DaemonError> {
    if let Some(field) = flow_engine::review_comments::comment_subject_error(comment) {
        return Err(FieldValidationError {
            field: field.to_owned(),
            code: "comment_subject".to_owned(),
            message: "A comment belongs to one card, or to one step in a round.".to_owned(),
        }
        .into());
    }
    let line_text = mask_secrets(&comment.line_text);
    let body = mask_secrets(&comment.body);
    let developer_answer = comment.developer_answer.as_deref().map(mask_secrets);
    let media_anchor_json = comment
        .media_anchor
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    sqlx::query(
        "INSERT INTO review_comments (
            id, session_id, card_id, turn_id, round, folder_id, commit_sha, path, side,
            start_line, end_line, line_text, body, state, developer_answer,
            anchor_status, created_at_ms, updated_at_ms, asset_id, media_anchor_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                   ?17, ?18, ?19, ?20)",
    )
    .bind(comment.id.as_str())
    .bind(comment.session_id.as_str())
    .bind(comment.card_id.as_ref().map_or("", CardId::as_str))
    .bind(comment.turn_id.as_ref().map(TurnId::as_str))
    .bind(comment.round.map(i64::from))
    .bind(&comment.folder_id)
    .bind(&comment.commit_sha)
    .bind(&comment.path)
    .bind(review_comment_side_to_str(comment.side))
    .bind(i64::from(comment.start_line))
    .bind(i64::from(comment.end_line))
    .bind(line_text.as_ref())
    .bind(body.as_ref())
    .bind(review_comment_state_to_str(comment.state))
    .bind(developer_answer.as_deref())
    .bind(review_comment_anchor_status_to_str(comment.anchor_status))
    .bind(comment.created_at_ms)
    .bind(comment.updated_at_ms)
    .bind(comment.asset_id.as_ref().map(AssetCatalogId::as_str))
    .bind(media_anchor_json.as_deref())
    .execute(conn)
    .await?;
    Ok(())
}

/// Promotes every `Draft` review comment of `subject` in `session_id` to `Open` on `conn`.
async fn promote_draft_review_comments_on(
    conn: &mut SqliteConnection,
    session_id: &str,
    subject: CommentSubject<'_>,
    updated_at_ms: i64,
) -> Result<u64, DaemonError> {
    let (card, turn, round) = subject.columns();
    let result = sqlx::query(
        "UPDATE review_comments
         SET state = 'Open', updated_at_ms = ?5
         WHERE session_id = ?1 AND card_id = ?2 AND turn_id IS ?3 AND round IS ?4
           AND state = 'Draft'",
    )
    .bind(session_id)
    .bind(card)
    .bind(turn)
    .bind(round)
    .bind(updated_at_ms)
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Deletes `review_comments` and `card_file_views` rows belonging to cards no longer on
/// `session`, inside the caller's transaction. A step's comments (`card_id = ''`) are kept.
async fn delete_removed_card_rows(
    conn: &mut SqliteConnection,
    session: &Session,
) -> Result<(), DaemonError> {
    let present: HashSet<&str> = session.cards.iter().map(|c| c.id.as_str()).collect();
    for (select, delete) in [
        (
            "SELECT DISTINCT card_id FROM pending_candidate_swaps WHERE session_id = ?1",
            "DELETE FROM pending_candidate_swaps WHERE session_id = ?1 AND card_id = ?2",
        ),
        (
            "SELECT DISTINCT card_id FROM review_comments WHERE session_id = ?1 AND card_id <> ''",
            "DELETE FROM review_comments WHERE session_id = ?1 AND card_id = ?2",
        ),
        (
            "SELECT DISTINCT card_id FROM card_file_views WHERE session_id = ?1",
            "DELETE FROM card_file_views WHERE session_id = ?1 AND card_id = ?2",
        ),
    ] {
        let card_ids: Vec<(String,)> = sqlx::query_as(select)
            .bind(session.id.as_str())
            .fetch_all(&mut *conn)
            .await?;
        for (card_id,) in card_ids {
            if !present.contains(card_id.as_str()) {
                sqlx::query(delete)
                    .bind(session.id.as_str())
                    .bind(&card_id)
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    Ok(())
}

/// Writes one checkpoint (its attempt row replaced) on `conn`, inside a caller's transaction or
/// on its own.
async fn save_checkpoint_on(
    conn: &mut SqliteConnection,
    cp: &SessionCheckpoint,
) -> Result<(), DaemonError> {
    let state = serde_json::to_value(cp.state)?;
    let checkpoint_json = mask_json_text(&serde_json::to_string(cp)?).into_owned();
    sqlx::query(
        "INSERT INTO session_checkpoints (session_id, turn_id, card_id, attempt, state,
            checkpoint_json, updated_at_utc_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(session_id, turn_id, card_id, attempt) DO UPDATE SET
            state = excluded.state, checkpoint_json = excluded.checkpoint_json,
            updated_at_utc_ms = excluded.updated_at_utc_ms",
    )
    .bind(cp.session_id.as_str())
    .bind(cp.turn_id.as_str())
    .bind(cp.card_id.as_ref().map_or("", CardId::as_str))
    .bind(i64::from(cp.attempt.get()))
    .bind(state.as_str().unwrap_or_default())
    .bind(checkpoint_json)
    .bind(cp.updated_at_utc_ms)
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        CardId, CardSize, CommitAuthorMode, DeliveryPolicy, OutputKind, TurnOutputRequirement,
        TurnOutputSpec,
    };
    use tempfile::TempDir;

    use super::*;

    fn sample_turn(session_id: &SessionId, title: &str, status: TurnStatus) -> SessionTurn {
        SessionTurn {
            id: TurnId::generate(),
            session_id: session_id.clone(),
            order_index: 0,
            round: 1,
            title: title.to_owned(),
            requires: String::new(),
            output_spec: TurnOutputSpec {
                requirement: TurnOutputRequirement::Optional,
                expected_kind: Some(OutputKind::Text),
                description: String::new(),
            },
            human_gate: false,
            loop_label: None,
            status,
            started_at_utc_ms: None,
            ended_at_utc_ms: None,
            duration_ms: 0,
            tokens: TokenUsage {
                input_tokens: 0,
                output_tokens: 0,
            },
            agents: Vec::new(),
            outputs: Vec::new(),
            conversation: Vec::new(),
            activity: Vec::new(),
            step_id: None,
            stopped_by: None,
            spec_checks: None,
            spec_unchecked: None,
            card_progress: None,
        }
    }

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
            chosen_for_round: None,
            chat_draft: None,
            pending_chat_return: None,
        }
    }

    #[test]
    fn session_status_precedence_is_deterministic() {
        let sid = SessionId::generate();
        let t_done = sample_turn(&sid, "Done", TurnStatus::Done);
        let t_skip = sample_turn(&sid, "Skip", TurnStatus::Skipped);
        let t_run = sample_turn(&sid, "Run", TurnStatus::Running);
        let t_wait = sample_turn(&sid, "Wait", TurnStatus::WaitingForYou);
        let t_fail = sample_turn(&sid, "Fail", TurnStatus::Failed);
        let t_pend = sample_turn(&sid, "Pend", TurnStatus::Pending);

        assert_eq!(compute_session_status(&[], &[]), SessionStatus::Paused);
        assert_eq!(
            compute_session_status(std::slice::from_ref(&t_pend), &[]),
            SessionStatus::Paused
        );
        assert_eq!(
            compute_session_status(&[t_done.clone(), t_skip.clone()], &[]),
            SessionStatus::Completed
        );
        assert_eq!(
            compute_session_status(&[t_done.clone(), t_run.clone()], &[]),
            SessionStatus::Running
        );
        assert_eq!(
            compute_session_status(&[t_run.clone(), t_fail.clone()], &[]),
            SessionStatus::Failed
        );
        assert_eq!(
            compute_session_status(&[t_fail, t_wait], &[]),
            SessionStatus::NeedsYou
        );

        let review_card = sample_card(&sid, "C-1", BoardColumn::HumanReview);
        assert_eq!(
            compute_session_status(&[t_done], &[review_card]),
            SessionStatus::NeedsYou
        );
    }

    /// A session between rounds is stored as its own text, kept by a route write, holds its
    /// open gates and takes a target or a requeue as a running one does.
    #[test]
    fn a_session_between_rounds_is_stored_kept_and_answers_like_a_running_one()
    -> Result<(), Box<dyn std::error::Error>> {
        let between = SessionStatus::BetweenRounds;
        assert_eq!(session_status_to_str(between), "BetweenRounds");
        assert_eq!(session_status_from_str("BetweenRounds")?, between);
        let flow: serde_json::Value = serde_json::from_str(include_str!(
            "../../../definitions/flows/flw_single_agent.json"
        ))?;
        let session: Session = serde_json::from_value(serde_json::json!({
            "id": "ses_1", "project_name": "P", "title": "S", "brief": "",
            "status": "BetweenRounds", "yolo_enabled": false, "delivered_round": 1,
            "current_round": 2, "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName", "turns": [], "cards": [], "timeline": [],
            "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
            "launch_snapshot": { "flow": flow, "skipped_step_ids": [], "launched_at_utc_ms": 1 }
        }))?;
        assert!(keeps_ended_status(&session));
        let gate = OpenGate {
            gate_id: GateId::new("gat_1"),
            session_id: session.id.clone(),
            kind: GateKind::NodeHumanReview,
            version: NonZeroU32::MIN,
            prompt: String::new(),
            turn_id: None,
            card_id: None,
            node_id: None,
            opened_at_utc_ms: 1,
            closed_note: None,
            run_id: None,
            sends_back: None,
        };
        assert_eq!(gate_closed_by(&session, &gate), None);
        use crate::session_driver::{bring_target_refusal, requeue_refusal};
        let running = SessionStatus::Running;
        assert_eq!(bring_target_refusal(between), bring_target_refusal(running));
        assert_eq!(requeue_refusal(between), requeue_refusal(running));
        Ok(())
    }

    #[tokio::test]
    async fn sessions_sqlite_crud_round_trips() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db =
            WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(tmp.path()).store_db).await?;

        let sid = SessionId::generate();
        let mut turn = sample_turn(&sid, "Plan work", TurnStatus::WaitingForYou);
        turn.started_at_utc_ms = Some(3_000);
        let mut card = sample_card(&sid, "C-1", BoardColumn::Blocked);
        card.acceptance_criteria = Some("Passes clippy and all unit tests".to_owned());

        let session = Session {
            child_of: None,
            round_team: None,
            first_estimate: None,
            current_estimate: None,
            appetite: None,
            resolved_appetite: None,
            appetite_warned_at_utc_ms: None,
            repeat_state: None,
            stop: None,
            first_version_at_utc_ms: None,
            blocked_by: None,
            breakpoints: None,
            step_mode: None,
            trigger_attribution: None,
            after_restart: None,
            yolo: None,
            launch_yolo: None,
            id: sid.clone(),
            project_id: None,
            flow_id: Some(flow_contracts::FlowId::from("tpl_software_factory")),
            project_name: "Workspace".to_owned(),
            title: "Build Neon Backend".to_owned(),
            brief: "Implement sessions and fs browser".to_owned(),
            status: SessionStatus::NeedsYou,
            yolo_enabled: false,
            delivered_round: 0,
            current_round: 1,
            delivery_policy: DeliveryPolicy::AfterEachRoundIntegration,
            commit_author_mode: CommitAuthorMode::KeepAgentName,
            active_turn_id: Some(turn.id.clone()),
            linked_run_id: None,
            spec_id: None,
            spec_version: None,
            skip_spec_turn: None,
            skip_optional_steps: None,
            folder_bindings: Some(vec![SessionFolderBinding {
                folder_id: "fld_01TEST".to_owned(),
                target_branch: Some("main".to_owned()),
                session_branch: Some("prometheon/ses-test".to_owned()),
            }]),
            turns: vec![turn],
            cards: vec![card],
            timeline: Vec::new(),
            assets: Vec::new(),
            created_at_utc_ms: 1_000,
            updated_at_utc_ms: 2_000,
            launch_snapshot: None,
            settings_snapshot: None,
            pause_reason: None,
            paused_at_utc_ms: None,
            finishing_runs_count: None,
            finished_by_user_at_utc_ms: None,
            guard_limits: None,
            protected_documents: None,
            spec_unchecked: None,
            active_nodes: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        };

        db.create_session(&session).await?;
        let sf_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM session_folders WHERE session_id = ?1")
                .bind(sid.as_str())
                .fetch_one(db.pool())
                .await?;
        assert_eq!(sf_count, 1);
        assert_eq!(db.get_session(&sid, None).await?, Some(session.clone()));
        assert_eq!(db.list_sessions(None).await?, vec![session.clone()]);

        // The highest card is deleted: its code is never issued again.
        let mut grown = session.clone();
        grown
            .cards
            .push(sample_card(&sid, "C-2", BoardColumn::Backlog));
        let grown = db
            .update_session(&grown, 2_000)
            .await?
            .ok_or("no session")?;
        let mut shrunk = grown.clone();
        shrunk.cards.retain(|c| c.code != "C-2");
        let shrunk =
            (db.update_session(&shrunk, grown.updated_at_utc_ms).await?).ok_or("no session")?;
        let issued = db.card_code_high(&sid).await?;
        assert_eq!(issued, 2);
        assert_eq!(next_card_code(&sid, &shrunk.cards, issued), "C-3");
        assert_eq!(next_card_code(&sid, &shrunk.cards, 0), "C-2");

        // What a read derives is never stored, whoever writes the filled copy back.
        let mut filled = shrunk.clone();
        filled.active_nodes = Some(vec![flow_contracts::ActiveNodeState {
            node_id: flow_contracts::NodeId("dev".to_owned()),
            card_ids: shrunk.cards.iter().map(|c| c.id.clone()).collect(),
            active_count: 1,
        }]);
        for turn in &mut filled.turns {
            let (moved_on, selected) = (0, 1);
            let progress = flow_contracts::TurnCardProgress { moved_on, selected };
            turn.card_progress = Some(progress);
        }
        for card in &mut filled.cards {
            card.chosen_for_round = Some(true);
        }
        (db.update_session(&filled, shrunk.updated_at_utc_ms).await?).ok_or("no session")?;
        let raw: String = sqlx::query_scalar("SELECT session_json FROM sessions WHERE id = ?1")
            .bind(sid.as_str())
            .fetch_one(db.pool())
            .await?;
        for key in ["active_nodes", "card_progress", "chosen_for_round"] {
            assert!(!raw.contains(key), "{key} in {raw}");
        }

        assert!(db.delete_session(&sid, 0).await?);
        let sf_after: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM session_folders WHERE session_id = ?1")
                .bind(sid.as_str())
                .fetch_one(db.pool())
                .await?;
        assert_eq!(sf_after, 0);
        assert_eq!(db.get_session(&sid, None).await?, None);

        Ok(())
    }

    /// The session and its events are written together or not at all: a write against a
    /// version another write replaced leaves no event behind, and only a committed event is
    /// broadcast.
    #[tokio::test]
    async fn a_logged_write_keeps_the_session_and_its_events_together()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db =
            WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(tmp.path()).store_db).await?;
        let session: Session = serde_json::from_value(serde_json::json!({"id": "ses",
            "project_name": "P", "title": "S", "brief": "", "status": "Running",
            "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
            "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName", "turns": [],
            "cards": [], "timeline": [], "assets": [], "created_at_utc_ms": 1,
            "updated_at_utc_ms": 1}))?;
        db.create_session(&session).await?;
        let mut live = db.event_store().subscribe();
        let event = |round| {
            NewEvent::session(
                session.id.clone(),
                None,
                SessionEvent::RoundStarted { round },
            )
        };
        let written = db.update_session_logged(&session, 1, vec![event(1)]);
        written.await?.ok_or("no session")?;
        let filter = flow_contracts::EventFilter {
            session_id: Some(session.id.clone()),
            run_id: None,
        };
        let stored = db.event_store().replay(&filter, 0, 10).await?;
        assert_eq!(stored.len(), 1);
        assert_eq!(live.try_recv().ok().as_ref(), stored.first());
        let stale = db.update_session_logged(&session, 1, vec![event(2)]).await;
        assert!(
            matches!(stale, Err(DaemonError::Conflict { .. })),
            "{stale:?}"
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(db.pool())
            .await?;
        assert_eq!(count, 1);
        assert!(
            live.try_recv().is_err(),
            "nothing broadcast for the refused write"
        );
        Ok(())
    }

    #[tokio::test]
    async fn review_comments_store_round_trip_and_readonly_reads()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let store_path = flow_contracts::WorkspacePaths::of(tmp.path()).store_db;
        let db = WorkspaceDb::connect(&store_path).await?;

        let sid = SessionId::generate();
        let card_a = CardId::generate();
        let card_b = CardId::generate();
        let session: Session = serde_json::from_value(serde_json::json!({
            "id": sid.as_str(),
            "project_name": "P", "title": "S", "brief": "", "status": "Running",
            "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
            "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
            "turns": [], "cards": [], "timeline": [], "assets": [],
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1
        }))?;
        db.create_session(&session).await?;

        let c1 = ReviewComment {
            id: ReviewCommentId::generate(),
            session_id: sid.clone(),
            card_id: Some(card_a.clone()),
            turn_id: None,
            round: None,
            folder_id: "fld_1".to_owned(),
            commit_sha: "aaa111".to_owned(),
            path: "src/b.rs".to_owned(),
            side: ReviewCommentSide::New,
            start_line: 10,
            end_line: 12,
            line_text: "let x = 1;\nlet y = 2;\nlet z = 3;".to_owned(),
            body: "Draft one".to_owned(),
            state: ReviewCommentState::Draft,
            developer_answer: None,
            anchor_status: ReviewCommentAnchorStatus::Anchored,
            created_at_ms: 100,
            updated_at_ms: 100,
            asset_id: None,
            media_anchor: None,
        };
        let c2 = ReviewComment {
            id: ReviewCommentId::generate(),
            path: "src/a.rs".to_owned(),
            side: ReviewCommentSide::Old,
            start_line: 3,
            end_line: 3,
            line_text: "old()".to_owned(),
            body: "Draft two".to_owned(),
            created_at_ms: 101,
            updated_at_ms: 101,
            ..c1.clone()
        };
        let other_card = ReviewComment {
            id: ReviewCommentId::generate(),
            card_id: Some(card_b.clone()),
            body: "Other card draft".to_owned(),
            ..c1.clone()
        };

        db.insert_review_comment(&c1).await?;
        db.insert_review_comment(&c2).await?;
        db.insert_review_comment(&other_card).await?;

        // Read-only connection takes no write lock and lists in path/line order.
        let ro = WorkspaceDb::connect_readonly(&store_path)
            .await?
            .ok_or("readonly open failed")?;
        assert_eq!(
            ro.list_review_comments(&sid, &card_a).await?,
            vec![c2.clone(), c1.clone()]
        );
        assert_eq!(ro.count_open_review_comments(&sid, &card_a).await?, 0);

        // Update body only, then promote all drafts on card_a to Open in one statement.
        let edited = db
            .update_review_comment(&sid, &card_a, &c1.id, Some("Edited body"), None, 200)
            .await?
            .ok_or("missing comment")?;
        assert_eq!(
            (edited.body.as_str(), edited.state, edited.updated_at_ms),
            ("Edited body", ReviewCommentState::Draft, 200)
        );
        assert_eq!(
            db.promote_draft_review_comments(&sid, &card_a, 300).await?,
            2
        );
        assert_eq!(ro.count_open_review_comments(&sid, &card_a).await?, 2);
        assert_eq!(ro.count_open_review_comments(&sid, &card_b).await?, 0);

        // Set developer answer and resolve c1; delete c2.
        assert!(
            db.set_review_comment_answer(&sid, &card_a, &c1.id, "Done.", 400)
                .await?
        );
        let resolved = db
            .update_review_comment(
                &sid,
                &card_a,
                &c1.id,
                None,
                Some(ReviewCommentState::Resolved),
                500,
            )
            .await?
            .ok_or("missing comment")?;
        assert_eq!(resolved.state, ReviewCommentState::Resolved);
        assert_eq!(resolved.developer_answer.as_deref(), Some("Done."));
        assert_eq!(ro.count_open_review_comments(&sid, &card_a).await?, 1);

        assert!(db.delete_review_comment(&sid, &card_a, &c2.id).await?);
        assert!(!db.delete_review_comment(&sid, &card_a, &c2.id).await?);
        assert_eq!(
            ro.list_review_comments(&sid, &card_a).await?,
            vec![resolved]
        );
        assert_eq!(ro.count_open_review_comments(&sid, &card_a).await?, 0);

        // Deleting the session deletes all of its comments across cards.
        assert!(db.delete_session(&sid, 0).await?);
        assert!(ro.list_review_comments(&sid, &card_a).await?.is_empty());
        assert!(ro.list_review_comments(&sid, &card_b).await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn decide_gate_promotes_drafts_in_same_commit_and_ignores_stale_or_non_user_send_back()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db =
            WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(tmp.path()).store_db).await?;
        let sid = SessionId::generate();
        let (card_a, card_b) = (CardId::generate(), CardId::generate());
        let make_comment = |card_id: &CardId, state: ReviewCommentState| ReviewComment {
            id: ReviewCommentId::generate(),
            session_id: sid.clone(),
            card_id: Some(card_id.clone()),
            turn_id: None,
            round: None,
            folder_id: "fld_1".to_owned(),
            commit_sha: "aaa111".to_owned(),
            path: "src/app.rs".to_owned(),
            side: ReviewCommentSide::New,
            start_line: 1,
            end_line: 1,
            line_text: "fn main() {}".to_owned(),
            body: "Note".to_owned(),
            state,
            developer_answer: None,
            anchor_status: ReviewCommentAnchorStatus::Anchored,
            created_at_ms: 100,
            updated_at_ms: 100,
            asset_id: None,
            media_anchor: None,
        };
        let draft_a = make_comment(&card_a, ReviewCommentState::Draft);
        let resolved_a = make_comment(&card_a, ReviewCommentState::Resolved);
        let draft_b = make_comment(&card_b, ReviewCommentState::Draft);
        for c in [&draft_a, &resolved_a, &draft_b] {
            db.insert_review_comment(c).await?;
        }
        let open_card_gate = |gid: &str| OpenGate {
            gate_id: GateId::new(gid),
            session_id: sid.clone(),
            kind: flow_contracts::GateKind::ApproveCard,
            version: NonZeroU32::MIN,
            prompt: "Review".to_owned(),
            turn_id: None,
            card_id: Some(card_a.clone()),
            node_id: None,
            opened_at_utc_ms: 100,
            closed_note: None,
            run_id: None,
            sends_back: None,
        };
        let g1 = open_card_gate("gat_1");
        db.open_gate(&g1).await?;

        // Stale version on a person's send back promotes nothing.
        let stale = GateDecisionRecord {
            gate_id: g1.gate_id.clone(),
            session_id: sid.clone(),
            version: NonZeroU32::MIN.saturating_add(1),
            decision: GateDecision::SendBack {
                note: String::new(),
            },
            by: Actor::User,
            decided_at_utc_ms: 200,
        };
        assert!(matches!(
            db.decide_gate(&stale, &[]).await?,
            Some((_, true))
        ));
        assert_eq!(db.count_open_review_comments(&sid, &card_a).await?, 0);

        // System send back closes the gate but leaves drafts untouched.
        let system_sb = GateDecisionRecord {
            version: NonZeroU32::MIN,
            by: Actor::System,
            decided_at_utc_ms: 210,
            ..stale.clone()
        };
        assert!(db.decide_gate(&system_sb, &[]).await?.is_none());
        assert_eq!(db.count_open_review_comments(&sid, &card_a).await?, 0);

        // User approval closes the gate but leaves drafts untouched.
        let g2 = open_card_gate("gat_2");
        db.open_gate(&g2).await?;
        let approve = GateDecisionRecord {
            gate_id: g2.gate_id.clone(),
            session_id: sid.clone(),
            version: NonZeroU32::MIN,
            decision: GateDecision::Approve,
            by: Actor::User,
            decided_at_utc_ms: 220,
        };
        assert!(db.decide_gate(&approve, &[]).await?.is_none());
        assert_eq!(db.count_open_review_comments(&sid, &card_a).await?, 0);

        // User send back closes the gate, stores the decision, and promotes card_a's drafts in one commit.
        let g3 = open_card_gate("gat_3");
        db.open_gate(&g3).await?;
        let user_sb = GateDecisionRecord {
            gate_id: g3.gate_id.clone(),
            session_id: sid.clone(),
            version: NonZeroU32::MIN,
            decision: GateDecision::SendBack {
                note: String::new(),
            },
            by: Actor::User,
            decided_at_utc_ms: 300,
        };
        assert!(db.decide_gate(&user_sb, &[]).await?.is_none());
        let rows_a = db.list_review_comments(&sid, &card_a).await?;
        assert!(rows_a.iter().any(|c| c.id == draft_a.id
            && c.state == ReviewCommentState::Open
            && c.updated_at_ms == 300));
        assert!(
            rows_a
                .iter()
                .any(|c| c.id == resolved_a.id && c.state == ReviewCommentState::Resolved)
        );
        let rows_b = db.list_review_comments(&sid, &card_b).await?;
        assert_eq!(rows_b[0].state, ReviewCommentState::Draft);

        // A stale repeat on the now-closed gate promotes nothing added afterwards.
        let late_draft = make_comment(&card_a, ReviewCommentState::Draft);
        db.insert_review_comment(&late_draft).await?;
        assert!(matches!(
            db.decide_gate(&user_sb, &[]).await?,
            Some((_, false))
        ));
        let after = db.list_review_comments(&sid, &card_a).await?;
        assert!(
            after
                .iter()
                .any(|c| c.id == late_draft.id && c.state == ReviewCommentState::Draft)
        );
        Ok(())
    }

    #[tokio::test]
    async fn deleting_a_card_removes_its_comments_and_file_views_in_the_same_transaction()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db =
            WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(tmp.path()).store_db).await?;
        let sid = SessionId::generate();
        let card_a = sample_card(&sid, "C-1", BoardColumn::Backlog);
        let card_b = sample_card(&sid, "C-2", BoardColumn::Backlog);
        let mut session: Session = serde_json::from_value(serde_json::json!({
            "id": sid.as_str(),
            "project_name": "P", "title": "S", "brief": "", "status": "Running",
            "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
            "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
            "turns": [], "cards": [], "timeline": [], "assets": [],
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1
        }))?;
        session.cards = vec![card_a.clone(), card_b.clone()];
        db.create_session(&session).await?;

        for card_id in [&card_a.id, &card_b.id] {
            db.insert_review_comment(&ReviewComment {
                id: ReviewCommentId::generate(),
                session_id: sid.clone(),
                card_id: Some(card_id.clone()),
                turn_id: None,
                round: None,
                folder_id: "fld_1".to_owned(),
                commit_sha: "aaa111".to_owned(),
                path: "src/app.rs".to_owned(),
                side: ReviewCommentSide::New,
                start_line: 1,
                end_line: 1,
                line_text: "fn main() {}".to_owned(),
                body: "Keep".to_owned(),
                state: ReviewCommentState::Draft,
                developer_answer: None,
                anchor_status: ReviewCommentAnchorStatus::Anchored,
                created_at_ms: 10,
                updated_at_ms: 10,
                asset_id: None,
                media_anchor: None,
            })
            .await?;
            db.set_card_file_views(
                &sid,
                card_id,
                "fld_1",
                &[flow_contracts::ViewedFile {
                    path: "src/app.rs".to_owned(),
                    patch_hash: Blake3Hash::new("hash_1"),
                    viewed: true,
                }],
            )
            .await?;
        }

        // A stale write removing card_a leaves its rows untouched.
        let mut without_a = session.clone();
        without_a.cards.retain(|c| c.id != card_a.id);
        assert!(matches!(
            db.update_session(&without_a, 999).await,
            Err(DaemonError::Conflict { .. })
        ));
        assert_eq!(db.list_review_comments(&sid, &card_a.id).await?.len(), 1);
        assert_eq!(db.card_file_views(&card_a.id, "fld_1").await?.len(), 1);

        // A comment on a step's change in a round is stored with `card_id = ''` and reads back
        // without a card; a comment with no subject, or with two, is refused naming the field.
        let on_card = db.list_review_comments(&sid, &card_b.id).await?.remove(0);
        let on_step = ReviewComment {
            id: ReviewCommentId::generate(),
            card_id: None,
            turn_id: Some(TurnId::new("trn_1")),
            round: Some(2),
            ..on_card.clone()
        };
        db.insert_review_comment(&on_step).await?;
        let read_step = || async {
            let row = sqlx::query("SELECT * FROM review_comments WHERE id = ?1")
                .bind(on_step.id.as_str())
                .fetch_one(db.pool())
                .await?;
            Ok::<_, Box<dyn std::error::Error>>((
                row.try_get::<String, _>("card_id")?,
                row_to_review_comment(&row)?,
            ))
        };
        assert_eq!(read_step().await?, (String::new(), on_step.clone()));
        for (card_id, turn_id, field) in [
            (None, None, "card_id"),
            (
                Some(card_b.id.clone()),
                Some(TurnId::new("trn_1")),
                "turn_id",
            ),
        ] {
            let bad = ReviewComment {
                id: ReviewCommentId::generate(),
                card_id,
                turn_id,
                round: None,
                ..on_card.clone()
            };
            let err = db
                .insert_review_comment_capped(&bad, 200)
                .await
                .err()
                .ok_or("no subject check")?;
            let answer = crate::error::Spec002ApiError::from(err).0;
            assert_eq!(
                (answer.status, answer.fields[0].field.as_str()),
                (422, field)
            );
        }

        // The valid write removes card_a's comments and viewed marks while keeping card_b's
        // and the step's.
        db.update_session(&without_a, 1)
            .await?
            .ok_or("no session")?;
        assert!(db.list_review_comments(&sid, &card_a.id).await?.is_empty());
        assert!(db.card_file_views(&card_a.id, "fld_1").await?.is_empty());
        assert_eq!(
            db.list_review_comments(&sid, &card_b.id).await?,
            vec![on_card]
        );
        assert_eq!(db.card_file_views(&card_b.id, "fld_1").await?.len(), 1);
        assert_eq!(read_step().await?.1, on_step);
        Ok(())
    }

    #[tokio::test]
    async fn a_comment_stored_before_steps_had_comments_reads_back_with_its_card()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db =
            WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(tmp.path()).store_db).await?;
        sqlx::query(
            "INSERT INTO review_comments (id, session_id, card_id, folder_id, commit_sha, path,
                side, start_line, end_line, line_text, body, state, anchor_status, created_at_ms,
                updated_at_ms)
             VALUES ('cmt_old', 'ses_old', 'crd_old', 'fld_1', 'aaa111', 'src/a.rs', 'New', 1, 1,
                'x', 'Old row', 'Open', 'Anchored', 5, 5)",
        )
        .execute(db.pool())
        .await?;
        let read = db
            .list_review_comments(&SessionId::new("ses_old"), &CardId::new("crd_old"))
            .await?;
        let [old] = read.as_slice() else {
            return Err("the old row is not listed under its card".into());
        };
        assert_eq!(
            (old.card_id.as_ref(), old.turn_id.as_ref(), old.round),
            (Some(&CardId::new("crd_old")), None, None)
        );
        let wire = serde_json::to_value(old)?;
        assert!(wire.get("turn_id").is_none() && wire.get("round").is_none());
        Ok(())
    }

    #[tokio::test]
    async fn open_card_gate_closes_when_card_leaves_review_or_is_deleted()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db =
            WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(tmp.path()).store_db).await?;
        for (after_col, want_open, want_note, want_status) in [
            (
                Some(BoardColumn::HumanReview),
                true,
                None,
                SessionStatus::NeedsYou,
            ),
            (
                Some(BoardColumn::Backlog),
                false,
                Some("Closed: its card left Human Review"),
                SessionStatus::Paused,
            ),
            (
                Some(BoardColumn::Blocked),
                false,
                Some("Closed: its card left Human Review"),
                SessionStatus::NeedsYou,
            ),
            (
                None,
                false,
                Some("Closed: its card was deleted"),
                SessionStatus::Paused,
            ),
        ] {
            let sid = SessionId::generate();
            let turn = sample_turn(&sid, "Review", TurnStatus::WaitingForYou);
            let card = sample_card(&sid, "C-1", BoardColumn::HumanReview);
            let gate = OpenGate {
                gate_id: GateId::new(format!("gat_{sid}")),
                session_id: sid.clone(),
                kind: GateKind::ApproveCard,
                version: std::num::NonZeroU32::MIN,
                prompt: "Review C-1".to_owned(),
                turn_id: Some(turn.id.clone()),
                card_id: Some(card.id.clone()),
                node_id: None,
                opened_at_utc_ms: 100,
                closed_note: None,
                run_id: None,
                sends_back: None,
            };
            let mut session: Session = serde_json::from_value(serde_json::json!({
                "id": sid.as_str(),
                "project_name": "P", "title": "S", "brief": "", "status": "NeedsYou",
                "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
                "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
                "turns": [turn], "cards": [card], "timeline": [], "assets": [],
                "created_at_utc_ms": 1, "updated_at_utc_ms": 1
            }))?;
            db.create_session(&session).await?;
            let saved = db
                .update_session_opening(&session, 1, Vec::new(), Some(&gate))
                .await?
                .ok_or("missing session")?;
            session = saved;
            match after_col {
                Some(col) => session.cards[0].column = col,
                None => session.cards.clear(),
            }
            let read = session.updated_at_utc_ms;
            let saved = db
                .update_session(&session, read)
                .await?
                .ok_or("missing session")?;
            assert_eq!(saved.status, want_status);
            let listed = db.list_gates(Some(&sid)).await?;
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].1, want_open);
            assert_eq!(listed[0].0.closed_note.as_deref(), want_note);
        }
        Ok(())
    }

    #[tokio::test]
    async fn media_review_comments_round_trip_and_promote() -> Result<(), Box<dyn std::error::Error>>
    {
        use flow_contracts::{AssetTryId, MediaCommentAnchor};

        let tmp = TempDir::new()?;
        let store_path = flow_contracts::WorkspacePaths::of(tmp.path()).store_db;
        let db = WorkspaceDb::connect(&store_path).await?;
        let (sid, card_id) = (SessionId::generate(), CardId::generate());

        let anchors = [
            (
                "assets/hero.png",
                Some("asc_1"),
                MediaCommentAnchor::ImagePoint {
                    x_norm: 0.25,
                    y_norm: 0.5,
                },
            ),
            (
                "assets/hero.png",
                Some("asc_1"),
                MediaCommentAnchor::ImageBox {
                    x_norm: 0.1,
                    y_norm: 0.2,
                    width_norm: 0.3,
                    height_norm: 0.4,
                },
            ),
            (
                "assets/sfx.wav",
                None,
                MediaCommentAnchor::MediaTimestamp {
                    start_ms: 1200,
                    end_ms: Some(2400),
                },
            ),
            (
                "assets/prop.glb",
                Some("asc_2"),
                MediaCommentAnchor::CandidateChoice {
                    try_id: AssetTryId::new("ast_1"),
                    candidate_index: 2,
                },
            ),
        ];
        let mut inserted = Vec::new();
        for (idx, (path, asset_id, anchor)) in anchors.into_iter().enumerate() {
            let comment = ReviewComment {
                id: ReviewCommentId::generate(),
                session_id: sid.clone(),
                card_id: Some(card_id.clone()),
                turn_id: None,
                round: None,
                folder_id: "fld_1".to_owned(),
                commit_sha: "abc123".to_owned(),
                path: path.to_owned(),
                side: ReviewCommentSide::New,
                start_line: 0,
                end_line: 0,
                line_text: String::new(),
                body: format!("Note {idx}"),
                state: ReviewCommentState::Draft,
                developer_answer: None,
                anchor_status: ReviewCommentAnchorStatus::Anchored,
                created_at_ms: 100 + i64::try_from(idx)?,
                updated_at_ms: 100 + i64::try_from(idx)?,
                asset_id: asset_id.map(AssetCatalogId::new),
                media_anchor: Some(anchor),
            };
            db.insert_review_comment(&comment).await?;
            inserted.push(comment);
        }

        let ro = WorkspaceDb::connect_readonly(&store_path)
            .await?
            .ok_or("readonly open failed")?;
        let listed = ro.list_review_comments(&sid, &card_id).await?;
        assert_eq!(listed.len(), 4);
        for want in &inserted {
            let got = listed.iter().find(|c| c.id == want.id).ok_or("missing")?;
            assert_eq!(got, want);
        }

        let edited = db
            .update_review_comment(&sid, &card_id, &inserted[0].id, Some("Updated"), None, 500)
            .await?
            .ok_or("missing updated")?;
        assert_eq!(edited.asset_id, inserted[0].asset_id);
        assert_eq!(edited.media_anchor, inserted[0].media_anchor);
        assert_eq!(
            db.promote_draft_review_comments(&sid, &card_id, 600)
                .await?,
            4
        );
        assert_eq!(ro.count_open_review_comments(&sid, &card_id).await?, 4);
        Ok(())
    }
}
