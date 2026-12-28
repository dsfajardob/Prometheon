#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `POST /api/plugin-host` (D-093, `docs/PLUGINS.md` §7): the plugin's own door to the host.
//! It is the same for every plugin: a call names neither the plugin nor the project, its ticket
//! does.
//!
//! A ticket is minted for one call of a plugin's server (an action the user clicked, or a host
//! event) and ends with it, 600 s at most. It holds at least 128 random bits, lives in this
//! process's memory only (as its hash) and is written to no log, record or event. What it
//! allows follows the call it was made for (`flow_engine::plugin_host_rules::ticket_allows`);
//! every call is then held to the plugin being on for the project and to the grants the user
//! gave (C3's answers, a project's winning over the app's). A refusal is typed
//! ([`PluginHostRefusal`]) and the body is always a [`PluginHostAnswer`].

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use flow_contracts::{
    PluginHostAnswer, PluginHostCall, PluginHostGrant, PluginHostRefusal, PluginId, PluginRefusal,
    PluginRunBatchId, ProjectId,
};
use flow_engine::plugin_host_rules::{
    HostTicketCall, PLUGIN_HOST_TICKET_MAX_SECS, missing_grant, ticket_allows,
};
use serde_json::Value;

use crate::{
    error::Spec002ApiError,
    library_db::plugin_grants_view,
    plugin_host_routes::{OnHere, PluginScope, effective_for},
    plugin_proposals, plugin_run_batches,
    routes::AppState,
    secret_scan::detect_secret_pattern,
};

/// The project a plugin acts in, as a ticket or a user's route names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostCtx {
    pub plugin_id: PluginId,
    pub project_id: ProjectId,
    pub root: PathBuf,
}

/// One ticket, kept by its hash.
#[derive(Clone, Debug)]
struct Ticket {
    ctx: HostCtx,
    call: HostTicketCall,
    expires: Instant,
}

/// The path of the plugin's own door.
pub const PLUGIN_HOST_PATH: &str = "/api/plugin-host";

/// The host's memory for the plugin host API: the live tickets and the open batches.
#[derive(Default)]
pub struct PluginHost {
    tickets: Mutex<HashMap<[u8; 32], Ticket>>,
    pub(crate) batches: Mutex<HashMap<PluginRunBatchId, Arc<plugin_run_batches::LiveBatch>>>,
    /// Cancelled when the daemon stops: what waits on a batch lets go of the app's state.
    pub(crate) stop: tokio_util::sync::CancellationToken,
}

/// A minted ticket; it ends when this is dropped, with the call it was made for.
pub(crate) struct TicketGuard {
    host: Arc<PluginHost>,
    key: [u8; 32],
}

