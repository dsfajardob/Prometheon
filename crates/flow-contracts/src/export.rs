use std::path::Path;

use specta::{Type, Types};
use specta_typescript::Typescript;
use specta_util::Remapper;

use crate::{
    Actor, AgentBackingKind, AgentCardMove, AgentCategory, AgentConfigFile,
    AgentConfigFileDocument, AgentId, AgentInvocation, AgentLevelInfo, AgentLevelTier,
    AgentNotRunnableReason, AgentOverride, AgentPerformanceCardPayload, AgentPerformanceRecord,
    AgentProfile, AgentRuntimeConfig, AgentToolCall, AgentToolName, AgentToolResult,
    AgentUiMetadata, AgentUsageReference, ApiErrorEnvelope, ApiErrorResponse, ArtifactFilter,
    ArtifactRecord, ArtifactType, AssetHandle, AssetKind, AttentionItem, AttentionKind, Blake3Hash,
    BoardColumn, BreakReason, BrowseDirectoryResponse, BuilderChat, BuilderChatId,
    BuilderConflictChoice, BuilderDraft, BuilderDraftAgent, BuilderDraftFlow, BuilderDraftId,
    BuilderDraftSnapshot, BuilderDraftStep, BuilderElementRationale, BuilderMessage,
    BuilderMessageId, BuilderMessageRole, BuilderPermissionKind, BuilderProposedPermission,
    BuilderSaveConflict, BuilderSavePreview, BuilderSaveRequest, BuilderSaveResponse,
    BuilderStepId, BuilderToolCallSummary, CancelRunResponse, CardId, CardSize, CardWorktree,
    CheckCommandEvidence, CheckDirectoryRequest, CheckDirectoryResponse, CodeLanguage,
    CodeNodeStdinPayload, CodeNodeTestRunRequest, CodeNodeTestRunResponse, CommitAuthorMode,
    ComposedPromptBundle, ComposedPromptPart, ComposedSystemPrompt, ConcurrencyConflictPayload,
    ContextMode, ConversationMode, CopySessionDocsRequest, CopySessionDocsResponse,
    CopySpecToProjectRequest, CopySpecToProjectResponse, CreateAgentProfileRequest,
    CreateDirectoryRequest, CreateProjectRequest, CreateProjectSpecRequest,
    CreateSessionCardRequest, CreateSessionRequest, CreateSessionTurnInput, CutRunReason,
    DataPredicate, DeliverRequest, DeliverResponse, DeliveryId, DeliveryOutcome, DeliveryPolicy,
    DeliveryRecord, DiffFileStat, DiffFileStatus, DiffSummary, DisabledImpactSeverity,
    DisabledNodeEffect, DisabledNodeRef, EdgeInteraction, EdgeKind, EffortId, EntityVersionDetail,
    EntityVersionSummary, EnvChanges, EventFilter, EventPayload, ExecutionContext,
    ExportSecretWarning, FieldProvenance, FieldValidationError, FindingSeverity,
    FlowAgentBindingDef, FlowCodeBindingDef, FlowConfigFile, FlowConfigFileDocument,
    FlowConnectionDef, FlowEdge, FlowEndpointNodeDef, FlowGateRole, FlowGraph, FlowGraphUiMeta,
    FlowId, FlowInputBindingDef, FlowInputMediaKind, FlowLoopBindingDef, FlowNode,
    FlowNodeTurnTask, FlowNodeUiMeta, FlowOverviewResponse, FlowOverviewTurnSummary, FlowRoleSlot,
    FlowRoundDef, FlowRouterBindingDef, FlowSettings, FlowSlotEdge, FlowSlotLoopBack, FlowSummary,
    FlowTalkLineDef, FlowTemplate, FlowTemplateId, FlowTurnDef, FlowValue, FolderAccessMode,
    FolderDeliveryResult, FolderLinkStatus, FolderPreflightCategory, FolderPreflightCheck,
    FolderPreflightReport, FolderPreflightStatus, FsDirectoryEntry, FsShortcut, GateDecision,
    GateDecisionRecord, GateId, GateKind, GitIdentity, GitInitPreview, GitSnapshot, HandoffMode,
    HarnessCapabilities, HarnessCommandDef, HarnessCommandLine, HarnessCommandOutput,
    HarnessCommandReport, HarnessCommandSpec, HarnessDefinitionFile, HarnessDescriptor,
    HarnessDetection, HarnessId, HarnessModelDef, HarnessOverview, HarnessReportSection,
    HarnessStreamEvent, ImportFlowResponse, ImportProjectSpecRequest, ImportQuarantineReport,
    InstantiateTemplateRequest, InstantiateTemplateResponse, InvocationBudgets, InvocationPreview,
    InvocationPreviewRequest, LimitKind, LinkedFolder, LinkedFolderInput, LogStream, LoginState,
    LoopPolicy, McpServerSpec, MergeCardRequest, MergeOutcome, ModelPrice, NodeExecutionSnapshot,
    NodeId, NodeKind, NodePosition, NodeRunStatus, OpenGate, OutputCheckContext, OutputCheckResult,
    OutputContract, OutputEvidence, OutputFinding, OutputKind, OverrideLayer, PauseReason,
    PlanQuotaWindow, PortDataType, PortDirection, PortId, PortSpec, PredictDisabledEffectsRequest,
    Project, ProjectAgentOverride, ProjectAgentOverrideRow, ProjectAgentOverrideUpdate,
    ProjectAgentOverridesResponse, ProjectFlowBinding, ProjectFlowView, ProjectId, ProjectSettings,
    ProjectSettingsFile, ProjectSpecDetail, ProjectSpecStatus, ProjectSpecSummary,
    ProjectSpecVersion, PromptPartOrigin, ProtectedDocumentSnapshot, QuestionId, QuestionTarget,
    QuotaStatus, RagStrategyInfo, RecentlyDeletedItem, ReportFact, ReportMeter, ReportTone,
    ResolvedAgent, ResolvedAgentSettings, ReviseSessionSpecRequest, ReviseSessionSpecResponse,
    RouterBranchRule, RunDetailsResponse, RunEvent, RunHarnessCommandRequest, RunId,
    RunProjectFlowRequest, RunResultBranch, RunStatus, RunSummary, SampledMetric, ScratchFile,
    Session, SessionAssetRecord, SessionBranch, SessionCard, SessionCommand, SessionEvent,
    SessionFolderBinding, SessionId, SessionPreflightReport, SessionStatus,
    SessionTemplateConfigFile, SessionTemplateDocument, SessionTemplateTurnDef,
    SessionTimelineSpan, SessionTurn, SettingOrigins, SlotReadiness, SpecCardColumnCounts,
    SpecCheckAttempt, SpecDiffLine, SpecDiffLineKind, SpecDocument, SpecDocumentDiff, SpecId,
    SpecLinkedSessionSummary, SpecProgressReport, SpecVersionDiff, StartRunRequest,
    StartRunResponse, StartTrialRunRequest, StepGateDef, StepId, StoredEvent, StreamSource,
    StructuredCardDraft, SyncTurnCardsRequest, TakeBackOutcome, TalkDirection,
    TalkLineStepOverride, TightestPlanHealth, TimelineSpanKind, TokenUsage, ToolCaller,
    ToolEndpoint, ToolPermissions, TrialRunSummary, TrialRunView, TurnActivityItem,
    TurnAgentExecution, TurnConversationItem, TurnId, TurnOutputRecord, TurnOutputRequirement,
    TurnOutputSpec, TurnStatus, UpdateAgentProfileRequest, UpdateFlowBindingRequest,
    UpdateProjectRequest, UpdateProjectSpecRequest, UpdateSessionCardRequest, UpdateSessionRequest,
    UpdateSessionTurnRequest, UpdateSessionYoloRequest, UpsertProjectAgentOverridesRequest,
    UsageScope, ValidateFlowRequest, ValidateFlowResponse, ValidationDiagnostic, ValidationError,
    ValidationSeverity, VersionDiffEntry, VersionDiffResponse, VersionedEntityKind, WorkspacePaths,
};

