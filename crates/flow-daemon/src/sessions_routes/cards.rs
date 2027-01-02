//! Board card CRUD, validation, owner routing, dependencies, returns, and structured draft sync.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use axum::{
    Json,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
};
use flow_contracts::session_runtime::{
    Actor, CardDependencyEdit, ReturnCardRequest, SessionCommand,
};
use flow_contracts::{
    AddCardDependencyRequest, AgentProfile, AvailableRoutesResponse, BoardColumn, CardId,
    CardMoveReason, CreateSessionCardRequest, FieldValidationError, FlowGraph, FlowId,
    LinkedFolder, NewEvent, NodeKind, OutputContract, OutputKind, RouteTarget, Session,
    SessionCard, SessionEvent, SessionId, SessionStatus, SessionTurn, StepId, StepMode,
    SyncTurnCardsRequest, TurnId, TurnOutputRecord, TurnStatus, UpdateSessionCardRequest,
    generate_prefixed_ulid, now_utc_ms,
};
use flow_engine::{
    session_engine::{
        card_loop::loop_limit,
        cards::{CardLocked, Mover, check_ask_edit, check_delete, check_edit, check_move},
        lifecycle::is_ended,
        progress::running_card_runs,
        routing::{
            available_routes, blocking_step, checks_owners, draft_owner, owner_hint, same_owner,
        },
        run_graph::{session_run_graph, turn_steps},
        state::SessionState,
        waves::validate_card_dependency_graph,
    },
    validate_card_folder_scope,
};
use serde::Deserialize;

use crate::{
    agent_configs::preconfigured_agent_profiles,
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    flow_configs::list_flow_template_graphs,
    projects_routes::list_agents_for_scope,
    routes::AppState,
    session_driver::{Answer, ReturnCardOutcome, remove_cards},
    session_estimates::refreshed_session,
    sessions_db::{card_with_branch_of, free_card_code, next_card_code},
    workspace_stores::{WorkspaceSearch, WorkspaceStore},
};

use super::{
    SessionTries, conflict_field,
    control::{wake_driver, with_stopped_by},
    field_err, find_session_store_for_write,
    launch::validate_and_resolve_cards,
    load_probed_project_folders,
    pagination::RoutesQuery,
    recompute_status_preserving_explicit_pause, trim_opt, unprocessable_field, write_session,
};

// ─── BOARD CARDS ────────────────────────────────────────────────────────────

const MAX_CARD_TITLE_CHARS: usize = 300;
const MAX_CARD_BRIEF_CHARS: usize = 32_000;
const MAX_CARD_CRITERIA_CHARS: usize = 32_000;
pub(crate) const MAX_CARD_COMMENT_CHARS: usize = 4_000;

/// Checks one text field a card route writes: refuses secrets (422, `forbidden_secret`),
/// control characters other than line breaks and tabs (`control_characters`), and values over
/// `max_chars` characters (`too_long`), naming `field`.
pub(crate) fn check_card_text(
    field: impl Into<String>,
    text: &str,
    max_chars: usize,
) -> Result<(), FieldValidationError> {
    let field = field.into();
    if let Err(mut err) = ensure_no_secret(&text) {
        err.field = field;
        return Err(err);
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(field_err(
            field,
            "control_characters",
            "Text must not contain control characters other than line breaks and tabs",
        ));
    }
    if text.chars().count() > max_chars {
        return Err(field_err(
            field,
            "too_long",
            format!("Text must be at most {max_chars} characters"),
        ));
    }
    Ok(())
}

fn check_card_fields(
    prefix: &str,
    title: Option<&str>,
    brief: Option<&str>,
    acceptance_criteria: Option<&str>,
    errors: &mut Vec<FieldValidationError>,
) {
    let name = |f: &str| {
        if prefix.is_empty() {
            f.to_owned()
        } else {
            format!("{prefix}.{f}")
        }
    };
    if let Some(t) = title
        && let Err(err) = check_card_text(name("title"), t, MAX_CARD_TITLE_CHARS)
    {
        errors.push(err);
    }
    if let Some(b) = brief
        && let Err(err) = check_card_text(name("brief"), b, MAX_CARD_BRIEF_CHARS)
    {
        errors.push(err);
    }
    if let Some(c) = acceptance_criteria
        && let Err(err) = check_card_text(name("acceptance_criteria"), c, MAX_CARD_CRITERIA_CHARS)
    {
        errors.push(err);
    }
}

/// Refuses a secret in any other text of a card request (its group, tags, names and codes),
/// which `check_card_fields` does not read one by one. Adds nothing when a field of the
/// request was already refused as a secret.
fn check_card_request<T: serde::Serialize>(
    prefix: &str,
    request: &T,
    errors: &mut Vec<FieldValidationError>,
) {
    if errors.iter().any(|e| e.code == "forbidden_secret") {
        return;
    }
    if let Err(mut err) = ensure_no_secret(request) {
        if !prefix.is_empty() {
            err.field = format!("{prefix}.{}", err.field);
        }
        errors.push(err);
    }
}

fn validate_card_update_text(req: &UpdateSessionCardRequest) -> Result<(), Spec002ApiError> {
    let mut errors = Vec::new();
    if let Some(ref raw_title) = req.title
        && raw_title.trim().is_empty()
    {
        errors.push(field_err(
            "title",
            "required",
            "Card title must not be empty",
        ));
    }
    check_card_fields(
        "",
        req.title.as_deref(),
        req.brief.as_deref(),
        req.acceptance_criteria.as_deref(),
        &mut errors,
    );
    check_card_request("", req, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        let detail = errors.first().map_or_else(
            || "Card update validation failed".to_owned(),
            |e| e.message.clone(),
        );
        Err(Spec002ApiError::unprocessable(detail, errors))
    }
}

fn validate_card_drafts_text(
    drafts: &[flow_contracts::StructuredCardDraft],
    require_title: bool,
) -> Result<(), Spec002ApiError> {
    let mut errors = Vec::new();
    for (idx, draft) in drafts.iter().enumerate() {
        let prefix = format!("cards.{idx}");
        if require_title && draft.title.trim().is_empty() {
            errors.push(field_err(
                format!("{prefix}.title"),
                "required",
                "Card title must not be empty",
            ));
        }
        check_card_fields(
            &prefix,
            Some(&draft.title),
            Some(&draft.brief),
            draft.acceptance_criteria.as_deref(),
            &mut errors,
        );
        check_card_request(&prefix, draft, &mut errors);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        let detail = errors.first().map_or_else(
            || "Card sync validation failed".to_owned(),
            |e| e.message.clone(),
        );
        Err(Spec002ApiError::unprocessable(detail, errors))
    }
}