impl Drop for TicketGuard {
    fn drop(&mut self) {
        lock(&self.host.tickets).remove(&self.key);
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PluginHost {
    /// A new ticket for one call of `ctx`'s plugin, made for `call`, living `lifetime` at most
    /// (and never past [`PLUGIN_HOST_TICKET_MAX_SECS`]). The value goes only into the server's
    /// environment; the host keeps its hash.
    pub(crate) fn mint(
        self: &Arc<Self>,
        ctx: HostCtx,
        call: HostTicketCall,
        lifetime: Duration,
    ) -> (String, TicketGuard) {
        // Two v4 UUIDs: 244 random bits.
        let (a, b) = (uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let raw = format!("pht_{a}{b}");
        let key = *blake3::hash(raw.as_bytes()).as_bytes();
        let lifetime = lifetime.min(Duration::from_secs(PLUGIN_HOST_TICKET_MAX_SECS));
        let ticket = Ticket {
            ctx,
            call,
            expires: Instant::now() + lifetime,
        };
        let mut tickets = lock(&self.tickets);
        let now = Instant::now();
        tickets.retain(|_, t| t.expires > now);
        tickets.insert(key, ticket);
        drop(tickets);
        let guard = TicketGuard {
            host: Arc::clone(self),
            key,
        };
        (raw, guard)
    }

    fn redeem(&self, raw: &str) -> Option<Ticket> {
        let key = *blake3::hash(raw.as_bytes()).as_bytes();
        let tickets = lock(&self.tickets);
        tickets
            .get(&key)
            .filter(|t| t.expires > Instant::now())
            .cloned()
    }

    /// How many tickets are live (for tests).
    #[must_use]
    pub fn live_tickets(&self) -> usize {
        let now = Instant::now();
        lock(&self.tickets)
            .values()
            .filter(|t| t.expires > now)
            .count()
    }
}

/// `POST /api/plugin-host`, then the user's routes of batches and proposals.
pub fn plugin_host_api_router() -> Router<AppState> {
    Router::new()
        .route("/plugin-host", post(post_host))
        .merge(plugin_run_batches::router())
        .merge(plugin_proposals::router())
}

/// The HTTP status a refusal is answered with; the body says the rest.
pub(crate) const fn refusal_status(r: &PluginHostRefusal) -> StatusCode {
    match r {
        PluginHostRefusal::TicketRefused => StatusCode::UNAUTHORIZED,
        PluginHostRefusal::GrantMissing { .. } | PluginHostRefusal::WrongCaller => {
            StatusCode::FORBIDDEN
        }
        PluginHostRefusal::PluginNotEnabled
        | PluginHostRefusal::UnknownBatch
        | PluginHostRefusal::UnknownRun
        | PluginHostRefusal::UnknownTarget
        | PluginHostRefusal::UnknownProposal => StatusCode::NOT_FOUND,
        PluginHostRefusal::BatchOpen { .. }
        | PluginHostRefusal::BatchState { .. }
        | PluginHostRefusal::PreflightChanged { .. }
        | PluginHostRefusal::TargetChanged
        | PluginHostRefusal::TooManyPending
        | PluginHostRefusal::ProposalState { .. } => StatusCode::CONFLICT,
        PluginHostRefusal::Invalid { .. }
        | PluginHostRefusal::SecretFound { .. }
        | PluginHostRefusal::TooManyRuns { .. }
        | PluginHostRefusal::NotReserved { .. }
        | PluginHostRefusal::OverLimits { .. }
        | PluginHostRefusal::AgentNotRunnable { .. } => StatusCode::UNPROCESSABLE_ENTITY,
    }
}

/// A refusal as the one error envelope of the user's routes:
/// `plugin_refusal: { "code": "host", "refusal": { "code": … } }`.
pub(crate) fn host_refused(refusal: PluginHostRefusal) -> Spec002ApiError {
    let status = refusal_status(&refusal);
    let detail = match &refusal {
        PluginHostRefusal::Invalid { field, reason } => format!("{field}: {reason}"),
        PluginHostRefusal::SecretFound { field, pattern_id } => {
            format!("'{field}' looks like a credential ({pattern_id}).")
        }
        PluginHostRefusal::TargetChanged => {
            "The setting changed since; nothing was written.".to_owned()
        }
        PluginHostRefusal::PreflightChanged { .. } => {
            "The figures changed since they were shown; read the batch again.".to_owned()
        }
        PluginHostRefusal::TicketRefused
        | PluginHostRefusal::PluginNotEnabled
        | PluginHostRefusal::GrantMissing { .. }
        | PluginHostRefusal::WrongCaller
        | PluginHostRefusal::TooManyRuns { .. }
        | PluginHostRefusal::NotReserved { .. }
        | PluginHostRefusal::BatchOpen { .. }
        | PluginHostRefusal::UnknownBatch
        | PluginHostRefusal::BatchState { .. }
        | PluginHostRefusal::OverLimits { .. }
        | PluginHostRefusal::UnknownRun
        | PluginHostRefusal::AgentNotRunnable { .. }
        | PluginHostRefusal::UnknownTarget
        | PluginHostRefusal::TooManyPending
        | PluginHostRefusal::UnknownProposal
        | PluginHostRefusal::ProposalState { .. } => "The request was refused.".to_owned(),
    };
    let mut err = Spec002ApiError::new(status, detail, vec![]);
    err.0.plugin_refusal = Some(Box::new(PluginRefusal::Host { refusal }));
    err
}

/// `Invalid` naming `field`, with one sentence.
pub(crate) fn invalid(field: impl Into<String>, reason: impl Into<String>) -> PluginHostRefusal {
    PluginHostRefusal::Invalid {
        field: field.into(),
        reason: reason.into(),
    }
}

/// A refusal for an internal failure: the request cannot be answered now.
pub(crate) fn failed(field: &str, err: impl std::fmt::Display) -> PluginHostRefusal {
    tracing::warn!(error = %err, field, "a plugin host request failed");
    invalid(field, "The host could not answer this now; try again.")
}

/// `SecretFound` for `text` under `field`, when it looks like a credential.
pub(crate) fn secret_in(field: &str, text: &str) -> Result<(), PluginHostRefusal> {
    match detect_secret_pattern(text) {
        Some(pattern) => Err(PluginHostRefusal::SecretFound {
            field: field.to_owned(),
            pattern_id: pattern.to_owned(),
        }),
        None => Ok(()),
    }
}

/// The first credential-shaped text of `value` (a string, a key, or a key variable with a
/// value assigned), as `(field path, pattern id)` with the path below `field`.
pub(crate) fn first_secret(field: &str, value: &Value) -> Option<(String, String)> {
    match value {
        Value::String(s) => detect_secret_pattern(s).map(|p| (field.to_owned(), p.to_owned())),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, v)| first_secret(&format!("{field}[{i}]"), v)),
        Value::Object(map) => map.iter().find_map(|(k, v)| {
            let path = format!("{field}.{k}");
            let pair = v
                .as_str()
                .and_then(|s| detect_secret_pattern(&format!("{k}={s}")));
            detect_secret_pattern(k)
                .or(pair)
                .map(|p| (path.clone(), p.to_owned()))
                .or_else(|| first_secret(&path, v))
        }),
        Value::Null | Value::Bool(_) | Value::Number(_) => None,
    }
}

/// The plugin as it is on for the project now, with the grants that hold there; refused
/// `plugin_not_enabled` when it is not on.
pub(crate) async fn on_with_grants(
    st: &AppState,
    ctx: &HostCtx,
) -> Result<(OnHere, Vec<PluginHostGrant>), PluginHostRefusal> {
    let on = effective_for(
        &st.data_dir,
        PluginScope::Project(&ctx.root),
        ctx.plugin_id.as_str(),
    )
    .await
    .ok_or(PluginHostRefusal::PluginNotEnabled)?;
    let requested = flow_engine::requested_host_grants(&on.entry.manifest);
    let view = plugin_grants_view(requested, on.entry.record.as_ref(), Some(&ctx.project_id));
    Ok((on, view.effective))
}

/// The project `project_id` names, as a user's route reads it; 404 when it is not known.
pub(crate) async fn project_ctx(
    st: &AppState,
    plugin_id: &PluginId,
    project_id: &ProjectId,
) -> Result<HostCtx, Spec002ApiError> {
    let ws =
        st.db.get_workspace(project_id).await?.ok_or_else(|| {
            Spec002ApiError::not_found(format!("Project '{project_id}' not found"))
        })?;
    Ok(HostCtx {
        plugin_id: plugin_id.clone(),
        project_id: project_id.clone(),
        root: ws.root_path,
    })
}

/// The ticket of `headers` (`Authorization: Bearer …`).
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let token = value.strip_prefix("Bearer ")?.trim();
    (!token.is_empty()).then_some(token)
}

