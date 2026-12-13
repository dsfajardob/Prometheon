#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use flow_contracts::{
    AgentProfile, AttentionItem, CardId, CommitAuthorMode, CreateSessionCardRequest,
    CreateSessionRequest, CreateSessionTurnInput, DeliveryPolicy, FieldValidationError, ProjectId,
    Session, SessionCard, SessionId, TurnId, TurnStatus, UpdateSessionCardRequest,
    UpdateSessionRequest, UpdateSessionTurnRequest, now_utc_ms,
};
use serde::Deserialize;

use crate::{
    error::Spec002ApiError,
    routes::AppState,
    sessions_db::{
        apply_turn_status_transition, build_session_turn, compute_session_status,
        derive_attention_items, find_next_active_turn_id, make_turn_activity_item, next_card_code,
    },
};

#[derive(Debug, Deserialize)]
struct ListSessionsQuery {
    project_id: Option<String>,
}

/// Builds the sub-router for SPEC-003 sessions, personalized turns, board cards, and home
/// attention items (nested under `/api`).
pub fn sessions_router() -> Router<AppState> {
    Router::new()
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

    let now = now_utc_ms();
    if let Some(card) = session.cards.get_mut(card_idx) {
        if let Some(raw_title) = req.title {
            card.title = raw_title.trim().to_owned();
        }
        if let Some(brief) = req.brief {
            card.brief = brief;
        }
        if let Some(column) = req.column {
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

// ─── HOME ATTENTION ─────────────────────────────────────────────────────────

async fn list_attention_items(
    State(state): State<AppState>,
) -> Result<Json<Vec<AttentionItem>>, Spec002ApiError> {
    let sessions = state.db.list_sessions(None).await?;
    Ok(Json(derive_attention_items(&sessions)))
}