pub(super) async fn create_session_card(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateSessionCardRequest>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    let (saved, _) = Box::pin(add_session_card(&state, &SessionId::new(id), req)).await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// Adds a card to the Backlog of `session_id` as the user's New card does and wakes the
/// session's driver (unless the card is a chat draft waiting for acceptance); answers the
/// session and the new card's code.
pub(crate) async fn add_session_card(
    state: &AppState,
    session_id: &SessionId,
    req: CreateSessionCardRequest,
) -> Result<(Session, String), Spec002ApiError> {
    let is_chat_draft = req.chat_draft == Some(true);
    let (store, session) = find_session_store_for_write(state, session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let (saved, code) = loop {
        let session = tries.next().await?;
        if let Some(saved) = create_session_card_once(&store, session, req.clone()).await? {
            break saved;
        }
    };
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    if !is_chat_draft {
        wake_driver(state, &store, session_id).await;
    }
    let saved = with_stopped_by(&store, saved).await?;
    Ok((saved, code))
}

/// One try of [`create_session_card`]: its code, dependency check, folder and owner route are
/// worked out on `session` as read; `Ok(None)` when its write met another write. Answers the
/// session as written and the new card's code.
async fn create_session_card_once(
    store: &WorkspaceStore,
    mut session: Session,
    req: CreateSessionCardRequest,
) -> Result<Option<(Session, String)>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let trimmed_title = req.title.trim();
    let mut errors = Vec::new();
    if trimmed_title.is_empty() {
        errors.push(field_err("title", "required", "Card title is required"));
    }
    check_card_fields(
        "",
        Some(&req.title),
        Some(&req.brief),
        req.acceptance_criteria.as_deref(),
        &mut errors,
    );
    check_card_request("", &req, &mut errors);
    if !errors.is_empty() {
        let detail = errors.first().map_or_else(
            || "Card validation failed".to_owned(),
            |e| e.message.clone(),
        );
        return Err(Spec002ApiError::unprocessable(detail, errors));
    }

    let code = req
        .code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let code = if let Some(code) = code {
        code
    } else {
        let issued = store.db().card_code_high(&session_id).await?;
        next_card_code(&session_id, &session.cards, issued)
    };

    // Two codes that make one branch name ("K 1", "k-1" and "K-1") would share one card branch.
    if let Some(other) = card_with_branch_of(&session_id, &session.cards, &code) {
        let why = format!(
            "Card {} already has the branch the code '{code}' makes; choose another code",
            other.code
        );
        return Err(unprocessable_field("code", "card_branch_taken", why));
    }

    // A card starts on the Backlog; only its work moves it on.
    if req.column != BoardColumn::Backlog {
        let why = "A new card starts on the Backlog; its work moves it on from there";
        return Err(unprocessable_field("column", "backlog_only", why));
    }

    let now = now_utc_ms();
    let new_deps = req.depends_on_codes.clone();
    let card = SessionCard {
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
        code,
        title: trimmed_title.to_owned(),
        brief: req.brief,
        acceptance_criteria: req
            .acceptance_criteria
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty()),
        column: BoardColumn::Backlog,
        group_name: req
            .group_name
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty()),
        folder_id: trim_opt(req.folder_id),
        group_id: trim_opt(req.group_id),
        tags: req.tags,
        depends_on_codes: req.depends_on_codes,
        assigned_agent_name: req
            .assigned_agent_name
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty()),
        author_name: req
            .author_name
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .unwrap_or("User")
            .to_owned(),
        round: req.round.unwrap_or(session.current_round),
        iteration: 1,
        max_iterations: card_round_limit(&session),
        size: req.size.unwrap_or_default(),
        branch_name: None,
        commits_count: 0,
        branch_gone: None,
        passed_qa_first_try: false,
        sent_back_count: 0,
        total_tokens: 0,
        updated_at_utc_ms: now,
        stopped_by: None,
        conflict_retry_used: None,
        folder_commits: None,
        kind: None,
        related_card_ids: None,
        chosen_for_round: None,
        chat_draft: req.chat_draft.filter(|&b| b),
        pending_chat_return: None,
        retest: None,
        asks_read_hash: None,
        asks_changed: None,
    };

    let code = card.code.clone();
    session.cards.push(card);
    let linked_folders =
        load_probed_project_folders(store, session.project_id.as_ref(), now).await?;
    validate_and_resolve_cards(
        &mut session.cards,
        session.folder_bindings.as_deref(),
        &linked_folders,
    )?;
    route_cards(&mut session, &[&code])?;
    // A cycle inside a linked group keeps its own answer (group_dependency_cycle).
    if !new_deps.is_empty() {
        check_card_dependencies(&session.cards, &new_deps)?;
    }

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    let written = write_session(store, &session, read).await?;
    Ok(written.map(|saved| (saved, code)))
}

pub(super) async fn update_session_card(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<UpdateSessionCardRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id_raw));
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    if !session.cards.iter().any(|card| card.id == card_id) {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    }
    validate_card_update_text(&req)?;
    Box::pin(change_card(&state, &store, session, &card_id, req, None)).await
}

/// A person's edit of one card. For a session with a flow its driver decides it on its own
/// state and writes it in one step ([`SessionCommand::EditCard`]): the run cannot take the card
/// between the check and the write. Without a flow the same rule holds with nothing held by a
/// run. An edit moves no card and emits no `CardMoved`: the estimate follows the edit here.
/// `dependency` is applied to the card as each try reads it.
async fn change_card(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session: Session,
    card_id: &CardId,
    req: UpdateSessionCardRequest,
    dependency: Option<CardDependencyEdit>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let accepted_draft = req.chat_draft == Some(false);
    if session.launch_snapshot.is_some() {
        let command = SessionCommand::EditCard {
            card_id: card_id.clone(),
            edit: Box::new(req),
            dependency,
        };
        ask_card_change(state, store, &session_id, command).await?;
    } else {
        let mut tries = SessionTries::new(store, session);
        loop {
            let session = tries.next().await?;
            let (req, dependency) = (req.clone(), dependency.as_ref());
            let edited = update_session_card_once(store, session, card_id, req, dependency, None);
            if edited.await?.is_some() {
                break;
            }
        }
    }
    if accepted_draft {
        wake_driver(state, store, &session_id).await;
    }
    let saved = store.db().get_session(&session_id, None).await?;
    let saved = saved.ok_or_else(|| Spec002ApiError::not_found("Session not found"))?;
    let saved = Box::pin(refreshed_session(store, &state.run_manager, saved)).await;
    Ok(Json(with_stopped_by(store, saved).await?))
}

/// Hands a person's change of a card to the session's driver and answers what it decided.
async fn ask_card_change(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session_id: &SessionId,
    command: SessionCommand,
) -> Result<(), Spec002ApiError> {
    let runs = Arc::clone(&state.run_manager);
    let drivers = &state.session_drivers;
    let answers = drivers.ask(Arc::clone(store), runs, session_id.clone(), vec![command]);
    match answers.await?.into_iter().next() {
        Some(Answer::CardChanged(changed)) => changed,
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Tidied(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::TakenBack(_)
            | Answer::Requeued(_)
            | Answer::TimingApplied
            | Answer::Settled(_),
        )
        | None => Err(crate::delivery_routes::unexpected()),
    }
}

/// The 409 of a change to a card refused with `code`, `why` said as one sentence.
pub(crate) fn card_refused(code: &str, why: String) -> Spec002ApiError {
    conflict_field("card_id", code, why)
}

/// The refusal code of a card the run holds, or that other cards wait for.
pub(crate) const fn locked_code(locked: &CardLocked) -> &'static str {
    match locked {
        CardLocked::DependedOn(_) => "card_waited_for",
        CardLocked::NotInBacklog(_) | CardLocked::Working | CardLocked::Chosen => "card_held",
    }
}

