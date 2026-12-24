#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The questions agents ask the person (FTR-QUESTIONS): the `user_questions` table of the
//! workspace store (`<workspace>/.prometheon/store.db`, HC8). [`record_asking`] is the only
//! place a question is stored and [`record_answers`] the only place one is answered; each writes
//! its rows and their events in one transaction and broadcasts the events once it committed.
//! Every text is refused with a secret in it before anything is stored; what passes is stored
//! masked (`mask_secrets`, which also replaces a `Bearer` token and a value assigned to a key
//! variable name that the refusal does not look for).

use std::collections::BTreeMap;

use flow_contracts::{
    Actor, AgentId, CardId, FieldValidationError, NewEvent, NodeId, QuestionAnsweredBy, QuestionId,
    QuestionTarget, Session, SessionEvent, SessionId, SessionStatus, StoredEvent, TurnId,
    UserQuestion, now_utc_ms,
};
use flow_engine::{chat_rules::has_control_characters, mask_secrets};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::{Row, sqlite::SqliteRow};

use crate::secret_scan::detect_secret_pattern;
use crate::{
    WorkspaceDb, error::DaemonError, event_store::WorkspaceEventStore,
    secret_scan::ensure_no_secret, sessions_db::session_status_to_str,
    workspace_stores::WorkspaceStore,
};
use flow_contracts::{
    EventFilter, EventPayload, EventStore as _, QUESTION_TEXT_MAX_CHARS, QuestionAnswerMode,
};

/// The most questions `list_pending_questions(None)` lists for a whole workspace.
const PENDING_LIST_MAX: u32 = 200;

const COLUMNS: &str = "SELECT id, session_id, turn_id, card_id, node_id, invocation_id, \
     round_number, dedup_key, prompt_text, rationale, choices_json, default_answer, \
     asked_at_utc_ms, answer, answer_mode, answered_by, answer_reason, attribution_json, \
     answered_at_utc_ms, ask_more FROM user_questions";

/// What a question belongs to: its card, or its turn when it belongs to no card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionScope {
    Card(CardId),
    Turn(TurnId),
}

impl QuestionScope {
    /// The card's or the turn's id: what a question's `dedup_key` starts from.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Card(card) => card.as_str(),
            Self::Turn(turn) => turn.as_str(),
        }
    }
}

/// An enum's wire name (`snake_case`), as a column holds it.
fn wire_name<T: Serialize>(value: &T) -> Result<String, DaemonError> {
    let value = serde_json::to_value(value)?;
    let name = value.as_str().map(str::to_owned);
    name.ok_or_else(|| DaemonError::Internal(format!("{value} is no wire name")))
}

fn from_wire_name<T: DeserializeOwned>(name: Option<String>) -> Result<Option<T>, DaemonError> {
    let parsed = name.map(|name| serde_json::from_value(Value::String(name)));
    Ok(parsed.transpose()?)
}

fn row_to_question(row: &SqliteRow) -> Result<UserQuestion, DaemonError> {
    let round: i64 = row.try_get("round_number")?;
    let choices: String = row.try_get("choices_json")?;
    let attribution: Option<String> = row.try_get("attribution_json")?;
    Ok(UserQuestion {
        id: QuestionId(row.try_get("id")?),
        session_id: SessionId(row.try_get("session_id")?),
        turn_id: TurnId(row.try_get("turn_id")?),
        card_id: row.try_get::<Option<String>, _>("card_id")?.map(CardId),
        node_id: NodeId(row.try_get("node_id")?),
        invocation_id: row.try_get("invocation_id")?,
        round_number: u32::try_from(round)
            .map_err(|_| DaemonError::Database(format!("bad question round {round}")))?,
        dedup_key: row.try_get("dedup_key")?,
        prompt_text: row.try_get("prompt_text")?,
        rationale: row.try_get("rationale")?,
        choices: serde_json::from_str(&choices)?,
        default_answer: row.try_get("default_answer")?,
        asked_at_utc_ms: row.try_get("asked_at_utc_ms")?,
        answer: row.try_get("answer")?,
        answer_mode: from_wire_name(row.try_get("answer_mode")?)?,
        answered_by: from_wire_name(row.try_get("answered_by")?)?,
        answer_reason: row.try_get("answer_reason")?,
        attribution: attribution
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        answered_at_utc_ms: row.try_get("answered_at_utc_ms")?,
        ask_more: row.try_get("ask_more")?,
    })
}

