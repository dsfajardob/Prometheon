#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use flow_contracts::{
    AgentProfile, AttentionItem, BoardColumn, CardId, CommitAuthorMode, CreateSessionCardRequest,
    CreateSessionRequest, CreateSessionTurnInput, DeliveryPolicy, FieldValidationError, FlowGraph,
    FlowId, NodeKind, OutputContract, OutputKind, ProjectId, Session, SessionCard, SessionId,
    SessionTemplateConfigFile, SessionTemplateDocument, SyncTurnCardsRequest, TurnId,
    TurnOutputRecord, TurnStatus, UpdateSessionCardRequest, UpdateSessionRequest,
    UpdateSessionTurnRequest, generate_prefixed_ulid, now_utc_ms,
};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::{
    agent_configs::preconfigured_agent_profiles,
    definitions::{
        definition_sort_key, detect_secret_pattern, load_session_definition_entries,
        load_session_definition_entries_from,
    },
    error::Spec002ApiError,
    flow_configs::list_flow_template_graphs,
    routes::AppState,
    sessions_db::{
        apply_turn_status_transition, build_session_turn, compute_session_status,
        derive_attention_items, find_next_active_turn_id, make_turn_activity_item, next_card_code,
    },
};

const SESSION_TEMPLATES_SUBDIR: &str = "session-templates";

#[derive(Debug, Deserialize)]
struct ListSessionsQuery {
    project_id: Option<String>,
}

/// Builds the sub-router for SPEC-003 sessions, personalized turns, board cards, and home
/// attention items (nested under `/api`).
pub fn sessions_router() -> Router<AppState> {
    Router::new()
        .route("/session-templates", get(list_session_templates))
        .route("/session-templates/import", post(import_session_template))
        .route(
            "/session-templates/{id}/export",
            get(export_session_template),
        )
        .route("/sessions", get(list_sessions).post(create_session))
        .route(
            "/sessions/{id}",
            get(get_session)
                .patch(update_session)
                .delete(delete_session),
        )
        .route("/sessions/{id}/turns", post(create_session_turn))
        .route(
            "/sessions/{id}/turns/{turn_id}",
            patch(update_session_turn).delete(delete_session_turn),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/sync-cards",
            post(sync_turn_cards),
        )
        .route("/sessions/{id}/cards", post(create_session_card))
        .route(
            "/sessions/{id}/cards/{card_id}",
            patch(update_session_card).delete(delete_session_card),
        )
        .route("/attention", get(list_attention_items))
}

fn recompute_status_preserving_explicit_pause(session: &mut Session, turn_status_changed: bool) {
    let computed = compute_session_status(&session.turns, &session.cards);
    let explicit_pause_active = !turn_status_changed
        && session.status == flow_contracts::SessionStatus::Paused
        && computed == flow_contracts::SessionStatus::Running;
    if !explicit_pause_active {
        session.status = computed;
    }
}

async fn load_agents_by_name_lower(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<HashMap<String, AgentProfile>, Spec002ApiError> {
    let agents = state.db.list_agents(project_id).await?;
    Ok(agents
        .into_iter()
        .map(|agent| (agent.name.trim().to_lowercase(), agent))
        .collect())
}

// ─── SESSIONS ───────────────────────────────────────────────────────────────

async fn list_sessions(
    State(state): State<AppState>,
    Query(query): Query<ListSessionsQuery>,
) -> Result<Json<Vec<Session>>, Spec002ApiError> {
    let project_id = query
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ProjectId::from);

    let sessions = state.db.list_sessions(project_id.as_ref()).await?;
    Ok(Json(sessions))
}

async fn create_session(
    State(state): State<AppState>,
    Json(req): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    let mut errors = Vec::new();
    let trimmed_title = req.title.trim();
    if trimmed_title.is_empty() {
        errors.push(FieldValidationError {
            field: "title".to_owned(),
            code: "required".to_owned(),
            message: "Session title is required".to_owned(),
        });
    }

    for (idx, turn) in req.turns.iter().enumerate() {
        if turn.title.trim().is_empty() {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.title"),
                code: "required".to_owned(),
                message: "Turn title is required".to_owned(),
            });
        }
    }

    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session validation failed",
            errors,
        ));
    }

    let project_name = if let Some(ref project_id) = req.project_id {
        let Some(project) = state.db.get_project(project_id).await? else {
            return Err(Spec002ApiError::not_found(format!(
                "Project '{project_id}' not found"
            )));
        };
        project.name
    } else {
        req.project_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("Workspace")
            .to_owned()
    };

    let agents_map = load_agents_by_name_lower(&state, req.project_id.as_ref()).await?;
    let session_id = SessionId::generate();
    let now = now_utc_ms();

    let turns: Vec<_> = req
        .turns
        .into_iter()
        .enumerate()
        .map(|(idx, turn_input)| {
            let order_index = u32::try_from(idx).unwrap_or(u32::MAX);
            build_session_turn(&session_id, order_index, turn_input, &agents_map)
        })
        .collect();

    let active_turn_id = turns.first().map(|turn| turn.id.clone());
    let current_round = turns.first().map_or(1, |turn| turn.round);
    let cards = Vec::new();
    let status = compute_session_status(&turns, &cards);

    let session = Session {
        id: session_id,
        project_id: req.project_id,
        flow_id: req.flow_id,
        project_name,
        title: trimmed_title.to_owned(),
        brief: req.brief,
        status,
        yolo_enabled: req.yolo_enabled,
        delivered_round: 0,
        current_round,
        delivery_policy: DeliveryPolicy::default(),
        commit_author_mode: CommitAuthorMode::default(),
        active_turn_id,
        linked_run_id: None,
        turns,
        cards,
        timeline: Vec::new(),
        assets: Vec::new(),
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
    };

    let created = state.db.create_session(&session).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn get_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let Some(session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok(Json(session))
}

