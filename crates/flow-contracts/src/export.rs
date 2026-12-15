use std::path::Path;

use specta::{Type, Types};
use specta_typescript::Typescript;
use specta_util::Remapper;

use crate::{
    AgentOverride, AgentSetting, ContextMode, DisabledNodeRef, FlowSettings, HarnessDefinitionFile, HarnessModelDef, ModelPrice, OverrideLayer, ProjectAgentOverride, ProjectSettingsFile, ResolvedAgent, SettingOrigin, StepGateDef,
    Actor, AgentToolCall, AgentToolName, AgentToolResult, CardWorktree, CheckCommandEvidence, CutRunReason, DeliverRequest, DeliveryId, DeliveryOutcome, DeliveryRecord, DiffFileStat, DiffFileStatus, DiffSummary, EventFilter, EventPayload, FindingSeverity, GateDecision, GateId, GateKind, GitIdentity, LimitKind, MergeCardRequest, MergeOutcome, NewEvent, OutputCheckContext, OutputCheckResult, OutputEvidence, OutputFinding, PauseReason, QuestionId, QuestionTarget, SessionBranch, SessionCommand, SessionEvent, StepId, StoredEvent, ToolCaller, ToolEndpoint,
    AgentInvocation, ConversationMode, EnvChanges, HarnessCapabilities, HarnessCommandLine,
    HarnessCommandOutput, HarnessCommandReport, HarnessDescriptor, HarnessId,
    HarnessReportSection, HarnessStreamEvent, LoginState, ReportFact, ReportMeter, ReportTone,
    StreamSource, UsageScope,
    AgentBackingKind, AgentCategory, AgentConfigFile, AgentConfigFileDocument, AgentId,
    AgentProfile, AgentRuntimeConfig, AgentUiMetadata, AgentUsageReference, ApiErrorEnvelope,
    ApiErrorResponse, AssetHandle, AssetKind, AttentionItem, AttentionKind, BaseFlowKind,
    Blake3Hash, BoardColumn, BreakReason, BrowseDirectoryResponse, CancelRunResponse, CardId,
    CardSize, CatalogModel, CliProviderId, CommitAuthorMode, ComposedPromptPart,
    ComposedSystemPrompt, CopySpecToProjectRequest, CopySpecToProjectResponse,
    CreateAgentProfileRequest, CreateDirectoryRequest, CreateProjectRequest,
    CreateProjectSpecRequest, CreateSessionCardRequest, CreateSessionRequest,
    CreateSessionTurnInput, DataPredicate, DeliveryPolicy, DetectedProvider, EdgeInteraction,
    EdgeKind, EffortLevel, ExecuteHarnessCommandRequest, ExecuteHarnessCommandResponse,
    ExecutionContext, FieldValidationError, FlowAgentBindingDef, FlowConfigFile,
    FlowConfigFileDocument, FlowConnectionDef, FlowEdge, FlowEndpointNodeDef, FlowGateRole,
    FlowGraph, FlowGraphUiMeta, FlowId, FlowInputBindingDef, FlowInputMediaKind,
    FlowLoopBindingDef, FlowNode, FlowNodeUiMeta, FlowRoleSlot, FlowRoundDef, FlowSummary,
    FlowTemplate, FlowTemplateId, FlowTurnDef, FlowValue, FolderAccessMode, FsDirectoryEntry,
    FsShortcut,
    GitSnapshot, HarnessClassDescriptor, HarnessCommandSpec, InvocationBudgets, LinkedFolder,
    LinkedFolderInput, LogStream, LoopPolicy, NodeExecutionSnapshot, NodeId, NodeKind,
    NodePosition, NodeRunStatus, OutputContract, OutputKind, PlanQuotaWindow, PortDataType,
    PortDirection, PortId, PortSpec, Project, ProjectFlowBinding, ProjectFlowView, ProjectId,
    ProjectSpecDetail, ProjectSpecStatus, ProjectSpecSummary, ProjectSpecVersion,
    PromptPartOrigin, QuotaStatus, RunDetailsResponse, RunEvent, RunId, RunSingleAgentFlowRequest,
    RunStatus, RunSummary, Session, SessionAssetRecord, SessionCard, SessionId, SessionStatus,
    SessionTemplateConfigFile, SessionTemplateDocument, SessionTemplateTurnDef,
    SessionTimelineSpan, SessionTurn, SlotReadiness, SpecId, StartRunResponse, StructuredCardDraft,
    SyncTurnCardsRequest, TimelineSpanKind,
    TokenUsage, ToolPermissions, TurnActivityItem, TurnAgentExecution, TurnConversationItem,
    TurnId, TurnOutputRecord, TurnOutputRequirement, TurnOutputSpec, TurnStatus,
    UpdateAgentProfileRequest, UpdateFlowBindingRequest, UpdateProjectRequest,
    UpdateProjectSpecRequest, UpdateSessionCardRequest, UpdateSessionRequest,
    UpdateSessionTurnRequest, ValidationError,
};