impl WorkspaceDb {
    /// The questions `filter` keeps (binding `binds` as `?1`, `?2`, ...), oldest first. A row
    /// whose JSON column cannot be read is left out with a warning naming only its id.
    async fn select_questions(
        &self,
        filter: &str,
        binds: &[Option<&str>],
    ) -> Result<Vec<UserQuestion>, DaemonError> {
        let sql = format!("{COLUMNS} WHERE {filter} ORDER BY seq ASC");
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        for bind in binds {
            query = query.bind(*bind);
        }
        let rows = query.fetch_all(self.pool()).await?;
        let mut questions = Vec::with_capacity(rows.len());
        for row in &rows {
            let read = row_to_question(row);
            if let Err(DaemonError::Serialization(_)) = read {
                let id = row.try_get::<String, _>("id").ok();
                tracing::warn!(question = id.as_deref(), "unreadable question left out");
                continue;
            }
            questions.push(read?);
        }
        Ok(questions)
    }

    /// Every question of `session_id`, pending and answered, oldest first.
    pub async fn list_session_questions(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<UserQuestion>, DaemonError> {
        self.select_questions("session_id = ?1", &[Some(session_id.as_str())])
            .await
    }

    /// The questions of the card `card_id` of `session_id`, pending and answered, oldest first.
    pub async fn list_card_questions(
        &self,
        session_id: &SessionId,
        card_id: &CardId,
    ) -> Result<Vec<UserQuestion>, DaemonError> {
        let binds = [Some(session_id.as_str()), Some(card_id.as_str())];
        self.select_questions("session_id = ?1 AND card_id = ?2", &binds)
            .await
    }

    /// The questions still waiting for an answer, oldest first: of `session_id`, or with `None`
    /// the first [`PENDING_LIST_MAX`] of the workspace's sessions that have not ended.
    pub async fn list_pending_questions(
        &self,
        session_id: Option<&SessionId>,
    ) -> Result<Vec<UserQuestion>, DaemonError> {
        if let Some(session_id) = session_id {
            let binds = [Some(session_id.as_str())];
            let filter = "session_id = ?1 AND answered_by IS NULL";
            return self.select_questions(filter, &binds).await;
        }
        use SessionStatus::{Cancelled, Completed, Failed, Stopped, StoppedAtLimit};
        let ended = [Completed, Failed, Stopped, StoppedAtLimit, Cancelled]
            .map(|status| format!("'{}'", session_status_to_str(status)))
            .join(", ");
        let filter = format!(
            "seq IN (SELECT seq FROM user_questions WHERE answered_by IS NULL AND session_id IN \
             (SELECT id FROM sessions WHERE status NOT IN ({ended})) ORDER BY seq \
             LIMIT {PENDING_LIST_MAX})"
        );
        self.select_questions(&filter, &[]).await
    }

    /// Every question `node_id` asked for `scope` in `session_id`, of every asking, pending and
    /// answered, oldest first: the `earlier` questions an asking is checked against.
    pub async fn questions_of_scope(
        &self,
        session_id: &SessionId,
        scope: &QuestionScope,
        node_id: &NodeId,
    ) -> Result<Vec<UserQuestion>, DaemonError> {
        let of_scope = match scope {
            QuestionScope::Card(_) => "card_id = ?3",
            QuestionScope::Turn(_) => "card_id IS NULL AND turn_id = ?3",
        };
        let filter = format!("session_id = ?1 AND node_id = ?2 AND {of_scope}");
        let binds = [session_id.as_str(), node_id.as_str(), scope.id()].map(Some);
        self.select_questions(&filter, &binds).await
    }
}

/// Refuses `text` when it holds a secret or a control character other than a line break or a
/// tab (chat's rule): 422 naming `field`, never the text.
fn check_text(field: String, text: &str) -> Result<(), DaemonError> {
    let refused = match ensure_no_secret(&BTreeMap::from([(field.as_str(), text)])) {
        Err(secret) => secret,
        Ok(()) if has_control_characters(text) => FieldValidationError {
            message: format!("Field '{field}' holds a control character"),
            code: "control_characters".to_owned(),
            field,
        },
        Ok(()) => return Ok(()),
    };
    Err(DaemonError::FieldValidation(vec![refused]))
}

/// `text` with every key-shaped value the refusal let through masked, in place.
fn mask_in_place(text: &mut String) {
    if let std::borrow::Cow::Owned(masked) = mask_secrets(text) {
        *text = masked;
    }
}

/// `event` scoped to the turn, card, node and run of `question`.
fn scoped(session: &Session, question: &UserQuestion, event: SessionEvent) -> NewEvent {
    let event = NewEvent::session(session.id.clone(), None, event)
        .with_turn(question.turn_id.clone())
        .with_node(question.node_id.clone())
        .with_invocation(question.invocation_id.clone());
    match &question.card_id {
        Some(card_id) => event.with_card(card_id.clone()),
        None => event,
    }
}

/// Stores the questions of one asking of `session` (pending rows of one run) and announces
/// them: the one place a question is stored. After the secret check it takes the store's event
/// write lock, begins a transaction, stores each row with its `session.question_asked` event
/// (from the agent `asker` to the person, scoped to the row's turn, card, node and run), commits
/// and only then broadcasts the events, in the order of `rows`. A row whose `dedup_key` the
/// session holds already is not stored again and gets no event; the rows stored are returned.
///
/// # Errors
/// [`DaemonError::FieldValidation`] (422) naming `questions[<i>].<field>` for a secret;
/// [`DaemonError::Internal`] for rows of another session, of more than one run or answered; a
/// store failure. Then nothing is stored or announced.
pub async fn record_asking(
    store: &WorkspaceStore,
    session: &Session,
    asker: &AgentId,
    mut rows: Vec<UserQuestion>,
) -> Result<Vec<UserQuestion>, DaemonError> {
    fn asking(q: &UserQuestion) -> (&str, &TurnId, Option<&CardId>, &NodeId) {
        (&q.invocation_id, &q.turn_id, q.card_id.as_ref(), &q.node_id)
    }
    let first = rows.first().map(asking);
    for (index, q) in rows.iter().enumerate() {
        if q.session_id != session.id || q.answered_by.is_some() || first != Some(asking(q)) {
            let detail = "an asking is pending questions of one run of the session";
            return Err(DaemonError::Internal(detail.to_owned()));
        }
        let at = |field: &str| format!("questions[{index}].{field}");
        check_text(at("prompt_text"), &q.prompt_text)?;
        check_text(at("rationale"), &q.rationale)?;
        check_text(at("default_answer"), &q.default_answer)?;
        for (i, choice) in q.choices.iter().enumerate() {
            check_text(at(&format!("choices[{i}]")), choice)?;
        }
    }
    for q in &mut rows {
        mask_in_place(&mut q.prompt_text);
        mask_in_place(&mut q.rationale);
        mask_in_place(&mut q.default_answer);
        q.choices.iter_mut().for_each(mask_in_place);
    }
    let log = store.db().event_store();
    let _writer = log.lock_writes().await;
    let mut tx = store.db().pool().begin().await?;
    let mut recorded = Vec::with_capacity(rows.len());
    let from = Actor::Agent {
        agent_id: asker.clone(),
    };
    let mut events: Vec<StoredEvent> = Vec::with_capacity(rows.len());
    for q in rows {
        let inserted = sqlx::query(
            "INSERT INTO user_questions (id, session_id, turn_id, card_id, node_id, invocation_id,
                round_number, dedup_key, prompt_text, rationale, choices_json, default_answer,
                asked_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT (session_id, dedup_key) DO NOTHING",
        )
        .bind(q.id.as_str())
        .bind(q.session_id.as_str())
        .bind(q.turn_id.as_str())
        .bind(q.card_id.as_ref().map(CardId::as_str))
        .bind(q.node_id.as_str())
        .bind(&q.invocation_id)
        .bind(i64::from(q.round_number))
        .bind(&q.dedup_key)
        .bind(&q.prompt_text)
        .bind(&q.rationale)
        .bind(serde_json::to_string(&q.choices)?)
        .bind(&q.default_answer)
        .bind(q.asked_at_utc_ms)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            continue;
        }
        let asked = SessionEvent::QuestionAsked {
            question_id: q.id.clone(),
            from: from.clone(),
            to: QuestionTarget::User,
            text: q.prompt_text.clone(),
            choices: q.choices.clone(),
            turn_id: Some(q.turn_id.clone()),
            question: Some(Box::new(q.clone())),
        };
        events.push(WorkspaceEventStore::insert(&mut tx, scoped(session, &q, asked)).await?);
        recorded.push(q);
    }
    tx.commit().await?;
    for event in &events {
        log.announce(event);
    }
    Ok(recorded)
}