/// One try of a card edit ([`change_card`]): an edit that changes the card is refused (409)
/// while the run holds it ([`check_edit`] over `run`, the engine's state of a session whose run
/// goes on), one of its brief and acceptance criteria alone only once it is Done
/// ([`check_ask_edit`]); its dependency and folder checks and the owner route are worked out on `session`
/// as read, and so is the card's new list of dependencies when `dependency` changes one of
/// them; `Ok(None)` when its write met another write.
pub(crate) async fn update_session_card_once(
    store: &WorkspaceStore,
    mut session: Session,
    card_id: &CardId,
    mut req: UpdateSessionCardRequest,
    dependency: Option<&CardDependencyEdit>,
    run: Option<&SessionState>,
) -> Result<Option<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let Some(card_idx) = session.cards.iter().position(|card| card.id == *card_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };

    validate_card_update_text(&req)?;

    let Some(card_snapshot) = session.cards.get(card_idx).cloned() else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };

    if let Some(change) = dependency {
        let mut deps = card_snapshot.depends_on_codes.clone();
        match change {
            CardDependencyEdit::Add(code) if !deps.contains(code) => deps.push(code.clone()),
            CardDependencyEdit::Add(_) => {}
            CardDependencyEdit::Remove(code) if deps.contains(code) => deps.retain(|d| d != code),
            CardDependencyEdit::Remove(code) => {
                let why = format!("The card does not wait for '{code}'");
                return Err(Spec002ApiError::not_found(why));
            }
        }
        req.depends_on_codes = Some(deps);
    }
    let deps_changed =
        (req.depends_on_codes.as_ref()).is_some_and(|d| *d != card_snapshot.depends_on_codes);
    let added: Vec<String> = (req.depends_on_codes.iter().flatten())
        .filter(|c| !card_snapshot.depends_on_codes.contains(c))
        .cloned()
        .collect();

    // A card moves only when its work moves it, or when a person returns it (`/return`). The
    // column it is in is accepted and changes nothing, so a whole card sent back still works.
    if req.column.is_some_and(|c| c != card_snapshot.column) {
        let why = "A card moves when its work moves it; you can return it to the Backlog";
        let field = field_err("column", "moved_by_its_work", why);
        return Err(Spec002ApiError::conflict(why, vec![field]));
    }

    if let Some(ref raw_folder_id) = req.folder_id {
        let trimmed = raw_folder_id.trim();
        let next_folder_id = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        if card_snapshot.column != BoardColumn::Backlog && next_folder_id != card_snapshot.folder_id
        {
            return Err(Spec002ApiError::unprocessable(
                "Card folder_id cannot be changed outside Backlog",
                vec![FieldValidationError {
                    field: "folder_id".to_owned(),
                    code: "folder_locked_outside_backlog".to_owned(),
                    message: format!(
                        "Cannot change folder_id on card '{}' once it has moved out of Backlog",
                        card_snapshot.code
                    ),
                }],
            ));
        }
    }

    if req.chat_draft == Some(true) && card_snapshot.chat_draft != Some(true) {
        let why =
            "Only a draft card from the chat can hold chat_draft; it cannot be turned back on.";
        return Err(unprocessable_field(
            "chat_draft",
            "cannot_mark_chat_draft",
            why,
        ));
    }

    let now = now_utc_ms();
    if let Some(card) = session.cards.get_mut(card_idx) {
        if let Some(raw_title) = req.title {
            raw_title.trim().clone_into(&mut card.title);
        }
        if let Some(brief) = req.brief {
            card.brief = brief;
        }
        if let Some(acceptance_criteria) = req.acceptance_criteria {
            let trimmed = acceptance_criteria.trim();
            card.acceptance_criteria = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(group_name) = req.group_name {
            let trimmed = group_name.trim();
            card.group_name = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(folder_id) = req.folder_id {
            card.folder_id = trim_opt(Some(folder_id));
        }
        if let Some(group_id) = req.group_id {
            card.group_id = trim_opt(Some(group_id));
        }
        if let Some(tags) = req.tags {
            card.tags = tags;
        }
        if let Some(depends_on_codes) = req.depends_on_codes {
            card.depends_on_codes = depends_on_codes;
        }
        if let Some(assigned_agent_name) = req.assigned_agent_name {
            let trimmed = assigned_agent_name.trim();
            card.assigned_agent_name = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(size) = req.size {
            card.size = size;
        }
        if let Some(keep) = req.keep_unfinished_branch {
            card.keep_unfinished_branch = keep.then_some(true);
        }
        if let Some(later) = req.later {
            card.later = later.then_some(true);
        }
        if let Some(preselected) = req.preselected {
            card.preselected = Some(preselected);
        }
        if let Some(chat_draft) = req.chat_draft {
            card.chat_draft = chat_draft.then_some(true);
        }
        if req.dismiss_chat_return == Some(true) {
            card.pending_chat_return = None;
        }
        card.updated_at_utc_ms = now;
    }
    // Decided on the person's edit alone, before the folder checks and the owner route fill in
    // what they work out.
    let asks_only = (session.cards.get_mut(card_idx)).is_some_and(|c| asks_edit(&card_snapshot, c));
    // A write that changes nothing on the card (or only clears a pending chat return request)
    // is no edit: the run may hold the card.
    let edited = session.cards.get(card_idx).is_some_and(|c| {
        let updated_at_utc_ms = card_snapshot.updated_at_utc_ms;
        let pending_chat_return = card_snapshot.pending_chat_return.clone();
        SessionCard {
            updated_at_utc_ms,
            pending_chat_return,
            ..c.clone()
        } != card_snapshot
    });
    // An edit leaves the card's owner as it is: only a new owner input is routed.
    let owner_input_changed = session.cards.get(card_idx).is_some_and(|c| {
        (&c.tags, &c.assigned_agent_name, &c.folder_id)
            != (
                &card_snapshot.tags,
                &card_snapshot.assigned_agent_name,
                &card_snapshot.folder_id,
            )
    });
    // A dependency added on its own is checked before the groups, so that a cycle inside a
    // linked group is named.
    if deps_changed && dependency.is_some() {
        check_card_dependencies(&session.cards, &added)?;
    }

    let linked_folders =
        load_probed_project_folders(store, session.project_id.as_ref(), now).await?;
    validate_and_resolve_cards(
        &mut session.cards,
        session.folder_bindings.as_deref(),
        &linked_folders,
    )?;
    if owner_input_changed {
        route_cards(&mut session, &[&card_snapshot.code])?;
    }
    if deps_changed && dependency.is_none() {
        check_card_dependencies(&session.cards, &added)?;
    }
    if edited {
        let refused = |l: CardLocked| card_refused(locked_code(&l), l.to_string());
        let checked = if asks_only {
            check_ask_edit(&card_snapshot)
        } else {
            check_edit(&card_snapshot, run)
        };
        checked.map_err(refused)?;
    }

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    write_session(store, &session, read).await
}

/// Whether the person's edit of `card` (as it was: `before`) changed only what the card asks,
/// its brief and acceptance criteria, which may change until it is Done; the rest changes only
/// while the run does not hold it. When what it asks changed outside the Backlog, checks that
/// passed against what it asked before no longer say it meets it, and YOLO does not approve it
/// on them: they are cleared. Checks that did not pass still say so.
fn asks_edit(before: &SessionCard, card: &mut SessionCard) -> bool {
    let asks_only = SessionCard {
        brief: before.brief.clone(),
        acceptance_criteria: before.acceptance_criteria.clone(),
        updated_at_utc_ms: before.updated_at_utc_ms,
        pending_chat_return: before.pending_chat_return.clone(),
        ..card.clone()
    } == *before;
    let asks_changed =
        card.brief != before.brief || card.acceptance_criteria != before.acceptance_criteria;
    if asks_changed && card.column != BoardColumn::Backlog && card.qa_passed == Some(true) {
        card.qa_passed = None;
    }
    asks_only
}

/// Refuses (422 on `depends_on_codes`) a dependency among `added` on a code no card of the
/// session has (`unknown_card`), and cards that would wait for each other (`dependency_cycle`,
/// the cycle named).
fn check_card_dependencies(cards: &[SessionCard], added: &[String]) -> Result<(), Spec002ApiError> {
    let known = |code: &&str| cards.iter().any(|c| c.code == *code);
    let unknown: Vec<&str> = added
        .iter()
        .map(String::as_str)
        .filter(|c| !known(c))
        .collect();
    if !unknown.is_empty() {
        let why = format!(
            "No card of this session has the code {}",
            unknown.join(", ")
        );
        return Err(unprocessable_field("depends_on_codes", "unknown_card", why));
    }
    validate_card_dependency_graph(cards).map_err(|cycle| {
        let why = format!(
            "These cards would wait for each other: {}",
            cycle.codes.join(" -> ")
        );
        unprocessable_field("depends_on_codes", "dependency_cycle", why)
    })
}

/// The graph a session runs and the per-card steps whose owners take its cards.
pub(crate) struct CardRouting {
    /// The session's run graph, the one its driver runs ([`session_run_graph`]).
    pub(crate) graph: FlowGraph,
    /// The per-card steps its turns run whose owners are checked ([`checks_owners`]: an entry
    /// router leads into them), in order: the steps a card's runs start owners at.
    pub(crate) steps: Vec<StepId>,
    titles: BTreeMap<StepId, String>,
}

/// The session's run graph and the per-card steps whose owners take its cards. `None` when it
/// has no flow or no such step; its cards then have no owner routes and are not checked.
pub(crate) fn card_routing(session: &Session) -> Option<CardRouting> {
    let snap = session.launch_snapshot.as_ref()?;
    let graph = session_run_graph(snap).ok()?;
    let mut defs: Vec<&flow_contracts::FlowTurnDef> = turn_steps(&session.turns, &snap.flow.turns)
        .into_iter()
        .filter(|(turn, _)| turn.status != TurnStatus::Skipped)
        .filter_map(|(_, step)| step)
        .filter(|s| s.step_mode == Some(StepMode::PerCardLoop) && checks_owners(&graph, &s.id))
        .collect();
    defs.sort_by_key(|s| s.order_index);
    defs.dedup_by(|a, b| a.id == b.id);
    if defs.is_empty() {
        return None;
    }
    let titles = (defs.iter()).map(|s| (s.id.clone(), s.title.clone()));
    Some(CardRouting {
        steps: defs.iter().map(|s| s.id.clone()).collect(),
        titles: titles.collect(),
        graph,
    })
}

/// The round limit of a new card of `session`: the loop of the first per-card step of the
/// graph it runs ([`loop_limit`]), 1 with no such loop or no launch snapshot.
pub(crate) fn card_round_limit(session: &Session) -> u32 {
    let snap = session.launch_snapshot.as_ref();
    let graph = snap.and_then(|s| Some((session_run_graph(s).ok()?, &s.flow.turns)));
    graph.map_or(1, |(graph, steps)| loop_limit(&graph, steps))
}

/// The folder a card with no folder of its own is put in, resolved as
/// `validate_card_folder_scope` resolves it (the session's single writable bound folder);
/// `folder` itself when it names one.
fn card_folder(
    session: &Session,
    folder: Option<String>,
    linked: &[LinkedFolder],
) -> Option<String> {
    if folder.is_some() {
        return folder;
    }
    let probe = route_probe_card(&session.id)?;
    let bindings = session.folder_bindings.as_deref().unwrap_or_default();
    let resolved = validate_card_folder_scope(std::slice::from_ref(&probe), bindings, linked);
    resolved.ok()?.remove(&probe.id)
}

/// A folderless card used only to ask the folder rule which folder such a card lands in; a test
/// keeps it parsing, so a new required card field cannot silently turn routes folderless.
fn route_probe_card(session_id: &SessionId) -> Option<SessionCard> {
    let probe = serde_json::json!({"id": "crd_route_probe", "session_id": session_id, "code": "",
        "title": "", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": [],
        "author_name": "", "round": 1, "iteration": 1, "max_iterations": 1, "size": "M",
        "commits_count": 0, "passed_qa_first_try": false, "sent_back_count": 0,
        "total_tokens": 0, "updated_at_utc_ms": 0});
    serde_json::from_value(probe).ok()
}

/// The owner routes of each folder a card of the session may be in (no folder, its bound
/// folders and its cards' folders), a missing folder resolved as a card's is; `None` when its
/// cards have no owner routes.
pub(crate) fn owner_routes(
    session: &Session,
    linked: &[LinkedFolder],
) -> Option<Vec<AvailableRoutesResponse>> {
    let routing = card_routing(session)?;
    let bound = session
        .folder_bindings
        .iter()
        .flatten()
        .map(|b| Some(b.folder_id.clone()));
    let folders: BTreeSet<Option<String>> = std::iter::once(None)
        .chain(bound)
        .chain(session.cards.iter().map(|c| c.folder_id.clone()))
        .collect();
    let routes = folders
        .into_iter()
        .map(|folder_id| AvailableRoutesResponse {
            session_id: session.id.clone(),
            routes: available_routes(
                &routing.graph,
                &routing.steps,
                card_folder(session, folder_id.clone(), linked).as_deref(),
            ),
            folder_id,
            owners_checked: Some(true),
        });
    Some(routes.collect())
}

/// Gives each card of `codes` its owner route ([`draft_owner`] over its folder's routes through
/// every checked card step): its `owner_tag` is that route's tag. A card no route of its folder
/// takes is refused (422, the card named with what would give it an owner). Cards of a session
/// with no owner routes pass.
pub(crate) fn route_cards(session: &mut Session, codes: &[&str]) -> Result<(), Spec002ApiError> {
    let Some(routing) = card_routing(session) else {
        return Ok(());
    };
    let mut errors = Vec::new();
    for card in (session.cards.iter_mut()).filter(|c| codes.contains(&c.code.as_str())) {
        let routes = available_routes(&routing.graph, &routing.steps, card.folder_id.as_deref());
        match draft_owner(&card.tags, card.assigned_agent_name.as_deref(), &routes) {
            Some(route) => card.owner_tag.clone_from(&route.tag),
            None => errors.push(field_err(
                format!("cards.{}", card.code),
                "no_owner_route",
                no_owner_message(&routing, card, &routes),
            )),
        }
    }
    if errors.is_empty() {
        return Ok(());
    }
    let detail = (errors.iter().map(|e| e.message.as_str())).collect::<Vec<_>>();
    Err(Spec002ApiError::unprocessable(detail.join("; "), errors))
}

/// Why no agent takes `card` (its folder's `routes` through every checked step), in plain
/// words, with what would give it one ([`owner_hint`]): "No agent takes card C-3 in this
/// folder. Tag it with one of: `web` → Web Dev." With several card steps, a step the card's
/// tags reach no owner at is named, with that step's routes.
fn no_owner_message(routing: &CardRouting, card: &SessionCard, routes: &[RouteTarget]) -> String {
    let (code, named) = (&card.code, card.assigned_agent_name.as_deref());
    let name_fits = named
        .filter(|n| !n.trim().is_empty())
        .is_none_or(|n| routes.iter().any(|r| same_owner(&r.agent_name, n)));
    let folder = card.folder_id.as_deref();
    let blocked = (routing.steps.len() > 1 && (name_fits || routes.is_empty()))
        .then(|| blocking_step(&routing.graph, &routing.steps, &card.tags, folder))
        .flatten();
    let (at, routes, named) = match blocked {
        Some(step) => {
            let title = routing
                .titles
                .get(step)
                .map_or(step.as_str(), String::as_str);
            let step_routes = available_routes(&routing.graph, std::slice::from_ref(step), folder);
            (format!(" of step '{title}'"), step_routes, None)
        }
        None => (String::new(), routes.to_vec(), named),
    };
    match owner_hint(named, &routes) {
        Some(hint) => format!("No agent{at} takes card {code} in this folder. {hint}"),
        None => format!("No agent{at} takes card {code} in this folder, whatever its tags."),
    }
}

/// The owners a card in `folder` may get (`GET /api/sessions/{id}/routes?folder=`), from the
/// flow's router edges; a pure read. `owners_checked` is set when the session's cards have
/// owner routes at all.
pub(super) async fn get_session_routes(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<RoutesQuery>,
) -> Result<Json<AvailableRoutesResponse>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let sid = &session_id;
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| async move {
            let Some(session) = store.db().get_session(sid, None).await? else {
                return Ok(None);
            };
            let folders = load_probed_project_folders(&store, session.project_id.as_ref(), 0);
            let folders = folders
                .await
                .map_err(|e| DaemonError::Internal(e.0.detail))?;
            Ok(Some((session, folders)))
        })
        .await?;
    let WorkspaceSearch::Found((session, folders)) = found else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    let folder_id = card_folder(&session, trim_opt(query.folder), &folders);
    let routing = card_routing(&session);
    let owners_checked = routing.is_some().then_some(true);
    let routes = routing.map_or_else(Vec::new, |r| {
        available_routes(&r.graph, &r.steps, folder_id.as_deref())
    });
    Ok(Json(AvailableRoutesResponse {
        session_id,
        folder_id,
        routes,
        owners_checked,
    }))
}