async fn update_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateSessionRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let Some(mut session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };

    let mut errors = Vec::new();
    if let Some(raw_title) = req.title {
        let trimmed = raw_title.trim();
        if trimmed.is_empty() {
            errors.push(FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Session title must not be empty".to_owned(),
            });
        } else {
            session.title = trimmed.to_owned();
        }
    }

    if let Some(ref turn_id) = req.active_turn_id
        && !session.turns.iter().any(|turn| &turn.id == turn_id)
    {
        errors.push(FieldValidationError {
            field: "active_turn_id".to_owned(),
            code: "turn_not_found".to_owned(),
            message: format!("Turn '{turn_id}' does not exist in session '{session_id}'"),
        });
    }

    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session update validation failed",
            errors,
        ));
    }

    if let Some(flow_id) = req.flow_id {
        session.flow_id = Some(flow_id);
    }
    if let Some(status) = req.status {
        session.status = status;
    }
    if let Some(yolo_enabled) = req.yolo_enabled {
        session.yolo_enabled = yolo_enabled;
    }
    if let Some(delivered_round) = req.delivered_round {
        session.delivered_round = delivered_round;
    }
    if let Some(current_round) = req.current_round {
        session.current_round = current_round;
    }
    if let Some(delivery_policy) = req.delivery_policy {
        session.delivery_policy = delivery_policy;
    }
    if let Some(commit_author_mode) = req.commit_author_mode {
        session.commit_author_mode = commit_author_mode;
    }
    if let Some(active_turn_id) = req.active_turn_id {
        session.active_turn_id = Some(active_turn_id);
    }

    session.updated_at_utc_ms = now_utc_ms();

    let Some(saved) = state.db.update_session(&session).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok(Json(saved))
}

async fn delete_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let deleted = state.db.delete_session(&session_id).await?;
    if !deleted {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ─── PERSONALIZED TURNS ─────────────────────────────────────────────────────

async fn create_session_turn(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<CreateSessionTurnInput>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let Some(mut session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };

    if input.title.trim().is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Turn validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Turn title is required".to_owned(),
            }],
        ));
    }

    let agents_map = load_agents_by_name_lower(&state, session.project_id.as_ref()).await?;
    let order_index = u32::try_from(session.turns.len()).unwrap_or(u32::MAX);
    let new_turn = build_session_turn(&session_id, order_index, input, &agents_map);
    let new_turn_id = new_turn.id.clone();

    session.turns.push(new_turn);
    if session.active_turn_id.is_none() {
        session.active_turn_id = Some(new_turn_id);
    }

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now_utc_ms();

    let Some(saved) = state.db.update_session(&session).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn update_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<UpdateSessionTurnRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let Some(mut session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };

    let Some(turn_idx) = session.turns.iter().position(|turn| turn.id == turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        )));
    };

    if let Some(ref raw_title) = req.title
        && raw_title.trim().is_empty()
    {
        return Err(Spec002ApiError::unprocessable(
            "Turn update validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Turn title must not be empty".to_owned(),
            }],
        ));
    }

    let now = now_utc_ms();
    let mut turn_status_changed = false;
    let mut transitioned_to_done = false;

    if let Some(turn) = session.turns.get_mut(turn_idx) {
        if let Some(raw_title) = req.title {
            turn.title = raw_title.trim().to_owned();
        }
        if let Some(round) = req.round {
            turn.round = round;
        }
        if let Some(requires) = req.requires {
            turn.requires = requires;
        }
        if let Some(output_spec) = req.output_spec {
            turn.output_spec = output_spec;
        }
        if let Some(human_gate) = req.human_gate {
            turn.human_gate = human_gate;
        }
        if let Some(loop_label) = req.loop_label {
            let trimmed = loop_label.trim();
            turn.loop_label = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(output) = req.add_output {
            turn.outputs.push(output);
        }
        if let Some(item) = req.add_conversation {
            turn.conversation.push(item);
        }
        if let Some(activity_text) = req.add_activity {
            let trimmed = activity_text.trim();
            if !trimmed.is_empty() {
                turn.activity
                    .push(make_turn_activity_item(trimmed.to_owned(), now));
            }
        }
        if let Some(new_status) = req.status {
            turn_status_changed = true;
            transitioned_to_done = new_status == TurnStatus::Done;
            apply_turn_status_transition(turn, new_status, now);
        }
    }

    if transitioned_to_done {
        let next_active = find_next_active_turn_id(&session.turns, turn_idx);
        if let Some(ref next_id) = next_active
            && let Some(next_turn) = session.turns.iter().find(|turn| &turn.id == next_id)
        {
            session.current_round = next_turn.round;
        }
        session.active_turn_id = next_active;
    }

    recompute_status_preserving_explicit_pause(&mut session, turn_status_changed);
    session.updated_at_utc_ms = now;

    let Some(saved) = state.db.update_session(&session).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok(Json(saved))
}