/// Who answered `question`, as its event names them: `None` unless it is answered, and
/// attributed exactly when the orchestrator answered.
fn answerer(question: &UserQuestion) -> Option<Actor> {
    use QuestionAnsweredBy::{DefaultFallback, Human, Orchestrator};
    match (question.answered_by?, &question.attribution) {
        (Human, None) => Some(Actor::User),
        (Orchestrator, Some(by)) => Some(Actor::Agent {
            agent_id: by.agent_id.clone(),
        }),
        (DefaultFallback, None) => Some(Actor::System),
        (Human | DefaultFallback, Some(_)) | (Orchestrator, None) => None,
    }
}

/// Stores `answers` (pending questions of `session` with their answer fields set) and announces
/// them: the one place a question is answered, whoever answered. After the secret check it takes
/// the event write lock, begins a transaction, writes each answer's columns at once (only while
/// the question is pending) with its `session.question_answered` event (scoped as the question),
/// commits and only then broadcasts the events, in the order of `answers`. All or none.
///
/// # Errors
/// [`DaemonError::FieldValidation`] (422) naming `answers[<i>].<field>` for a secret;
/// [`DaemonError::Conflict`] (409) for a question that is no pending one of the session;
/// [`DaemonError::Internal`] for an answer without who, how or when; a store failure. Then
/// nothing is stored or announced.
pub async fn record_answers(
    store: &WorkspaceStore,
    session: &Session,
    mut answers: Vec<UserQuestion>,
) -> Result<Vec<UserQuestion>, DaemonError> {
    let mut by = Vec::with_capacity(answers.len());
    for (index, q) in answers.iter().enumerate() {
        let answered = q.answer_mode.is_some() && q.answered_at_utc_ms.is_some();
        let Some(actor) = answerer(q).filter(|_| answered) else {
            let detail = format!("question {} is answered without who, how or when", q.id);
            return Err(DaemonError::Internal(detail));
        };
        by.push(actor);
        for (field, text) in [("answer", &q.answer), ("answer_reason", &q.answer_reason)] {
            let at = format!("answers[{index}].{field}");
            text.as_deref()
                .map_or(Ok(()), |text| check_text(at, text))?;
        }
    }
    for q in &mut answers {
        q.answer.iter_mut().for_each(mask_in_place);
        q.answer_reason.iter_mut().for_each(mask_in_place);
    }
    let log = store.db().event_store();
    let _writer = log.lock_writes().await;
    let mut tx = store.db().pool().begin().await?;
    let mut events: Vec<StoredEvent> = Vec::with_capacity(answers.len());
    for (q, by) in answers.iter().zip(by) {
        let attribution = q
            .attribution
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let written = sqlx::query(
            "UPDATE user_questions SET answer = ?1, answer_mode = ?2, answered_by = ?3,
                answer_reason = ?4, attribution_json = ?5, answered_at_utc_ms = ?6, ask_more = ?7
             WHERE id = ?8 AND session_id = ?9 AND answered_by IS NULL",
        )
        .bind(q.answer.as_deref())
        .bind(q.answer_mode.as_ref().map(wire_name).transpose()?)
        .bind(q.answered_by.as_ref().map(wire_name).transpose()?)
        .bind(q.answer_reason.as_deref())
        .bind(attribution)
        .bind(q.answered_at_utc_ms)
        .bind(q.ask_more)
        .bind(q.id.as_str())
        .bind(session.id.as_str())
        .execute(&mut *tx)
        .await?;
        if written.rows_affected() == 0 {
            return Err(DaemonError::Conflict {
                message: format!("Question '{}' is answered already", q.id),
                current_version: 0,
            });
        }
        let answered = SessionEvent::QuestionAnswered {
            question_id: q.id.clone(),
            by,
            text: q.answer.clone().unwrap_or_default(),
            question: Some(Box::new(q.clone())),
        };
        events.push(WorkspaceEventStore::insert(&mut tx, scoped(session, q, answered)).await?);
    }
    tx.commit().await?;
    for event in &events {
        log.announce(event);
    }
    Ok(answers)
}

