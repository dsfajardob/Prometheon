//! A host module for tests only (feature `test-support`, which production never enables): one
//! read-only record route, one echo tool and a session hook that counts its calls.

use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use axum::{
    Extension, Router,
    extract::Path,
    response::{IntoResponse, Response},
    routing::get,
};
use flow_contracts::{
    ContractResult, PluginHostModuleId, SessionId,
    traits::{HostModuleScope, HostModuleToolSpec, PluginHostModule},
};
use serde_json::{Value, json};

use super::read_record;
use crate::routes::AppState;

pub const MODULE_ID: &str = "test-records";
pub const TOOL: &str = "test_records_echo";
/// How many times a route handler of the module ran.
pub static HANDLER_CALLS: AtomicUsize = AtomicUsize::new(0);
/// The sessions the hook was called for, in order.
pub static ENDED_SESSIONS: Mutex<Vec<SessionId>> = Mutex::new(Vec::new());

pub struct TestRecordsModule;

async fn get_record(
    Extension(scope): Extension<HostModuleScope>,
    Path(rel): Path<String>,
) -> Response {
    HANDLER_CALLS.fetch_add(1, Ordering::SeqCst);
    match read_record(&scope, &rel).await {
        Ok(Some(bytes)) => bytes.into_response(),
        Ok(None) => crate::error::Spec002ApiError::not_found("No such record").into_response(),
        Err(err) => err.into_response(),
    }
}

#[async_trait]
impl PluginHostModule for TestRecordsModule {
    type Routes = Router<AppState>;

    fn module_id(&self) -> PluginHostModuleId {
        PluginHostModuleId::new(MODULE_ID)
    }

    fn router(&self) -> Router<AppState> {
        Router::new().route("/records/{*rel}", get(get_record))
    }

    fn tool_specs(&self) -> Vec<HostModuleToolSpec> {
        vec![HostModuleToolSpec {
            name: TOOL.to_owned(),
            description: "Echoes its arguments.".to_owned(),
            input_schema: json!({ "type": "object" }),
        }]
    }

    async fn call_tool(
        &self,
        scope: &HostModuleScope,
        _name: &str,
        args: Value,
    ) -> ContractResult<Value> {
        Ok(json!({ "plugin_id": scope.plugin_id, "args": args }))
    }

    async fn on_session_ended(
        &self,
        _scope: &HostModuleScope,
        session: &SessionId,
    ) -> ContractResult<()> {
        let mut ended = ENDED_SESSIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ended.push(session.clone());
        Ok(())
    }
}