async fn delete_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let Some(mut session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };

    let Some(turn_idx) = session.turns.iter().position(|turn| turn.id == turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        )));
    };

    let removed = session.turns.remove(turn_idx);
    for (idx, turn) in session.turns.iter_mut().enumerate() {
        turn.order_index = u32::try_from(idx).unwrap_or(u32::MAX);
    }

    if session.active_turn_id.as_ref() == Some(&removed.id) {
        session.active_turn_id = session
            .turns
            .iter()
            .find(|turn| {
                matches!(
                    turn.status,
                    TurnStatus::Pending | TurnStatus::WaitingForYou | TurnStatus::Running
                )
            })
            .map(|turn| turn.id.clone());
    }

    recompute_status_preserving_explicit_pause(&mut session, true);
    session.updated_at_utc_ms = now_utc_ms();

    let Some(saved) = state.db.update_session(&session).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok(Json(saved))
}

// ─── BOARD CARDS ────────────────────────────────────────────────────────────

async fn create_session_card(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateSessionCardRequest>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let Some(mut session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };

    let trimmed_title = req.title.trim();
    if trimmed_title.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Card validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Card title is required".to_owned(),
            }],
        ));
    }

    let code = req
        .code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(|| next_card_code(&session.cards), str::to_owned);

    if req.column == BoardColumn::InProgress {
        let unfinished = find_unfinished_dependencies(&session.cards, &code, &req.depends_on_codes);
        if !unfinished.is_empty() {
            let message = format!(
                "Cannot start card '{code}' before unfinished dependencies are Done: {}",
                unfinished.join(", ")
            );
            return Err(Spec002ApiError::conflict(
                message.clone(),
                vec![FieldValidationError {
                    field: "depends_on_codes".to_owned(),
                    code: "unfinished_dependencies".to_owned(),
                    message,
                }],
            ));
        }
    }

    let now = now_utc_ms();
    let card = SessionCard {
        id: CardId::generate(),
        session_id: session_id.clone(),
        code,
        title: trimmed_title.to_owned(),
        brief: req.brief,
        acceptance_criteria: req
            .acceptance_criteria
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty()),
        column: req.column,
        group_name: req
            .group_name
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty()),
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
        max_iterations: 3,
        size: req.size.unwrap_or_default(),
        branch_name: None,
        commits_count: 0,
        passed_qa_first_try: false,
        sent_back_count: 0,
        total_tokens: 0,
        updated_at_utc_ms: now,
    };

    session.cards.push(card);
    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    let Some(saved) = state.db.update_session(&session).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn update_session_card(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<UpdateSessionCardRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let card_id = CardId::new(card_id_raw);

    let Some(mut session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };

    let Some(card_idx) = session.cards.iter().position(|card| card.id == card_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };

    if let Some(ref raw_title) = req.title
        && raw_title.trim().is_empty()
    {
        return Err(Spec002ApiError::unprocessable(
            "Card update validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Card title must not be empty".to_owned(),
            }],
        ));
    }

    let Some(card_snapshot) = session.cards.get(card_idx).cloned() else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };

    if req.column == Some(BoardColumn::InProgress) {
        let effective_deps = req
            .depends_on_codes
            .as_deref()
            .unwrap_or(&card_snapshot.depends_on_codes);
        let unfinished =
            find_unfinished_dependencies(&session.cards, &card_snapshot.code, effective_deps);
        if !unfinished.is_empty() {
            let message = format!(
                "Cannot move card '{}' to InProgress before unfinished dependencies are Done: {}",
                card_snapshot.code,
                unfinished.join(", ")
            );
            return Err(Spec002ApiError::conflict(
                message.clone(),
                vec![FieldValidationError {
                    field: "depends_on_codes".to_owned(),
                    code: "unfinished_dependencies".to_owned(),
                    message,
                }],
            ));
        }
    }

    let now = now_utc_ms();
    if let Some(card) = session.cards.get_mut(card_idx) {
        if let Some(raw_title) = req.title {
            card.title = raw_title.trim().to_owned();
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
        if let Some(column) = req.column {
            if column == BoardColumn::InProgress && card.column == BoardColumn::HumanReview {
                card.sent_back_count = card.sent_back_count.saturating_add(1);
                card.iteration = 1;
            }
            card.column = column;
        }
        if let Some(group_name) = req.group_name {
            let trimmed = group_name.trim();
            card.group_name = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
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
        card.updated_at_utc_ms = now;
    }

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    let Some(saved) = state.db.update_session(&session).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok(Json(saved))
}

async fn delete_session_card(
    State(state): State<AppState>,
    AxumPath((id, card_id_raw)): AxumPath<(String, String)>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let card_id = CardId::new(card_id_raw);

    let Some(mut session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };

    let Some(card_idx) = session.cards.iter().position(|card| card.id == card_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };

    session.cards.remove(card_idx);
    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now_utc_ms();

    let Some(saved) = state.db.update_session(&session).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok(Json(saved))
}

// ─── STRUCTURED PM CARD SYNC & DEPENDENCY GUARDS ────────────────────────────

fn find_unfinished_dependencies(
    cards: &[SessionCard],
    self_code: &str,
    deps: &[String],
) -> Vec<String> {
    let mut unfinished = Vec::new();
    for raw_dep in deps {
        let dep_code = raw_dep.trim();
        if dep_code.is_empty() || dep_code == self_code {
            continue;
        }
        if let Some(dep_card) = cards.iter().find(|c| c.code == dep_code)
            && dep_card.column != BoardColumn::Done
            && !unfinished.iter().any(|existing| existing == dep_code)
        {
            unfinished.push(dep_code.to_owned());
        }
    }
    unfinished
}

fn validate_acyclic_card_dependencies(
    existing_cards: &[SessionCard],
    drafts: &[flow_contracts::StructuredCardDraft],
) -> Result<(), Vec<FieldValidationError>> {
    let mut dep_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut known_codes: HashSet<String> = HashSet::new();
    let mut max_c_num: u32 = 0;

    for card in existing_cards {
        known_codes.insert(card.code.clone());
        if let Some(num) = card
            .code
            .strip_prefix("C-")
            .and_then(|s| s.parse::<u32>().ok())
        {
            max_c_num = max_c_num.max(num);
        }
        let cleaned_deps = card
            .depends_on_codes
            .iter()
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty())
            .collect();
        dep_map.insert(card.code.clone(), cleaned_deps);
    }

    for (idx, draft) in drafts.iter().enumerate() {
        let target_code = match draft
            .code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            Some(explicit) => {
                if let Some(num) = explicit
                    .strip_prefix("C-")
                    .and_then(|s| s.parse::<u32>().ok())
                {
                    max_c_num = max_c_num.max(num);
                }
                known_codes.insert(explicit.to_owned());
                explicit.to_owned()
            }
            None => {
                let mut candidate_num = max_c_num.saturating_add(1).max(1);
                loop {
                    let candidate = format!("C-{candidate_num}");
                    if known_codes.insert(candidate.clone()) {
                        max_c_num = candidate_num;
                        break candidate;
                    }
                    candidate_num = candidate_num.saturating_add(1);
                }
            }
        };

        let mut cleaned_deps = Vec::new();
        for raw_dep in &draft.depends_on_codes {
            let dep = raw_dep.trim();
            if dep.is_empty() {
                continue;
            }
            if dep == target_code {
                return Err(vec![FieldValidationError {
                    field: format!("cards.{idx}.depends_on_codes"),
                    code: "dependency_cycle".to_owned(),
                    message: format!("Card '{target_code}' cannot depend on itself"),
                }]);
            }
            cleaned_deps.push(dep.to_owned());
        }
        dep_map.insert(target_code, cleaned_deps);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum VisitState {
        Visiting,
        Visited,
    }

    fn dfs(
        node: &str,
        dep_map: &HashMap<String, Vec<String>>,
        states: &mut HashMap<String, VisitState>,
    ) -> Option<(String, String)> {
        states.insert(node.to_owned(), VisitState::Visiting);
        if let Some(deps) = dep_map.get(node) {
            for dep in deps {
                match states.get(dep.as_str()).copied() {
                    Some(VisitState::Visiting) => {
                        return Some((node.to_owned(), dep.clone()));
                    }
                    Some(VisitState::Visited) => {}
                    None => {
                        if dep_map.contains_key(dep.as_str())
                            && let Some(cycle) = dfs(dep, dep_map, states)
                        {
                            return Some(cycle);
                        }
                    }
                }
            }
        }
        states.insert(node.to_owned(), VisitState::Visited);
        None
    }

    let mut keys: Vec<String> = dep_map.keys().cloned().collect();
    keys.sort();
    let mut states: HashMap<String, VisitState> = HashMap::with_capacity(keys.len());

    for key in keys {
        if !states.contains_key(&key)
            && let Some((from, to)) = dfs(&key, &dep_map, &mut states)
        {
            return Err(vec![FieldValidationError {
                field: "cards".to_owned(),
                code: "dependency_cycle".to_owned(),
                message: format!("Card dependency cycle detected involving '{from}' -> '{to}'"),
            }]);
        }
    }

    Ok(())
}