/// Makes the card wait for the card `prerequisite_code` (nothing changes when it already does).
pub(super) async fn add_card_dependency(
    State(state): State<AppState>,
    AxumPath((id, card_id)): AxumPath<(String, String)>,
    Json(req): Json<AddCardDependencyRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let code = req.prerequisite_code.trim().to_owned();
    Box::pin(edit_card_dependencies(
        &state,
        id,
        card_id,
        CardDependencyEdit::Add(code),
    ))
    .await
}

/// The card no longer waits for the card `depends_on_code`.
pub(super) async fn remove_card_dependency(
    State(state): State<AppState>,
    AxumPath((id, card_id, code)): AxumPath<(String, String, String)>,
) -> Result<Json<Session>, Spec002ApiError> {
    Box::pin(edit_card_dependencies(
        &state,
        id,
        card_id,
        CardDependencyEdit::Remove(code),
    ))
    .await
}

/// Saves one changed dependency as an edit of the card ([`change_card`]): the same rule, the
/// new list built from the card as the write reads it, and an unknown code or a cycle refused
/// (422, the cycle named also inside a linked group).
async fn edit_card_dependencies(
    state: &AppState,
    id: String,
    card_id: String,
    change: CardDependencyEdit,
) -> Result<Json<Session>, Spec002ApiError> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id));
    let (store, session) = find_session_store_for_write(state, &session_id).await?;
    let req = UpdateSessionCardRequest {
        depends_on_codes: None,
        title: None,
        brief: None,
        acceptance_criteria: None,
        column: None,
        group_name: None,
        folder_id: None,
        group_id: None,
        tags: None,
        assigned_agent_name: None,
        size: None,
        keep_unfinished_branch: None,
        later: None,
        preselected: None,
        chat_draft: None,
        dismiss_chat_return: None,
    };
    Box::pin(change_card(
        state,
        &store,
        session,
        &card_id,
        req,
        Some(change),
    ))
    .await
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct DeleteCardQuery {
    /// The user confirmed that the card's commits not yet in the session may be lost.
    #[serde(default)]
    confirm_delete_commits: bool,
}