use crate::AppSettings;
use crate::catalog::{
    CatalogDiffModelEntry, CatalogEntryProvenance, CatalogHarnessEntry, CatalogModelChange,
    CatalogModelEntry, CatalogRefreshDiff, LoginProbeStatus, MergedHarnessCatalog,
    ModelCatalogOverridesFile, RemovedModelWarning,
};
use crate::invocations::*;
use crate::library::*;
use crate::projects_agents::{
    DataFieldDef, DataFieldType, OutputValidationRecord, RecordedDecision, SubmitOutputPayload,
    SubmittedOutput,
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
        .register::<ArtifactType>()
        .register::<ArtifactRecord>()
        .register::<ArtifactFilter>()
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
        .register::<AgentNotRunnableReason>()
        .register::<ValidationError>()
        .register::<ValidationSeverity>()
        .register::<ValidationDiagnostic>()
        .register::<ValidateFlowRequest>()
        .register::<ValidateFlowResponse>()
        .register::<RunStatus>()
        .register::<NodeRunStatus>()
        .register::<LogStream>()
        .register::<NodeExecutionSnapshot>()
        .register::<RunSummary>()
        .register::<StartRunRequest>()
        .register::<StartRunResponse>()
        .register::<CancelRunResponse>()
        .register::<RunResultBranch>()
        .register::<RunDetailsResponse>()
        .register::<RunEvent>()
        .register::<ApiErrorResponse>()
        // SPEC-002: Projects, Base Flows & Agent Profiles
        .register::<ProjectId>()
        .register::<FlowTemplateId>()
        .register::<AgentId>()
        .register::<SpecId>()
        .register::<FolderAccessMode>()
        .register::<FolderLinkStatus>()
        .register::<FolderPreflightCategory>()
        .register::<FolderPreflightStatus>()
        .register::<FolderPreflightCheck>()
        .register::<FolderPreflightReport>()
        .register::<GitInitPreview>()
        .register::<LinkedFolder>()
        .register::<Project>()
        .register::<ProjectSettings>()
        .register::<RagStrategyInfo>()
        .register::<ProjectSpecStatus>()
        .register::<ProjectSpecSummary>()
        .register::<ProjectSpecVersion>()
        .register::<FlowRoleSlot>()
        .register::<FlowSlotEdge>()
        .register::<FlowSlotLoopBack>()
        .register::<FlowTemplate>()
        .register::<ProjectFlowBinding>()
        .register::<ToolPermissions>()
        .register::<OutputKind>()
        .register::<DataFieldType>()
        .register::<DataFieldDef>()
        .register::<OutputContract>()
        .register::<RecordedDecision>()
        .register::<SubmittedOutput>()
        .register::<SubmitOutputPayload>()
        .register::<OutputValidationRecord>()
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
        .register::<ImportProjectSpecRequest>()
        .register::<SpecDocument>()
        .register::<SpecDiffLineKind>()
        .register::<SpecDiffLine>()
        .register::<SpecDocumentDiff>()
        .register::<SpecVersionDiff>()
        .register::<SpecCardColumnCounts>()
        .register::<SpecLinkedSessionSummary>()
        .register::<SpecProgressReport>()
        .register::<ProjectSpecDetail>()
        .register::<CopySpecToProjectRequest>()
        .register::<CopySpecToProjectResponse>()
        .register::<SlotReadiness>()
        .register::<ProjectFlowView>()
        .register::<UpdateFlowBindingRequest>()
        .register::<RunProjectFlowRequest>()
        .register::<CreateAgentProfileRequest>()
        .register::<UpdateAgentProfileRequest>()
        .register::<PromptPartOrigin>()
        .register::<ComposedPromptPart>()
        .register::<ComposedSystemPrompt>()
        .register::<ComposedPromptBundle>()
        .register::<AgentUsageReference>()
        // SPEC-003: Agent Categories, Folder Browser, Personalized Turns & Sessions
        .register::<AgentCategory>()
        .register::<PlanQuotaWindow>()
        .register::<AgentUiMetadata>()
        .register::<FsShortcut>()
        .register::<FsDirectoryEntry>()
        .register::<BrowseDirectoryResponse>()
        .register::<CreateDirectoryRequest>()
        .register::<CheckDirectoryRequest>()
        .register::<CheckDirectoryResponse>()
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
        .register::<SessionFolderBinding>()
        .register::<CopySessionDocsRequest>()
        .register::<CopySessionDocsResponse>()
        .register::<Session>()
        .register::<SessionPreflightReport>()
        .register::<crate::CardExecutionState>()
        .register::<crate::AttemptEnd>()
        .register::<crate::SessionCheckpoint>()
        .register::<crate::SessionPreflightResponse>()
        .register::<AttentionKind>()
        .register::<AttentionItem>()
        .register::<CreateSessionTurnInput>()
        .register::<CreateSessionRequest>()
        .register::<UpdateSessionRequest>()
        .register::<UpdateSessionTurnRequest>()
        .register::<UpdateSessionYoloRequest>()
        .register::<CreateSessionCardRequest>()
        .register::<UpdateSessionCardRequest>()
        .register::<crate::CardDependencyEdge>()
        .register::<crate::PlanWave>()
        .register::<crate::SessionPlanResponse>()
        .register::<crate::AvailableRoutesResponse>()
        .register::<crate::RoundTeamSummary>()
        .register::<crate::AddCardDependencyRequest>()
        // SPEC-004: CLI Harness Classes, Config Files, Personalized Commands & Turn-Aware Flows
        .register::<AgentBackingKind>()
        .register::<HarnessCommandSpec>()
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
        .register::<HarnessDetection>()
        .register::<HarnessOverview>()
        .register::<ReportTone>()
        .register::<ReportFact>()
        .register::<ReportMeter>()
        .register::<HarnessReportSection>()
        .register::<HarnessCommandReport>()
        .register::<ModelPrice>()
        .register::<EffortId>()
        .register::<HarnessCommandDef>()
        .register::<HarnessModelDef>()
        .register::<HarnessDefinitionFile>()
        .register::<CatalogEntryProvenance>()
        .register::<LoginProbeStatus>()
        .register::<CatalogModelEntry>()
        .register::<CatalogHarnessEntry>()
        .register::<MergedHarnessCatalog>()
        .register::<ModelCatalogOverridesFile>()
        .register::<CatalogDiffModelEntry>()
        .register::<CatalogModelChange>()
        .register::<CatalogRefreshDiff>()
        .register::<RemovedModelWarning>()
        .register::<StepGateDef>()
        .register::<FlowSettings>()
        .register::<HandoffMode>()
        .register::<TalkDirection>()
        .register::<RouterBranchRule>()
        .register::<FlowRouterBindingDef>()
        .register::<FlowNodeTurnTask>()
        .register::<FlowTalkLineDef>()
        .register::<TalkLineStepOverride>()
        .register::<FlowOverviewTurnSummary>()
        .register::<FlowOverviewResponse>()
        .register::<OverrideLayer>()
        .register::<ContextMode>()
        .register::<AgentOverride>()
        .register::<SettingOrigins>()
        .register::<ResolvedAgent>()
        .register::<FieldProvenance>()
        .register::<ResolvedAgentSettings>()
        .register::<DisabledImpactSeverity>()
        .register::<DisabledNodeEffect>()
        .register::<ProjectAgentOverride>()
        .register::<ProjectAgentOverrideRow>()
        .register::<ProjectAgentOverrideUpdate>()
        .register::<UpsertProjectAgentOverridesRequest>()
        .register::<PredictDisabledEffectsRequest>()
        .register::<ProjectAgentOverridesResponse>()
        .register::<DisabledNodeRef>()
        .register::<ProjectSettingsFile>()
        .register::<WorkspacePaths>()
        .register::<StepId>()
        .register::<GateId>()
        .register::<QuestionId>()
        .register::<DeliveryId>()
        .register::<Actor>()
        .register::<GateKind>()
        .register::<GateDecision>()
        .register::<OpenGate>()
        .register::<GateDecisionRecord>()
        .register::<crate::session_runtime::GateDecisionRequest>()
        .register::<crate::session_runtime::SelectCardsRequest>()
        .register::<crate::session_runtime::GateConflict>()
        .register::<crate::session_runtime::GateConflictReason>()
        .register::<crate::session_runtime::SessionGuardLimits>()
        .register::<crate::session_runtime::CutRunRecord>()
        .register::<crate::session_runtime::AfterRestartPolicy>()
        .register::<crate::session_runtime::GeneralSettings>()
        .register::<crate::session_runtime::StoppedSessionNotice>()
        .register::<crate::session_runtime::RecoveryBannerSummary>()
        .register::<crate::session_runtime::NodeContinuationMode>()
        .register::<crate::session_runtime::EmergencyStopCounts>()
        .register::<crate::session_runtime::EmergencyStopReport>()
        .register::<crate::session_runtime::HeldBreakpointState>()
        .register::<crate::session_runtime::BreakpointActionRequest>()
        .register::<crate::session_runtime::BreakpointId>()
        .register::<crate::session_runtime::HeldBreakpoint>()
        .register::<crate::session_runtime::SetBreakpointsRequest>()
        .register::<crate::session_runtime::RunOverrideAudit>()
        .register::<crate::session_runtime::BreakpointRelease>()
        .register::<crate::triggers::TriggerConfig>()
        .register::<crate::triggers::TriggerRunRecord>()
        .register::<crate::triggers::TriggerDraft>()
        .register::<crate::triggers::RunTriggerRequest>()
        .register::<crate::triggers::TriggerDryRun>()
        .register::<crate::triggers::SessionToTriggerRequest>()
        .register::<PauseReason>()
        .register::<CutRunReason>()
        .register::<LimitKind>()
        .register::<QuestionTarget>()
        .register::<FindingSeverity>()
        .register::<OutputFinding>()
        .register::<SpecCheckAttempt>()
        .register::<ProtectedDocumentSnapshot>()
        .register::<CheckCommandEvidence>()
        .register::<OutputEvidence>()
        .register::<OutputCheckContext>()
        .register::<OutputCheckResult>()
        .register::<DeliveryOutcome>()
        .register::<SessionEvent>()
        .register::<SessionCommand>()
        .register::<EventPayload>()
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
        .register::<FolderDeliveryResult>()
        .register::<DeliverResponse>()
        .register::<crate::DeliveryWaitInfo>()
        .register::<crate::FolderDeliveryStatus>()
        .register::<TakeBackOutcome>()
        .register::<crate::GitIdentitySource>()
        .register::<crate::GitIdentityReading>()
        .register::<crate::MissingGitIdentity>()
        .register::<crate::FolderIdentity>()
        .register::<crate::IdentityOverview>()
        .register::<crate::CleanCodeViolation>()
        .register::<crate::CleanCodeCheck>()
        .register::<crate::TakeBackRequest>()
        .register::<crate::RequeueTakenBackRequest>()
        .register::<crate::TakeBackBlocked>()
        .register::<crate::TakeBackPreview>()
        .register::<crate::TakenBackMark>()
        .register::<crate::DocumentSyncDirection>()
        .register::<crate::SessionDocumentKind>()
        .register::<crate::SessionDocumentItem>()
        .register::<crate::ProjectDocumentsSettings>()
        .register::<McpServerSpec>()
        .register::<ScratchFile>()
        .register::<AgentToolName>()
        .register::<AgentToolCall>()
        .register::<AgentToolResult>()
        .register::<ToolCaller>()
        .register::<ToolEndpoint>()
        .register::<crate::ToolGrantSet>()
        .register::<crate::ToolCallRecord>()
        .register::<crate::SubmitOutputToolArgs>()
        .register::<crate::AskAgentToolArgs>()
        .register::<crate::SaveArtifactToolArgs>()
        .register::<crate::GetArtifactToolArgs>()
        .register::<crate::harness::AdapterErrorClass>()
        .register::<crate::session_runtime::InvocationKind>()
        .register::<crate::session_runtime::InvocationPlan>()
        .register::<crate::session_runtime::InvocationModelUsage>()
        .register::<crate::session_runtime::InvocationResult>()
        .register::<crate::session_runtime::StuckReason>()
        .register::<crate::session_runtime::RepeatedToolCall>()
        .register::<crate::session_runtime::GuardWarningEvent>()
        .register::<crate::session_runtime::StuckDetails>()
        .register::<crate::session_runtime::LimitHoldReason>()
        .register::<crate::session_runtime::LimitWaitingInvocation>()
        .register::<crate::session_runtime::LimitHoldSummary>()
        .register::<crate::projects_agents::LoopGuardConfig>()
        .register::<crate::session_runtime::AgentMessageKind>()
        .register::<crate::session_runtime::ConversationRecord>()
        .register::<crate::session_runtime::AgentMessageRecord>()
        .register::<crate::session_runtime::ConversationsResponse>()
        .register::<InvocationPreviewRequest>()
        .register::<InvocationPreview>()
        .register::<RunHarnessCommandRequest>()
        .register::<AgentConfigFile>()
        .register::<crate::FallbackEntry>()
        .register::<crate::FallbackList>()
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
        .register::<CodeLanguage>()
        .register::<FlowCodeBindingDef>()
        .register::<CodeNodeStdinPayload>()
        .register::<CodeNodeTestRunRequest>()
        .register::<CodeNodeTestRunResponse>()
        .register::<FlowLoopBindingDef>()
        .register::<FlowConnectionDef>()
        .register::<FlowConfigFile>()
        .register::<ExportSecretWarning>()
        .register::<ImportQuarantineReport>()
        .register::<ImportFlowResponse>()
        .register::<FlowConfigFileDocument>()
        .register::<InstantiateTemplateRequest>()
        .register::<InstantiateTemplateResponse>()
        // SPEC-006: Declarative Session Templates & Structured PM Card Sync
        .register::<SessionTemplateTurnDef>()
        .register::<SessionTemplateConfigFile>()
        .register::<SessionTemplateDocument>()
        .register::<StructuredCardDraft>()
        .register::<SyncTurnCardsRequest>()
        .register::<ReviseSessionSpecRequest>()
        .register::<ReviseSessionSpecResponse>()
        .register::<AppSettings>()
        // STORE-01: storage version header and the versioned settings file
        .register::<crate::StorageVersionHeader>()
        .register::<crate::DaemonSettingsFile>()
        // SETTINGS-01: Preferences and the Settings screen
        .register::<crate::UserProfile>()
        .register::<crate::HourCycle>()
        .register::<crate::DateStyle>()
        .register::<crate::LocalePreferences>()
        .register::<crate::StartPage>()
        .register::<crate::DefaultCli>()
        .register::<crate::ThemePreference>()
        .register::<crate::DensityPreference>()
        .register::<crate::MotionPreference>()
        .register::<crate::AppearancePreferences>()
        .register::<crate::NotificationKind>()
        .register::<crate::NotificationPreferences>()
        .register::<crate::ConfirmableAction>()
        .register::<crate::ConfirmationPreferences>()
        .register::<crate::ProjectPreferenceOverrides>()
        .register::<crate::SettingSource>()
        .register::<crate::EffectivePreferences>()
        .register::<crate::DefaultCliStatus>()
        .register::<crate::DefaultCliResolution>()
        .register::<crate::SettingsExportFile>()
        .register::<crate::SettingsImportPreview>()
        .register::<crate::SettingsStorageInfo>()
        .register::<crate::LocalServerProbe>()
        // FTR-VERSIONS: Edit history & recovery
        .register::<VersionedEntityKind>()
        .register::<EntityVersionSummary>()
        .register::<EntityVersionDetail>()
        .register::<VersionDiffEntry>()
        .register::<VersionDiffResponse>()
        .register::<RecentlyDeletedItem>()
        .register::<ConcurrencyConflictPayload>()
        // FTR-TRIAL: Trial runs
        .register::<StartTrialRunRequest>()
        .register::<TrialRunSummary>()
        .register::<TrialRunView>()
        // Library & Open Plugin Architecture
        .register::<LibrarySourceId>()
        .register::<LibraryItemId>()
        .register::<LibrarySourceKind>()
        .register::<LibraryItemKind>()
        .register::<LibrarySupportLevel>()
        .register::<LibraryWarningKind>()
        .register::<PluginCapabilityKind>()
        .register::<PluginSettingFieldType>()
        .register::<PluginSettingField>()
        .register::<PluginMcpServerDef>()
        .register::<PluginInspectorTraceDef>()
        .register::<PrometheonPluginManifest>()
        .register::<LocalMcpServerConfig>()
        .register::<LibrarySourceRecord>()
        .register::<LibrarySourcesConfigFile>()
        .register::<LibraryCliSupport>()
        .register::<LibraryScannedItem>()
        .register::<LibraryScanPreview>()
        .register::<PreviewLibrarySourceRequest>()
        .register::<InstallLibrarySourceRequest>()
        .register::<UpdateLibrarySourceRequest>()
        .register::<LibraryUpdateDiff>()
        // Custom Program Agents & Invocation Telemetry
        .register::<CustomAgentContractInput>()
        .register::<CustomAgentContractOutput>()
        .register::<CustomAgentKpi>()
        .register::<CustomAgentReportedToolCall>()
        .register::<CustomAgentCodeResponse>()
        .register::<ImportCustomAgentRequest>()
        .register::<EnableCustomAgentRequest>()
        .register::<PrepareCustomAgentResponse>()
        .register::<InvocationRecord>()
        .register::<InvocationMove>()
        // SCORE-01: Agent performance card contracts
        .register::<AgentLevelTier>()
        .register::<AgentLevelInfo>()
        .register::<SampledMetric>()
        .register::<AgentPerformanceRecord>()
        .register::<TightestPlanHealth>()
        .register::<AgentCardMove>()
        .register::<AgentPerformanceCardPayload>()
        // BUILDER-01: Declarative Builder contracts
        .register::<BuilderChatId>()
        .register::<BuilderDraftId>()
        .register::<BuilderMessageId>()
        .register::<BuilderStepId>()
        .register::<BuilderMessageRole>()
        .register::<BuilderToolCallSummary>()
        .register::<BuilderMessage>()
        .register::<BuilderElementRationale>()
        .register::<BuilderDraftAgent>()
        .register::<BuilderDraftFlow>()
        .register::<BuilderDraftSnapshot>()
        .register::<BuilderDraftStep>()
        .register::<BuilderDraft>()
        .register::<BuilderChat>()
        .register::<BuilderPermissionKind>()
        .register::<BuilderProposedPermission>()
        .register::<BuilderConflictChoice>()
        .register::<BuilderSaveConflict>()
        .register::<BuilderSavePreview>()
        .register::<BuilderSaveRequest>()
        .register::<BuilderSaveResponse>()
        .register::<crate::disclaimer::DisclaimerTopic>()
        .register::<crate::disclaimer::DisclaimerSection>()
        .register::<crate::disclaimer::DisclaimerDefinitionFile>()
        .register::<crate::disclaimer::DisclaimerAcceptance>()
        .register::<crate::disclaimer::DisclaimerStatus>()
        .register::<crate::disclaimer::DisclaimerView>()
        .register::<crate::disclaimer::AcceptDisclaimerRequest>()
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
