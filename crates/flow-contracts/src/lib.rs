#![forbid(unsafe_code)]

pub mod agent_cards;
pub mod art_direction;
pub mod asset_catalog;
pub mod assets;
pub mod attention;
pub mod builder;
pub mod catalog;
pub mod change_sets;
pub mod chat;
pub mod child_sessions;
pub mod coordinator;
pub mod dashboard;
pub mod delivery;
pub mod diagnostics;
pub mod disclaimer;
pub mod environment;
pub mod examples;
pub mod export;
pub mod extensions;
pub mod failures;
mod flow_context;
pub mod flow_schema;
pub mod flow_tree;
pub mod handovers;
pub mod harness;
pub mod inside;
pub mod invocations;
pub mod languages;
pub mod library;
pub mod live;
pub mod media_review;
pub mod mixed;
pub mod new_branch;
pub mod overrides;
pub mod plans;
pub mod platform;
pub mod plugin_host;
pub mod plugin_views;
pub mod plugins;
pub mod preferences;
pub mod pricing;
pub mod processes;
pub mod projects_agents;
pub mod prompt_parts;
pub mod questions;
pub mod repeat;
pub mod run_keys;
pub mod search;
pub mod session_runtime;
pub mod sessions_turns;
pub mod settings;
pub mod storage;
pub mod studio;
pub mod themes;
pub mod tools;
pub mod traits;
pub mod trials;
pub mod triggers;
pub use dashboard::{
    BigNumberDelta, DashboardBucketPoint, DashboardChartMetric, DashboardCut, DashboardKpi,
    DashboardLevel, DashboardQueryParams, DashboardResponse, DashboardRow, DashboardRowKind,
    DashboardSeriesValue, DashboardTimePreset, KpiValue, OmittedRunReason, OmittedRunSummary,
    RecentConsumptionSummary,
};
pub use diagnostics::{
    DiagnosticCheckId, DiagnosticCheckItem, DiagnosticLanguagePackEntry, DiagnosticPluginEntry,
    DiagnosticRefusedThemePack, DiagnosticSeverity, DiagnosticThemePackEntry,
    DiagnosticsExtensions, DiagnosticsReport, DiagnosticsThemes,
};
pub use plans::{
    PlanCliFacts, PlanMeterThresholds, PlanReadingSource, PlanWindowLevel, PlanWindowReading,
    PlanWindowSample, PlanWindowState, PlansChangedFrame, PlansOverviewResponse,
    ProviderLimitEvent,
};
pub use platform::{
    CapabilityAvailability, DesktopNotification, HostTool, KeepAwakeStatus, OpenOutcome,
    OpenRequest, OsKind, PlatformCapabilities, PlatformCapability, PlatformCapabilityReport,
    UpdateKeepAwakeRequest,
};
pub use pricing::{
    BillingClass, BillingMode, CostCeilingSettings, CostSource, DEFAULT_ARTIFACT_LIMIT_BYTES,
    MoneyBreakdown, PlanPriceEntry, PlanWorthOmitted, PlanWorthResponse, PlanWorthRow,
    PlanWorthSummary, PriceDate, PriceSource, RunCostSnapshot, SessionCostLimit,
    SessionCostLimitView,
};
pub mod usage;
pub mod versions;
pub mod workspace;

use serde::{Deserialize, Serialize};
use specta::Type;
use std::{collections::BTreeMap, fmt, num::NonZeroU32, path::PathBuf};