/// Deletes the card through the session's driver, with its own worktree and its own branch in
/// every Git folder of the session ([`SessionCommand::DeleteCard`]). The driver's refusals
/// answer 409 with their code: `card_running`, `card_has_commits`,
/// `uncommitted_changes_would_be_lost`, `card_branch_moved`, `worktree_missing_but_registered`.
pub(super) async fn delete_session_card(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
    Query(query): Query<DeleteCardQuery>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let card_id = CardId::new(card_id_raw);

    let (store, session) = find_session_store_for_write(&state, &session_id).await?;

    if !session.cards.iter().any(|card| card.id == card_id) {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    }

    // A session without a flow has no driver and its cards no branches: only the board changes.
    if session.launch_snapshot.is_some() {
        let command = SessionCommand::DeleteCard {
            card_id: card_id.clone(),
            confirm_delete_commits: query.confirm_delete_commits,
        };
        let runs = Arc::clone(&state.run_manager);
        let drivers = &state.session_drivers;
        let answers =
            (drivers.ask(Arc::clone(&store), runs, session_id.clone(), vec![command])).await?;
        return match answers.into_iter().next() {
            Some(Answer::CardDeleted(Ok(()))) => {
                let saved = store.db().get_session(&session_id, None).await?;
                let saved = saved.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Session '{session_id}' not found"))
                })?;
                let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
                Ok(Json(with_stopped_by(&store, saved).await?))
            }
            Some(Answer::CardDeleted(Err((code, why)))) => {
                let field = field_err("card_id", code, why.clone());
                Err(Spec002ApiError::conflict(why, vec![field]))
            }
            Some(
                Answer::Delivered(_)
                | Answer::BroughtIn(_)
                | Answer::Tidied(_)
                | Answer::Committed
                | Answer::TakenBack(_)
                | Answer::Requeued(_)
                | Answer::TimingApplied
                | Answer::Settled(_)
                | Answer::CardChanged(_),
            )
            | None => Err(crate::delivery_routes::unexpected()),
        };
    }
    // Only the board changes, on the session as each try reads it.
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let mut session = tries.next().await?;
        let read = session.updated_at_utc_ms;
        if !session.cards.iter().any(|card| card.id == card_id) {
            return Err(Spec002ApiError::not_found(format!(
                "Card '{card_id}' not found in session '{session_id}'"
            )));
        }
        // The same rule as the driver's, with nothing held by a run.
        let card = session.cards.iter().find(|card| card.id == card_id);
        if let Some(card) = card
            && let Err(locked) = check_delete(card, &session.cards, None)
        {
            return Err(card_refused(locked_code(&locked), locked.to_string()));
        }
        remove_cards(&mut session, &[&card_id]);
        recompute_status_preserving_explicit_pause(&mut session, false);
        session.updated_at_utc_ms = now_utc_ms();
        if let Some(saved) = write_session(&store, &session, read).await? {
            break saved;
        }
    };
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

pub(super) async fn return_session_card(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
    body: Option<Json<ReturnCardRequest>>,
) -> Result<Json<Session>, Spec002ApiError> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id_raw));
    let raw_comment = body.and_then(|Json(b)| b.comment);
    Box::pin(return_card_to_backlog(
        &state,
        &session_id,
        card_id,
        raw_comment,
    ))
    .await
    .map(Json)
}

/// A person returns the card to the Backlog, with an optional comment kept on its move. For a
/// session with a flow its driver does it ([`SessionCommand::ReturnCard`]): the card's running
/// work is cut and the round goes on without it. Without a flow only the board changes, under
/// the same rule. A card the rule refuses (Done, or already on the Backlog) answers 409.
pub(crate) async fn return_card_to_backlog(
    state: &AppState,
    session_id: &SessionId,
    card_id: CardId,
    raw_comment: Option<String>,
) -> Result<Session, Spec002ApiError> {
    let (saved, _) = Box::pin(return_card_to_backlog_inner(
        state,
        session_id,
        card_id,
        raw_comment,
        false,
    ))
    .await?;
    Ok(saved)
}

/// Returns `card_id` on behalf of the chat coordinator (`from_chat = true`): on a driven
/// session, `Driver::return_card` atomically checks whether the card has running work inside the
/// driver's actor loop and stages `pending_chat_return` without cutting runs if so; on a
/// driverless session, checks live work and `InProgress` under `SessionTries`.
pub(crate) async fn return_card_from_chat(
    state: &AppState,
    session_id: &SessionId,
    card_id: CardId,
    raw_comment: Option<String>,
) -> Result<(Session, ReturnCardOutcome), Spec002ApiError> {
    Box::pin(return_card_to_backlog_inner(
        state,
        session_id,
        card_id,
        raw_comment,
        true,
    ))
    .await
}

async fn return_card_to_backlog_inner(
    state: &AppState,
    session_id: &SessionId,
    card_id: CardId,
    raw_comment: Option<String>,
    from_chat: bool,
) -> Result<(Session, ReturnCardOutcome), Spec002ApiError> {
    let (store, session) = find_session_store_for_write(state, session_id).await?;
    let missing = || Spec002ApiError::not_found(format!("Card '{card_id}' not found"));
    if !session.cards.iter().any(|card| card.id == card_id) {
        return Err(missing());
    }
    if let Some(ref raw) = raw_comment {
        check_card_text("comment", raw, MAX_CARD_COMMENT_CHARS)?;
    }
    let staged_comment = raw_comment
        .as_deref()
        .map_or_else(String::new, |c| c.trim().to_owned());
    let comment = (!staged_comment.is_empty()).then(|| staged_comment.clone());
    let refused = |why: String| {
        let field = field_err("card_id", "card_not_returned", why.clone());
        Spec002ApiError::conflict(why, vec![field])
    };
    let outcome = if session.launch_snapshot.is_some() {
        let command = SessionCommand::ReturnCard {
            card_id: card_id.clone(),
            comment,
            from_chat: from_chat.then_some(true),
        };
        let runs = Arc::clone(&state.run_manager);
        let drivers = &state.session_drivers;
        let answers =
            (drivers.ask(Arc::clone(&store), runs, session_id.clone(), vec![command])).await?;
        match answers.into_iter().next() {
            Some(Answer::Requeued(Ok(outcome))) => outcome,
            Some(Answer::Requeued(Err((_, why)))) => return Err(refused(why)),
            Some(
                Answer::Delivered(_)
                | Answer::BroughtIn(_)
                | Answer::Tidied(_)
                | Answer::Committed
                | Answer::CardDeleted(_)
                | Answer::TakenBack(_)
                | Answer::TimingApplied
                | Answer::Settled(_)
                | Answer::CardChanged(_),
            )
            | None => return Err(crate::delivery_routes::unexpected()),
        }
    } else {
        let mut live_work = false;
        if from_chat {
            let checkpoints = store.db().list_checkpoints(session_id).await?;
            for (cid, run_id) in running_card_runs(&checkpoints) {
                if cid == card_id
                    && let Ok(Some(sub)) = state.run_manager.subscribe_run(&run_id).await
                    && sub.done_rx.is_some()
                {
                    live_work = true;
                    break;
                }
            }
            if !live_work {
                let refreshed = Box::pin(refreshed_session(
                    &store,
                    &state.run_manager,
                    session.clone(),
                ))
                .await;
                if let Ok(filled) = with_stopped_by(&store, refreshed).await {
                    live_work = filled
                        .active_nodes
                        .as_ref()
                        .is_some_and(|ns| ns.iter().any(|n| n.card_ids.contains(&card_id)));
                }
            }
        }
        // No driver: the same rule, and the card with its `CardMoved` in one write (or staged
        // `pending_chat_return` when `from_chat` meets running work).
        let mut tries = SessionTries::new(&store, session);
        let (outcome, staged_changed) = loop {
            let mut session = tries.next().await?;
            let read = session.updated_at_utc_ms;
            let card = session.cards.iter_mut().find(|c| c.id == card_id);
            let card = card.ok_or_else(missing)?;
            let kind = card.kind.unwrap_or_default();
            if from_chat
                && kind != flow_contracts::CardKind::Integration
                && card.column != BoardColumn::Done
                && (card.column == BoardColumn::InProgress || live_work)
            {
                let prev = card.pending_chat_return.clone();
                let next = Some(staged_comment.clone());
                let now = now_utc_ms();
                card.pending_chat_return.clone_from(&next);
                card.updated_at_utc_ms = now;
                session.updated_at_utc_ms = now;
                if write_session(&store, &session, read).await?.is_some() {
                    break (ReturnCardOutcome::StagedPendingConfirm, prev != next);
                }
                continue;
            }
            let from = card.column;
            let reason = CardMoveReason::Returned;
            let to = check_move(reason, Mover::Person, from).map_err(|r| refused(r.to_string()))?;
            let now = now_utc_ms();
            (
                card.column,
                card.column_entered_at_utc_ms,
                card.updated_at_utc_ms,
            ) = (to, Some(now), now);
            card.pending_chat_return = None;
            recompute_status_preserving_explicit_pause(&mut session, false);
            let event = SessionEvent::CardMoved {
                card_id: card_id.clone(),
                from,
                to,
                by: Actor::User,
                previous_branch_head: None,
                reason: Some(reason),
                comment: comment.clone(),
            };
            let event = NewEvent::session(session_id.clone(), None, event);
            match store
                .db()
                .update_session_logged(&session, read, vec![event])
                .await
            {
                Err(DaemonError::Conflict { .. }) => {}
                written => {
                    written?.ok_or_else(missing)?;
                    break (ReturnCardOutcome::Returned, false);
                }
            }
        };
        if staged_changed {
            let ev = SessionEvent::CardUpdated {
                card_id: card_id.clone(),
                changed_fields: vec!["pending_chat_return".to_owned()],
                column: None,
            };
            let _ = crate::session_driver::commit_session_event(
                &store,
                &state.run_manager,
                session_id,
                None,
                ev,
            )
            .await;
        }
        outcome
    };
    let saved = store.db().get_session(session_id, None).await?;
    let saved = saved.ok_or_else(|| Spec002ApiError::not_found("Session not found"))?;
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    Ok((with_stopped_by(&store, saved).await?, outcome))
}