async fn resolve_flow_graph_for_lookup(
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
    turn: &flow_contracts::SessionTurn,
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
    all_agents.extend(state.db.list_agents(None).await?);
    if session.project_id.is_some() {
        let scoped = state.db.list_agents(session.project_id.as_ref()).await?;
        all_agents.extend(scoped);
    }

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
            .filter_map(|a| a.agent_id.as_ref().map(|id| id.as_str()))
            .collect();
        let turn_agent_names: HashSet<String> = turn
            .agents
            .iter()
            .map(|a| a.agent_name.trim().to_lowercase())
            .collect();

        for node in &flow.nodes {
            if !matches!(node.kind, NodeKind::Harness { .. }) {
                continue;
            }
            let Some(ref meta) = node.ui_meta else {
                continue;
            };
            let node_has_cards = meta.agent_output_kind == Some(OutputKind::Cards)
                || meta
                    .agent_id
                    .as_ref()
                    .and_then(|id| agents_by_id.get(id.as_str()))
                    .is_some_and(|p| matches!(p.output_contract, OutputContract::Cards { .. }));
            if !node_has_cards {
                continue;
            }

            let matches_turn_agent = meta
                .agent_id
                .as_ref()
                .is_some_and(|id| turn_agent_ids.contains(id.as_str()))
                || meta
                    .agent_name
                    .as_ref()
                    .is_some_and(|n| turn_agent_names.contains(&n.trim().to_lowercase()));

            if matches_turn_agent {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

async fn sync_turn_cards(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<SyncTurnCardsRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let Some(mut session) = state.db.get_session(&session_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };

    let Some(turn_idx) = session.turns.iter().position(|t| t.id == turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        )));
    };

    let turn_snapshot = session.turns[turn_idx].clone();
    if !turn_declares_cards_contract(&state, &session, &turn_snapshot).await? {
        return Err(Spec002ApiError::unprocessable(
            "Turn does not declare a Cards output contract",
            vec![FieldValidationError {
                field: "turn_id".to_owned(),
                code: "missing_cards_contract".to_owned(),
                message: "Turn does not declare a Cards output contract".to_owned(),
            }],
        ));
    }

    let mut errors = Vec::new();
    for (idx, draft) in req.cards.iter().enumerate() {
        if draft.title.trim().is_empty() {
            errors.push(FieldValidationError {
                field: format!("cards.{idx}.title"),
                code: "required".to_owned(),
                message: "Card title must not be empty".to_owned(),
            });
        }
    }
    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Card sync validation failed",
            errors,
        ));
    }

    if let Err(cycle_errors) = validate_acyclic_card_dependencies(&session.cards, &req.cards) {
        return Err(Spec002ApiError::unprocessable(
            "Card dependencies contain a cycle",
            cycle_errors,
        ));
    }

    let now = now_utc_ms();
    let author_name = {
        let trimmed = req.author_name.trim();
        if trimmed.is_empty() {
            "PM".to_owned()
        } else {
            trimmed.to_owned()
        }
    };

    let mut synced_summaries: Vec<String> = Vec::with_capacity(req.cards.len());
    let turn_round = turn_snapshot.round;

    for draft in req.cards {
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

        if let Some(ref target_code) = explicit_code
            && let Some(existing) = session
                .cards
                .iter_mut()
                .find(|c| c.session_id == session_id && c.code == *target_code)
        {
            existing.title = trimmed_title.clone();
            existing.brief = draft.brief;
            existing.acceptance_criteria = cleaned_acceptance;
            existing.tags = draft.tags;
            existing.depends_on_codes = cleaned_deps;
            existing.assigned_agent_name = cleaned_assignee;
            existing.group_name = cleaned_group;
            existing.size = draft.size;
            existing.updated_at_utc_ms = now;
            synced_summaries.push(format!("{target_code}: {trimmed_title}"));
            continue;
        }

        let code = explicit_code.unwrap_or_else(|| next_card_code(&session.cards));
        synced_summaries.push(format!("{code}: {trimmed_title}"));

        session.cards.push(SessionCard {
            id: CardId::generate(),
            session_id: session_id.clone(),
            code,
            title: trimmed_title,
            brief: draft.brief,
            acceptance_criteria: cleaned_acceptance,
            column: BoardColumn::Backlog,
            group_name: cleaned_group,
            tags: draft.tags,
            depends_on_codes: cleaned_deps,
            assigned_agent_name: cleaned_assignee,
            author_name: author_name.clone(),
            round: turn_round,
            iteration: 1,
            max_iterations: 3,
            size: draft.size,
            branch_name: None,
            commits_count: 0,
            passed_qa_first_try: false,
            sent_back_count: 0,
            total_tokens: 0,
            updated_at_utc_ms: now,
        });
    }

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

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now;

    let Some(saved) = state.db.update_session(&session).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    Ok(Json(saved))
}

