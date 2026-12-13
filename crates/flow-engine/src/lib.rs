#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Flow graph validator, pure loop-breaker evaluator, and actor-driven async
//! cyclic execution engine.

pub mod coordinator;
pub mod loop_eval;
pub mod validator;

pub use coordinator::{
    CoordinatorConfig, CoordinatorServices, EngineError, FlowCoordinator, NoopEventSink,
    RunExecutionReport,
};
pub use loop_eval::evaluate_loop_break;
pub use validator::validate_flow;
