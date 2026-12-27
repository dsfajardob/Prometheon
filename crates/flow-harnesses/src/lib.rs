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
mod codex_session;
#[forbid(unsafe_code)]
pub mod command_runner;
#[forbid(unsafe_code)]
pub mod custom_program_runner;
#[forbid(unsafe_code)]
pub mod parser;
pub mod platform;
#[forbid(unsafe_code)]
pub mod plugin_tool_runner;
mod process_watch; // `#![forbid(unsafe_code)]` at its top
pub mod provider_detect;
#[forbid(unsafe_code)]
pub mod registry;
#[forbid(unsafe_code)]
pub mod runner;
#[forbid(unsafe_code)]
pub mod tool_transport;

pub use classes::{
    AntigravityHarness, ClaudeCodeHarness, CodexHarness, HermesHarness, OpenCodeHarness, PiHarness,
    drop_mcp_server, preview_invocation,
};
pub use command_runner::{
    DEFAULT_COMMAND_TIMEOUT, MAX_COMMAND_STREAM_BYTES, RunHarnessCommandError,
    build_command_report, run_harness_command,
};
pub use custom_program_runner::{
    CustomInvocationKind, CustomProgramError, CustomProgramPaths, CustomProgramPrepareReport,
    CustomProgramRawOutcome, CustomProgramRequest, CustomProgramRunner, CustomProgramStdinPayload,
    DEFAULT_PREPARE_TIMEOUT, FACTORY_AGENT_PY, MAX_CUSTOM_PROGRAM_STREAM_BYTES,
    has_pep723_script_metadata, is_os_baseline_env, os_baseline_env_names, prepare_custom_program,
};
pub use registry::{
    DefaultHarnessRegistry, find_harness_by_binary, harness_commands_to_specs, known_harness_ids,
};

pub use coalescer::{CoalescedLogFrame, LOG_COALESCE_INTERVAL_MS, spawn_log_coalescer};
pub use parser::merge_quota_status;
pub use platform::{
    ProcessTreeGuard, configure_process_group,
    fake::{FakePlatformCalls, FakePlatformServices},
    inspect_process_identity, is_process_alive, native_platform_services, platform_data_dir,
    terminate_process_group, terminate_process_tree,
};
pub use plugin_tool_runner::{
    DEFAULT_PLUGIN_CALL_TIMEOUT, MAX_PLUGIN_CALL_TIMEOUT, MAX_PLUGIN_OUTPUT_BYTES,
    PluginCallLimits, PluginServerSpec, list_plugin_tools, run_plugin_tool,
};
pub use provider_detect::{
    DEFAULT_PROBE_TIMEOUT, DEFAULT_PROBE_TIMEOUT_MS, HostCliProviderDetector, extract_version_line,
};
pub use runner::{DEFAULT_GRACE_PERIOD_MS, HarnessError, HeadlessHarnessAdapter};