// ─── DECLARATIVE SESSION TEMPLATES ──────────────────────────────────────────

fn validate_safe_session_template_id(template_id: &str) -> Result<&str, String> {
    if !template_id.is_empty()
        && template_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(template_id)
    } else {
        Err(format!(
            "Invalid session template_id '{template_id}'; only ASCII alphanumeric, '_', and '-' are allowed"
        ))
    }
}

fn session_template_path(data_dir: &Path, template_id: &str) -> PathBuf {
    data_dir
        .join(SESSION_TEMPLATES_SUBDIR)
        .join(format!("{template_id}.json"))
}

async fn atomic_write_session_template(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("session-template.json");
    let tmp_name = format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .await?;
    file.write_all(contents.as_bytes()).await?;
    file.sync_all().await?;
    drop(file);

    if let Err(err) = tokio::fs::rename(&tmp_path, path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }

    Ok(())
}

fn validate_session_template_config(
    config: &SessionTemplateConfigFile,
) -> Result<(), Vec<FieldValidationError>> {
    let mut errors = Vec::new();
    if config.schema_version != 1 {
        errors.push(FieldValidationError {
            field: "schema_version".to_owned(),
            code: "unsupported_schema_version".to_owned(),
            message: format!(
                "Unsupported session template schema_version {}; expected 1",
                config.schema_version
            ),
        });
    }

    if let Err(msg) = validate_safe_session_template_id(&config.template_id) {
        errors.push(FieldValidationError {
            field: "template_id".to_owned(),
            code: "invalid_template_id".to_owned(),
            message: msg,
        });
    }

    if config.name.trim().is_empty() {
        errors.push(FieldValidationError {
            field: "name".to_owned(),
            code: "required".to_owned(),
            message: "Session template name must not be empty".to_owned(),
        });
    }

    if config.turns.is_empty() {
        errors.push(FieldValidationError {
            field: "turns".to_owned(),
            code: "required".to_owned(),
            message: "Session template must declare at least one turn".to_owned(),
        });
    }

    let mut seen_turn_ids: HashSet<&str> = HashSet::with_capacity(config.turns.len());
    for (idx, turn) in config.turns.iter().enumerate() {
        let trimmed_id = turn.id.trim();
        if trimmed_id.is_empty() {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.id"),
                code: "required".to_owned(),
                message: "Turn id must not be empty".to_owned(),
            });
        } else if !seen_turn_ids.insert(trimmed_id) {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.id"),
                code: "duplicate_turn_id".to_owned(),
                message: format!("Duplicate turn id '{}' in session template", turn.id),
            });
        }
        if turn.round < 1 {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.round"),
                code: "invalid_round".to_owned(),
                message: format!(
                    "Turn '{}' round must be >= 1 (got {})",
                    turn.id, turn.round
                ),
            });
        }
        if turn.title.trim().is_empty() {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.title"),
                code: "required".to_owned(),
                message: "Turn title must not be empty".to_owned(),
            });
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn compute_session_template_has_cards_contract(
    config: &SessionTemplateConfigFile,
    agents_by_id: &HashMap<String, AgentProfile>,
    flows_by_id: &HashMap<String, FlowGraph>,
) -> bool {
    for turn in &config.turns {
        if turn.output_spec.expected_kind == Some(OutputKind::Cards) {
            return true;
        }
        for agent_id in &turn.agent_ids {
            if let Some(agent) = agents_by_id.get(agent_id.as_str())
                && matches!(agent.output_contract, OutputContract::Cards { .. })
            {
                return true;
            }
        }
    }

    if let Some(ref flow_id) = config.flow_id
        && let Some(flow) = flows_by_id.get(flow_id.as_str())
        && flow.nodes.iter().any(|node| {
            let Some(ref meta) = node.ui_meta else {
                return false;
            };
            meta.agent_output_kind == Some(OutputKind::Cards)
                || meta
                    .agent_id
                    .as_ref()
                    .and_then(|id| agents_by_id.get(id.as_str()))
                    .is_some_and(|agent| matches!(agent.output_contract, OutputContract::Cards { .. }))
        })
    {
        return true;
    }

    false
}