pub use agent_cards::*;
pub use art_direction::*;
pub use asset_catalog::*;
pub use assets::*;
pub use attention::{
    ACTIVITY_FEED_MAX_ITEMS, ACTIVITY_FEED_WINDOW_MS, ActivityFeedItem, ActivityKind,
    AttentionChangedFrame, AttentionSnapshot,
};
pub use builder::*;
pub use catalog::{
    EffortId, HarnessCommandDef, HarnessDefinitionFile, HarnessModelDef, LocalServerProbe,
    ModelPrice, SubAgentTokenAccounting,
};
pub use change_sets::*;
pub use chat::{
    CHAT_ATTACHMENT_MAX_BYTES, CHAT_MESSAGE_MAX_ATTACHMENTS, CHAT_MESSAGE_MAX_CHARS,
    ChatDispatchHook, ChatDispatchRequest, ChatId, ChatLimits, ChatMentionTarget, ChatMessage,
    ChatMessageId, ChatMessagesResponse, ChatRole, ChatRoute, ChatThread, CreateChatThreadRequest,
    DEFAULT_CHAT_ID_PREFIX, PostChatMessageRequest, PostChatMessageResponse, SessionChatsResponse,
};
pub use child_sessions::*;
pub use coordinator::{
    AgentAttribution, COORDINATOR_CHAT_HISTORY_MAX, COORDINATOR_NODE_ID, CoordinatorCommand,
    CoordinatorCommandKind, CoordinatorForbiddenAction, CoordinatorSettings,
    CoordinatorSettingsResponse, CoordinatorUnavailable,
};
pub use delivery::{
    APP_BRANCH_PREFIX, BringInOutcome, BringSessionInRequest, CardDiffFile, CardDiffResponse,
    CardWorktree, CleanCodeCheck, CleanCodeViolation, DEFAULT_DOCUMENTS_PATH, DeliverRequest,
    DeliverResponse, DeliveredCardHead, DeliveryRecord, DeliveryWaitInfo, DiffFileStat,
    DiffFileStatus, DiffHunk, DiffLinesResponse, DiffSummary, DocumentSyncDirection,
    FolderDeliveryResult, FolderDeliveryStatus, FolderIdentity, FolderLastDelivery, GitIdentity,
    GitIdentityReading, GitIdentitySource, IdentityOverview, MergeCardRequest, MergeOutcome,
    MissingGitIdentity, OpenInEditorRequest, OpenInEditorResponse, ProjectDocumentsSettings,
    PullRequestOutcome, RequeueTakenBackRequest, SessionBranch, SessionDocumentItem,
    SessionDocumentKind, TakeBackBlocked, TakeBackOutcome, TakeBackPreview, TakeBackRequest,
    TakenBackMark, UpdateViewedFilesRequest, ViewedFile, card_branch_name,
    card_branch_prefix_of_session_branch, documents_of_record_paths, meeting_branch_name,
    session_branch_name, session_short_hash,
};
pub use disclaimer::{
    AcceptDisclaimerRequest, DISCLAIMER_SCHEMA_VERSION, DisclaimerAcceptance,
    DisclaimerDefinitionFile, DisclaimerSection, DisclaimerStatus, DisclaimerTopic, DisclaimerView,
};
pub use environment::{
    BillingEnvVar, BillingSignalDef, DaemonHealth, ENV_CATALOG_SCHEMA_VERSION, EnvAuditSummary,
    EnvCatalogFile, EnvCliReadName, EnvFilterRequest, EnvHeldBack, EnvHeldBackReason, EnvNameRules,
    EnvScope, EnvStartPreview, HarnessEnvFacts, ProjectEnvPolicy, ProjectEnvironmentResponse,
    StartupWarning, StartupWarningKind,
};
pub use examples::{
    CopyExampleRequest, CopyExampleResponse, EXAMPLE_SCHEMA_VERSION, ExampleAppNeed,
    ExampleManifestFile, ExampleMinutes, ExampleMissingApp, ExampleNeeds, ExampleSummary,
    ExamplesResponse,
};
pub use extensions::*;
pub use failures::*;
pub use flow_context::*;
pub use flow_schema::{
    FlowNodeTurnTask, FlowOverviewResponse, FlowOverviewTurnSummary, FlowRouterBindingDef,
    FlowSettings, FlowSettingsDef, FlowTalkLineDef, HandoffMode, RouterBranchRule, StepGateDef,
    TalkDirection, TalkLineStepOverride,
};
pub use flow_tree::*;
pub use handovers::*;
pub use harness::{
    AgentInvocation, ConversationMode, DiscoveredModels, EnvChanges, HarnessCapabilities,
    HarnessCommandLine, HarnessCommandOutput, HarnessCommandReport, HarnessDescriptor,
    HarnessDetection, HarnessId, HarnessOverview, HarnessReportSection, HarnessStreamEvent,
    InvocationPreview, InvocationPreviewRequest, LoginState, McpServerSpec, MultiAgentWay,
    ProviderProbeBatch, ReportFact, ReportMeter, ReportTone, RunHarnessCommandRequest, ScratchFile,
    StreamSource, UnreportedTokens, UsageScope,
};
pub use inside::*;
pub use invocations::*;
pub use languages::*;
pub use library::*;
pub use live::*;
pub use media_review::*;
pub use mixed::*;
pub use new_branch::{
    BranchNameProblem, NEW_BRANCH_NAME_MAX_BYTES, NewTargetBranch, branch_name_key,
    branch_name_problem, clashing_branch, composed_branch_name, is_app_branch,
};
pub use overrides::{
    AgentOverride, ContextMode, DisabledImpactSeverity, DisabledNodeEffect, DisabledNodeRef,
    FieldProvenance, OverrideLayer, PredictDisabledEffectsRequest, ProjectAgentOverride,
    ProjectAgentOverrideRow, ProjectAgentOverrideUpdate, ProjectAgentOverridesResponse,
    ProjectSettingsFile, ResolvedAgent, ResolvedAgentSettings, SettingOrigins,
    UpsertProjectAgentOverridesRequest,
};
pub use plugin_host::*;
pub use plugin_views::*;
pub use plugins::{
    EffectivePlugin, InstallPluginRequest, InstalledPluginRecord, PLUGIN_AGENT_SWITCHES_MAX,
    PLUGIN_AGENT_SWITCHES_VAR, PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS, PLUGIN_HOST_API_VERSION,
    PluginActionDef, PluginActionLogEntry, PluginActionRequest, PluginAgentSwitchDef,
    PluginAgentSwitchValues, PluginApproval, PluginCallReason, PluginCompatibility,
    PluginContextProviderDef, PluginContributions, PluginCopyFailure, PluginDataUsage,
    PluginEnablementResult, PluginEnablementScope, PluginEnvVarStatus, PluginGraphEdge,
    PluginGraphNode, PluginHostApiRange, PluginId, PluginIncompatibility, PluginKeyValue,
    PluginLayer, PluginListEntry, PluginOverride, PluginPermissions, PluginPin, PluginPreview,
    PluginProjectQuery, PluginRefusal, PluginRunKind, PluginScopeEntry, PluginScopesQuery,
    PluginScopesResponse, PluginServerEnv, PluginSessionUse, PluginSessionView, PluginSettingScope,
    PluginSlot, PluginSourceRequest, PluginState, PluginSurfaceDef, PluginToolOutcome,
    PluginToolResult, PluginTraceFile, PluginTraceList, PluginTraceQuery, PluginTraceStep,
    PluginTrustDiff, PluginTrustReview, PluginUpdatePreview, PluginViewCard, PluginViewData,
    PluginViewKind, PluginsListResponse, SetPluginEnablementRequest, SetPluginSettingsRequest,
    UpdatePluginRequest,
};
pub use preferences::{
    AppearancePreferences, ConfirmableAction, ConfirmationPreferences, DateStyle, DefaultCli,
    DefaultCliResolution, DefaultCliStatus, DensityPreference, EffectivePreferences,
    EffectsPreference, HourCycle, LocalePreferences, MotionPreference, NotificationKind,
    NotificationPreferences, ProjectPreferenceOverrides, SettingSource, SettingsExportFile,
    SettingsImportPreview, SettingsStorageInfo, StartPage, ThemePreference, UserProfile,
    preference_app_defaults,
};
pub use processes::{
    OrphanSweepDecision, OsProcessIdentity, TrackedProcessRecord, TrackedProcessState,
};
pub use projects_agents::{
    AgentBackingKind, AgentCategory, AgentConfigFile, AgentConfigFileDocument, AgentId,
    AgentProfile, AgentRuntimeConfig, AgentUiMetadata, AgentUsageReference, ApiErrorEnvelope,
    ComposedPromptBundle, ComposedPromptPart, ComposedSystemPrompt, ContextFileId,
    ContextFileListResponse, ContextFileRecord, ContextFileSource, ContextFileType,
    CopySpecToProjectRequest, CopySpecToProjectResponse, CreateAgentProfileRequest,
    CreateProjectRequest, CreateProjectSpecRequest, DEFAULT_CORE_INSTRUCTION, DashboardBucket,
    DashboardFilterOption, DashboardSeries, DashboardSeriesPoint, FallbackEntry, FallbackList,
    FieldValidationError, FlowRoleSlot, FlowSlotEdge, FlowSlotLoopBack, FlowTemplate,
    FlowTemplateId, FolderAccessMode, FolderLinkStatus, FolderPreflightCategory,
    FolderPreflightCheck, FolderPreflightReport, FolderPreflightStatus, GitInitPreview,
    HarnessCommandSpec, HomeStripDay, HomeStripResponse, ImportProjectSpecRequest,
    InvocationBudgets, LinkedFolder, LinkedFolderInput, MAX_FALLBACKS, OpenContextToolArgs,
    OutputContract, OutputKind, OutputValidationRecord, PlanQuotaWindow, Project,
    ProjectDashboardFilter, ProjectDashboardResponse, ProjectFlowBinding, ProjectFlowView,
    ProjectId, ProjectMeasure, ProjectSettings, ProjectSpecDetail, ProjectSpecStatus,
    ProjectSpecSummary, ProjectSpecVersion, ProjectTileDef, ProjectTileId, ProjectTileInput,
    ProjectTileMode, ProjectTilePatch, ProjectTileSource, ProjectTileView, PromptPartOrigin,
    PromptPartRecord, PromptSection, RagStrategyInfo, RecordedDecision, RunProjectFlowRequest,
    SessionMeasureRecord, SlotReadiness, SpecCardColumnCounts, SpecDiffLine, SpecDiffLineKind,
    SpecDocument, SpecDocumentDiff, SpecId, SpecLinkedSessionSummary, SpecProgressReport,
    SpecVersionDiff, SubmitOutputPayload, SubmittedOutput, ToolPermissions,
    UpdateAgentProfileRequest, UpdateContextFileRequest, UpdateFlowBindingRequest,
    UpdateProjectRequest, UpdateProjectSpecRequest, generate_linked_folder_id,
    generate_prefixed_ulid, generate_spec_version_id, now_utc_ms,
};
pub use prompt_parts::*;
pub use questions::{
    AgentDecisionRecord, AnswerQuestionsRequest, AnswerQuestionsResponse, AskUserQuestionInput,
    AskUserToolInput, QUESTION_CHOICE_MAX_CHARS, QUESTION_CHOICES_MAX, QUESTION_CHOICES_MIN,
    QUESTION_ID_PREFIX, QUESTION_ROUNDS_MAX, QUESTION_TEXT_MAX_CHARS, QUESTIONS_PER_ASKING_DEFAULT,
    QUESTIONS_PER_ASKING_MAX, QuestionAnswerInput, QuestionAnswerMode, QuestionAnsweredBy,
    QuestionAskingPolicy, SessionDecisionsResponse, SessionQuestionsResponse, UserQuestion,
};
pub use repeat::*;
pub use run_keys::{RUN_KEY_ENV_VAR, RunKey, RunKeyScope};
pub use search::*;
pub use session_runtime::{
    ActiveNodeState, Actor, AddCardDependencyRequest, AgentDefinitionSnapshot, AgentMessageKind,
    AgentMessageRecord, AvailableRoutesResponse, CardDependencyEdge, CardMoveReason,
    CardReviewEntry, CheckCommandEvidence, ConversationRecord, ConversationsResponse, CutRunReason,
    DeliveryId, DeliveryOutcome, EmergencyStopCounts, EmergencyStopReport, EphemeralEvent,
    EphemeralPayload, EventFilter, EventPayload, FindingSeverity, GateConflict, GateConflictReason,
    GateDecision, GateDecisionRecord, GateDecisionRequest, GateId, GateKind, GitEvidence,
    InspectableBlobRef, InspectedToolCall, InvocationDetailResponse, LimitKind, NewEvent, OpenGate,
    OutputCheckContext, OutputCheckResult, OutputEvidence, OutputFinding, PauseReason, PlanWave,
    PreviewInstance, PreviewLogResponse, PreviewMode, PreviewStatus, QuestionId, QuestionTarget,
    RetestNotRun, RetestOutcome, ReturnCardRequest, RoundRosterNode, RoundTeamMember,
    RoundTeamRole, RoundTeamSummary, RouteTarget, SelectCardsRequest, SessionCommand, SessionEvent,
    SessionPlanResponse, StartPreviewRequest, StepId, StepMode, StepSkipCondition, StoredEvent,
    TurnCardProgress, WsClientCommand,
};
pub use sessions_turns::{
    ActivityCalendarResponse, ActivityDay, ActivityDayDetail, ActivityDaySession, ActivityLevel,
    ActivityLevels, ActivityMetric, AgentSettingsSnapshot, AppetiteChoice, AttemptEnd,
    AttentionItem, AttentionKind, BoardColumn, BrowseDirectoryResponse, CardExecutionState,
    CardFolderCommits, CardId, CardKind, CardRetest, CardRetestState, CardSize, CardTimelineEntry,
    CardTimelineEntryKind, CardTimelineIteration, CardTimelineResponse, CardsBy,
    CheckDirectoryRequest, CheckDirectoryResponse, CommitAuthorMode, CompareSessionSide,
    CompareTurnSide, ComparedTurn, CopySessionDocsRequest, CopySessionDocsResponse,
    CreateDirectoryRequest, CreateSessionCardRequest, CreateSessionRequest, CreateSessionTurnInput,
    DashboardPointRecord, DeliveryPolicy, FsDirectoryEntry, FsFileEntry, FsShortcut,
    NewReviewComment, PinDashboardMetricRequest, ProtectedDocumentSnapshot, ReplayFrame,
    ReplayFrameKind, ReviewComment, ReviewCommentAnchorStatus, ReviewCommentId, ReviewCommentPatch,
    ReviewCommentSide, ReviewCommentState, ReviseSessionSpecRequest, ReviseSessionSpecResponse,
    Session, SessionAssetRecord, SessionAttachment, SessionCard, SessionCheckpoint,
    SessionCompareResponse, SessionDashboardPin, SessionDashboardResponse, SessionFolderBinding,
    SessionFolderOffer, SessionId, SessionLaunchSnapshot, SessionNodeOverride,
    SessionPreflightCheck, SessionPreflightReport, SessionPreflightResponse, SessionReplayResponse,
    SessionSettingsSnapshot, SessionStatus, SessionSummaryReport, SessionSummaryResponse,
    SessionTemplateConfigFile, SessionTemplateDocument, SessionTemplateTurnDef,
    SessionTimelineResponse, SessionTimelineSpan, SessionTurn, SettingDifference,
    ShareableReportPart, ShareableReportPreview, ShareableReportRequest, ShareableReportSection,
    SpecCheckAttempt, StructuredCardDraft, SummaryAgentUsage, SummaryCardLine, SummaryChanges,
    SummaryDelivery, SummaryDisagreement, SummaryFallback, SummaryImage, SummaryLeftRunningProcess,
    SummaryObjection, SummaryOutputLine, SummaryRunInside, SummarySendBack, SummarySubAgentLine,
    SyncTurnCardsRequest, TestCaseEntry, TestCaseState, TestIterationDelta, TestResultsResponse,
    TestRunReport, TestRunnerFormat, TimelineArrow, TimelineLane, TimelineLaneSpan, TimelineMark,
    TimelineMarkKind, TimelineSpanKind, TurnActivityItem, TurnAgentExecution, TurnConversationItem,
    TurnId, TurnLineEntry, TurnLineResponse, TurnOutputRecord, TurnOutputRequirement,
    TurnOutputSpec, TurnProgressFigure, TurnStatus, UpdateSessionCardRequest, UpdateSessionRequest,
    UpdateSessionTurnRequest, UpdateSessionYoloRequest, YoloConfig,
};
pub use sessions_turns::{
    MAX_CONVERSATION_TURNS, MIN_CONVERSATION_TURNS, StepHandoffSet, StepLinkAdd, StepTalkAdd,
    UpdateSessionStepRequest,
};
pub use settings::AppSettings;
pub use storage::{
    AGENT_FILE_SCHEMA_VERSION, BACKUP_ARCHIVE_VERSION, BackupArchiveEntry, BackupArchiveManifest,
    BackupContentCounts, BlobSweepReport, ChosenBranch, CreateBackupRequest, CreateBackupResponse,
    DAILY_BACKUP_INTERVAL_MS, DaemonSettingsFile, DailyBackupSchedule, DeleteImpactCounts,
    DeleteImpactPreview, FLOW_FILE_SCHEMA_VERSION, PROJECT_SETTINGS_SCHEMA_VERSION, PurgeRequest,
    RestoreBackupRequest, RestoreBackupResponse, RestorePreview, RestoreReplacementCounts,
    RetentionDeletedItem, RetentionItemKind, SESSION_TEMPLATE_FILE_SCHEMA_VERSION,
    SETTINGS_SCHEMA_VERSION, SoftDeleteRequest, StorageSettingsResponse, StorageUsageBreakdown,
    StorageUsageCategory, StorageUsageCategoryEntry, StorageUsageResponse, StorageVersionHeader,
    UndeliveredBranch, UnknownKeys, UpdateStorageSettingsRequest,
};
pub use studio::*;
pub use themes::*;
pub use tools::{
    AgentToolCall, AgentToolName, AgentToolResult, AskAgentToolArgs, AskForPictureToolArgs,
    FillTemplateToolArgs, GetArtifactToolArgs, MakePictureToolArgs, ReportKpiToolArgs, RunTicket,
    SaveArtifactToolArgs, SaveAssetToolArgs, SubmitOutputToolArgs, ToolCallRecord, ToolCaller,
    ToolEndpoint, ToolGrantSet, ToolWiring,
};
pub use traits::{
    AgentToolTransport, AssetStore, CliHarnessBackend, CliProviderDetector, ContextTextExtractor,
    ContractError, ContractResult, DeliveryDriver, EventStore, FlowEngineBackend, HarnessAdapter,
    HarnessOutcome, HarnessRegistry, HarnessRequest, KeepAwakeGuard, NodeExecutionFailure,
    NodeExecutionRequest, NodeExecutionResult, NodeExecutor, NodeExecutorRegistry, OutputCheck,
    PlatformServices, ProcessTree, ProcessWatchPolicy, RunEventSink, WorktreeDriver,
    WorktreeMergeOutcome, WorktreeOptions,
};
pub use trials::{StartTrialRunRequest, TrialRunSummary, TrialRunView};
pub use triggers::{
    FILE_WATCH_STABLE_SECONDS, RunTriggerRequest, SessionToTriggerRequest, TriggerAttribution,
    TriggerConfig, TriggerDraft, TriggerDryRun, TriggerId, TriggerKind, TriggerOverlapPolicy,
    TriggerRunOutcome, TriggerRunRecord, TriggerSchedule, Weekday,
};
pub use usage::{
    AgentTime, ColumnDuration, ConsultCell, GateWaitTime, ReportedTokens, ReportedUsage,
    SessionUsageReport, StepState, StepTime, TimeFigures, UsageGroupBy, UsageRecord, UsageResponse,
    UsageSource, UsageTotals,
};
pub use versions::{
    ConcurrencyConflictPayload, EntityVersionDetail, EntityVersionSummary, MAX_KEPT_VERSIONS,
    PromptTarget, RecentlyDeletedItem, UpdateFlowRequest, VersionDiffEntry, VersionDiffResponse,
    VersionOrigin, VersionedEntityKind,
};
pub use workspace::{
    WORKSPACE_DIR_NAME, WORKSPACE_GIT_EXCLUDE_LINE, WorkspacePaths, folder_worktree_node,
    is_safe_relative_path,
};