/// Tries the merge of a card that a failed merge left in Blocked again, through the session's
/// driver ([`SessionCommand::MergeCard`]), and answers the session once the merge was tried:
/// the card is Done, or still Blocked with why on its turn. 409 when the card is not Blocked by
/// a merge, or the session has no flow or has ended; 404 for an unknown card.
pub(super) async fn retry_card_merge(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
) -> Result<Json<Session>, Spec002ApiError> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id_raw));
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    if !session.cards.iter().any(|card| card.id == card_id) {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found"
        )));
    }
    if session.launch_snapshot.is_none() {
        let why = "This session has no flow; nothing merges its cards.";
        return Err(card_refused("not_blocked_by_merge", why.to_owned()));
    }
    let command = SessionCommand::MergeCard { card_id };
    ask_card_change(&state, &store, &session_id, command).await?;
    let saved = store.db().get_session(&session_id, None).await?;
    let saved = saved.ok_or_else(|| Spec002ApiError::not_found("Session not found"))?;
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// Puts taken-back cards (one, some, or every one; an empty body means every one) from Done
/// back on the Backlog through the session's driver ([`SessionCommand::RequeueTakenBack`]),
/// each on a fresh branch; a `Completed` session is reopened for a round it has left. Refusals
/// answer 409 with their code naming the card: `session_ended`, `no_round_left`, `not_taken_back`,
/// `session_branch_gone`, `card_running`, `card_has_commits`, `uncommitted_changes`,
/// `session_not_reverted`, `card_branch_moved`, `card_branch_in_use`.
pub(super) async fn requeue_taken_back_cards(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<flow_contracts::RequeueTakenBackRequest>>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, _) = find_session_store_for_write(&state, &session_id).await?;
    let card_ids = body.and_then(|Json(b)| b.card_ids);
    let command = SessionCommand::RequeueTakenBack { card_ids };
    let runs = Arc::clone(&state.run_manager);
    let drivers = &state.session_drivers;
    let asked = drivers.ask(Arc::clone(&store), runs, session_id.clone(), vec![command]);
    match asked.await?.into_iter().next() {
        Some(Answer::Requeued(Ok(_))) => {
            let saved = store.db().get_session(&session_id, None).await?;
            let saved = saved.ok_or_else(|| {
                Spec002ApiError::not_found(format!("Session '{session_id}' not found"))
            })?;
            Ok(Json(with_stopped_by(&store, saved).await?))
        }
        Some(Answer::Requeued(Err((code, why)))) => {
            Err(crate::delivery_routes::refused("card_ids", code, why))
        }
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Tidied(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::TakenBack(_)
            | Answer::TimingApplied
            | Answer::Settled(_)
            | Answer::CardChanged(_),
        )
        | None => Err(crate::delivery_routes::unexpected()),
    }
}

// ─── STRUCTURED PM CARD SYNC & DEPENDENCY GUARDS ────────────────────────────

pub(super) async fn resolve_flow_graph_for_lookup(
    state: &AppState,
    flow_id: &FlowId,
) -> Option<FlowGraph> {
    if let Ok(Some(graph)) = state.db.get_flow(flow_id).await {
        return Some(graph);
    }
    if let Ok(templates) = list_flow_template_graphs(&state.data_dir).await {
        return templates.into_iter().find(|t| &t.id == flow_id);
    }
    None
}