async fn load_contract_lookup_maps(
    state: &AppState,
) -> Result<(HashMap<String, AgentProfile>, HashMap<String, FlowGraph>), Spec002ApiError> {
    let mut agents_by_id: HashMap<String, AgentProfile> = preconfigured_agent_profiles()
        .into_iter()
        .map(|a| (a.id.as_str().to_owned(), a))
        .collect();
    for agent in state.db.list_agents(None).await? {
        agents_by_id.insert(agent.id.as_str().to_owned(), agent);
    }

    let mut flows_by_id: HashMap<String, FlowGraph> = HashMap::new();
    if let Ok(templates) = list_flow_template_graphs(&state.data_dir).await {
        for tpl in templates {
            flows_by_id.insert(tpl.id.as_str().to_owned(), tpl);
        }
    }
    if let Ok(summaries) = state.db.list_flows().await {
        for summary in summaries {
            if let Ok(Some(flow)) = state.db.get_flow(&summary.id).await {
                flows_by_id.insert(flow.id.as_str().to_owned(), flow);
            }
        }
    }

    Ok((agents_by_id, flows_by_id))
}

/// Loads session templates from `custom_definitions_root` (or the default definitions root /
/// build-time embedded fallback) merged with `{data_dir}/session-templates/*.json` (where files in
/// `data_dir` override built-in entries by `template_id`), ordered by optional `sort_index` then
/// ascending `template_id`.
pub async fn list_session_template_documents_from(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
    agents_by_id: &HashMap<String, AgentProfile>,
    flows_by_id: &HashMap<String, FlowGraph>,
) -> Result<Vec<SessionTemplateDocument>, Spec002ApiError> {
    let mut by_id: HashMap<String, (String, SessionTemplateConfigFile, String)> = HashMap::new();

    for (file_name, raw_json) in load_session_definition_entries_from(custom_definitions_root) {
        if detect_secret_pattern(&raw_json).is_some() {
            continue;
        }
        let Ok(config) = serde_json::from_str::<SessionTemplateConfigFile>(&raw_json) else {
            continue;
        };
        if validate_session_template_config(&config).is_err() {
            continue;
        }
        by_id.insert(
            config.template_id.clone(),
            (
                format!("definitions/sessions/{file_name}"),
                config,
                raw_json,
            ),
        );
    }

    let custom_dir = data_dir.join(SESSION_TEMPLATES_SUBDIR);
    if custom_dir.is_dir() {
        let mut entries = tokio::fs::read_dir(&custom_dir).await.map_err(|err| {
            Spec002ApiError::internal(format!("Failed to read session-templates directory: {err}"))
        })?;
        let mut paths = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(|err| {
            Spec002ApiError::internal(format!("Failed to scan session-templates directory: {err}"))
        })? {
            let path = entry.path();
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            if name_str.starts_with('.') {
                continue;
            }
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
                paths.push(path);
            }
        }
        paths.sort();

        for path in paths {
            let Ok(raw_json) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            if detect_secret_pattern(&raw_json).is_some() {
                continue;
            }
            let Ok(config) = serde_json::from_str::<SessionTemplateConfigFile>(&raw_json) else {
                continue;
            };
            if validate_session_template_config(&config).is_err() {
                continue;
            }
            let file_path = format!("{SESSION_TEMPLATES_SUBDIR}/{}.json", config.template_id);
            by_id.insert(config.template_id.clone(), (file_path, config, raw_json));
        }
    }

    let mut docs: Vec<SessionTemplateDocument> = by_id
        .into_values()
        .map(|(file_path, config, raw_json)| {
            let has_cards_contract = compute_session_template_has_cards_contract(
                &config,
                agents_by_id,
                flows_by_id,
            );
            SessionTemplateDocument {
                template_id: config.template_id.clone(),
                file_path,
                has_cards_contract,
                config,
                raw_json,
            }
        })
        .collect();

    docs.sort_by(|a, b| {
        definition_sort_key(a.config.sort_index, &a.template_id)
            .cmp(&definition_sort_key(b.config.sort_index, &b.template_id))
    });

    Ok(docs)
}

