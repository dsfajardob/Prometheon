//! The Prompt Lab host module (FTR-LAB, plugin `prompt-lab`): dormant until a plugin naming
//! `prompt_lab` is on. It offers no tool and no session hook, and starts nothing by itself: an
//! experiment runs only when the user confirms its preflight through its routes (D-088), and
//! Emergency Stop ends every running one. Its records live in its own
//! file in the plugin's data folder of the chosen workspace ([`store::LabStore`]).

mod routes;
pub mod runner;
pub mod store;

use async_trait::async_trait;
use axum::Router;
use flow_contracts::{PluginHostModuleId, traits::PluginHostModule};

use crate::routes::AppState;

pub const MODULE_ID: &str = "prompt_lab";

pub struct PromptLabModule;

#[async_trait]
impl PluginHostModule for PromptLabModule {
    type Routes = Router<AppState>;

    fn module_id(&self) -> PluginHostModuleId {
        PluginHostModuleId::new(MODULE_ID)
    }

    fn router(&self) -> Router<AppState> {
        routes::router()
    }
}