async fn turn_declares_cards_contract(
    state: &AppState,
    session: &Session,
    turn: &SessionTurn,
) -> Result<bool, Spec002ApiError> {
    match turn.output_spec.expected_kind {
        Some(OutputKind::Cards) => return Ok(true),
        Some(
            OutputKind::Text
            | OutputKind::Code
            | OutputKind::Data
            | OutputKind::Verdict
            | OutputKind::Asset,
        ) => return Ok(false),
        Some(OutputKind::Any) | None => {}
    }

    let mut all_agents = preconfigured_agent_profiles();
    all_agents.extend(list_agents_for_scope(state, session.project_id.as_ref()).await?);

    let mut agents_by_id: HashMap<String, &AgentProfile> = HashMap::new();
    let mut agents_by_name_lower: HashMap<String, &AgentProfile> = HashMap::new();
    for agent in &all_agents {
        agents_by_id.insert(agent.id.as_str().to_owned(), agent);
        agents_by_name_lower.insert(agent.name.trim().to_lowercase(), agent);
    }

    for turn_agent in &turn.agents {
        let matched = turn_agent
            .agent_id
            .as_ref()
            .and_then(|id| agents_by_id.get(id.as_str()).copied())
            .or_else(|| {
                agents_by_name_lower
                    .get(&turn_agent.agent_name.trim().to_lowercase())
                    .copied()
            });
        if let Some(profile) = matched
            && matches!(profile.output_contract, OutputContract::Cards { .. })
        {
            return Ok(true);
        }
    }

    if let Some(ref flow_id) = session.flow_id
        && let Some(flow) = resolve_flow_graph_for_lookup(state, flow_id).await
    {
        let turn_agent_ids: HashSet<&str> = turn
            .agents
            .iter()
            .filter_map(|a| a.agent_id.as_ref().map(flow_contracts::AgentId::as_str))
            .collect();
        let turn_agent_names: HashSet<String> = turn
            .agents
            .iter()
            .map(|a| a.agent_name.trim().to_lowercase())
            .collect();

        for node in &flow.nodes {
            let node_agent_id = match &node.kind {
                NodeKind::Agent { agent_id, .. } | NodeKind::Harness { agent_id, .. } => {
                    agent_id.as_ref()
                }
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Code { .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. }
                | NodeKind::SubFlow { .. } => continue,
            };
            let node_agent = node_agent_id.and_then(|id| agents_by_id.get(id.as_str()).copied());
            let node_has_cards = node_agent
                .is_some_and(|p| matches!(p.output_contract, OutputContract::Cards { .. }));
            if !node_has_cards {
                continue;
            }

            let matches_turn_agent = node_agent_id
                .is_some_and(|id| turn_agent_ids.contains(id.as_str()))
                || node_agent
                    .is_some_and(|p| turn_agent_names.contains(&p.name.trim().to_lowercase()));

            if matches_turn_agent {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

/// Context parameters shared by [`apply_card_drafts`] callers.
pub(crate) struct CardDraftsApply<'a> {
    pub(crate) author_name: &'a str,
    pub(crate) linked_folders: &'a [LinkedFolder],
    pub(crate) now: i64,
    pub(crate) issued: u32,
    pub(crate) run: Option<&'a SessionState>,
}

/// Puts card drafts on the board the way a card sync does: a draft with the code of a card on
/// the board updates that card unless the run holds it ([`check_edit`] over `run`; a held card
/// is left as it is), any other becomes a new Backlog card; the turn at `turn_idx` gets one
/// Cards output that lists them. A new card without a code of its own gets the next code above
/// `issued` ([`crate::db::WorkspaceDb::card_code_high`]).
pub(crate) fn apply_card_drafts(
    session: &mut Session,
    turn_idx: usize,
    drafts: Vec<flow_contracts::StructuredCardDraft>,
    ctx: &CardDraftsApply<'_>,
) -> Result<(), Spec002ApiError> {
    let &CardDraftsApply {
        author_name,
        linked_folders,
        now,
        issued,
        run,
    } = ctx;
    let session_id = session.id.clone();
    validate_card_drafts_text(&drafts, false)?;
    let author_name = {
        let trimmed = author_name.trim();
        if trimmed.is_empty() {
            "Agent".to_owned()
        } else {
            trimmed.to_owned()
        }
    };

    let round_limit = card_round_limit(session);
    let mut synced_summaries: Vec<String> = Vec::with_capacity(drafts.len());
    let mut synced_codes: Vec<String> = Vec::with_capacity(drafts.len());
    let turn_round = session.turns.get(turn_idx).map_or(1, |t| t.round);

    for draft in drafts {
        let trimmed_title = draft.title.trim().to_owned();
        let cleaned_acceptance = draft
            .acceptance_criteria
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty());
        let cleaned_group = draft
            .group_name
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty());
        let cleaned_assignee = draft
            .assigned_agent_name
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty());
        let cleaned_deps: Vec<String> = draft
            .depends_on_codes
            .into_iter()
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty())
            .collect();

        let explicit_code = draft
            .code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);

        let cleaned_folder_id = trim_opt(draft.folder_id);
        let cleaned_group_id = trim_opt(draft.group_id);

        if let Some(ref target_code) = explicit_code
            && let Some(existing) = session
                .cards
                .iter_mut()
                .find(|c| c.session_id == session_id && c.code == *target_code)
        {
            if check_edit(existing, run).is_err() {
                continue;
            }
            existing.title.clone_from(&trimmed_title);
            existing.brief = draft.brief;
            existing.acceptance_criteria = cleaned_acceptance;
            existing.tags = draft.tags;
            existing.depends_on_codes = cleaned_deps;
            existing.assigned_agent_name = cleaned_assignee;
            existing.group_name = cleaned_group;
            if cleaned_folder_id.is_some() {
                existing.folder_id = cleaned_folder_id;
            }
            if cleaned_group_id.is_some() {
                existing.group_id = cleaned_group_id;
            }
            if let Some(size) = draft.size {
                existing.size = size;
            }
            // An agent may put an existing card off, never bring back one a person put off.
            if draft.later == Some(true) {
                existing.later = Some(true);
            }
            existing.updated_at_utc_ms = now;
            synced_summaries.push(format!("{target_code}: {trimmed_title}"));
            synced_codes.push(target_code.clone());
            continue;
        }

        // A code whose branch another card has is renamed: a sync never fails on it.
        let code = match explicit_code {
            Some(code) => free_card_code(&session_id, &session.cards, code),
            None => next_card_code(&session_id, &session.cards, issued),
        };
        synced_summaries.push(format!("{code}: {trimmed_title}"));
        synced_codes.push(code.clone());

        session.cards.push(SessionCard {
            owner_tag: None,
            column_entered_at_utc_ms: None,
            keep_unfinished_branch: None,
            taken_back_delivery_id: None,
            later: draft.later,
            preselected: None,
            auto_approved: None,
            qa_passed: None,
            qa_not_passed_flag: None,
            id: CardId::generate(),
            session_id: session_id.clone(),
            code,
            title: trimmed_title,
            brief: draft.brief,
            acceptance_criteria: cleaned_acceptance,
            column: BoardColumn::Backlog,
            group_name: cleaned_group,
            folder_id: cleaned_folder_id,
            group_id: cleaned_group_id,
            tags: draft.tags,
            depends_on_codes: cleaned_deps,
            assigned_agent_name: cleaned_assignee,
            author_name: author_name.clone(),
            round: turn_round,
            iteration: 1,
            max_iterations: round_limit,
            size: draft.size.unwrap_or_default(),
            branch_name: None,
            commits_count: 0,
            branch_gone: None,
            passed_qa_first_try: false,
            sent_back_count: 0,
            total_tokens: 0,
            updated_at_utc_ms: now,
            stopped_by: None,
            conflict_retry_used: None,
            folder_commits: None,
            kind: None,
            related_card_ids: None,
            chosen_for_round: None,
            chat_draft: None,
            pending_chat_return: None,
            retest: None,
            asks_read_hash: None,
            asks_changed: None,
        });
    }

    validate_and_resolve_cards(
        &mut session.cards,
        session.folder_bindings.as_deref(),
        linked_folders,
    )?;
    route_cards(
        session,
        &synced_codes.iter().map(String::as_str).collect::<Vec<_>>(),
    )?;
    check_card_dependencies(&session.cards, &[])?;

    let synced_count = synced_summaries.len();
    let label = format!("{synced_count} Kanban cards synchronized");
    let summary = synced_summaries.join("; ");

    if let Some(turn) = session.turns.get_mut(turn_idx) {
        if let Some(existing_output) = turn
            .outputs
            .iter_mut()
            .find(|out| out.kind == OutputKind::Cards)
        {
            existing_output.label = label;
            existing_output.summary = summary;
            existing_output.created_at_utc_ms = now;
        } else {
            turn.outputs.push(TurnOutputRecord {
                id: generate_prefixed_ulid("out"),
                label,
                kind: OutputKind::Cards,
                summary,
                card_code: None,
                branch_or_path: None,
                status_badge: Some("Synced".to_owned()),
                asset_hash: None,
                created_at_utc_ms: now,
            });
        }
    }
    Ok(())
}

pub(crate) enum RequestedCardsError {
    SessionStopped,
    BoardRejected,
}

pub(crate) const fn cards_step_session_eligible(session: &Session) -> Result<(), &'static str> {
    match session.status {
        SessionStatus::Running | SessionStatus::NeedsYou | SessionStatus::BlockedNeedsYou => Ok(()),
        SessionStatus::Paused if session.pause_reason.is_none() => Ok(()),
        SessionStatus::Paused | SessionStatus::Pausing => {
            Err("This session is paused, so no cards run was started.")
        }
        SessionStatus::BetweenRounds => {
            Err("This session waits for its next round, so no cards run was started.")
        }
        SessionStatus::Completed
        | SessionStatus::Failed
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Cancelled => Err("This session has ended, so no cards run was started."),
    }
}