async fn list_session_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<SessionTemplateDocument>>, Spec002ApiError> {
    let (agents_by_id, flows_by_id) = load_contract_lookup_maps(&state).await?;
    let docs = list_session_template_documents_from(
        &state.data_dir,
        None,
        &agents_by_id,
        &flows_by_id,
    )
    .await?;
    Ok(Json(docs))
}

async fn import_session_template(
    State(state): State<AppState>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<SessionTemplateDocument>), Spec002ApiError> {
    let raw_text = serde_json::to_string(&raw_value)
        .map_err(|err| Spec002ApiError::unprocessable(err.to_string(), Vec::new()))?;
    if let Some(pattern) = detect_secret_pattern(&raw_text) {
        let message = format!(
            "Session template import rejected: forbidden secret/API-key pattern ({pattern}) detected"
        );
        return Err(Spec002ApiError::unprocessable(
            message.clone(),
            vec![FieldValidationError {
                field: "config".to_owned(),
                code: "forbidden_secret".to_owned(),
                message,
            }],
        ));
    }

    let config: SessionTemplateConfigFile = serde_json::from_value(raw_value).map_err(|err| {
        let message = format!("Invalid SessionTemplateConfigFile schema: {err}");
        Spec002ApiError::unprocessable(
            message.clone(),
            vec![FieldValidationError {
                field: "config".to_owned(),
                code: "invalid_schema".to_owned(),
                message,
            }],
        )
    })?;

    if let Err(errors) = validate_session_template_config(&config) {
        return Err(Spec002ApiError::unprocessable(
            "Session template validation failed",
            errors,
        ));
    }

    let pretty = serde_json::to_string_pretty(&config)
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    let raw_json = format!("{pretty}\n");
    let dest_path = session_template_path(&state.data_dir, &config.template_id);
    atomic_write_session_template(&dest_path, &raw_json)
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to write session template file: {err}"))
        })?;

    let (agents_by_id, flows_by_id) = load_contract_lookup_maps(&state).await?;
    let has_cards_contract =
        compute_session_template_has_cards_contract(&config, &agents_by_id, &flows_by_id);

    let doc = SessionTemplateDocument {
        template_id: config.template_id.clone(),
        file_path: format!("{SESSION_TEMPLATES_SUBDIR}/{}.json", config.template_id),
        has_cards_contract,
        config,
        raw_json,
    };

    Ok((StatusCode::CREATED, Json(doc)))
}