pub async fn session_routed_questions(
    db: &WorkspaceDb,
    sid: &SessionId,
) -> Result<BTreeMap<QuestionId, QuestionTarget>, DaemonError> {
    use SessionEvent::QuestionRouted as QR;
    let f = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let mut routed = BTreeMap::new();
    for ev in db.event_store().replay(&f, 0, u32::MAX).await? {
        if let EventPayload::Session(QR { question_id, to }) = ev.payload {
            routed.insert(question_id, to);
        }
    }
    Ok(routed)
}

pub async fn record_question_routed(
    store: &WorkspaceStore,
    s: &Session,
    qs: &[UserQuestion],
    to: QuestionTarget,
) -> Result<Vec<UserQuestion>, DaemonError> {
    if qs.is_empty() {
        return Ok(Vec::new());
    }
    let pend = store.db().list_pending_questions(Some(&s.id)).await?;
    let mut out = Vec::new();
    for q in qs.iter().filter(|q| pend.iter().any(|p| p.id == q.id)) {
        let ev = SessionEvent::QuestionRouted {
            question_id: q.id.clone(),
            to: to.clone(),
        };
        store.db().event_store().append(scoped(s, q, ev)).await?;
        out.push(q.clone());
    }
    Ok(out)
}

pub async fn record_default_fallback(
    store: &WorkspaceStore,
    s: &Session,
    qs: &[UserQuestion],
    reason: &str,
) -> Result<Vec<UserQuestion>, DaemonError> {
    use QuestionAnswerMode::Default as Def;
    use QuestionAnsweredBy::DefaultFallback as Fallback;
    let mut rows = store.db().list_pending_questions(Some(&s.id)).await?;
    rows.retain(|p| qs.iter().any(|q| q.id == p.id));
    if rows.is_empty() {
        return Ok(rows);
    }
    let (t, now) = (reason.trim(), now_utc_ms());
    let bad = t.is_empty() || detect_secret_pattern(t).is_some() || has_control_characters(t);
    let why: String = if bad {
        "The answering agent could not answer, so the default answer was taken.".into()
    } else {
        t.chars().take(QUESTION_TEXT_MAX_CHARS as usize).collect()
    };
    for q in &mut rows {
        (q.answer, q.answer_mode) = (Some(q.default_answer.clone()), Some(Def));
        (q.answered_by, q.answered_at_utc_ms) = (Some(Fallback), Some(now));
        q.answer_reason = Some(why.clone());
    }
    record_answers(store, s, rows).await
}
