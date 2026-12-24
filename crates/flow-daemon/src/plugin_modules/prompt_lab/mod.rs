//! The Prompt Lab host module (FTR-LAB, plugin `prompt-lab`): dormant until a plugin naming
//! `prompt_lab` is on. It offers no tool and no session hook, and starts nothing by itself: an
//! experiment or a review runs only when the user confirms its preflight (D-088), a proposal
//! changes a definition only when the user accepts it (`proposal_routes`), and
//! Emergency Stop ends every running one. A running experiment holds its plugin (no uninstall while
//! it runs) and stops before its next step once the plugin is off; its Cancel route stays open
//! for it after that. Its records live in its own file in the plugin's data folder of the chosen
//! workspace ([`store::LabStore`]).

mod proposal_routes;
pub mod proposals;
pub mod review_runner;
mod routes;
pub mod runner;
pub mod store;

use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use flow_contracts::{PluginHostModuleId, traits::PluginHostModule};

use crate::routes::AppState;

pub const MODULE_ID: &str = "prompt_lab";

/// The module, with the experiments this daemon is running (shared by its gated routes and its
/// stop route).
#[derive(Default)]
pub struct PromptLabModule {
    labs: Arc<routes::Labs>,
    reviews: Arc<review_runner::Reviews>,
}

#[async_trait]
impl PluginHostModule for PromptLabModule {
    type Routes = Router<AppState>;

    fn module_id(&self) -> PluginHostModuleId {
        PluginHostModuleId::new(MODULE_ID)
    }

    fn router(&self) -> Router<AppState> {
        let reviews = review_runner::router(Arc::clone(&self.labs), Arc::clone(&self.reviews));
        routes::router(Arc::clone(&self.labs))
            .merge(reviews)
            .merge(proposal_routes::router())
    }

    fn stop_router(&self) -> Option<Router<AppState>> {
        Some(routes::stop_router(Arc::clone(&self.labs)))
    }
}