async fn export_session_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionTemplateConfigFile>, Spec002ApiError> {
    if let Err(msg) = validate_safe_session_template_id(&id) {
        return Err(Spec002ApiError::bad_request(msg));
    }

    let disk_path = session_template_path(&state.data_dir, &id);
    if disk_path.is_file() {
        let raw = tokio::fs::read_to_string(&disk_path).await.map_err(|err| {
            Spec002ApiError::internal(format!("Failed to read session template file: {err}"))
        })?;
        let config: SessionTemplateConfigFile = serde_json::from_str(&raw).map_err(|err| {
            Spec002ApiError::internal(format!("Failed to parse session template file: {err}"))
        })?;
        return Ok(Json(config));
    }

    let custom_dir = state.data_dir.join(SESSION_TEMPLATES_SUBDIR);
    if custom_dir.is_dir()
        && let Ok(mut entries) = tokio::fs::read_dir(&custom_dir).await
    {
        let mut paths = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            if name_str.starts_with('.') {
                continue;
            }
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
                paths.push(path);
            }
        }
        paths.sort();

        for path in paths {
            let Ok(raw) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            if detect_secret_pattern(&raw).is_some() {
                continue;
            }
            if let Ok(config) = serde_json::from_str::<SessionTemplateConfigFile>(&raw)
                && config.template_id == id
            {
                return Ok(Json(config));
            }
        }
    }

    for (_file_name, raw_json) in load_session_definition_entries() {
        if let Ok(config) = serde_json::from_str::<SessionTemplateConfigFile>(&raw_json)
            && config.template_id == id
        {
            return Ok(Json(config));
        }
    }

    Err(Spec002ApiError::not_found(format!(
        "Session template '{id}' not found"
    )))
}

// ─── HOME ATTENTION ─────────────────────────────────────────────────────────

async fn list_attention_items(
    State(state): State<AppState>,
) -> Result<Json<Vec<AttentionItem>>, Spec002ApiError> {
    let sessions = state.db.list_sessions(None).await?;
    Ok(Json(derive_attention_items(&sessions)))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn test_session_template_json(
        template_id: &str,
        name: &str,
        sort_index: Option<u32>,
    ) -> serde_json::Value {
        let mut obj = serde_json::json!({
            "schema_version": 1,
            "template_id": template_id,
            "name": name,
            "description": "Session template for directory-scan test",
            "flow_id": null,
            "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName",
            "yolo_default": false,
            "turns": [
                {
                    "id": "turn_1",
                    "order_index": 1,
                    "round": 1,
                    "title": "1 Step",
                    "requires": "Brief",
                    "output_spec": {
                        "requirement": "Optional",
                        "expected_kind": "Text",
                        "description": "Notes"
                    },
                    "human_gate": false,
                    "loop_label": null,
                    "agent_ids": []
                }
            ]
        });
        if let Some(idx) = sort_index {
            obj["sort_index"] = serde_json::json!(idx);
        }
        obj
    }

    #[tokio::test]
    async fn session_templates_order_by_sort_index_then_id_and_discover_dropped_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let defs = TempDir::new()?;
        let data_dir = TempDir::new()?;
        let defs_sessions = defs.path().join("sessions");
        let data_sessions = data_dir.path().join(SESSION_TEMPLATES_SUBDIR);
        tokio::fs::create_dir_all(&defs_sessions).await?;
        tokio::fs::create_dir_all(&data_sessions).await?;

        for (id, name, sort_index) in [
            ("tpl_s_none", "Session None", None),
            ("tpl_s_z", "Session Z", Some(2)),
            ("tpl_s_a", "Session A", Some(2)),
        ] {
            tokio::fs::write(
                defs_sessions.join(format!("{id}.json")),
                serde_json::to_string_pretty(&test_session_template_json(id, name, sort_index))?,
            )
            .await?;
        }

        let empty_agents = HashMap::new();
        let empty_flows = HashMap::new();

        let initial = list_session_template_documents_from(
            data_dir.path(),
            Some(defs.path()),
            &empty_agents,
            &empty_flows,
        )
        .await
        .map_err(|err| err.0.detail)?;
        assert_eq!(
            initial
                .iter()
                .map(|doc| doc.template_id.as_str())
                .collect::<Vec<_>>(),
            vec!["tpl_s_a", "tpl_s_z", "tpl_s_none"]
        );

        // Drop a new session template into definitions/sessions, a new one into {data_dir}/session-templates,
        // and an override for tpl_s_none into {data_dir}/session-templates.
        tokio::fs::write(
            defs_sessions.join("tpl_s_new_def.json"),
            serde_json::to_string_pretty(&test_session_template_json(
                "tpl_s_new_def",
                "Dropped Def Session",
                Some(0),
            ))?,
        )
        .await?;
        tokio::fs::write(
            data_sessions.join("arbitrary_name.json"),
            serde_json::to_string_pretty(&test_session_template_json(
                "tpl_s_new_data",
                "Dropped Data Session",
                Some(1),
            ))?,
        )
        .await?;
        tokio::fs::write(
            data_sessions.join("tpl_s_none.json"),
            serde_json::to_string_pretty(&test_session_template_json(
                "tpl_s_none",
                "Overridden Session None",
                Some(1),
            ))?,
        )
        .await?;

        let after_drop = list_session_template_documents_from(
            data_dir.path(),
            Some(defs.path()),
            &empty_agents,
            &empty_flows,
        )
        .await
        .map_err(|err| err.0.detail)?;
        assert_eq!(
            after_drop
                .iter()
                .map(|doc| doc.template_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "tpl_s_new_def",
                "tpl_s_new_data",
                "tpl_s_none",
                "tpl_s_a",
                "tpl_s_z",
            ]
        );
        let overridden = after_drop
            .iter()
            .find(|doc| doc.template_id == "tpl_s_none")
            .ok_or("missing overridden tpl_s_none")?;
        assert_eq!(overridden.config.name, "Overridden Session None");

        Ok(())
    }
}