async fn post_host(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let answer = Box::pin(answer(&st, &headers, &body)).await;
    let status = match &answer {
        PluginHostAnswer::Refused(r) => refusal_status(r),
        PluginHostAnswer::Batch(_)
        | PluginHostAnswer::Batches(_)
        | PluginHostAnswer::Output(_)
        | PluginHostAnswer::Settings(_)
        | PluginHostAnswer::Proposal(_)
        | PluginHostAnswer::Proposals(_) => StatusCode::OK,
    };
    (status, Json(answer)).into_response()
}

/// The answer to one call: the ticket, what it allows, the plugin on, the grants, then the
/// method.
async fn answer(st: &AppState, headers: &HeaderMap, body: &[u8]) -> PluginHostAnswer {
    let ticket = bearer(headers).and_then(|raw| st.plugin_host.redeem(raw));
    let Some(ticket) = ticket else {
        return PluginHostAnswer::Refused(PluginHostRefusal::TicketRefused);
    };
    let call: PluginHostCall = match serde_json::from_slice(body) {
        Ok(call) => call,
        Err(err) => {
            let reason = format!("The call cannot be read: {err}");
            return PluginHostAnswer::Refused(invalid("call", reason));
        }
    };
    match Box::pin(dispatch(st, &ticket, call)).await {
        Ok(answer) => answer,
        Err(refusal) => PluginHostAnswer::Refused(refusal),
    }
}