fn normalized_card_title(title: &str) -> String {
    let words: Vec<_> = title.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// Puts coordinator-requested card drafts into `Backlog` through [`apply_card_drafts`]: drops
/// empty/secret/invalid drafts, deduplicates by title and code, and aborts if stopped or ended.
pub(crate) async fn add_requested_card_drafts(
    state: &AppState,
    sid: &SessionId,
    step_id: &StepId,
    step_idx: u32,
    drafts: Vec<flow_contracts::StructuredCardDraft>,
    author: &str,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<Vec<String>, RequestedCardsError> {
    fn rej<E>(_: E) -> RequestedCardsError {
        RequestedCardsError::BoardRejected
    }
    let (store, session) = find_session_store_for_write(state, sid)
        .await
        .map_err(|_| RequestedCardsError::SessionStopped)?;
    let mut tries = SessionTries::new(&store, session);
    let (saved, turn_id, added, emitted) = loop {
        let mut s = tries.next().await.map_err(rej)?;
        if cancel.is_cancelled() || is_ended(s.status) {
            return Err(RequestedCardsError::SessionStopped);
        }
        let mut titles = HashSet::with_capacity(s.cards.len());
        let mut codes = HashMap::with_capacity(s.cards.len());
        for c in &s.cards {
            titles.insert(normalized_card_title(&c.title));
            codes.insert(c.code.trim().to_lowercase(), c.code.clone());
        }
        let mut deduped = Vec::with_capacity(drafts.len());
        for mut d in drafts.clone() {
            let leading = d.title.len() - d.title.trim_start().len();
            if leading > 0 {
                d.title.drain(..leading);
            }
            d.title.truncate(d.title.trim_end().len());
            if d.title.is_empty() {
                continue;
            }
            if d.brief.trim().is_empty() {
                d.brief.clone_from(&d.title);
            }
            // The runner masks a key before the cards are read: a draft that holds the mark is
            // already free of it and is kept as it is.
            if validate_card_drafts_text(std::slice::from_ref(&d), true).is_err() {
                continue;
            }
            let nt = normalized_card_title(&d.title);
            if nt.is_empty() || !titles.insert(nt) {
                continue;
            }
            if let Some(code) = d.code.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                let lower = code.to_lowercase();
                if codes.contains_key(&lower) {
                    continue;
                }
                codes.insert(lower, code.to_owned());
            }
            deduped.push(d);
        }
        for d in &mut deduped {
            d.depends_on_codes
                .retain_mut(|dep| match codes.get(&dep.trim().to_lowercase()) {
                    Some(c) => {
                        dep.clone_from(c);
                        true
                    }
                    None => false,
                });
        }
        if deduped.is_empty() {
            return Ok(Vec::new());
        }
        let (read, now) = (s.updated_at_utc_ms, now_utc_ms());
        let pid = s.project_id.as_ref();
        let linked = load_probed_project_folders(&store, pid, now)
            .await
            .map_err(rej)?;
        let issued = store.db().card_code_high(sid).await.map_err(rej)?;
        let ts = &s.turns;
        let idx = ts
            .iter()
            .position(|t| t.step_id.as_ref() == Some(step_id))
            .or_else(|| ts.iter().position(|t| t.order_index == step_idx))
            .unwrap_or(usize::MAX);
        let tid = ts
            .get(idx)
            .map(|t| t.id.clone())
            .or_else(|| s.active_turn_id.clone());
        let tid = tid.or_else(|| ts.first().map(|t| t.id.clone()));
        let (before, emitted) = (s.cards.len(), deduped.clone());
        apply_card_drafts(
            &mut s,
            idx,
            deduped,
            &CardDraftsApply {
                author_name: author,
                linked_folders: &linked,
                now,
                issued,
                run: None,
            },
        )
        .map_err(rej)?;
        if let Some(new_cards) = s.cards.get_mut(before..) {
            for card in new_cards {
                card.chat_draft = Some(true);
            }
        }
        let added = s.cards.get(before..).unwrap_or_default().to_vec();
        if !(matches!(s.status, SessionStatus::Paused | SessionStatus::Pausing)
            && s.pause_reason.is_some())
        {
            recompute_status_preserving_explicit_pause(&mut s, false);
        }
        s.updated_at_utc_ms = now;
        if let Some(saved) = write_session(&store, &s, read).await.map_err(rej)? {
            break (saved, tid, added, emitted);
        }
    };
    if let Some(turn_id) = turn_id {
        let emit = crate::session_driver::commit_session_event;
        for (c, mut draft) in added.iter().zip(emitted) {
            (draft.code, draft.size) = (Some(c.code.clone()), Some(c.size));
            let ev = SessionEvent::CardCreated {
                card_id: c.id.clone(),
                turn_id: turn_id.clone(),
                code: c.code.clone(),
                draft,
            };
            let _ = emit(&store, &state.run_manager, sid, None, ev).await;
        }
    }
    let _ = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    Ok(added.into_iter().map(|c| c.code).collect())
}

pub(super) async fn sync_turn_cards(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<SyncTurnCardsRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        let req = req.clone();
        if let Some(saved) = sync_turn_cards_once(&state, &store, session, &turn_id, req).await? {
            break saved;
        }
    };
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// One try of [`sync_turn_cards`]: the drafts are applied to `session` as read; `Ok(None)` when
/// its write met another write.
async fn sync_turn_cards_once(
    state: &AppState,
    store: &WorkspaceStore,
    mut session: Session,
    turn_id: &TurnId,
    req: SyncTurnCardsRequest,
) -> Result<Option<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let Some(turn_idx) = session.turns.iter().position(|t| t.id == *turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        )));
    };

    let turn_snapshot = session.turns[turn_idx].clone();
    if !turn_declares_cards_contract(state, &session, &turn_snapshot).await? {
        return Err(Spec002ApiError::unprocessable(
            "Turn does not declare a Cards output contract",
            vec![FieldValidationError {
                field: "turn_id".to_owned(),
                code: "missing_cards_contract".to_owned(),
                message: "Turn does not declare a Cards output contract".to_owned(),
            }],
        ));
    }

    validate_card_drafts_text(&req.cards, true)?;

    let now = now_utc_ms();
    let linked_folders =
        load_probed_project_folders(store, session.project_id.as_ref(), now).await?;
    let issued = store.db().card_code_high(&session_id).await?;
    // No engine state here: a card the run moved on from the Backlog is left as it is.
    apply_card_drafts(
        &mut session,
        turn_idx,
        req.cards,
        &CardDraftsApply {
            author_name: &req.author_name,
            linked_folders: &linked_folders,
            now,
            issued,
            run: None,
        },
    )?;

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    write_session(store, &session, read).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// An edit of what a card at work asks clears checks that passed against what it asked
    /// before, and keeps checks that did not pass; one of anything else says so, and in the
    /// Backlog nothing is cleared.
    #[test]
    fn an_edit_of_what_a_card_asks_clears_its_stale_passed_checks() -> TestResult {
        let s = session()?;
        let before = s.cards.first().cloned().ok_or("no card")?;
        let passed = SessionCard {
            qa_passed: Some(true),
            ..before.clone()
        };
        let mut card = SessionCard {
            acceptance_criteria: Some("It loads fast".to_owned()),
            ..passed.clone()
        };
        assert!(asks_edit(&passed, &mut card), "what it asks, alone");
        assert_eq!(card.qa_passed, None);

        let failed = SessionCard {
            qa_passed: Some(false),
            qa_not_passed_flag: Some(true),
            ..before
        };
        let mut card = SessionCard {
            acceptance_criteria: Some("It loads fast".to_owned()),
            ..failed.clone()
        };
        assert!(asks_edit(&failed, &mut card));
        let kept = (card.qa_passed, card.qa_not_passed_flag);
        assert_eq!(kept, (Some(false), Some(true)), "not passed stays said");

        let mut retitled = SessionCard {
            title: "Else".to_owned(),
            ..passed.clone()
        };
        assert!(!asks_edit(&passed, &mut retitled));
        assert_eq!(retitled.qa_passed, Some(true), "nothing it asks changed");

        let waiting = SessionCard {
            column: BoardColumn::Backlog,
            ..passed
        };
        let mut card = SessionCard {
            brief: "New".to_owned(),
            ..waiting.clone()
        };
        assert!(asks_edit(&waiting, &mut card));
        assert_eq!(card.qa_passed, Some(true), "a Backlog card keeps its marks");
        Ok(())
    }

    #[test]
    fn the_route_probe_card_still_parses() {
        assert!(route_probe_card(&SessionId::from("ses_1")).is_some());
    }

    /// A card an agent syncs whose code makes the branch of a card on the board (case ignored)
    /// is renamed with the next free suffix, and one without a code skips a taken branch: the
    /// sync never fails on it.
    #[test]
    fn a_synced_card_whose_branch_is_taken_is_renamed() -> TestResult {
        let mut s = session()?;
        let drafts = serde_json::from_value(json!([
            {"code": "c-1", "title": "Twin", "brief": ""},
            {"code": "c 2", "title": "Typed", "brief": ""},
            {"title": "Coded by the app", "brief": ""},
        ]))?;
        let synced = apply_card_drafts(
            &mut s,
            0,
            drafts,
            &CardDraftsApply {
                author_name: "Agent",
                linked_folders: &[],
                now: 2,
                issued: 0,
                run: None,
            },
        );
        assert!(
            synced.is_ok(),
            "the sync is never refused on a taken branch"
        );
        let codes: Vec<&str> = s.cards.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(codes, ["C-1", "c-1-2", "c 2", "C-3"]);
        Ok(())
    }

    fn session() -> Result<Session, serde_json::Error> {
        let turn = json!({"id": "trn", "session_id": "ses", "order_index": 0, "round": 1, "title": "Build",
            "requires": "", "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
            "human_gate": false, "loop_label": null, "status": "Pending", "started_at_utc_ms": null,
            "ended_at_utc_ms": null, "duration_ms": 0, "tokens": {"input_tokens": 0, "output_tokens": 0},
            "agents": [], "outputs": [], "conversation": [], "activity": []});
        let card = json!({"id": "crd", "session_id": "ses", "code": "C-1", "title": "C", "brief": "",
            "column": "InProgress", "group_name": null, "tags": [], "depends_on_codes": [],
            "assigned_agent_name": null, "author_name": "A", "round": 1, "iteration": 1,
            "max_iterations": 3, "size": "M", "branch_name": null, "commits_count": 0,
            "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 1});
        serde_json::from_value(
            json!({"id": "ses", "project_name": "P", "title": "S", "brief": "",
            "status": "Paused", "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
            "delivery_policy": "AfterEachRoundIntegration", "commit_author_mode": "KeepAgentName",
            "turns": [turn], "cards": [card], "timeline": [], "assets": [],
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1}),
        )
    }
}