#[must_use]
pub fn collect_types() -> Types {
    Types::default()
        .register::<FlowId>()
        .register::<NodeId>()
        .register::<PortId>()
        .register::<RunId>()
        .register::<Blake3Hash>()
        .register::<PortDataType>()
        .register::<EdgeKind>()
        .register::<AssetKind>()
        .register::<AssetHandle>()
        .register::<GitSnapshot>()
        .register::<TokenUsage>()
        .register::<QuotaStatus>()
        .register::<ExecutionContext>()
        .register::<DataPredicate>()
        .register::<LoopPolicy>()
        .register::<BreakReason>()
        .register::<FlowValue>()
        .register::<NodeKind>()
        .register::<PortDirection>()
        .register::<PortSpec>()
        .register::<NodePosition>()
        .register::<FlowNode>()
        .register::<FlowEdge>()
        .register::<FlowGraph>()
        .register::<FlowSummary>()
        .register::<ValidationError>()
        .register::<RunStatus>()
        .register::<NodeRunStatus>()
        .register::<LogStream>()
        .register::<NodeExecutionSnapshot>()
        .register::<RunSummary>()
        .register::<StartRunResponse>()
        .register::<CancelRunResponse>()
        .register::<RunDetailsResponse>()
        .register::<RunEvent>()
        .register::<ApiErrorResponse>()
        // SPEC-002: Projects, Base Flows & Agent Profiles
        .register::<ProjectId>()
        .register::<FlowTemplateId>()
        .register::<AgentId>()
        .register::<SpecId>()
        .register::<FolderAccessMode>()
        .register::<LinkedFolder>()
        .register::<Project>()
        .register::<ProjectSpecStatus>()
        .register::<ProjectSpecSummary>()
        .register::<ProjectSpecVersion>()
        .register::<BaseFlowKind>()
        .register::<FlowRoleSlot>()
        .register::<FlowTemplate>()
        .register::<ProjectFlowBinding>()
        .register::<CliProviderId>()
        .register::<EffortLevel>()
        .register::<CatalogModel>()
        .register::<DetectedProvider>()
        .register::<ToolPermissions>()
        .register::<OutputKind>()
        .register::<OutputContract>()
        .register::<InvocationBudgets>()
        .register::<AgentRuntimeConfig>()
        .register::<AgentProfile>()
        .register::<FieldValidationError>()
        .register::<ApiErrorEnvelope>()
        .register::<LinkedFolderInput>()
        .register::<CreateProjectRequest>()
        .register::<UpdateProjectRequest>()
        .register::<CreateProjectSpecRequest>()
        .register::<UpdateProjectSpecRequest>()
        .register::<ProjectSpecDetail>()
        .register::<CopySpecToProjectRequest>()
        .register::<CopySpecToProjectResponse>()
        .register::<SlotReadiness>()
        .register::<ProjectFlowView>()
        .register::<UpdateFlowBindingRequest>()
        .register::<RunSingleAgentFlowRequest>()
        .register::<CreateAgentProfileRequest>()
        .register::<UpdateAgentProfileRequest>()
        .register::<PromptPartOrigin>()
        .register::<ComposedPromptPart>()
        .register::<ComposedSystemPrompt>()
        .register::<AgentUsageReference>()
        // SPEC-003: Agent Categories, Folder Browser, Personalized Turns & Sessions
        .register::<AgentCategory>()
        .register::<PlanQuotaWindow>()
        .register::<AgentUiMetadata>()
        .register::<FsShortcut>()
        .register::<FsDirectoryEntry>()
        .register::<BrowseDirectoryResponse>()
        .register::<CreateDirectoryRequest>()
        .register::<SessionId>()
        .register::<TurnId>()
        .register::<CardId>()
        .register::<SessionStatus>()
        .register::<DeliveryPolicy>()
        .register::<CommitAuthorMode>()
        .register::<TurnStatus>()
        .register::<TurnOutputRequirement>()
        .register::<TurnOutputSpec>()
        .register::<TurnOutputRecord>()
        .register::<TurnConversationItem>()
        .register::<TurnActivityItem>()
        .register::<TurnAgentExecution>()
        .register::<SessionTurn>()
        .register::<BoardColumn>()
        .register::<CardSize>()
        .register::<SessionCard>()
        .register::<TimelineSpanKind>()
        .register::<SessionTimelineSpan>()
        .register::<SessionAssetRecord>()
        .register::<Session>()
        .register::<AttentionKind>()
        .register::<AttentionItem>()
        .register::<CreateSessionTurnInput>()
        .register::<CreateSessionRequest>()
        .register::<UpdateSessionRequest>()
        .register::<UpdateSessionTurnRequest>()
        .register::<CreateSessionCardRequest>()
        .register::<UpdateSessionCardRequest>()
        // SPEC-004: CLI Harness Classes, Config Files, Personalized Commands & Turn-Aware Flows
        .register::<AgentBackingKind>()
        .register::<HarnessCommandSpec>()
        .register::<HarnessClassDescriptor>()
        .register::<HarnessId>()
        .register::<HarnessCapabilities>()
        .register::<HarnessDescriptor>()
        .register::<ConversationMode>()
        .register::<AgentInvocation>()
        .register::<HarnessCommandLine>()
        .register::<EnvChanges>()
        .register::<StreamSource>()
        .register::<UsageScope>()
        .register::<HarnessStreamEvent>()
        .register::<HarnessCommandOutput>()
        .register::<LoginState>()
        .register::<ReportTone>()
        .register::<ReportFact>()
        .register::<ReportMeter>()
        .register::<HarnessReportSection>()
        .register::<HarnessCommandReport>()
        .register::<ModelPrice>()
        .register::<HarnessModelDef>()
        .register::<HarnessDefinitionFile>()
        .register::<StepGateDef>()
        .register::<FlowSettings>()
        .register::<OverrideLayer>()
        .register::<ContextMode>()
        .register::<AgentSetting>()
        .register::<AgentOverride>()
        .register::<SettingOrigin>()
        .register::<ResolvedAgent>()
        .register::<ProjectAgentOverride>()
        .register::<DisabledNodeRef>()
        .register::<ProjectSettingsFile>()
        .register::<StepId>()
        .register::<GateId>()
        .register::<QuestionId>()
        .register::<DeliveryId>()
        .register::<Actor>()
        .register::<GateKind>()
        .register::<GateDecision>()
        .register::<PauseReason>()
        .register::<CutRunReason>()
        .register::<LimitKind>()
        .register::<QuestionTarget>()
        .register::<FindingSeverity>()
        .register::<OutputFinding>()
        .register::<CheckCommandEvidence>()
        .register::<OutputEvidence>()
        .register::<OutputCheckContext>()
        .register::<OutputCheckResult>()
        .register::<DeliveryOutcome>()
        .register::<SessionEvent>()
        .register::<SessionCommand>()
        .register::<EventPayload>()
        .register::<NewEvent>()
        .register::<StoredEvent>()
        .register::<EventFilter>()
        .register::<GitIdentity>()
        .register::<SessionBranch>()
        .register::<CardWorktree>()
        .register::<DiffFileStatus>()
        .register::<DiffFileStat>()
        .register::<DiffSummary>()
        .register::<MergeCardRequest>()
        .register::<MergeOutcome>()
        .register::<DeliverRequest>()
        .register::<DeliveryRecord>()
        .register::<AgentToolName>()
        .register::<AgentToolCall>()
        .register::<AgentToolResult>()
        .register::<ToolCaller>()
        .register::<ToolEndpoint>()
        .register::<ExecuteHarnessCommandRequest>()
        .register::<ExecuteHarnessCommandResponse>()
        .register::<AgentConfigFile>()
        .register::<AgentConfigFileDocument>()
        .register::<EdgeInteraction>()
        .register::<FlowInputMediaKind>()
        .register::<FlowGateRole>()
        .register::<FlowNodeUiMeta>()
        .register::<FlowTurnDef>()
        .register::<FlowRoundDef>()
        .register::<FlowGraphUiMeta>()
        .register::<FlowEndpointNodeDef>()
        .register::<FlowInputBindingDef>()
        .register::<FlowAgentBindingDef>()
        .register::<FlowLoopBindingDef>()
        .register::<FlowConnectionDef>()
        .register::<FlowConfigFile>()
        .register::<FlowConfigFileDocument>()
        // SPEC-006: Declarative Session Templates & Structured PM Card Sync
        .register::<SessionTemplateTurnDef>()
        .register::<SessionTemplateConfigFile>()
        .register::<SessionTemplateDocument>()
        .register::<StructuredCardDraft>()
        .register::<SyncTurnCardsRequest>()
}

/// Renders the TypeScript contract definitions as a deterministic string.
pub fn render_typescript() -> Result<String, String> {
    let types = Remapper::new()
        .rule(
            <serde_json::Number as Type>::definition(&mut Types::default()),
            <specta_typescript::Number as Type>::definition(&mut Types::default()),
        )
        .remap_types(collect_types());
    let ts = Typescript::default().header(
        "// This file is auto-generated by flow-contracts (specta). Do not edit manually.\n",
    );
    ts.export(&types, specta_serde::Format)
        .map_err(|err| format!("specta export failed: {err}"))
}

/// Exports the TypeScript bindings to `output_path`.
pub fn export_typescript_to(output_path: &Path) -> Result<(), String> {
    let rendered = render_typescript()?;
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create directory {}: {err}", parent.display()))?;
    }
    std::fs::write(output_path, rendered)
        .map_err(|err| format!("failed to write {}: {err}", output_path.display()))
}
