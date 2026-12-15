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
pub mod parser;
pub mod platform;
pub mod provider_detect;
#[forbid(unsafe_code)]
pub mod runner;

pub use classes::{
    AntigravityHarness, ClaudeCodeHarness, CodexHarness, HermesHarness, OpenCodeHarness, PiHarness,
    all_harness_backends, all_harness_descriptors, harness_backend_for,
};

pub use coalescer::{CoalescedLogFrame, LOG_COALESCE_INTERVAL_MS, spawn_log_coalescer};
pub use parser::{ParsedLine, merge_quota_status, parse_telemetry_line, render_template};
pub use platform::{
    ProcessTreeGuard, configure_process_group, is_process_alive, terminate_process_tree,
};
pub use provider_detect::{
    DEFAULT_CACHE_TTL, DEFAULT_CACHE_TTL_SECS, DEFAULT_PROBE_TIMEOUT, DEFAULT_PROBE_TIMEOUT_MS,
    HostCliProviderDetector, extract_version_line,
};
pub use runner::{
    DEFAULT_GRACE_PERIOD_MS, HarnessError, HarnessInvocationRequest, HeadlessHarnessAdapter,
};
