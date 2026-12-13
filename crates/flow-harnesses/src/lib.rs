#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Headless CLI harness runner, process-tree cleanup, and 30 Hz telemetry parser (Phase B3).

#[forbid(unsafe_code)]
pub mod coalescer;
#[forbid(unsafe_code)]
pub mod parser;
pub mod platform;
#[forbid(unsafe_code)]
pub mod runner;

pub use coalescer::{CoalescedLogFrame, LOG_COALESCE_INTERVAL_MS, spawn_log_coalescer};
pub use parser::{ParsedLine, merge_quota_status, parse_telemetry_line, render_template};
pub use platform::{
    ProcessTreeGuard, configure_process_group, is_process_alive, terminate_process_tree,
};
pub use runner::{DEFAULT_GRACE_PERIOD_MS, HarnessError, HeadlessHarnessAdapter};
