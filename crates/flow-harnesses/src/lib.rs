#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Headless CLI harness runner, process-tree cleanup, and 30 Hz telemetry parser (Phase B3).

#[forbid(unsafe_code)]
pub mod classes;
#[forbid(unsafe_code)]
pub mod coalescer;
#[forbid(unsafe_code)]
pub mod command_runner;
#[forbid(unsafe_code)]
pub mod parser;
pub mod platform;
pub mod provider_detect;
#[forbid(unsafe_code)]
pub mod registry;
#[forbid(unsafe_code)]
pub mod runner;

pub use classes::{
    AntigravityHarness, ClaudeCodeHarness, CodexHarness, HermesHarness, OpenCodeHarness, PiHarness,
    preview_invocation,
};
pub use command_runner::{
    DEFAULT_COMMAND_TIMEOUT, MAX_COMMAND_STREAM_BYTES, RunHarnessCommandError,
    build_command_report, run_harness_command,
};
pub use registry::{
    DefaultHarnessRegistry, find_harness_by_binary, harness_commands_to_specs, known_harness_ids,
};

pub use coalescer::{CoalescedLogFrame, LOG_COALESCE_INTERVAL_MS, spawn_log_coalescer};
pub use parser::merge_quota_status;
pub use platform::{
    ProcessTreeGuard, configure_process_group, is_process_alive, terminate_process_tree,
};
pub use provider_detect::{
    DEFAULT_CACHE_TTL, DEFAULT_CACHE_TTL_SECS, DEFAULT_PROBE_TIMEOUT, DEFAULT_PROBE_TIMEOUT_MS,
    HostCliProviderDetector, extract_version_line,
};
pub use runner::{DEFAULT_GRACE_PERIOD_MS, HarnessError, HeadlessHarnessAdapter};
