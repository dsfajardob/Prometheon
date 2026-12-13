use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    AgentId, AssetHandle, AssetKind, Blake3Hash, CliProviderId, DetectedProvider, EffortLevel,
    ExecuteHarnessCommandResponse, FlowConfigFile, FlowGraph, FlowNode, FlowValue, GitSnapshot,
    HarnessClassDescriptor, HarnessCommandSpec, NodeId, PortId, QuotaStatus, RawLogChunk,
    RunEvent, RunId, TokenUsage,
};

#[derive(Debug, Error)]
pub enum ContractError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("git operation failed: {0}")]
    Git(String),
    #[error("CAS error: {0}")]
    Cas(String),
    #[error("harness execution failed: {0}")]
    Harness(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("execution cancelled")]
    Cancelled,
    #[error("{0}")]
    Other(String),
}

pub type ContractResult<T> = Result<T, ContractError>;

#[async_trait]
pub trait WorktreeDriver: Send + Sync {
    async fn acquire(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base: &GitSnapshot,
        exclusive_handoff: bool,
    ) -> ContractResult<PathBuf>;

    async fn checkpoint(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<GitSnapshot>;

    async fn rollback(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<()>;

    async fn release(&self, run_id: &RunId, node_id: &NodeId) -> ContractResult<()>;

    async fn prune_expired_leases(&self) -> ContractResult<()>;
}

#[async_trait]
pub trait AssetStore: Send + Sync {
    async fn put_file(
        &self,
        path: &Path,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle>;

    async fn put_bytes(
        &self,
        bytes: &[u8],
        filename: &str,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle>;

    async fn open_read(&self, hash: &Blake3Hash) -> ContractResult<tokio::fs::File>;

    fn blob_path(&self, hash: &Blake3Hash) -> ContractResult<PathBuf>;

    async fn materialize(&self, hash: &Blake3Hash, dest_path: &Path) -> ContractResult<()>;
}

#[derive(Clone, Debug)]
pub struct HarnessRequest {
    pub run_id: RunId,
    pub node_id: NodeId,
    pub iteration: u32,
    pub cli_bin: String,
    pub args_template: Vec<String>,
    pub prompt_template: String,
    pub output_globs: Vec<String>,
    pub workdir: PathBuf,
    pub scratch_dir: PathBuf,
    pub log_file: PathBuf,
    pub inputs: BTreeMap<PortId, FlowValue>,
    pub env_overrides: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct HarnessOutcome {
    pub exit_code: i32,
    pub token_usage: TokenUsage,
    pub quota_status: QuotaStatus,
    pub stdout_json: Option<serde_json::Value>,
    pub stdout_text: String,
    pub captured_files: Vec<PathBuf>,
}

#[async_trait]
pub trait HarnessAdapter: Send + Sync {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome>;
}

#[derive(Clone, Debug)]
pub struct NodeExecutionRequest {
    pub run_id: RunId,
    pub node: FlowNode,
    pub iteration: u32,
    pub inputs: BTreeMap<PortId, FlowValue>,
    pub cancel: CancellationToken,
}

#[derive(Clone, Debug)]
pub struct NodeExecutionResult {
    pub outputs: BTreeMap<PortId, FlowValue>,
    pub token_usage: TokenUsage,
    pub quota_status: QuotaStatus,
    pub log_asset: Option<AssetHandle>,
    pub worktree_path: Option<PathBuf>,
    pub checkpoint_ref: Option<String>,
}

#[async_trait]
pub trait NodeExecutor: Send + Sync {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult>;
}

#[async_trait]
pub trait RunEventSink: Send + Sync {
    async fn emit(&self, event: RunEvent);
}

#[async_trait]
pub trait CliProviderDetector: Send + Sync {
    async fn detect_providers(&self, force_refresh: bool) -> Vec<DetectedProvider>;
}

/// Unified backend interface implemented by each concrete CLI harness class
/// (`AntigravityHarness`, `ClaudeCodeHarness`, `CodexHarness`, `PiHarness`,
/// `OpenCodeHarness`, `HermesHarness`) and referenced by declarative agent config files.
#[async_trait]
pub trait CliHarnessBackend: Send + Sync {
    fn provider_id(&self) -> CliProviderId;

    fn class_name(&self) -> &'static str;

    fn display_name(&self) -> &'static str;

    fn binary_name(&self) -> &'static str;

    fn capabilities(&self) -> Vec<String>;

    fn supported_commands(&self) -> Vec<HarnessCommandSpec>;

    fn descriptor(&self) -> HarnessClassDescriptor {
        HarnessClassDescriptor {
            provider: self.provider_id(),
            class_name: self.class_name().to_owned(),
            display_name: self.display_name().to_owned(),
            binary_name: self.binary_name().to_owned(),
            capabilities: self.capabilities(),
            commands: self.supported_commands(),
        }
    }

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortLevel>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        capabilities: &[String],
    ) -> Vec<String>;

    async fn execute_personalized_command(
        &self,
        agent_id: &AgentId,
        command: &str,
        extra_args: Option<&str>,
        resolved_binary: Option<&Path>,
    ) -> ContractResult<ExecuteHarnessCommandResponse>;
}

/// Pure-code flow engine interface separating flow compilation/execution functionality
/// (concrete engine classes and pure methods) from declarative `FlowConfigFile` definitions.
pub trait FlowEngineBackend: Send + Sync {
    fn class_name(&self) -> &'static str;

    fn ensure_start_and_end_nodes(&self, graph: &mut FlowGraph);

    fn extract_config_file(&self, graph: &FlowGraph, is_template: bool) -> FlowConfigFile;

    fn compile_config_to_graph(&self, config: &FlowConfigFile) -> ContractResult<FlowGraph>;
}