macro_rules! impl_branded_id {
    ($name:ident) => {
        impl $name {
            #[must_use]
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }
    };
    ($name:ident, $prefix:literal) => {
        $crate::impl_branded_id!($name);

        impl $name {
            #[must_use]
            pub fn generate() -> Self {
                Self($crate::generate_prefixed_ulid($prefix))
            }
        }
    };
}
pub(crate) use impl_branded_id;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct FlowId(pub String);
impl_branded_id!(FlowId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct NodeId(pub String);
impl_branded_id!(NodeId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct PortId(pub String);
impl_branded_id!(PortId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct RunId(pub String);
impl_branded_id!(RunId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct Blake3Hash(pub String);
impl_branded_id!(Blake3Hash);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PortDataType {
    Text,
    Json,
    Asset,
    Workspace,
    Any,
}

impl PortDataType {
    /// Returns `true` if a source output port of type `self` may connect to `target`.
    /// Follows SPEC-001: `source == target` or `target == PortDataType::Any`.
    #[must_use]
    pub const fn is_compatible_with(self, target: Self) -> bool {
        match (self, target) {
            (_, Self::Any)
            | (Self::Text, Self::Text)
            | (Self::Json, Self::Json)
            | (Self::Asset, Self::Asset)
            | (Self::Workspace, Self::Workspace) => true,
            (Self::Any, Self::Text | Self::Json | Self::Asset | Self::Workspace)
            | (Self::Text, Self::Json | Self::Asset | Self::Workspace)
            | (Self::Json, Self::Text | Self::Asset | Self::Workspace)
            | (Self::Asset, Self::Text | Self::Json | Self::Workspace)
            | (Self::Workspace, Self::Text | Self::Json | Self::Asset) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum EdgeKind {
    Forward,
    LoopBack,
}

/// What a kept file is. New names are added at the end. A name this build does not know is read
/// as `Binary`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
pub enum AssetKind {
    Text,
    Code,
    Image,
    Video,
    Model3d,
    Log,
    Binary,
    Audio,
    Font,
    Scene,
    Data,
}

impl AssetKind {
    pub const ALL: [AssetKind; 11] = [
        Self::Text,
        Self::Code,
        Self::Image,
        Self::Video,
        Self::Model3d,
        Self::Log,
        Self::Binary,
        Self::Audio,
        Self::Font,
        Self::Scene,
        Self::Data,
    ];

    /// The wire name, which is also the text the store keeps.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Code => "Code",
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Model3d => "Model3d",
            Self::Log => "Log",
            Self::Binary => "Binary",
            Self::Audio => "Audio",
            Self::Font => "Font",
            Self::Scene => "Scene",
            Self::Data => "Data",
        }
    }

    /// The kind with this wire name; any other text is `Binary`.
    #[must_use]
    pub fn from_name(raw: &str) -> AssetKind {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == raw)
            .unwrap_or(Self::Binary)
    }
}

impl<'de> Deserialize<'de> for AssetKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::from_name(&raw))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetHandle {
    pub hash: Blake3Hash,
    pub kind: AssetKind,
    pub mime: String,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    pub filename: String,
    pub producer_node: NodeId,
}

/// The ten kinds of artifact an agent can leave in a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactType {
    Document,
    Plan,
    Brief,
    CodeDiff,
    TestReport,
    Review,
    LogBundle,
    Image,
    StructuredOutput,
    Attachment,
}

/// Provenance of one artifact file kept under `<workspace>/.prometheon/`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArtifactRecord {
    pub id: String,
    pub session_id: SessionId,
    pub turn_id: TurnId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    pub producer: String,
    pub iteration: u32,
    pub name: String,
    pub relative_path: String,
    #[serde(rename = "type")]
    pub artifact_type: ArtifactType,
    pub mime: String,
    pub blake3_hash: Blake3Hash,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

/// Query for listing artifacts; at least one field must be set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArtifactFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "type")]
    pub artifact_type: Option<ArtifactType>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GitSnapshot {
    pub repo_root: PathBuf,
    pub commit_sha: String,
    pub hidden_ref: String,
    pub diff_asset: Option<AssetHandle>,
    /// The head of each other writable Git folder of the run (folder id → commit in that
    /// folder's repository), worked on in its own run worktree; `commit_sha` stays the
    /// primary folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_heads: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TokenUsage {
    #[specta(type = specta_typescript::Number)]
    pub input_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub output_tokens: u64,
}

impl TokenUsage {
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    #[must_use]
    pub const fn saturating_add(&self, other: &Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_add(other.input_tokens),
            output_tokens: self.output_tokens.saturating_add(other.output_tokens),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum QuotaStatus {
    #[default]
    Healthy,
    Warning {
        message: String,
    },
    Exhausted {
        provider: String,
        #[specta(type = Option<specta_typescript::Number>)]
        reset_unix_ms: Option<u64>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExecutionContext {
    pub iteration: u32,
    #[specta(type = specta_typescript::Number)]
    pub elapsed_ms: u64,
    pub loop_tokens: TokenUsage,
    pub run_tokens: TokenUsage,
    pub quota: QuotaStatus,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum DataPredicate {
    Equals {
        port: PortId,
        expected: serde_json::Value,
    },
    JsonPointerTruthy {
        port: PortId,
        pointer: String,
    },
    NumberAtLeast {
        port: PortId,
        pointer: String,
        #[specta(type = specta_typescript::Number)]
        min: f64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LoopPolicy {
    pub max_iterations: NonZeroU32,
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_duration_ms: Option<u64>,
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_loop_tokens: Option<u64>,
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_run_tokens: Option<u64>,
    pub break_on_quota_warning: bool,
    pub until_data: Vec<DataPredicate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_when: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BreakReason {
    DataConditionMet {
        #[specta(type = specta_typescript::Number)]
        predicate_index: usize,
    },
    MaxIterationsReached,
    TimeoutReached,
    LoopTokenBudgetReached,
    RunTokenBudgetReached,
    QuotaTriggered {
        status: QuotaStatus,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum FlowValue {
    Text(String),
    Json(serde_json::Value),
    Asset(AssetHandle),
    Workspace(GitSnapshot),
    Skip,
}

impl FlowValue {
    #[must_use]
    pub const fn data_type(&self) -> Option<PortDataType> {
        match self {
            Self::Text(_) => Some(PortDataType::Text),
            Self::Json(_) => Some(PortDataType::Json),
            Self::Asset(_) => Some(PortDataType::Asset),
            Self::Workspace(_) => Some(PortDataType::Workspace),
            Self::Skip => None,
        }
    }

    #[must_use]
    pub const fn is_skip(&self) -> bool {
        matches!(self, Self::Skip)
    }
}

pub(crate) const fn default_true() -> bool {
    true
}

const fn default_code_timeout_secs() -> u32 {
    300
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CodeLanguage {
    Python,
    Shell,
}

/// The most seconds a Code node may run (`timeout_secs`); a test run keeps its own, lower cap.
pub const CODE_TIMEOUT_MAX_SECS: u32 = 3600;

/// The start of the environment variable a Code node's program reads a named input from:
/// `PROMETHEON_IN_<NAME>`, the name in capitals.
pub const CODE_INPUT_ENV_PREFIX: &str = "PROMETHEON_IN_";

/// How a Code node's program is started. `None` on the node starts it by its `language`, as
/// before: Python through `uv`, Shell through the host's shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CodeRunner {
    /// `python3 <file>` (`python` on Windows).
    Python,
    /// `uv run --no-project --script <file>`.
    Uv,
    /// `node <file>`.
    Node,
    /// `sh <file>` (`cmd /C <file>` on Windows).
    Shell,
    /// The file itself, which must be a program (an `.exe` on Windows).
    Direct,
}

/// One named input of a Code node's program. The program reads it from the `in` object on its
/// stdin and from `PROMETHEON_IN_<NAME>`; never from its arguments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CodeInputDef {
    /// What the program reads it as: `[A-Za-z_][A-Za-z0-9_]{0,63}`.
    pub name: String,
    /// A value fixed in the node; also the fallback when nothing handed names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    /// `None` means required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
}

/// The program a Code node runs: a file of the project or the node's own text, how it is
/// started, the fixed words after it and its named inputs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct CodeProgramDef {
    /// A path inside the project folder; `None` runs the node's own text (`script`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// `None` starts it by the node's `language`, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<CodeRunner>,
    /// Fixed words of the flow's author after the file. An input never becomes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<CodeInputDef>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum NodeKind {
    Start {},
    End {},
    Input {
        value: FlowValue,
    },
    Agent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<AgentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overrides: Option<AgentOverride>,
        output_globs: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        required_output: Option<OutputKind>,
    },
    Code {
        language: CodeLanguage,
        script: String,
        output_kind: OutputKind,
        #[serde(default)]
        writes_code: bool,
        #[serde(default = "default_code_timeout_secs")]
        timeout_secs: u32,
        #[serde(default)]
        env_names: Vec<String>,
        #[serde(default = "default_true")]
        reviewed: bool,
        /// The fields this code node's data must hold. Read only when `output_kind` is `Data`;
        /// `None` means any JSON object. Checked when the node ends: a missing field or a wrong
        /// type fails the node. Fields beyond the list are kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_fields: Option<Vec<projects_agents::DataFieldDef>>,
        /// The program it runs (a project file, its runner, fixed words, named inputs). `None`
        /// runs `script` by `language`, as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        program: Option<CodeProgramDef>,
    },
    Harness {
        cli_bin: String,
        args_template: Vec<String>,
        prompt_template: String,
        output_globs: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<AgentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness_id: Option<HarnessId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        env: Option<EnvChanges>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scratch_files: Option<Vec<ScratchFile>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        static_vars: Option<BTreeMap<String, String>>,
    },
    LoopController {
        policy: LoopPolicy,
    },
    Router {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route_field: Option<String>,
        #[serde(default)]
        routes: Vec<RouterBranchRule>,
    },
    /// A step node that runs another flow as a child session and returns what it returned
    /// (`child_sessions`). Not runnable until its executor is registered.
    SubFlow {
        flow_id: FlowId,
        /// The saved version of `flow_id` to run; `None` means the version at the top
        /// session's start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pinned_version: Option<NonZeroU32>,
        output_kind: OutputKind,
        /// What the child is asked; its `{...}` places are names of the flow context.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_template: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        given_bindings: Option<Vec<SubFlowGiven>>,
        /// The parent's folders the child may use; `None` means all of them, as they are.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder_access: Option<Vec<SubFlowFolderAccess>>,
        /// `None` means `SubFlowYolo::AsSession`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        yolo: Option<SubFlowYolo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<session_runtime::SessionGuardLimits>,
        /// In a per-card step: leave out the child's spec step when the card is a spec.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skip_spec_if_card_is_spec: Option<bool>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PortDirection {
    Input,
    Output,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PortSpec {
    pub id: PortId,
    pub label: String,
    pub data_type: PortDataType,
    pub required: bool,
    pub is_loop_feedback: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct NodePosition {
    #[specta(type = specta_typescript::Number)]
    pub x: f64,
    #[specta(type = specta_typescript::Number)]
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum EdgeInteraction {
    #[default]
    OutputHandoff,
    Conversation,
    NextRound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FlowInputMediaKind {
    Workspace,
    Text,
    Code,
    Image,
    Video,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FlowGateRole {
    AutoDecision,
    LoopRouter,
    HumanReview,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowNodeUiMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_loop_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_role: Option<FlowGateRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consult_agent_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_media_kind: Option<FlowInputMediaKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_member_ids: Option<Vec<NodeId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_patch: Option<AgentOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_tasks: Option<Vec<FlowNodeTurnTask>>,
    /// Files or folders the node may change, relative to its working folder (`.` is all of
    /// it). Feeds `OutputEvidence::owned_paths`; `None` means no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_paths: Option<Vec<String>>,
    /// Whether a rejection from this adviser stops YOLO from approving the card.
    /// Absent (`None`) means `true`. Valid only on an adviser (an enabled agent node with a
    /// `Verdict` output inside a step that gates each card with `GateKind::ApproveCard`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stops_yolo: Option<bool>,
}

fn deserialize_opt_step_id_list<'de, D>(deserializer: D) -> Result<Option<Vec<StepId>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StepIdListInput {
        Single(StepId),
        List(Vec<StepId>),
    }

    let opt = Option::<StepIdListInput>::deserialize(deserializer)?;
    Ok(opt.map(|input| match input {
        StepIdListInput::Single(step) => vec![step],
        StepIdListInput::List(steps) => steps,
    }))
}

fn deserialize_opt_trimmed_list<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let list = Option::<Vec<String>>::deserialize(deserializer)?;
    Ok(list.map(|items| {
        items
            .into_iter()
            .map(|item| item.trim().to_owned())
            .collect()
    }))
}

fn deserialize_opt_talk_lines<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<FlowTalkLineDef>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum TalkLineEntryInput {
        Full(FlowTalkLineDef),
        Pair(Vec<NodeId>),
    }

    let Some(entries) = Option::<Vec<TalkLineEntryInput>>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            TalkLineEntryInput::Full(def) => out.push(def),
            TalkLineEntryInput::Pair(pair) => {
                let [from_node, to_node]: [NodeId; 2] =
                    pair.try_into().map_err(|v: Vec<NodeId>| {
                        serde::de::Error::invalid_length(
                            v.len(),
                            &"two node IDs [from_node, to_node]",
                        )
                    })?;
                if from_node.as_str().trim().is_empty() || to_node.as_str().trim().is_empty() {
                    return Err(serde::de::Error::custom(
                        "talk_lines shorthand pair must contain non-empty node IDs",
                    ));
                }
                let id = format!("talk_{}_{}", from_node.as_str(), to_node.as_str());
                out.push(FlowTalkLineDef {
                    id,
                    from_node,
                    to_node,
                    direction: Some(TalkDirection::TwoWay),
                    turn_id: None,
                    enabled: None,
                    max_messages: None,
                    purpose: None,
                    step_overrides: None,
                });
            }
        }
    }
    Ok(Some(out))
}

/// The longest name a step may have, in characters (`FlowTurnDef::title`).
pub const STEP_NAME_MAX_CHARS: usize = 40;

/// Names the flow protocol keeps for itself; no step id is one of them. `input`, `round`,
/// `previous` and `given` open a name of the flow context; `none`, `end` and `next_round` are
/// where a route may point.
pub const RESERVED_STEP_IDS: [&str; 7] = [
    "input",
    "round",
    "previous",
    "given",
    "none",
    "end",
    "next_round",
];

/// What the session was asked, as a source a step takes from (`StepInputDef`).
pub const FLOW_INPUT_SOURCE: &str = "input";

/// How much a step takes of one value in its reach (`FlowTurnDef::inputs`). `source` is
/// [`FLOW_INPUT_SOURCE`] or the id of a node of an earlier step. An entry narrows a value and
/// never brings one in reach: a forward edge into the step does that, and what the session was
/// asked is always in reach. A value with no entry is taken whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum StepInputDef {
    /// The whole value.
    Whole { source: String },
    /// Only the named top-level fields of a structured value. A field the value does not have
    /// is left out; a value that is not structured hands nothing.
    SelectedFields { source: String, fields: Vec<String> },
    /// Nothing of it. The edge still orders the two steps.
    None { source: String },
}

impl StepInputDef {
    /// The value this entry narrows.
    #[must_use]
    pub fn source(&self) -> &str {
        match self {
            Self::Whole { source }
            | Self::SelectedFields { source, .. }
            | Self::None { source } => source,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowTurnDef {
    pub id: StepId,
    pub order_index: u32,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_kind: Option<OutputKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_turns: Option<u32>,
    /// The decision this step waits for once its output is in. `None` means it goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<StepGateDef>,
    /// "Wait for me": the session waits before this step starts, in every round, until the
    /// person says Continue or Stop here. Nothing decides it for them, YOLO included. Continue
    /// lets the step run for that round, reruns included (a repair, a review's re-entry, a card
    /// sent back, a resume after a cut): none asks again; a new round always asks. `None` means
    /// no. Read it through [`FlowTurnDef::waits_for_me`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_for_me: Option<bool>,
    /// How much this step takes of each value in its reach. `None` means all of each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<StepInputDef>>,
    /// Whether a node of this step may run another flow. `None` means yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_subflow: Option<bool>,
    /// Steps whose outputs must exist before this one starts, beyond what the graph implies.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_opt_step_id_list"
    )]
    #[specta(type = Option<Vec<StepId>>)]
    pub requires: Option<Vec<StepId>>,
    /// The app tools this step's agents may call. `None` means the engine's default set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_tools: Option<Vec<AgentToolName>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_fan_out: Option<bool>,
    /// Whether this step's agents may consult each other along talk lines. `None` means yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversations_allowed: Option<bool>,
    /// The launch choice that leaves this step out. `None` means the step always runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skippable_when: Option<StepSkipCondition>,
    /// Whether the step runs once or once per card. `None` means `StepMode::Standard`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_mode: Option<StepMode>,
    /// Named step outputs (`output_name`) that must exist before this step starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prerequisite_outputs: Option<Vec<String>>,
    /// The most cards a `PerCardLoop` step runs at once. `None` means two at a time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel_cards: Option<NonZeroU32>,
    /// The agent node of this flow that checks this step's output, outside the graph, and
    /// answers with a verdict. `None` means the output is not checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_by: Option<NodeId>,
    /// How many times a failed check sends the output back for revision before a person is
    /// asked; at most [`MAX_CHECK_RETRIES`]. `None` means [`DEFAULT_CHECK_RETRIES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_check_retries: Option<NonZeroU32>,
    /// Documents of record of this step that later steps must not change once its check has
    /// passed. Each is a path relative to the session's documents folder, as in
    /// `OutputContract::Text::expected_files`, kept trimmed: one file (no pattern) that this
    /// step's own agents declare. Needs `check_by`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_opt_trimmed_list"
    )]
    #[specta(type = Option<Vec<String>>)]
    pub protected_documents: Option<Vec<String>>,
    /// Whether later steps' agents are refused any change to this step's `protected_documents`
    /// once its check has passed. `None` means no. Needs `check_by`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forbid_protected_doc_edits: Option<bool>,
    /// Whether this step's agents may consult agents outside the round going on. `None` means
    /// yes; `Some(false)` stops this step's agents from consulting agents outside the round
    /// (D-028).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_off_round_consults: Option<bool>,
    /// Whether this step's agents may ask the person. `None` means the flow's
    /// `question_policy` ([`QuestionAskingPolicy`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_policy: Option<QuestionAskingPolicy>,
    /// Where this step stands against the card rounds. `None` means `Main`. Read it through
    /// [`FlowTurnDef::effective_segment`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment: Option<StepSegment>,
    /// When an `After` step runs. `None` means `EachRound`. Read it through
    /// [`FlowTurnDef::effective_after_cadence`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_cadence: Option<AfterCadence>,
}

impl FlowTurnDef {
    /// Whether the session waits for the person before this step starts: `wait_for_me`, or the
    /// older spelling, a `gate` of kind `PreTurnWaitForMe`.
    #[must_use]
    pub fn waits_for_me(&self) -> bool {
        self.wait_for_me == Some(true)
            || matches!(&self.gate, Some(gate) if gate.kind == GateKind::PreTurnWaitForMe)
    }
}

/// The most revisions a step check may ask for (`FlowTurnDef::max_check_retries`).
pub const MAX_CHECK_RETRIES: u32 = 5;
/// The revisions a step check asks for when its step sets no cap.
pub const DEFAULT_CHECK_RETRIES: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowRoundDef {
    pub id: String,
    pub order_index: u32,
    pub short_label: String,
    pub title: String,
    pub turn_ids: Vec<StepId>,
    pub auto_advance: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowGraphUiMeta {
    pub turns: Vec<FlowTurnDef>,
    pub is_template: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds: Option<Vec<FlowRoundDef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_round_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_file_path: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_opt_talk_lines"
    )]
    #[specta(type = Option<Vec<FlowTalkLineDef>>)]
    pub talk_lines: Option<Vec<FlowTalkLineDef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prerequisites: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_index: Option<u32>,
    /// What YOLO does by default for sessions of this flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_yolo: Option<YoloConfig>,
    /// Imported flow nodes that requested a write-capable plugin switch and have not been approved
    /// yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unapproved_write_switch_node_ids: Option<Vec<NodeId>>,
    /// Default round dashboard pins declared by this flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_pins: Option<Vec<FlowDefaultPinDef>>,
    /// `FlowConfigFile::default_responder_agent_id`, carried on the graph so saving the graph
    /// keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_responder_agent_id: Option<AgentId>,
    /// `FlowConfigFile::question_policy`, carried on the graph so saving the graph keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_policy: Option<QuestionAskingPolicy>,
    /// `FlowConfigFile::max_questions_per_asking`, carried on the graph so saving the graph
    /// keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_questions_per_asking: Option<NonZeroU32>,
    /// How the flow repeats its steps (`FlowConfigFile::repeat`), carried both ways so the
    /// editor saves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<FlowRepeat>,
    /// What the flow takes and returns (`FlowConfigFile::interface`), carried both ways.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<Box<FlowInterfaceDef>>,
    /// When the flow was archived (`FlowConfigFile::archived_at_utc_ms`), carried both ways.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub archived_at_utc_ms: Option<i64>,
    /// When the flow was deleted; missing means it is not. A deleted flow stays in Recently
    /// Deleted for 7 days and can be restored until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub deleted_at_utc_ms: Option<i64>,
    /// The values the session running this graph was given (`given.<name>`); never saved with
    /// a flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<BTreeMap<String, String>>,
}

/// Where a declarative flow pin reads its value each round.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DashboardPinSource {
    /// A KPI reported by an agent via the `report_kpi` tool.
    Kpi { kpi_name: String },
    /// A field extracted from a step's output (dot path or JSON pointer).
    StepOutput { step_id: StepId, field_path: String },
    /// A field extracted from a specific node's output (dot path or JSON pointer).
    NodeOutput { node_id: NodeId, field_path: String },
}

/// Kind of value stored in a round dashboard point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DashboardValueKind {
    Number,
    List,
    Text,
    Boolean,
    Json,
}

/// One default pin declared on a flow so sessions chart or list it across rounds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowDefaultPinDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub source: DashboardPinSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_kind: Option<DashboardValueKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowEndpointNodeDef {
    pub node_id: NodeId,
    pub label: String,
    pub position: NodePosition,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowInputBindingDef {
    pub node_id: NodeId,
    pub label: String,
    pub media_kind: FlowInputMediaKind,
    pub value: FlowValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    pub position: NodePosition,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowAgentBindingDef {
    pub node_id: NodeId,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_kind: Option<OutputKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_loop_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_role: Option<FlowGateRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consult_agent_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_globs: Option<Vec<String>>,
    pub position: NodePosition,
    /// This node's changes to its agent (the flow-node layer of the scoped overrides).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<AgentOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_patch: Option<AgentOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_tasks: Option<Vec<FlowNodeTurnTask>>,
    /// See `FlowNodeUiMeta::owned_paths`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_paths: Option<Vec<String>>,
    /// See `FlowNodeUiMeta::stops_yolo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stops_yolo: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowCodeBindingDef {
    pub node_id: NodeId,
    pub label: String,
    pub language: CodeLanguage,
    pub script: String,
    pub output_kind: OutputKind,
    #[serde(default)]
    pub writes_code: bool,
    #[serde(default = "default_code_timeout_secs")]
    pub timeout_secs: u32,
    #[serde(default)]
    pub env_names: Vec<String>,
    #[serde(default = "default_true")]
    pub reviewed: bool,
    /// The fields this code node's data must hold. Read only when `output_kind` is `Data`;
    /// `None` means any JSON object. Checked when the node ends: a missing field or a wrong
    /// type fails the node. Fields beyond the list are kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_fields: Option<Vec<projects_agents::DataFieldDef>>,
    /// See `NodeKind::Code::program`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<CodeProgramDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_loop_id: Option<NodeId>,
    pub position: NodePosition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CodeNodeStdinPayload {
    pub run_id: RunId,
    pub node_id: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
    pub iteration: u32,
    pub output_kind: OutputKind,
    pub workspace_root: PathBuf,
    pub inputs: BTreeMap<PortId, FlowValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// A node that writes code: each other writable Git folder of the run, by its name in the
    /// run (the slug of its label), in the node's worktree of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<BTreeMap<String, PathBuf>>,
    /// The program's named inputs by name (`CodeProgramDef::inputs`), written `"in"`.
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    pub named: Option<BTreeMap<String, serde_json::Value>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CodeNodeTestRunRequest {
    pub workspace_root: PathBuf,
    pub language: CodeLanguage,
    pub script: String,
    pub output_kind: OutputKind,
    #[serde(default)]
    pub writes_code: bool,
    #[serde(default = "default_code_timeout_secs")]
    pub timeout_secs: u32,
    #[serde(default)]
    pub env_names: Vec<String>,
    #[serde(default)]
    pub inputs: BTreeMap<PortId, FlowValue>,
    /// See `NodeKind::Code::program`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<CodeProgramDef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CodeNodeTestRunResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parsed_output: Option<FlowValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    pub stdout: String,
    pub stderr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One printed line of a Code node's program, masked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CodeLogLine {
    pub stream: LogStream,
    pub text: String,
}

/// A Code node of a session as its views show it: where it is, how long it takes here, what it
/// printed and what was read from it. Read from the project's stored events; nothing is kept for
/// it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionCodeNodeView {
    pub node_id: NodeId,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    pub status: NodeRunStatus,
    /// The round it is in or last ran (1 for a node outside a loop).
    pub round: u32,
    /// The round cap of the loop it sits in; `None` outside a loop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<u32>,
    /// When it started; set while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub started_at_utc_ms: Option<i64>,
    /// How long its last ended run took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub last_ms: Option<u64>,
    /// The median of its last successful runs in this project (`code_timing::typical_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub typical_ms: Option<u64>,
    /// How many runs `typical_ms` is read from.
    pub samples: u32,
    /// The last value read from what it printed, masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Its last printed lines, masked, oldest first.
    pub log: Vec<CodeLogLine>,
    /// When its last run wrote files it does not keep (it doesn't change the project), the
    /// line that names them, masked: "It wrote 2 files that were not kept, ...".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_kept: Option<String>,
}

/// `GET /api/sessions/{id}/code-nodes`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionCodeNodesResponse {
    pub nodes: Vec<SessionCodeNodeView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowLoopBindingDef {
    pub node_id: NodeId,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    pub member_node_ids: Vec<NodeId>,
    pub policy: LoopPolicy,
    pub position: NodePosition,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowConnectionDef {
    pub id: String,
    pub from_node: NodeId,
    pub from_port: PortId,
    pub to_node: NodeId,
    pub to_port: PortId,
    pub kind: EdgeKind,
    pub interaction: EdgeInteraction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_out: Option<bool>,
    /// How the upstream output reaches the target; `None` means `HandoffMode::Brief`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_mode: Option<HandoffMode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowConfigFile {
    pub schema_version: u32,
    pub flow_id: FlowId,
    pub name: String,
    pub description: String,
    pub is_template: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_badge: Option<String>,
    pub engine_class: String,
    pub start_node: FlowEndpointNodeDef,
    pub end_node: FlowEndpointNodeDef,
    #[serde(default)]
    pub rounds: Vec<FlowRoundDef>,
    pub turns: Vec<FlowTurnDef>,
    pub inputs: Vec<FlowInputBindingDef>,
    pub agents: Vec<FlowAgentBindingDef>,
    pub loops: Vec<FlowLoopBindingDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routers: Option<Vec<FlowRouterBindingDef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_nodes: Option<Vec<FlowCodeBindingDef>>,
    /// Step nodes that run another flow (`NodeKind::SubFlow`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subflow_nodes: Option<Vec<FlowSubFlowBindingDef>>,
    pub connections: Vec<FlowConnectionDef>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_opt_talk_lines"
    )]
    #[specta(type = Option<Vec<FlowTalkLineDef>>)]
    pub talk_lines: Option<Vec<FlowTalkLineDef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prerequisites: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<FlowSettings>,
    /// Position in lists. Files without it follow, ordered by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_index: Option<u32>,
    /// The minutes of each appetite and how far a plan may go past it; missing means
    /// `FlowAppetitePolicy::default()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appetite: Option<FlowAppetitePolicy>,
    /// Default round dashboard pins declared by this flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_pins: Option<Vec<FlowDefaultPinDef>>,
    /// The agent that answers a session chat message that mentions nobody, by the id of its
    /// definition (`agents/<id>.json`); it need not be a node of the flow. `None`: the flow
    /// names none and the app's coordinator answers. A session reads it from the flow as
    /// launched, so a later edit does not change a running session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_responder_agent_id: Option<AgentId>,
    /// Whether the flow's agents may ask the person; a step's own `question_policy` wins.
    /// `None` means [`QuestionAskingPolicy::Never`]. A session reads it from the flow as
    /// launched, so a later edit does not change a running session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_policy: Option<QuestionAskingPolicy>,
    /// The most questions one `ask_user` call of this flow's agents may hold. `None` means
    /// [`QUESTIONS_PER_ASKING_DEFAULT`]; a value above [`QUESTIONS_PER_ASKING_MAX`] is refused
    /// when the flow is written. Read from the flow as launched, like `question_policy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_questions_per_asking: Option<NonZeroU32>,
    /// How a session of this flow repeats its steps; missing means once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<FlowRepeat>,
    /// What the flow takes (`given.<name>`) and returns to a flow step that runs it; missing
    /// means it takes nothing and returns what its last step's last nodes return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<Box<FlowInterfaceDef>>,
    /// When the flow was archived; missing means it is not. An archived flow is left out of
    /// lists to start from, and the flow steps that run it keep running it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub archived_at_utc_ms: Option<i64>,
    /// The version of this definition, raised by whoever ships a new one; missing means 1.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_definition_version"
    )]
    #[specta(type = Option<NonZeroU32>)]
    pub definition_version: Option<NonZeroU32>,
    /// Keys this version does not know, kept as they were (Rust-only).
    #[serde(
        flatten,
        skip_serializing_if = "crate::storage::UnknownKeys::is_empty",
        deserialize_with = "deserialize_definition_extra"
    )]
    #[specta(skip)]
    pub extra: UnknownKeys,
}

/// `definition_version` of a flow or agent file: when present, an integer of 1 or more (the
/// error names the field). A file without it (or with `null`) is version 1.
///
/// # Errors
/// Any other value that is not an integer from 1 to `u32::MAX`.
pub fn deserialize_definition_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<NonZeroU32>, D::Error> {
    let Some(value) = Option::<serde_json::Value>::deserialize(deserializer)? else {
        return Ok(None);
    };
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .and_then(NonZeroU32::new)
        .map(Some)
        .ok_or_else(|| {
            serde::de::Error::custom(format!(
                "definition_version: must be an integer of 1 or more, got {value}"
            ))
        })
}

/// The unknown keys of a flow or agent file, without `update_available_version`: the daemon works
/// that out when it reads, so a file that carries it is not refused and the key is not kept.
///
/// # Errors
/// Only what reading the keys as a map fails on.
pub fn deserialize_definition_extra<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<UnknownKeys, D::Error> {
    let mut keys = UnknownKeys::deserialize(deserializer)?;
    let _ = keys.remove("update_available_version");
    Ok(keys)
}

/// The `definition_version` a write of a flow or agent file carries. `stored` is `None` when no
/// file exists yet and `Some(its version)` when one does. A version the write brings wins; else a
/// stored file keeps its own, none included (none means 1); only a first copy, with no file at
/// all, takes the shipped definition's.
#[must_use]
pub fn definition_version_to_write(
    incoming: Option<NonZeroU32>,
    stored: Option<Option<NonZeroU32>>,
    shipped: Option<NonZeroU32>,
) -> Option<NonZeroU32> {
    incoming.or(stored.unwrap_or(shipped))
}

/// The version a user copy of a shipped definition is offered: the shipped one, when its
/// `definition_version` is higher than the copy's (a missing version counts as 1 on both sides).
/// A changed shipped file whose version was not raised offers nothing.
#[must_use]
pub fn definition_update_available(
    installed: Option<NonZeroU32>,
    shipped: Option<NonZeroU32>,
) -> Option<NonZeroU32> {
    let shipped = shipped.unwrap_or(NonZeroU32::MIN);
    (shipped > installed.unwrap_or(NonZeroU32::MIN)).then_some(shipped)
}

/// `appetite` of a flow file: the minutes of active work each appetite allows, and the ratio a
/// plan's preselected cards may reach before the plan is refused. Checked when the file is
/// read: minutes above 0 and ascending (small, medium, large), `overflow_ratio` at least 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Type)]
pub struct FlowAppetitePolicy {
    pub small_minutes: u32,
    pub medium_minutes: u32,
    pub large_minutes: u32,
    #[specta(type = specta_typescript::Number)]
    pub overflow_ratio: f64,
}

impl Default for FlowAppetitePolicy {
    fn default() -> Self {
        Self {
            small_minutes: 15,
            medium_minutes: 60,
            large_minutes: 240,
            overflow_ratio: 1.5,
        }
    }
}

impl FlowAppetitePolicy {
    /// # Errors
    /// Minutes of 0 or not ascending, or an `overflow_ratio` below 1 (or not a number).
    pub fn validate(&self) -> Result<(), String> {
        let (s, m, l) = (self.small_minutes, self.medium_minutes, self.large_minutes);
        if s == 0 || s >= m || m >= l {
            return Err(format!(
                "appetite: minutes must be above 0 and ascending, got {s}, {m}, {l}"
            ));
        }
        if !(self.overflow_ratio >= 1.0 && self.overflow_ratio.is_finite()) {
            return Err(format!(
                "appetite.overflow_ratio: {} is below 1",
                self.overflow_ratio
            ));
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for FlowAppetitePolicy {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // A key left out takes its default; the whole policy is checked after.
        fn small() -> u32 {
            FlowAppetitePolicy::default().small_minutes
        }
        fn medium() -> u32 {
            FlowAppetitePolicy::default().medium_minutes
        }
        fn large() -> u32 {
            FlowAppetitePolicy::default().large_minutes
        }
        fn ratio() -> f64 {
            FlowAppetitePolicy::default().overflow_ratio
        }
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default = "small")]
            small_minutes: u32,
            #[serde(default = "medium")]
            medium_minutes: u32,
            #[serde(default = "large")]
            large_minutes: u32,
            #[serde(default = "ratio")]
            overflow_ratio: f64,
        }
        let raw = Raw::deserialize(deserializer)?;
        let policy = Self {
            small_minutes: raw.small_minutes,
            medium_minutes: raw.medium_minutes,
            large_minutes: raw.large_minutes,
            overflow_ratio: raw.overflow_ratio,
        };
        policy.validate().map_err(serde::de::Error::custom)?;
        Ok(policy)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExportSecretWarning {
    pub location: String,
    pub pattern_id: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ImportQuarantineReport {
    pub unreviewed_code_node_ids: Vec<NodeId>,
    pub requested_write_switch_node_ids: Vec<NodeId>,
    pub required_env_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved_agent_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_env_names: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ImportFlowResponse {
    pub flow: FlowGraph,
    pub quarantine: ImportQuarantineReport,
    /// The flow's name in the imported file when another flow already had it: the flow was
    /// saved as `Name 2` (or the next free number) instead (EPC-012 FTR-EXPORT).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowConfigFileDocument {
    pub flow_id: FlowId,
    pub is_template: bool,
    pub engine_class: String,
    pub file_path: String,
    pub config: FlowConfigFile,
    pub raw_json: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_warnings: Option<Vec<ExportSecretWarning>>,
    /// The plugin whose contributed file this template comes from, while that plugin is on;
    /// missing for shipped and user templates (a user file with the same id wins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_plugin_id: Option<PluginId>,
    /// A newer shipped version of this definition, when there is one. Worked out when the file is
    /// read, never stored in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_available_version: Option<NonZeroU32>,
}

/// A user copy of a shipped flow template or agent whose shipped definition has a higher
/// `definition_version` (`GET /api/definition-updates`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DefinitionUpdate {
    pub id: String,
    pub installed_version: NonZeroU32,
    pub available_version: NonZeroU32,
}

/// `GET /api/definition-updates`: the flow templates and the global agents a newer shipped
/// version is offered for, each list sorted by id. Worked out when read, never stored.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DefinitionUpdates {
    pub flow_templates: Vec<DefinitionUpdate>,
    pub agents: Vec<DefinitionUpdate>,
}

/// One entry of `GET /api/flow-graph-templates`: the compiled template and, for a template a
/// plugin contributes, that plugin (missing for shipped and user templates).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowTemplateListEntry {
    #[serde(flatten)]
    pub graph: FlowGraph,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_plugin_id: Option<PluginId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstantiateTemplateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InstantiateTemplateResponse {
    pub flow: FlowGraph,
    pub created_agents: Vec<AgentProfile>,
    pub reused_agent_ids: Vec<AgentId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowNode {
    pub id: NodeId,
    pub label: String,
    pub position: NodePosition,
    pub kind: NodeKind,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_meta: Option<FlowNodeUiMeta>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowEdge {
    pub id: String,
    pub source_node: NodeId,
    pub source_port: PortId,
    pub target_node: NodeId,
    pub target_port: PortId,
    pub kind: EdgeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction: Option<EdgeInteraction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_out: Option<bool>,
    /// How the upstream output reaches the target; `None` means `HandoffMode::Brief`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_mode: Option<HandoffMode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowGraph {
    pub id: FlowId,
    pub name: String,
    pub description: String,
    pub nodes: Vec<FlowNode>,
    pub edges: Vec<FlowEdge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_meta: Option<FlowGraphUiMeta>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowSummary {
    pub id: FlowId,
    pub name: String,
    pub description: String,
    pub node_count: u32,
    pub edge_count: u32,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_version_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub last_run_at_utc_ms: Option<u64>,
    /// `FlowConfigFile::archived_at_utc_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub archived_at_utc_ms: Option<i64>,
    /// When the flow was deleted; missing means it is not. A deleted flow stays in Recently
    /// Deleted for 7 days and can be restored until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub deleted_at_utc_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum AgentNotRunnableReason {
    HarnessNotInstalled { harness_id: HarnessId },
    UnknownHarness { harness_id: HarnessId },
    CustomProgram,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ValidationError {
    DuplicateNodeId {
        node_id: NodeId,
    },
    DuplicateEdgeId {
        edge_id: String,
    },
    MissingNode {
        edge_id: String,
        node_id: NodeId,
    },
    MissingPort {
        edge_id: String,
        node_id: NodeId,
        port_id: PortId,
        direction: PortDirection,
    },
    IncompatiblePortTypes {
        edge_id: String,
        source_type: PortDataType,
        target_type: PortDataType,
    },
    InvalidLoopBackTarget {
        edge_id: String,
        target_node: NodeId,
        target_port: PortId,
    },
    InvalidEndConnection {
        edge_id: String,
        node_id: NodeId,
    },
    UnguardedCycle {
        nodes: Vec<NodeId>,
    },
    AgentNotChosen {
        node_id: NodeId,
    },
    UnknownAgent {
        node_id: NodeId,
        agent_id: AgentId,
    },
    AgentNotRunnable {
        node_id: NodeId,
        agent_id: AgentId,
        reason: AgentNotRunnableReason,
    },
    RawCommandNode {
        node_id: NodeId,
    },
    InvalidOutputGlob {
        node_id: NodeId,
        pattern: String,
    },
    InvalidStopsYolo {
        node_id: NodeId,
    },
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ValidationSeverity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ValidationDiagnostic {
    pub severity: ValidationSeverity,
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_id: Option<NodeId>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct ValidateFlowRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<FlowGraph>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ValidateFlowResponse {
    pub valid: bool,
    pub errors: Vec<ValidationDiagnostic>,
    pub warnings: Vec<ValidationDiagnostic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum RunStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum NodeRunStatus {
    Pending,
    Running,
    Succeeded,
    Skipped,
    Failed,
    Cancelled,
    RolledBack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LogStream {
    Stdout,
    Stderr,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawLogChunk {
    pub node_id: NodeId,
    pub stream: LogStream,
    pub bytes: Vec<u8>,
    pub timestamp_unix_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct NodeExecutionSnapshot {
    pub node_id: NodeId,
    pub status: NodeRunStatus,
    pub iteration: u32,
    pub token_usage: TokenUsage,
    pub quota_status: QuotaStatus,
    pub break_reason: Option<BreakReason>,
    pub outputs: BTreeMap<PortId, FlowValue>,
    pub log_asset: Option<AssetHandle>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composed_prompt: Option<ComposedSystemPrompt>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RunSummary {
    pub run_id: RunId,
    pub flow_id: FlowId,
    pub status: RunStatus,
    #[specta(type = specta_typescript::Number)]
    pub started_at_ms: u64,
    #[specta(type = Option<specta_typescript::Number>)]
    pub finished_at_ms: Option<u64>,
    pub total_tokens: TokenUsage,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StartRunRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StartRunResponse {
    pub run_id: RunId,
    pub flow_id: FlowId,
    pub status: RunStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CancelRunResponse {
    pub run_id: RunId,
    pub cancelled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RunResultBranch {
    pub node_id: NodeId,
    pub branch: String,
    pub commit: String,
    /// The linked folder whose repository holds the branch; `None` for the primary folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RunDetailsResponse {
    pub summary: RunSummary,
    pub nodes: Vec<NodeExecutionSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_branches: Option<Vec<RunResultBranch>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub enum RunEvent {
    RunStateChanged {
        run_id: RunId,
        status: RunStatus,
        #[specta(type = specta_typescript::Number)]
        timestamp_unix_ms: u64,
        error: Option<String>,
    },
    NodeStateChanged {
        run_id: RunId,
        node_id: NodeId,
        status: NodeRunStatus,
        iteration: u32,
        #[specta(type = specta_typescript::Number)]
        timestamp_unix_ms: u64,
        error: Option<String>,
        /// The work invocation behind this state, when one runs the node (its record is
        /// `GET /api/invocations/{id}` once it ends). Absent for the coordinator's own changes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invocation_id: Option<String>,
    },
    NodeTelemetry {
        run_id: RunId,
        node_id: NodeId,
        iteration: u32,
        token_usage: TokenUsage,
        run_tokens: TokenUsage,
        quota_status: QuotaStatus,
    },
    NodeLogChunk {
        run_id: RunId,
        node_id: NodeId,
        stream: LogStream,
        text: String,
        #[specta(type = specta_typescript::Number)]
        timestamp_unix_ms: u64,
    },
    NodeOutputProduced {
        run_id: RunId,
        node_id: NodeId,
        port_id: PortId,
        value: FlowValue,
    },
    LoopBreakTriggered {
        run_id: RunId,
        node_id: NodeId,
        iteration: u32,
        reason: BreakReason,
        rolled_back_to_ref: Option<String>,
    },
    NodeLogSealed {
        run_id: RunId,
        node_id: NodeId,
        log_asset: AssetHandle,
    },
    /// A loop or stall guard counting toward its limit on a running node, before it trips.
    GuardWarning(session_runtime::GuardWarningEvent),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ApiErrorResponse {
    pub code: String,
    pub message: String,
    pub validation_errors: Vec<ValidationError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<FieldValidationError>>,
}

/// Canonical port IDs shared by engine, harnesses, daemon, and UI plugins.
pub mod ports {
    pub const START_OUT: &str = "out";
    pub const END_IN: &str = "in";

    pub const INPUT_OUT: &str = "out";

    pub const HARNESS_IN_WORKSPACE: &str = "workspace";
    pub const HARNESS_IN_PROMPT: &str = "prompt";
    pub const HARNESS_IN_ASSET: &str = "asset";
    pub const HARNESS_IN_FEEDBACK: &str = "feedback";

    pub const HARNESS_OUT_WORKSPACE: &str = "workspace";
    pub const HARNESS_OUT_RESULT: &str = "result";
    pub const HARNESS_OUT_TEXT: &str = "text";
    pub const HARNESS_OUT_ASSET: &str = "asset";

    pub const LOOP_IN: &str = "in";
    pub const LOOP_FEEDBACK: &str = "feedback";
    pub const LOOP_CONTINUE: &str = "continue";
    pub const LOOP_EXIT: &str = "exit";
    pub const LOOP_BREAK_REASON: &str = "break_reason";

    pub const ROUTER_IN: &str = "in";
    pub const ROUTER_OUT: &str = "out";
}

fn port(id: impl Into<PortId>, label: impl Into<String>, data_type: PortDataType) -> PortSpec {
    PortSpec {
        id: id.into(),
        label: label.into(),
        data_type,
        required: false,
        is_loop_feedback: false,
    }
}

/// Constructs canonical default input/output port specifications for a given `NodeKind`.
#[must_use]
pub fn default_ports_for_kind(kind: &NodeKind) -> (Vec<PortSpec>, Vec<PortSpec>) {
    match kind {
        NodeKind::Start {} => (
            Vec::new(),
            vec![port(ports::START_OUT, "Start", PortDataType::Text)],
        ),
        NodeKind::End {} => (Vec::new(), Vec::new()),
        NodeKind::Input { value } => {
            let data_type = value.data_type().unwrap_or(PortDataType::Any);
            (
                Vec::new(),
                vec![port(ports::INPUT_OUT, "Output", data_type)],
            )
        }
        NodeKind::Agent { .. }
        | NodeKind::Code { .. }
        | NodeKind::Harness { .. }
        | NodeKind::SubFlow { .. } => (
            vec![
                port(
                    ports::HARNESS_IN_WORKSPACE,
                    "Workspace",
                    PortDataType::Workspace,
                ),
                port(ports::HARNESS_IN_PROMPT, "Prompt", PortDataType::Text),
                port(ports::HARNESS_IN_ASSET, "Asset", PortDataType::Asset),
                port(ports::HARNESS_IN_FEEDBACK, "Feedback", PortDataType::Any),
            ],
            vec![
                port(
                    ports::HARNESS_OUT_WORKSPACE,
                    "Workspace",
                    PortDataType::Workspace,
                ),
                port(ports::HARNESS_OUT_RESULT, "Result JSON", PortDataType::Json),
                port(ports::HARNESS_OUT_TEXT, "Stdout Text", PortDataType::Text),
                port(
                    ports::HARNESS_OUT_ASSET,
                    "Output Asset",
                    PortDataType::Asset,
                ),
            ],
        ),
        NodeKind::LoopController { .. } => (
            vec![
                port(ports::LOOP_IN, "Entry", PortDataType::Any),
                PortSpec {
                    is_loop_feedback: true,
                    ..port(ports::LOOP_FEEDBACK, "Loop Feedback", PortDataType::Any)
                },
            ],
            vec![
                port(ports::LOOP_CONTINUE, "Continue", PortDataType::Any),
                port(ports::LOOP_EXIT, "Exit", PortDataType::Any),
                port(ports::LOOP_BREAK_REASON, "Break Reason", PortDataType::Json),
            ],
        ),
        NodeKind::Router { routes, .. } => {
            let outputs = if routes.is_empty() {
                vec![port(ports::ROUTER_OUT, "Out", PortDataType::Any)]
            } else {
                routes
                    .iter()
                    .map(|rule| {
                        let id = rule
                            .target_port
                            .clone()
                            .unwrap_or_else(|| PortId::from(rule.id.as_str()));
                        let label = rule.label.clone().unwrap_or_else(|| {
                            if rule.is_default {
                                "Default".to_owned()
                            } else {
                                rule.id.clone()
                            }
                        });
                        port(id, label, PortDataType::Any)
                    })
                    .collect()
            };
            (
                vec![PortSpec {
                    required: true,
                    ..port(ports::ROUTER_IN, "In", PortDataType::Any)
                }],
                outputs,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_compatibility_matches_spec() {
        assert!(PortDataType::Text.is_compatible_with(PortDataType::Text));
        assert!(PortDataType::Text.is_compatible_with(PortDataType::Any));
        assert!(PortDataType::Workspace.is_compatible_with(PortDataType::Any));
        assert!(!PortDataType::Text.is_compatible_with(PortDataType::Workspace));
        assert!(!PortDataType::Any.is_compatible_with(PortDataType::Workspace));
    }

    #[test]
    fn token_usage_saturates() {
        let a = TokenUsage {
            input_tokens: u64::MAX,
            output_tokens: 10,
        };
        assert_eq!(a.total(), u64::MAX);
    }

    #[test]
    fn typescript_export_renders_core_contracts() {
        let rendered = export::render_typescript();
        assert!(rendered.is_ok());
        if let Ok(ts) = rendered {
            assert!(ts.contains("export type FlowGraph"));
            assert!(ts.contains("export type LoopPolicy"));
            assert!(ts.contains("export type RunEvent"));
            assert!(ts.contains("export type HandoffMode"));
            assert!(ts.contains("export type TalkDirection"));
            assert!(ts.contains("export type RouterBranchRule"));
            assert!(ts.contains("export type FlowRouterBindingDef"));
            assert!(ts.contains("export type FlowNodeTurnTask"));
            assert!(ts.contains("export type FlowTalkLineDef"));
            assert!(ts.contains("export type FlowOverviewTurnSummary"));
            assert!(ts.contains("export type FlowOverviewResponse"));
            assert!(ts.contains("export type ExportSecretWarning"));
            assert!(ts.contains("export type ImportQuarantineReport"));
            assert!(ts.contains("export type ImportFlowResponse"));
            assert!(ts.contains("secret_warnings"));
            assert!(ts.contains("export type FlowDefaultPinDef"));
            assert!(ts.contains("export type DashboardPinSource"));
            assert!(ts.contains("export type DashboardValueKind"));
            assert!(ts.contains("export type DashboardPointRecord"));
            assert!(ts.contains("export type SessionDashboardPin"));
            assert!(ts.contains("export type SessionDashboardResponse"));
            assert!(ts.contains("export type PinDashboardMetricRequest"));
            assert!(ts.contains("export type ReportKpiToolArgs"));
        }
    }

    #[test]
    fn router_default_ports_cover_empty_and_rule_branches() {
        let empty_router = NodeKind::Router {
            route_field: None,
            routes: Vec::new(),
        };
        let (in_ports, out_ports) = default_ports_for_kind(&empty_router);
        assert_eq!(in_ports.len(), 1);
        assert_eq!(in_ports[0].id.as_str(), ports::ROUTER_IN);
        assert_eq!(in_ports[0].data_type, PortDataType::Any);
        assert!(in_ports[0].required);
        assert_eq!(out_ports.len(), 1);
        assert_eq!(out_ports[0].id.as_str(), ports::ROUTER_OUT);
        assert_eq!(out_ports[0].data_type, PortDataType::Any);

        let branched_router = NodeKind::Router {
            route_field: Some("verdict".to_owned()),
            routes: vec![
                RouterBranchRule {
                    id: "approve".to_owned(),
                    label: Some("Approved".to_owned()),
                    when: Some("verdict == 'approved'".to_owned()),
                    is_default: false,
                    target_port: Some(PortId::from("port_approve")),
                },
                RouterBranchRule {
                    id: "fallback".to_owned(),
                    label: None,
                    when: None,
                    is_default: true,
                    target_port: None,
                },
            ],
        };
        let (b_in, b_out) = default_ports_for_kind(&branched_router);
        assert_eq!(b_in.len(), 1);
        assert_eq!(b_out.len(), 2);
        assert_eq!(b_out[0].id.as_str(), "port_approve");
        assert_eq!(b_out[0].label, "Approved");
        assert_eq!(b_out[1].id.as_str(), "fallback");
        assert_eq!(b_out[1].label, "Default");
    }

    #[test]
    fn legacy_flow_config_file_round_trips_json() -> Result<(), Box<dyn std::error::Error>> {
        let raw = include_str!("../../../definitions/flows/tpl_parallel_fanout.json");
        let parsed: FlowConfigFile = serde_json::from_str(raw)?;
        assert!(parsed.routers.is_none());
        assert!(parsed.talk_lines.is_none());
        assert!(parsed.prerequisites.is_none());
        assert!(parsed.default_pins.is_none());

        let serialized = serde_json::to_string(&parsed)?;
        assert!(!serialized.contains("default_pins"));
        let reparsed: FlowConfigFile = serde_json::from_str(&serialized)?;
        assert_eq!(parsed, reparsed);
        Ok(())
    }

    #[test]
    fn a_flow_file_and_its_graph_keep_repeat_and_refuse_one_without_a_cap()
    -> Result<(), Box<dyn std::error::Error>> {
        let raw = include_str!("../../../definitions/flows/tpl_parallel_fanout.json");
        let file: serde_json::Value = serde_json::from_str(raw)?;
        let plain: FlowConfigFile = serde_json::from_value(file.clone())?;
        assert!(plain.repeat.is_none());
        assert!(serde_json::to_value(&plain)?.get("repeat").is_none());
        let meta = serde_json::json!({"turns": [], "is_template": false});
        for (repeat, ok) in [
            (serde_json::json!({"mode": {"kind": "once"}}), true),
            (
                serde_json::json!({"mode": {"kind": "rounds", "count": 3}, "delay_secs": 30}),
                true,
            ),
            (
                serde_json::json!({"mode": {"kind": "until_stopped", "max_rounds": 20},
                    "on_failed_step": "go_on", "max_tokens": 5000,
                    "rules": [{"when": "risk.verdict == \"fail\"", "ends": "round"}]}),
                true,
            ),
            (
                serde_json::json!({"mode": {"kind": "until_stopped"}}),
                false,
            ),
            (
                serde_json::json!({"mode": {"kind": "rounds", "count": 0}}),
                false,
            ),
        ] {
            let (mut with_file, mut with_meta) = (file.clone(), meta.clone());
            with_file["repeat"] = repeat.clone();
            with_meta["repeat"] = repeat.clone();
            let parsed_file = serde_json::from_value::<FlowConfigFile>(with_file);
            let parsed_meta = serde_json::from_value::<FlowGraphUiMeta>(with_meta);
            assert_eq!(
                (parsed_file.is_ok(), parsed_meta.is_ok()),
                (ok, ok),
                "{repeat}"
            );
            if let (Ok(parsed_file), Ok(parsed_meta)) = (parsed_file, parsed_meta) {
                assert_eq!(serde_json::to_value(&parsed_file)?["repeat"], repeat);
                assert_eq!(serde_json::to_value(&parsed_meta)?["repeat"], repeat);
            }
        }
        Ok(())
    }

    #[test]
    fn multi_turn_flow_config_with_routers_turn_tasks_and_talk_lines_round_trips()
    -> Result<(), Box<dyn std::error::Error>> {
        let config = FlowConfigFile {
            appetite: None,
            default_responder_agent_id: None,
            question_policy: None,
            max_questions_per_asking: None,
            repeat: None,
            interface: None,
            archived_at_utc_ms: None,
            default_pins: Some(vec![
                FlowDefaultPinDef {
                    name: "pass_rate".to_owned(),
                    label: Some("QA Pass Rate".to_owned()),
                    source: DashboardPinSource::Kpi {
                        kpi_name: "pass_rate".to_owned(),
                    },
                    value_kind: Some(DashboardValueKind::Number),
                    unit: Some("%".to_owned()),
                },
                FlowDefaultPinDef {
                    name: "build_risks".to_owned(),
                    label: None,
                    source: DashboardPinSource::StepOutput {
                        step_id: StepId::from("turn_build"),
                        field_path: "risks".to_owned(),
                    },
                    value_kind: Some(DashboardValueKind::List),
                    unit: None,
                },
            ]),
            definition_version: None,
            extra: Default::default(),
            schema_version: 1,
            flow_id: FlowId::from("flw_multi_turn_router"),
            name: "Multi-Turn Router Flow".to_owned(),
            description: "Tests routers, turn_tasks, conditional/fan-out connections, talk_lines"
                .to_owned(),
            is_template: false,
            template_badge: None,
            engine_class: "TurnRoundFlowEngine".to_owned(),
            start_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node-start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 20.0, y: 100.0 },
            },
            end_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node-end"),
                label: "End".to_owned(),
                position: NodePosition { x: 900.0, y: 100.0 },
            },
            rounds: Vec::new(),
            turns: vec![
                FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: StepId::from("turn_plan"),
                    order_index: 1,
                    title: "Plan".to_owned(),
                    description: "Create plan".to_owned(),
                    output_name: Some("plan".to_owned()),
                    output_kind: Some(OutputKind::Cards),
                    conversation_turns: Some(2),
                    gate: None,
                    requires: None,
                    app_tools: None,
                    optional: Some(false),
                    parallel_fan_out: Some(true),
                    conversations_allowed: None,
                    skippable_when: None,
                    step_mode: None,
                    prerequisite_outputs: None,
                    max_parallel_cards: None,
                    check_by: None,
                    max_check_retries: None,
                    protected_documents: None,
                    forbid_protected_doc_edits: None,
                },
                FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: StepId::from("turn_build"),
                    order_index: 2,
                    title: "Build".to_owned(),
                    description: "Implement plan".to_owned(),
                    output_name: Some("patch".to_owned()),
                    output_kind: Some(OutputKind::Code),
                    conversation_turns: None,
                    gate: None,
                    requires: Some(vec![StepId::from("turn_plan")]),
                    app_tools: None,
                    optional: Some(true),
                    parallel_fan_out: None,
                    conversations_allowed: None,
                    skippable_when: None,
                    step_mode: None,
                    prerequisite_outputs: None,
                    max_parallel_cards: None,
                    check_by: None,
                    max_check_retries: None,
                    protected_documents: None,
                    forbid_protected_doc_edits: None,
                },
            ],
            inputs: Vec::new(),
            agents: vec![FlowAgentBindingDef {
                node_id: NodeId::from("agent-lead"),
                label: "Tech Lead".to_owned(),
                agent_id: Some(AgentId::new("agt_starter_architect")),
                output_kind: Some(OutputKind::Verdict),
                turn_id: Some(StepId::from("turn_plan")),
                round_id: None,
                parent_loop_id: None,
                gate_role: None,
                consult_agent_names: None,
                output_globs: None,
                position: NodePosition { x: 260.0, y: 100.0 },
                overrides: None,
                override_patch: None,
                enabled: Some(true),
                turn_tasks: Some(vec![
                    FlowNodeTurnTask {
                        turn_id: StepId::from("turn_plan"),
                        task_prompt: Some("Draft architecture".to_owned()),
                        output_kind: Some(OutputKind::Cards),
                        position: Some(NodePosition { x: 260.0, y: 100.0 }),
                        parent_loop_id: None,
                    },
                    FlowNodeTurnTask {
                        turn_id: StepId::from("turn_build"),
                        task_prompt: Some("Review implementation".to_owned()),
                        output_kind: Some(OutputKind::Verdict),
                        position: Some(NodePosition { x: 260.0, y: 260.0 }),
                        parent_loop_id: None,
                    },
                ]),
                owned_paths: None,
                stops_yolo: None,
            }],
            loops: Vec::new(),
            routers: Some(vec![FlowRouterBindingDef {
                node_id: NodeId::from("router-gate"),
                label: "Verdict Router".to_owned(),
                turn_id: Some(StepId::from("turn_plan")),
                round_id: None,
                parent_loop_id: None,
                route_field: Some("verdict".to_owned()),
                routes: vec![
                    RouterBranchRule {
                        id: "approved".to_owned(),
                        label: Some("Approved".to_owned()),
                        when: Some("verdict == 'pass'".to_owned()),
                        is_default: false,
                        target_port: Some(PortId::from("pass")),
                    },
                    RouterBranchRule {
                        id: "fallback".to_owned(),
                        label: Some("Fallback".to_owned()),
                        when: None,
                        is_default: true,
                        target_port: None,
                    },
                ],
                position: NodePosition { x: 520.0, y: 100.0 },
                enabled: Some(true),
            }]),
            connections: vec![FlowConnectionDef {
                id: "conn-1".to_owned(),
                from_node: NodeId::from("agent-lead"),
                from_port: PortId::from(ports::HARNESS_OUT_RESULT),
                to_node: NodeId::from("router-gate"),
                to_port: PortId::from(ports::ROUTER_IN),
                kind: EdgeKind::Forward,
                interaction: EdgeInteraction::OutputHandoff,
                when: Some("ready == true".to_owned()),
                is_default: Some(false),
                fan_out: Some(true),
                handoff_mode: Some(HandoffMode::Summary),
            }],
            talk_lines: Some(vec![FlowTalkLineDef {
                id: "talk-1".to_owned(),
                from_node: NodeId::from("agent-lead"),
                to_node: NodeId::from("agent-peer"),
                direction: Some(TalkDirection::TwoWay),
                turn_id: Some(StepId::from("turn_plan")),
                enabled: None,
                max_messages: None,
                purpose: None,
                step_overrides: None,
            }]),
            prerequisites: Some(vec!["git".to_owned()]),
            settings: None,
            sort_index: Some(10),
            code_nodes: None,
            subflow_nodes: None,
        };

        let json = serde_json::to_string_pretty(&config)?;
        let decoded: FlowConfigFile = serde_json::from_str(&json)?;
        assert_eq!(config, decoded);
        Ok(())
    }

    /// Only a first copy (no file) takes the shipped version; a stored file keeps its own.
    #[test]
    fn a_written_version_falls_back_to_the_shipped_one_only_without_a_file() {
        let v = NonZeroU32::new;
        for (incoming, stored, shipped, written) in [
            (None, None, v(2), v(2)),
            (None, Some(None), v(2), None),
            (None, Some(v(1)), v(2), v(1)),
            (v(3), None, v(2), v(3)),
            (v(3), Some(v(1)), None, v(3)),
            (None, None, None, None),
        ] {
            assert_eq!(
                definition_version_to_write(incoming, stored, shipped),
                written,
                "{incoming:?} {stored:?} {shipped:?}"
            );
        }
    }

    /// A copy is offered the shipped version only when it is higher; missing counts as 1.
    #[test]
    fn definition_update_is_offered_only_for_a_higher_shipped_version() {
        let v = NonZeroU32::new;
        for (installed, shipped, offered) in [
            (v(1), v(2), v(2)),
            (None, None, None),
            (None, v(3), v(3)),
            (v(3), v(2), None),
            (v(2), v(2), None),
            (v(1), None, None),
        ] {
            assert_eq!(
                definition_update_available(installed, shipped),
                offered,
                "{installed:?} {shipped:?}"
            );
        }
    }

    /// `definition_version` of a flow or an agent file: missing (or null) is version 1, present
    /// must be an integer of 1 or more (the error names the field). `update_available_version` in a file is
    /// ignored and not written back.
    #[test]
    fn definition_version_is_checked_and_the_computed_update_key_is_dropped()
    -> Result<(), Box<dyn std::error::Error>> {
        fn check<T>(shipped: &str, version: fn(&T) -> Option<NonZeroU32>) -> Result<(), String>
        where
            T: serde::de::DeserializeOwned + Serialize,
        {
            let base: serde_json::Value =
                serde_json::from_str(shipped).map_err(|e| e.to_string())?;
            let cases = [
                (None, Ok(None)),
                (Some(serde_json::json!(1)), Ok(NonZeroU32::new(1))),
                (Some(serde_json::json!(7)), Ok(NonZeroU32::new(7))),
                (Some(serde_json::json!(0)), Err(())),
                (Some(serde_json::json!(-1)), Err(())),
                (Some(serde_json::json!(1.5)), Err(())),
                (Some(serde_json::json!("2")), Err(())),
                (Some(serde_json::Value::Null), Ok(None)),
                (Some(serde_json::json!(u64::from(u32::MAX) + 1)), Err(())),
            ];
            for (value, expected) in cases {
                let mut raw = base.clone();
                if let Some(value) = value.clone() {
                    raw["definition_version"] = value;
                }
                raw["update_available_version"] = serde_json::json!(9);
                match (serde_json::from_value::<T>(raw), expected) {
                    (Ok(parsed), Ok(want)) => {
                        assert_eq!(version(&parsed), want, "{value:?}");
                        let back = serde_json::to_value(&parsed).map_err(|e| e.to_string())?;
                        assert_eq!(back.get("update_available_version"), None);
                        let want = want.map(|v| serde_json::json!(v.get()));
                        assert_eq!(back.get("definition_version"), want.as_ref());
                    }
                    (Err(err), Err(())) => {
                        assert!(err.to_string().contains("definition_version"), "{err}");
                    }
                    (got, want) => return Err(format!("{value:?}: {:?} vs {want:?}", got.is_ok())),
                }
            }
            Ok(())
        }
        check::<FlowConfigFile>(
            include_str!("../../../definitions/flows/tpl_parallel_fanout.json"),
            |c| c.definition_version,
        )?;
        check::<AgentConfigFile>(
            include_str!("../../../definitions/agents/agt_cli_claude.json"),
            |c| c.definition_version,
        )?;
        Ok(())
    }

    #[test]
    fn flow_config_shorthand_talk_lines_and_turn_requires_canonicalize()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut raw: serde_json::Value = serde_json::from_str(include_str!(
            "../../../definitions/flows/tpl_parallel_fanout.json"
        ))?;
        let obj = raw.as_object_mut().ok_or("expected object")?;
        if let Some(turns) = obj.get_mut("turns").and_then(|v| v.as_array_mut())
            && let Some(first) = turns.first_mut().and_then(|v| v.as_object_mut())
        {
            first.insert("requires".to_owned(), serde_json::json!("step_0"));
        }
        obj.insert(
            "talk_lines".to_owned(),
            serde_json::json!([
                ["agent_a", "agent_b"],
                {
                    "id": "talk-explicit",
                    "from_node": "agent_b",
                    "to_node": "agent_c",
                    "direction": "one_way",
                    "turn_id": "step_1"
                }
            ]),
        );

        let parsed: FlowConfigFile = serde_json::from_value(raw)?;
        assert_eq!(parsed.turns[0].requires, Some(vec![StepId::from("step_0")]));
        let talks = parsed.talk_lines.as_ref().ok_or("expected talk_lines")?;
        assert_eq!(talks.len(), 2);
        assert_eq!(
            talks[0],
            FlowTalkLineDef {
                id: "talk_agent_a_agent_b".to_owned(),
                from_node: NodeId::from("agent_a"),
                to_node: NodeId::from("agent_b"),
                direction: Some(TalkDirection::TwoWay),
                turn_id: None,
                enabled: None,
                max_messages: None,
                purpose: None,
                step_overrides: None,
            }
        );
        assert_eq!(talks[1].id, "talk-explicit");
        assert_eq!(talks[1].direction, Some(TalkDirection::OneWay));

        let canonical_json = serde_json::to_value(&parsed)?;
        assert_eq!(
            canonical_json["turns"][0]["requires"],
            serde_json::json!(["step_0"])
        );
        assert!(canonical_json["talk_lines"][0].is_object());
        assert_eq!(canonical_json["talk_lines"][0]["direction"], "two_way");

        let bad_pair: Result<FlowConfigFile, _> = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "flow_id": "flw_bad",
            "name": "Bad",
            "description": "Bad",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "s", "label": "S", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "e", "label": "E", "position": { "x": 100.0, "y": 0.0 } },
            "turns": [],
            "inputs": [],
            "agents": [],
            "loops": [],
            "connections": [],
            "talk_lines": [["only_one"]]
        }));
        assert!(bad_pair.is_err());
        Ok(())
    }

    #[test]
    fn talk_lines_conversation_steps_and_owned_paths_round_trip()
    -> Result<(), Box<dyn std::error::Error>> {
        let config: FlowConfigFile = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "flow_id": "flw_talk", "name": "T", "description": "T",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "s", "label": "S", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "e", "label": "E", "position": { "x": 1.0, "y": 0.0 } },
            "turns": [{ "id": "step_1", "order_index": 0, "title": "One", "description": "",
                "conversations_allowed": false }],
            "inputs": [], "loops": [], "connections": [],
            "agents": [{ "node_id": "a", "label": "A", "owned_paths": ["src", "."],
                "position": { "x": 0.0, "y": 0.0 } }],
            "talk_lines": [
                { "id": "t1", "from_node": "a", "to_node": "b", "direction": "both",
                  "enabled": true, "max_messages": 4, "purpose": "Check the API shape",
                  "step_overrides": [{ "turn_id": "step_1", "enabled": false }] },
                { "id": "t2", "from_node": "a", "to_node": "b", "direction": "forward" },
                { "id": "t3", "from_node": "a", "to_node": "b", "direction": "reverse" }
            ]
        }))?;
        let talks = config.talk_lines.clone().unwrap_or_default();
        let directions: Vec<_> = talks.iter().map(|t| t.direction).collect();
        assert_eq!(
            directions,
            [
                Some(TalkDirection::TwoWay),
                Some(TalkDirection::OneWay),
                Some(TalkDirection::Reverse)
            ]
        );
        assert_eq!(talks[0].max_messages.map(NonZeroU32::get), Some(4));
        assert_eq!(talks[0].step_overrides.as_deref().map(<[_]>::len), Some(1));
        assert_eq!(config.turns[0].conversations_allowed, Some(false));
        assert_eq!(
            config.agents[0].owned_paths,
            Some(vec!["src".to_owned(), ".".to_owned()])
        );
        let again: FlowConfigFile = serde_json::from_value(serde_json::to_value(&config)?)?;
        assert_eq!(again, config);
        let zero: Result<FlowTalkLineDef, _> = serde_json::from_value(
            serde_json::json!({ "id": "t", "from_node": "a", "to_node": "b", "max_messages": 0 }),
        );
        assert!(zero.is_err());

        let ui: FlowGraphUiMeta = serde_json::from_value(serde_json::json!({
            "turns": [], "is_template": false,
            "talk_lines": [{ "id": "t1", "from_node": "a", "to_node": "b", "max_messages": 2 }]
        }))?;
        assert_eq!(
            ui.talk_lines
                .and_then(|t| t.first().and_then(|l| l.max_messages)),
            NonZeroU32::new(2)
        );
        Ok(())
    }
}