async fn dispatch(
    st: &AppState,
    ticket: &Ticket,
    call: PluginHostCall,
) -> Result<PluginHostAnswer, PluginHostRefusal> {
    if !ticket_allows(&ticket.call, &call) {
        return Err(PluginHostRefusal::WrongCaller);
    }
    let ctx = &ticket.ctx;
    let (_on, holding) = on_with_grants(st, ctx).await?;
    if let Some(grant) = missing_grant(&call, &holding) {
        return Err(PluginHostRefusal::GrantMissing { grant });
    }
    Ok(match call {
        PluginHostCall::RunsRequest(request) => PluginHostAnswer::Batch(Box::new(
            plugin_run_batches::request(st, ctx, &holding, request).await?,
        )),
        PluginHostCall::RunsAdd(add) => PluginHostAnswer::Batch(Box::new(
            plugin_run_batches::add(st, ctx, &holding, add).await?,
        )),
        PluginHostCall::RunsGet { batch_id } => PluginHostAnswer::Batch(Box::new(
            plugin_run_batches::get_batch(st, ctx, &batch_id).await?,
        )),
        PluginHostCall::RunsList { group } => PluginHostAnswer::Batches(
            plugin_run_batches::list(st, ctx, group.as_deref(), false).await?,
        ),
        PluginHostCall::RunsOutput { batch_id, key } => {
            PluginHostAnswer::Output(plugin_run_batches::output(st, ctx, &batch_id, &key).await?)
        }
        PluginHostCall::RunsCancel { batch_id } => PluginHostAnswer::Batch(Box::new(
            plugin_run_batches::cancel(st, ctx, &batch_id, plugin_run_batches::Canceller::Plugin)
                .await?,
        )),
        PluginHostCall::DefinitionsSettings(query) => {
            PluginHostAnswer::Settings(plugin_proposals::settings(st, ctx, &query).await?)
        }
        PluginHostCall::DefinitionsPropose(request) => {
            PluginHostAnswer::Proposal(Box::new(plugin_proposals::propose(st, ctx, request).await?))
        }
        PluginHostCall::DefinitionsProposals { group } => {
            PluginHostAnswer::Proposals(plugin_proposals::list(st, ctx, group.as_deref()).await?)
        }
    })
}

/// Whether `root` is the folder `ctx` names (both canonical where they can be).
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    a == b || canon(a) == canon(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_ticket_has_enough_random_bits_and_ends_with_its_guard() {
        let host = Arc::new(PluginHost::default());
        let ctx = HostCtx {
            plugin_id: PluginId::new("p"),
            project_id: ProjectId::new("prj"),
            root: PathBuf::from("/w"),
        };
        let (raw, guard) = host.mint(ctx.clone(), HostTicketCall::Action, Duration::from_secs(5));
        // 64 hex digits of two v4 UUIDs (6 fixed version/variant bits each): 244 random bits.
        let digits = raw.trim_start_matches("pht_");
        assert_eq!(digits.len(), 64);
        let random_bits = u32::try_from(digits.len() * 4 - 12).unwrap_or(0);
        assert!(random_bits >= flow_contracts::PLUGIN_HOST_TICKET_MIN_BITS);
        assert!(host.redeem(&raw).is_some_and(|t| t.ctx == ctx));
        assert!(host.redeem("pht_other").is_none());
        drop(guard);
        assert!(host.redeem(&raw).is_none());
        let (expired, _guard) = host.mint(ctx, HostTicketCall::Settled, Duration::ZERO);
        assert!(host.redeem(&expired).is_none());
    }

    #[test]
    fn a_secret_is_found_under_its_path() {
        let value = json!({ "a": ["ok", { "OPENAI_API_KEY": "abcdefghijklmnop1234" }] });
        let found = first_secret("arguments", &value).map(|(f, _)| f);
        assert_eq!(found.as_deref(), Some("arguments.a[1].OPENAI_API_KEY"));
        assert_eq!(first_secret("arguments", &json!({ "text": "hello" })), None);
    }
}
