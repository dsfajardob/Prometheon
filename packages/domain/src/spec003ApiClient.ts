import type {
  ActivityLevel,
  ChosenBranch,
  CompareSessionSide,
  CompareTurnSide,
  SessionCompareResponse,
  SettingDifference,
  ActivityCalendarResponse,
  ActivityDay,
  ActivityDayDetail,
  ActivityDaySession,
  ActivityLevels,
  ActiveNodeState,
  Actor,
  InvocationRecord,
  LiveRunningInvocation,
  WatchActiveInvocation,
  WatchActiveResponse,
  SessionEvent,
  GitIdentityReading,
  GitIdentitySource,
  AfterRestartPolicy,
  AppetiteChoice,
  AttemptEnd,
  AutoDisabledNode,
  BoardColumn,
  BreakpointActionRequest,
  BreakpointTarget,
  BrowseDirectoryResponse,
  CardAdvice,
  CardDiffFile,
  CardDiffResponse,
  CardFolderCommits,
  CardId,
  CardRetest,
  CardTimelineEntry,
  CardTimelineEntryKind,
  AdapterErrorClass,
  CardTimelineResponse,
  DiffFileStatus,
  SessionSummaryReport,
  ShareableReportPart,
  ShareableReportPreview,
  ShareableReportRequest,
  SessionSummaryResponse,
  SummaryCardLine,
  SummaryRunInside,
  NodeRunStatus,
  ReplayFrame,
  ReplayFrameKind,
  SessionReplayResponse,
  SessionTimelineResponse,
  TimelineArrow,
  TimelineLaneSpan,
  TimelineMark,
  TimelineMarkKind,
  CardKind,
  CardMoveReason,
  CardReviewEntry,
  CardsBy,
  CardSize,
  CheckDirectoryResponse,
  ChildSessionLink,
  CommitAuthorMode,
  ConcurrencySettings,
  CreateDirectoryRequest,
  CreateSessionCardRequest,
  CreateSessionRequest,
  CreateSessionTurnInput,
  DashboardPointRecord,
  DashboardValueKind,
  DeliverResponse,
  DeliveredCardHead,
  DeliveryOutcome,
  DeliveryWaitInfo,
  DiffHunk,
  DiffLinesResponse,
  DiffSummary,
  EmergencyStopReport,
  FolderDeliveryStatus,
  FolderIdentity,
  FolderLastDelivery,
  FrozenTreeFlow,
  FsDirectoryEntry,
  FsShortcut,
  GateConflict,
  GateDecision,
  AgentDefinitionSnapshot, AgentId, ComposedPromptBundle, ComposedPromptPart, CustomAgentKpi, CustomAgentReportedToolCall, FindingSeverity,
  GeneralSettings,
  GateDecisionRequest,
  HeldBreakpoint,
  IdentityOverview,
  InspectableBlobRef, InspectedToolCall, InvocationDetailResponse, InvocationModelUsage, ProcessEndedBy, SubRunId, SubRunTokens,
  LimitKind,
  LinkedFolder,
  MergeOutcome,
  NewReviewComment,
  NodeId,
  OutputFinding, OutputValidationRecord,
  PauseReason,
  PinDashboardMetricRequest,
  PreviewInstance,
  PreviewLogResponse,
  ProjectId,
  PromptPartOrigin, PromptPartRecord,
  RecoveryBannerSummary,
  ReviewComment,
  ReviewCommentAnchorStatus,
  ReviewCommentId,
  ReviewCommentPatch,
  ReviewCommentSide,
  ReviewCommentState,
  ReviseSessionSpecRequest,
  RoundEnding,
  RoundSummary,
  RoundTeamSummary,
  RoundTeamRole,
  RouteTarget,
  AvailableRoutesResponse,
  ReviseSessionSpecResponse,
  RunId,
  Session,
  SessionAssetRecord,
  SessionAttachment,
  SessionCard,
  SessionDashboardPin,
  SessionDashboardResponse,
  SessionFolderBinding,
  SessionId,
  SessionLaunchSnapshot,
  SessionNodeOverride,
  SessionPreflightCheck,
  StartNodeDisableReason,
  SessionPreflightResponse,
  SessionRepeatState,
  SessionRoundRecord,
  SessionRoundsResponse,
  SessionStatus,
  SessionPipelineNodeSummary,
  SessionPipelineResponse,
  SessionTreeResponse,
  SessionTreeRow,
  SessionStop,
  SessionPlanResponse,
  StopCause,
  StopRoundsRequest,
  StopWhen,
  SessionTemplateConfigFile,
  SessionTemplateDocument,
  SessionTimelineSpan,
  SessionTurn,
  SelectCardsRequest,
  SetBreakpointsRequest,
  SpecCheckAttempt,
  SpecDiffLine,
  StartPreviewRequest,
  StepId,
  SyncTurnCardsRequest,
  TestCaseEntry,
  TestCaseState,
  TestIterationDelta,
  TestResultsResponse,
  TestRunReport,
  TestRunnerFormat,
  TimelineSpanKind,
  TokenUsage,
  TriggerConfig,
  TriggerDraft,
  TriggerDryRun,
  TriggerId,
  TriggerKind,
  TriggerRunOutcome,
  TriggerRunRecord,
  RunTriggerRequest,
  SessionToTriggerRequest,
  TurnActivityItem,
  TurnAgentExecution,
  TurnCardProgress,
  TurnConversationItem,
  TurnId,
  TurnLineEntry,
  TurnLineResponse,
  TurnOutputRecord,
  TurnOutputRequirement,
  TurnOutputSpec,
  TurnStatus,
  UpdateSessionCardRequest,
  UpdateSessionRequest,
  UpdateSessionStepRequest,
  UpdateSessionTurnRequest,
  UpdateSessionYoloRequest,
  ViewedFile,
  Weekday,
} from '@prometheon/contracts';
import { readAssetKind } from '@prometheon/contracts';
import { parseAttentionSnapshot } from './attentionApiClient';
import type { AttentionLists } from './attentionApiClient';
import { parseSessionEstimate } from './estimateApiClient';
import { parseEnvAuditSummary } from './environmentApiClient';
import { parseAgentOverride, parseFlowRepeat, parseQuotaStatus, parseYoloConfig } from './apiClient';
import { parseSessionTemplateDocument } from './definitionParsers';
import { parseArtifactRecord } from './artifactsApiClient';
import { parseAgentMessageRecord } from './conversationsApiClient';
import { parseErrorClass, parseInvocationRecord, parseToolCallRecord } from './invocationsApiClient';
import { parseReportedTokens } from './usageApiClient';
import { parseHandoverRecord } from './handoversApiClient';
import { failureField, parseCardFailures } from './failureWire';
import { PROCESS_KINDS, SUB_AGENT_TOKEN_ACCOUNTINGS, SUB_RUN_MODES, SUB_RUN_STATES } from './insideRun';
import type { InvocationInsideRead, RunProcessRead, SubAgentUsageRead, SubRunDetailRead, SubRunRead } from './insideRun';
import { parseAgentConfigFile, parseFlowConfigFile, parseFlowInputBindingDef } from './harnessApiClient';
import { createPreviewApiClient } from './previewApiClient';
import type { PreviewListQuery } from './previewApiClient';
import {
  LIMIT_KINDS as LIVE_LIMIT_KINDS,
  knownWord,
  parseDeliveryPolicy,
  parseDiffKind,
  parseDiffStatus,
  parseIdentityChanged,
  parseLiveToolCall,
  parseOutputContract,
  parseReviewCommentMediaFields,
  parseWorkerState,
  toWebSocketBaseUrl,
} from './wireParsers';
import type { BuilderWebSocketLike, WebSocketConnectionState } from './wireParsers';
import {
  expectArray,
  expectBoolean,
  expectNullableNumber,
  expectNullableString,
  expectNumber,
  expectRecord,
  expectString,
  expectStringArray,
  fetchJson,
  fetchVoid,
  isRecord,
  normalizeBaseUrl,
  parseMissingGitIdentities,
  parseNullableOutputKind,
  parseOutputKind,
  Spec002ApiError,
  deleteWithBranches,
} from './wireHelpers';

export { parseAttentionItem } from './attentionApiClient';
export { parseOpenGate } from './wireParsers';

/** One stored event of a session's log: its place in the workspace log and what kind it is. */
export interface SessionEventFrame {
  readonly seq: number;
  readonly stream: 'run' | 'session';
  readonly type: string;
  /** Set when the event moves a node in, along or out of the line for a place to run. */
  readonly queue?: SessionQueueChange | undefined;
  /** Set on `git_identity_changed`: Git commits as someone else in this folder than at the start. */
  readonly identityChanged?: { readonly folderId: string; readonly source: GitIdentitySource } | undefined;
  /** Set on `card_git_updated`: these cards' stored Git state (branch gone, commits) changed. */
  readonly cardGitUpdated?: readonly CardId[] | undefined;
  /** Set on `card_moved`: which card changed column, why, and what the person who moved it wrote. */
  readonly cardMoved?: CardMove | undefined;
}

/** One `SessionEvent::CardMoved` as the Board reads it, with the time the log stored it. */
export interface CardMove {
  readonly cardId: CardId;
  readonly from: BoardColumn;
  readonly to: BoardColumn;
  /** `null` on a move logged before reasons existed. */
  readonly reason: CardMoveReason | null;
  readonly comment: string | null;
  readonly atUtcMs: number;
}

const CARD_MOVED = 'card_moved' satisfies SessionEvent['type'];

function parseCardMoveReason(value: unknown, field: string): CardMoveReason | null {
  switch (value) {
    case undefined:
    case null:
      return null;
    case 'finished': case 'requeued': case 'sent_back_to_fix': case 'merge_blocked': case 'returned':
    case 'started': case 'checking': case 'findings_returned': case 'passed_checks': case 'checks_not_passed':
    case 'next_round': case 'failed': case 'sent_back': case 'prerequisite_blocked':
      return value;
    default:
      // A reason this build does not know has no words yet; the move itself still counts.
      expectString(value, field);
      return null;
  }
}

function parseCardMoved(type: string, event: Record<string, unknown>, ts: unknown): CardMove | undefined {
  if (type !== CARD_MOVED) return undefined;
  const at = 'StoredEvent.payload.event';
  return {
    cardId: expectString(event['card_id'], `${at}.card_id`),
    from: parseBoardColumn(event['from'], `${at}.from`),
    to: parseBoardColumn(event['to'], `${at}.to`),
    reason: parseCardMoveReason(event['reason'], `${at}.reason`),
    comment: expectNullableString(event['comment'], `${at}.comment`),
    atUtcMs: expectNumber(ts, 'StoredEvent.ts_utc_ms'),
  };
}

/** The event after which the session's cards show new Git state; checked against the wire union. */
const CARD_GIT_UPDATED = 'card_git_updated' satisfies SessionEvent['type'];

function parseCardGitUpdated(type: string, event: Record<string, unknown>): readonly CardId[] | undefined {
  return type === CARD_GIT_UPDATED ? expectStringArray(event['card_ids'], 'StoredEvent.payload.event.card_ids') : undefined;
}

/** A change to the line of nodes waiting for a place to run. */
export interface SessionQueueChange {
  readonly runId: RunId;
  /** `null`: every node of the run left the line (the run ended or was cut). */
  readonly nodeId: NodeId | null;
  /** The node's place in line, 1 is next; `null` once it left the line. */
  readonly position: number | null;
}

function parseQueueChange(type: string, event: Record<string, unknown>): SessionQueueChange | undefined {
  const runId = (): RunId => expectString(event['run_id'], 'StoredEvent.payload.event.run_id');
  const nodeId = (): NodeId => expectString(event['node_id'], 'StoredEvent.payload.event.node_id');
  switch (type) {
    case 'node_queue_updated':
      return { runId: runId(), nodeId: nodeId(), position: expectNumber(event['position'], 'StoredEvent.payload.event.position') };
    case 'node_queue_admitted':
      return { runId: runId(), nodeId: nodeId(), position: null };
    case 'run_cut':
      return { runId: runId(), nodeId: expectNullableString(event['node_id'], 'StoredEvent.payload.event.node_id'), position: null };
    case 'step_run_finished':
      return { runId: runId(), nodeId: null, position: null };
    default:
      return undefined;
  }
}

export interface SessionEventHandlers {
  readonly onEvent: (frame: SessionEventFrame) => void;
  readonly onStateChange?: ((state: WebSocketConnectionState) => void) | undefined;
}

export interface Spec003ApiClientOptions {
  readonly webSocketFactory?: ((url: string) => BuilderWebSocketLike) | undefined;
}

/** A session-wide control: `POST /api/sessions/{id}/<action>`. */
export type SessionControlAction = 'pause' | 'stop-now' | 'resume' | 'cancel' | 'finish';

/** An answer to a failed spec check: `POST …/turns/{turn_id}/<action>`. */
export type SpecCheckAnswer =
  | { readonly action: 'revise' }
  | { readonly action: 'retry-with-comment'; readonly comment: string }
  | { readonly action: 'go-on-anyway' };

/** Request body for `PUT /api/sessions/{id}/pins`, matching daemon `UpdateSessionPinsBody`. */
export type UpdateSessionPinsRequest =
  | { readonly pin_name: string; readonly pinned: boolean; readonly label?: string | null | undefined; readonly unit?: string | null | undefined }
  | { readonly pins: readonly PinDashboardMetricRequest[] }
  | { readonly pin?: readonly PinDashboardMetricRequest[] | undefined; readonly unpin?: readonly string[] | undefined };

export interface Spec003ApiClient {
  browseDirectory(
    path?: string,
    includeHidden?: boolean,
  ): Promise<BrowseDirectoryResponse>;
  checkDirectory(path: string): Promise<CheckDirectoryResponse>;
  createDirectory(
    req: CreateDirectoryRequest,
  ): Promise<BrowseDirectoryResponse>;
  /** `top: true` lists only top sessions, the ones no flow step started. */
  listSessions(projectId?: ProjectId, filter?: { readonly top?: boolean; readonly includeArchived?: boolean }): Promise<Session[]>;
  /** The tree a session belongs to, from its top session down (`GET /api/sessions/{id}/tree`). */
  getSessionTree(sessionId: SessionId): Promise<SessionTreeResponse>;
  /** The tree's frozen flows and where each of its sessions stands (`GET /api/sessions/{id}/pipeline`). */
  getSessionPipeline?: (sessionId: SessionId) => Promise<SessionPipelineResponse>;
  /** "Start it again": a new session inside the flow step `nodeId` (`POST .../subflows/{node_id}/restart`, 202 with the new session). */
  restartSubFlow(sessionId: SessionId, nodeId: NodeId): Promise<Session>;
  createSession(req: CreateSessionRequest): Promise<Session>;
  /** Checks a flow launch without starting it; the answer carries the prior session's choices. */
  preflightSession?: (req: CreateSessionRequest) => Promise<SessionPreflightResponse>;
  /**
   * Reads one session. `projectId`, when the caller knows the session's project, makes the daemon
   * look in that folder only: 404 when the session is not there, 409 workspace_unavailable only
   * when that folder cannot be opened. Without it any folder that cannot be opened answers 409.
   */
  getSession(sessionId: SessionId, projectId?: string | null): Promise<Session>;
  updateSession(
    sessionId: SessionId,
    req: UpdateSessionRequest,
  ): Promise<Session>;
  /** Replaces the session's YOLO switches live (`PATCH /api/sessions/{id}/yolo`). */
  updateSessionYolo?: (sessionId: SessionId, req: UpdateSessionYoloRequest) => Promise<Session>;
  /** Soft delete; `deleteBranches` are the ticked undelivered branches, taken at purge. */
  deleteSession(sessionId: SessionId, deleteBranches?: readonly ChosenBranch[]): Promise<void>;
  addSessionTurn(
    sessionId: SessionId,
    req: CreateSessionTurnInput,
  ): Promise<Session>;
  updateSessionTurn(
    sessionId: SessionId,
    turnId: TurnId,
    req: UpdateSessionTurnRequest,
  ): Promise<Session>;
  /** Changes a step of the session that has not started; 409 when it has, 422 when invalid. */
  updateSessionStep(
    sessionId: SessionId,
    stepId: StepId,
    req: UpdateSessionStepRequest,
  ): Promise<Session>;
  deleteSessionTurn(sessionId: SessionId, turnId: TurnId): Promise<Session>;
  createSessionCard(
    sessionId: SessionId,
    req: CreateSessionCardRequest,
  ): Promise<Session>;
  updateSessionCard(
    sessionId: SessionId,
    cardId: CardId,
    req: UpdateSessionCardRequest,
  ): Promise<Session>;
  /** `confirmDeleteCommits`: the user agreed to lose the card's commits and uncommitted work. */
  deleteSessionCard(sessionId: SessionId, cardId: CardId, confirmDeleteCommits?: boolean): Promise<Session>;
  /** Returns the card to the Backlog (`POST …/cards/{card_id}/return`), with the person's comment on its move. */
  returnSessionCard?: (sessionId: SessionId, cardId: CardId, comment: string | null) => Promise<Session>;
  /** Tries the merge of a card a failed merge left in Blocked again; 409 `not_blocked_by_merge` otherwise. */
  retryCardMerge?: (sessionId: SessionId, cardId: CardId) => Promise<Session>;
  syncTurnCards(
    sessionId: SessionId,
    turnId: TurnId,
    req: SyncTurnCardsRequest,
  ): Promise<Session>;
  listSessionTemplates(): Promise<SessionTemplateDocument[]>;
  importSessionTemplate(
    config: SessionTemplateConfigFile,
  ): Promise<SessionTemplateDocument>;
  /** `GET /api/attention`: what waits for the person and what happened, as the daemon derived it. */
  listAttention(): Promise<AttentionLists>;
  /** `POST /api/sessions/{id}/deliver`: delivers every folder now (also Try again), one result each. */
  deliverSession?: (sessionId: SessionId) => Promise<DeliverResponse>;
  /** `POST /api/sessions/{id}/folders/{folder_id}/bring-target`: merges the target into the session after a conflict. */
  bringTargetIn?: (sessionId: SessionId, folderId: string) => Promise<MergeOutcome>;
  /** `GET /api/sessions/{id}/delivery-status`: what the delivery status bar shows, per folder. */
  getDeliveryStatus?: (sessionId: SessionId) => Promise<FolderDeliveryStatus[]>;
  reviseSessionSpec?: (sessionId: SessionId, req: ReviseSessionSpecRequest) => Promise<ReviseSessionSpecResponse>;
  /** Starts a new attempt of every failed part of the turn (`POST …/turns/{turn_id}/retry`). */
  retrySessionTurn?: (sessionId: SessionId, turnId: TurnId) => Promise<void>;
  /** Answers a turn that waits on a failed spec check; the daemon answers with the session. */
  answerSpecCheck?: (sessionId: SessionId, turnId: TurnId, answer: SpecCheckAnswer) => Promise<Session>;
  /** Decides an open gate against the version the user saw; a 409 throws `GateConflictError`. */
  decideGate?: (sessionId: SessionId, gateId: string, req: GateDecisionRequest) => Promise<void>;
  /** The session's plan (`GET /api/sessions/{id}/plan`), computed by the daemon on each read. */
  getSessionPlan?: (sessionId: SessionId) => Promise<SessionPlanResponse>;
  /** The owners a card in the folder may get (`GET /api/sessions/{id}/routes?folder=`); no folder lets the daemon pick it. */
  getSessionRoutes?: (sessionId: SessionId, folderId: string | null) => Promise<AvailableRoutesResponse>;
  /** Makes the card wait for `prerequisiteCode`; a cycle or an unknown code answers 422 with its message. */
  addCardDependency?: (sessionId: SessionId, cardId: CardId, prerequisiteCode: string) => Promise<Session>;
  /** The card no longer waits for the card `code`. */
  removeCardDependency?: (sessionId: SessionId, cardId: CardId, code: string) => Promise<Session>;
  /** Chooses the cards that go on at a select-cards gate; a 409 throws `GateConflictError`. */
  selectGateCards?: (sessionId: SessionId, gateId: string, req: SelectCardsRequest) => Promise<void>;
  /** Pauses, stops now, resumes, cancels or finishes the session; the daemon answers with it. */
  controlSession?: (sessionId: SessionId, action: SessionControlAction) => Promise<Session>;
  /** The session's rounds, oldest first, and how many keep their details (`GET /api/sessions/{id}/rounds`). */
  getSessionRounds?: (sessionId: SessionId) => Promise<SessionRoundsResponse>;
  /** The server's turn line: progress, facts, open gates and the live turn (`GET /api/sessions/{id}/turn-line`). */
  getTurnLine?: (sessionId: SessionId) => Promise<TurnLineResponse>;
  /** One card's history grouped by iteration (`GET /api/cards/{id}/timeline`). */
  getCardTimeline?: (cardId: CardId) => Promise<CardTimelineResponse>;
  /** The session's lanes, question arrows and marks (`GET /api/sessions/{id}/timeline`). */
  getSessionTimeline?: (sessionId: SessionId) => Promise<SessionTimelineResponse>;
  /** The session's stored events as replay frames (`GET /api/sessions/{id}/replay`); nothing runs. */
  getSessionReplay?: (sessionId: SessionId) => Promise<SessionReplayResponse>;
  /** The session's summary from stored records, with its sanitized Markdown (`GET /api/sessions/{id}/summary`). */
  getSessionSummary?: (sessionId: SessionId) => Promise<SessionSummaryResponse>;
  /** Two sessions of one flow side by side (`GET /api/sessions/compare`); other flows answer 400. */
  compareSessions?: (left: SessionId, right: SessionId) => Promise<SessionCompareResponse>;
  /** Home's activity calendar (`GET /api/activity/calendar`), days local to `offsetMinutes` from UTC. */
  getActivityCalendar?: (months: number, offsetMinutes: number) => Promise<ActivityCalendarResponse>;
  /** One calendar day and the sessions behind its numbers (`GET /api/activity/calendar/{day}`). */
  getActivityDay?: (dayIso: string, offsetMinutes: number) => Promise<ActivityDayDetail>;
  /** Starts the next round without waiting out the time between rounds (`POST …/rounds/start-now`); answers with the session. */
  startRoundNow?: (sessionId: SessionId) => Promise<Session>;
  /** Stops a session that repeats, after this round or now (`POST …/rounds/stop`); answers with the session. */
  stopRounds?: (sessionId: SessionId, req: StopRoundsRequest) => Promise<Session>;
  /** Streams the session's events; after a dropped connection it asks only for what it missed. */
  connectSessionEvents?: (sessionId: SessionId, handlers: SessionEventHandlers) => () => void;
  /** The sessions a restart stopped and that still wait (`GET /api/recovery/banner`). */
  getRecoveryBanner?: () => Promise<RecoveryBannerSummary>;
  /** Resumes every waiting session the person did not pause; answers with what still waits. */
  resumeAllStopped?: () => Promise<RecoveryBannerSummary>;
  /** Hides the strip without changing any session; answers with what still waits. */
  dismissRecoveryBanner?: () => Promise<RecoveryBannerSummary>;
  /** Stops everything at once, with no confirmation (`POST /api/emergency-stop`). */
  emergencyStop?: () => Promise<EmergencyStopReport>;
  /** Turns triggers on again after an emergency stop; answers with what still waits. */
  resumeTriggers?: () => Promise<RecoveryBannerSummary>;
  getGeneralSettings?: () => Promise<GeneralSettings>;
  updateGeneralSettings?: (settings: GeneralSettings) => Promise<GeneralSettings>;
  /** The app-wide caps on agent invocations running at once (`GET /api/settings/concurrency`). */
  getConcurrencySettings?: () => Promise<ConcurrencySettings>;
  /** Changes only the caps the patch names; answers with every cap. */
  updateConcurrencySettings?: (patch: ConcurrencySettings) => Promise<ConcurrencySettings>;
  listProjectTriggers?: (projectId: ProjectId) => Promise<TriggerConfig[]>;
  createTrigger?: (projectId: ProjectId, draft: TriggerDraft) => Promise<TriggerConfig>;
  updateTrigger?: (triggerId: TriggerId, draft: TriggerDraft) => Promise<TriggerConfig>;
  /** A trigger, saved off, that starts this session's launch again (`POST /api/sessions/{id}/to-trigger`). */
  sessionToTrigger?: (sessionId: SessionId, req: SessionToTriggerRequest) => Promise<TriggerConfig>;
  /** Fires the trigger now; the same caller key never starts a second session. */
  runTrigger?: (triggerId: TriggerId, req: RunTriggerRequest) => Promise<TriggerRunRecord>;
  /** What a firing now would do, without recording or starting anything. */
  dryRunTrigger?: (triggerId: TriggerId, req: RunTriggerRequest) => Promise<TriggerDryRun>;
  /** The latest firings, newest first (`GET /api/triggers/{id}/runs?limit=`). */
  listTriggerRuns?: (triggerId: TriggerId, limit: number) => Promise<TriggerRunRecord[]>;
  deleteTrigger?: (triggerId: TriggerId) => Promise<void>;
  /** Replaces where the session pauses (`PUT /api/sessions/{id}/breakpoints`); answers with it. */
  setSessionBreakpoints?: (sessionId: SessionId, req: SetBreakpointsRequest) => Promise<Session>;
  /** The nodes of the session paused at a breakpoint now. */
  listHeldBreakpoints?: (sessionId: SessionId) => Promise<HeldBreakpoint[]>;
  /** Decides at a held breakpoint; 409 when it no longer waits, 422 when the decision is refused. */
  resolveBreakpoint?: (sessionId: SessionId, breakpointId: string, action: BreakpointActionRequest) => Promise<void>;
  /** A card's diff in one linked folder, as stored (`GET …/cards/{card_id}/diff`); one not kept yet (409 `diff_not_kept`) is made once by `POST …/diff`. */
  getCardDiff?: (sessionId: SessionId, cardId: CardId, query: CardDiffQuery) => Promise<CardDiffResponse>;
  /** Unchanged lines of a file of the diff on screen (`POST …/diff/lines`, it reads Git); 409 `diff_changed` once that diff is gone. */
  getCardDiffLines?: (sessionId: SessionId, cardId: CardId, query: CardDiffFileQuery, start: number, count: number) => Promise<DiffLinesResponse>;
  /** One file of the diff on screen with its hunks, large or generated (`POST …/diff?path=&commit=<head_sha>`, it reads Git); 409 `diff_changed` once that diff is gone, 409 `diff_unavailable` with a sentence above the cap or for a binary file. */
  getCardDiffFile?: (sessionId: SessionId, cardId: CardId, query: CardDiffFileQuery & CardDiffQuery) => Promise<CardDiffFile>;
  /** The URL of a picture of the stored diff (`GET …/diff/raw`), for an image: nothing is fetched. */
  cardDiffRawUrl?: (sessionId: SessionId, cardId: CardId, query: CardDiffFileQuery) => string;
  /** Sets or clears viewed marks (`PUT …/viewed-files`); 409 `diff_changed` when a patch changed. */
  setCardViewedFiles?: (sessionId: SessionId, cardId: CardId, folder: string | null, files: readonly ViewedFile[]) => Promise<void>;
  /** A card's review history, oldest first (`GET …/cards/{card_id}/reviews`). */
  getCardReviews?: (sessionId: SessionId, cardId: CardId) => Promise<CardReviewEntry[]>;
  /** A card's review advisers' latest verdicts (`GET …/cards/{card_id}/advice`). */
  getCardAdvice?: (sessionId: SessionId, cardId: CardId) => Promise<CardAdvice[]>;
  /** Inline review comments on a card's diff (`GET …/cards/{card_id}/comments`), as re-anchored when the card's work last changed. */
  listCardComments?: (sessionId: SessionId, cardId: CardId) => Promise<ReviewComment[]>;
  /** Adds a new Draft inline review comment (`POST …/cards/{card_id}/comments`). */
  createCardComment?: (sessionId: SessionId, cardId: CardId, comment: NewReviewComment) => Promise<ReviewComment>;
  /** Edits a comment's body or toggles Open/Resolved (`PATCH …/cards/{card_id}/comments/{comment_id}`). */
  updateCardComment?: (sessionId: SessionId, cardId: CardId, commentId: ReviewCommentId, patch: ReviewCommentPatch) => Promise<ReviewComment>;
  /** Deletes one inline review comment (`DELETE …/cards/{card_id}/comments/{comment_id}`). */
  deleteCardComment?: (sessionId: SessionId, cardId: CardId, commentId: ReviewCommentId) => Promise<void>;
  /** Global Git identity and, with `projectId`, each linked Git folder's identity (`GET /api/git/identity`). */
  getGitIdentity?: (projectId?: ProjectId | null) => Promise<IdentityOverview>;
  /** Round Dashboard pins, round-by-round points, and unpinned KPI backfill (`GET /api/sessions/{id}/dashboard`). */
  getSessionDashboard?: (sessionId: SessionId) => Promise<SessionDashboardResponse>;
  /** Pins or unpins metrics on the session's Round Dashboard (`PUT /api/sessions/{id}/pins`). */
  updateSessionPins?: (sessionId: SessionId, body: UpdateSessionPinsRequest) => Promise<SessionDashboardResponse>;
  /** A card's persisted check-command test runs (`GET /api/sessions/{id}/cards/{card_id}/test-results`). */
  getCardTestResults?: ((sessionId: SessionId, cardId: CardId) => Promise<TestResultsResponse>) | undefined;
  /** All persisted check-command test runs for a session (`GET /api/sessions/{id}/test-results`). */
  getSessionTestResults?: ((sessionId: SessionId) => Promise<TestResultsResponse>) | undefined;
  /** The session as one redacted zip (`POST /api/sessions/{id}/export`): no home path, environment value or key. */
  exportSession?: ((sessionId: SessionId) => Promise<Blob>) | undefined;
  /** What each part of the shareable report holds (`POST /api/sessions/{id}/shareable-report/preview`). */
  previewShareableReport?: (sessionId: SessionId) => Promise<ShareableReportPreview>;
  /** Writes the one-file HTML report into the workspace and returns it (`POST /api/sessions/{id}/shareable-report`). */
  writeShareableReport?: (sessionId: SessionId, request: ShareableReportRequest) => Promise<Blob>;
  listPreviews?: ((query?: PreviewListQuery) => Promise<PreviewInstance[]>) | undefined;
  startPreview?: ((request: StartPreviewRequest) => Promise<PreviewInstance>) | undefined;
  openPreview?: ((previewId: string) => Promise<PreviewInstance>) | undefined;
  stopPreview?: ((previewId: string) => Promise<PreviewInstance>) | undefined;
  getPreviewLogs?: ((previewId: string) => Promise<PreviewLogResponse>) | undefined;
  acceptFolderPreview?: ((folderId: string) => Promise<LinkedFolder>) | undefined;
  /** Historical invocations recorded across every turn/card run of a session (`GET /api/sessions/{id}/invocations`). */
  listSessionInvocations?: (sessionId: SessionId) => Promise<InvocationRecord[]>;
  /** The invocations of a session that run now, as the daemon holds them in memory (`GET /api/sessions/{id}/invocations/running`); empty after a restart. */
  listRunningInvocations?: (sessionId: SessionId) => Promise<LiveRunningInvocation[]>;
  /** `GET /api/watch/active`: every agent at work now in any session, the longest running first. */
  getWatchActive?: () => Promise<WatchActiveResponse>;
  /** Full invocation detail (`GET /api/invocations/{id}`) with snapshot, prompt origins, tool calls, and blob refs; `signal` cancels the read. */
  getInvocationDetail?: (invocationId: string, options?: { readonly signal?: AbortSignal }) => Promise<InvocationDetailResponse>;
  /** The inside of one invocation (`GET /api/invocations/{id}/inside`): its sub-agents without prompt and result, and its kept processes. */
  getInvocationInside?: (invocationId: string) => Promise<InvocationInsideRead>;
  /** One sub-agent in full (`GET /api/sub-runs/{id}`): prompt, result, tool calls and transcript. */
  getSubRun?: (subRunId: SubRunId) => Promise<SubRunDetailRead>;
  /** Loads raw UTF-8 text from an inspectable blob download URL or CAS hash. */
  fetchBlobText?: (downloadUrlOrHash: string) => Promise<string>;
}

/** Which diff of a card: `folder: null` lets the daemon pick the card's own folder. */
export interface CardDiffQuery {
  readonly folder: string | null;
  readonly sinceLastReview: boolean;
}

/** A file of the diff on screen; `commit` is that diff's `base_sha` or `head_sha`. */
export interface CardDiffFileQuery {
  readonly folder: string | null;
  readonly path: string;
  readonly commit: string;
}

/** A refused diff route: its code (`diff_changed`, `no_session_branch`, …; null for a 404) and its sentence. */
export interface DiffRefusal {
  readonly code: string | null;
  readonly sentence: string;
}

export function diffRefusal(err: unknown): DiffRefusal {
  if (err instanceof Spec002ApiError) return { code: err.fields[0]?.code ?? null, sentence: err.detail };
  return { code: null, sentence: err instanceof Error ? err.message : 'The diff could not be read.' };
}

/** `?k=v&…` with every value through `encodeURIComponent`; null values are left out. */
function queryOf(pairs: readonly (readonly [string, string | null])[]): string {
  const kept = pairs.filter((p): p is readonly [string, string] => p[1] !== null);
  return kept.length === 0 ? '' : `?${kept.map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join('&')}`;
}

function parseActor(value: unknown, field: string): Actor {
  const rec = expectRecord(value, field);
  if (rec['kind'] === 'user') return { kind: 'user' };
  if (rec['kind'] === 'system') return { kind: 'system' };
  if (rec['kind'] === 'agent') return { kind: 'agent', agent_id: expectString(rec['agent_id'], `${field}.agent_id`) };
  throw new Error(`${field}.kind must be a known Actor kind`);
}

function parseGateDecision(value: unknown, field: string): GateDecision {
  const rec = expectRecord(value, field);
  if (rec['decision'] === 'approve') return { decision: 'approve' };
  if (rec['decision'] === 'stop') return { decision: 'stop' };
  if (rec['decision'] === 'send_back') return { decision: 'send_back', note: expectString(rec['note'], `${field}.note`) };
  if (rec['decision'] === 'select') return { decision: 'select', item_ids: expectStringArray(rec['item_ids'], `${field}.item_ids`) };
  throw new Error(`${field}.decision must be a known GateDecision`);
}

function parseCardReviewEntry(value: unknown, field: string): CardReviewEntry {
  const rec = expectRecord(value, field);
  return {
    gate_id: expectString(rec['gate_id'], `${field}.gate_id`), round: expectNumber(rec['round'], `${field}.round`),
    decision: parseGateDecision(rec['decision'], `${field}.decision`), by: parseActor(rec['by'], `${field}.by`),
    decided_at_utc_ms: expectNumber(rec['decided_at_utc_ms'], `${field}.decided_at_utc_ms`),
    ...(rec['merge_commit'] !== undefined ? { merge_commit: expectNullableString(rec['merge_commit'], `${field}.merge_commit`) } : {}),
  };
}

function parseLiveRunningInvocation(value: unknown, field: string): LiveRunningInvocation {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const turnId = expectNullableString(rec['turn_id'], `${field}.turn_id`);
  const cardId = expectNullableString(rec['card_id'], `${field}.card_id`);
  const kind = rec['kind'];
  return {
    invocation_id: str('invocation_id'), node_id: str('node_id'), agent_id: str('agent_id'),
    started_at_utc_ms: expectNumber(rec['started_at_utc_ms'], `${field}.started_at_utc_ms`),
    ...(turnId !== null ? { turn_id: turnId } : {}),
    ...(cardId !== null ? { card_id: cardId } : {}),
    ...(kind === 'work' || kind === 'consult' ? { kind } : {}),
  };
}

/** `GET /api/watch/active`. A state or limit word this client does not know reads as not known. */
export function parseWatchActiveResponse(value: unknown, field: string = 'WatchActiveResponse'): WatchActiveResponse {
  const rec = expectRecord(value, field);
  const invocations = expectArray(rec['invocations'], `${field}.invocations`).map((item, i): WatchActiveInvocation => {
    const f = `${field}.invocations[${String(i)}]`;
    const row = expectRecord(item, f);
    const opt = (key: string): string | null => (row[key] === undefined ? null : expectNullableString(row[key], `${f}.${key}`));
    const ratio = row['tightest_limit_ratio'];
    return {
      session_id: expectString(row['session_id'], `${f}.session_id`),
      session_title: expectString(row['session_title'], `${f}.session_title`),
      project_name: expectString(row['project_name'], `${f}.project_name`),
      running: parseLiveRunningInvocation(row['running'], `${f}.running`),
      agent_name: expectString(row['agent_name'], `${f}.agent_name`),
      harness_id: opt('harness_id'),
      active_card_id: opt('active_card_id'),
      active_card_code: opt('active_card_code'),
      active_card_title: opt('active_card_title'),
      state: parseWorkerState(row['state'], `${f}.state`),
      last_action: opt('last_action'),
      elapsed_ms: expectNumber(row['elapsed_ms'], `${f}.elapsed_ms`),
      tightest_limit_ratio: ratio === undefined || ratio === null ? null : expectNumber(ratio, `${f}.tightest_limit_ratio`),
      tightest_limit: knownWord(LIVE_LIMIT_KINDS, row['tightest_limit']),
    };
  });
  return { invocations };
}

function parseCardAdvice(value: unknown, field: string): CardAdvice {
  const rec = expectRecord(value, field);
  const attempt = expectNumber(rec['attempt'], `${field}.attempt`);
  if (!Number.isInteger(attempt) || attempt < 1) {
    throw new Error(`${field}.attempt must be a positive integer`);
  }
  return {
    step_id: expectString(rec['step_id'], `${field}.step_id`),
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    agent_label: expectString(rec['agent_label'], `${field}.agent_label`),
    approved: expectBoolean(rec['approved'], `${field}.approved`),
    ...(rec['finding'] !== undefined
      ? { finding: expectNullableString(rec['finding'], `${field}.finding`) }
      : {}),
    stops_yolo: expectBoolean(rec['stops_yolo'], `${field}.stops_yolo`),
    attempt,
  };
}

const REVIEW_COMMENT_SIDES: readonly ReviewCommentSide[] = ['Old', 'New'];
const REVIEW_COMMENT_STATES: readonly ReviewCommentState[] = ['Draft', 'Open', 'Resolved'];
const REVIEW_COMMENT_ANCHOR_STATUSES: readonly ReviewCommentAnchorStatus[] = ['Anchored', 'LineChanged'];

/** Reads a review comment; it names exactly one subject: a card, or a step (turn) in a round. */
export function parseReviewComment(value: unknown, field: string): ReviewComment {
  const rec = expectRecord(value, field);
  const card_id = rec['card_id'] ?? undefined;
  const turn_id = rec['turn_id'] ?? undefined;
  const round = rec['round'] ?? undefined;
  const onCard = card_id !== undefined && turn_id === undefined && round === undefined;
  const onStep = card_id === undefined && turn_id !== undefined && round !== undefined;
  if (!onCard && !onStep) throw new Error(`${field} must name a card, or a turn and a round`);
  const side = REVIEW_COMMENT_SIDES.find((s) => s === rec['side']);
  if (side === undefined) throw new Error(`${field}.side must be Old or New`);
  const state = REVIEW_COMMENT_STATES.find((s) => s === rec['state']);
  if (state === undefined) throw new Error(`${field}.state must be Draft, Open or Resolved`);
  const anchor_status = REVIEW_COMMENT_ANCHOR_STATUSES.find((s) => s === rec['anchor_status']);
  if (anchor_status === undefined) throw new Error(`${field}.anchor_status must be Anchored or LineChanged`);
  return {
    id: expectString(rec['id'], `${field}.id`),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    ...(card_id !== undefined ? { card_id: expectString(card_id, `${field}.card_id`) } : {}),
    ...(turn_id !== undefined ? { turn_id: expectString(turn_id, `${field}.turn_id`) } : {}),
    ...(round !== undefined ? { round: expectNumber(round, `${field}.round`) } : {}),
    folder_id: expectString(rec['folder_id'], `${field}.folder_id`),
    commit_sha: expectString(rec['commit_sha'], `${field}.commit_sha`),
    path: expectString(rec['path'], `${field}.path`),
    side,
    start_line: expectNumber(rec['start_line'], `${field}.start_line`),
    end_line: expectNumber(rec['end_line'], `${field}.end_line`),
    line_text: expectString(rec['line_text'], `${field}.line_text`),
    body: expectString(rec['body'], `${field}.body`),
    state,
    ...(rec['developer_answer'] !== undefined ? { developer_answer: expectNullableString(rec['developer_answer'], `${field}.developer_answer`) } : {}),
    anchor_status,
    created_at_ms: expectNumber(rec['created_at_ms'], `${field}.created_at_ms`),
    updated_at_ms: expectNumber(rec['updated_at_ms'], `${field}.updated_at_ms`),
    ...parseReviewCommentMediaFields(rec, field),
  };
}

const IDENTITY_SOURCES: readonly GitIdentitySource[] = ['environment', 'worktree', 'local', 'global', 'system'];

function parseGitIdentityReading(value: unknown, field: string): GitIdentityReading | null {
  if (value === null || value === undefined) return null;
  const rec = expectRecord(value, field);
  const id = expectRecord(rec['identity'], `${field}.identity`);
  const source = IDENTITY_SOURCES.find((s) => s === rec['source']);
  if (source === undefined) throw new Error(`${field}.source must be a known Git identity source`);
  return {
    identity: { name: expectString(id['name'], `${field}.identity.name`), email: expectString(id['email'], `${field}.identity.email`) },
    source, origin: expectNullableString(rec['origin'], `${field}.origin`),
  };
}

function parseIdentityOverview(value: unknown, field: string = 'IdentityOverview'): IdentityOverview {
  const rec = expectRecord(value, field);
  return {
    global: parseGitIdentityReading(rec['global'], `${field}.global`), stale: expectBoolean(rec['stale'], `${field}.stale`),
    ...(rec['read'] !== undefined ? { read: expectBoolean(rec['read'], `${field}.read`) } : {}),
    ...(rec['commands'] !== undefined ? { commands: expectStringArray(rec['commands'], `${field}.commands`) } : {}),
    folders: expectArray(rec['folders'], `${field}.folders`).map((v, i): FolderIdentity => {
      const p = `${field}.folders[${String(i)}]`;
      const f = expectRecord(v, p);
      return {
        folder_id: expectString(f['folder_id'], `${p}.folder_id`), path: expectString(f['path'], `${p}.path`),
        reading: parseGitIdentityReading(f['reading'], `${p}.reading`),
        differs_from_global: expectBoolean(f['differs_from_global'], `${p}.differs_from_global`), stale: expectBoolean(f['stale'], `${p}.stale`),
        ...(f['read'] !== undefined ? { read: expectBoolean(f['read'], `${p}.read`) } : {}),
      };
    }),
  };
}

function parseDiffLine(value: unknown, field: string): SpecDiffLine {
  const rec = expectRecord(value, field);
  return {
    kind: parseDiffKind(rec['kind'], `${field}.kind`),
    text: expectString(rec['text'], `${field}.text`),
    old_line: expectNullableNumber(rec['old_line'], `${field}.old_line`),
    new_line: expectNullableNumber(rec['new_line'], `${field}.new_line`),
  };
}

const parseDiffLines = (value: unknown, field: string): SpecDiffLine[] =>
  expectArray(value, field).map((l, i) => parseDiffLine(l, `${field}[${String(i)}]`));

function parseDiffHunk(value: unknown, field: string): DiffHunk {
  const rec = expectRecord(value, field);
  return {
    old_start: expectNumber(rec['old_start'], `${field}.old_start`),
    old_lines: expectNumber(rec['old_lines'], `${field}.old_lines`),
    new_start: expectNumber(rec['new_start'], `${field}.new_start`),
    new_lines: expectNumber(rec['new_lines'], `${field}.new_lines`),
    header: expectString(rec['header'], `${field}.header`),
    lines: parseDiffLines(rec['lines'], `${field}.lines`),
  };
}

function parseCardDiffFile(value: unknown, field: string): CardDiffFile {
  const rec = expectRecord(value, field);
  const hunks = rec['hunks'];
  return {
    path: expectString(rec['path'], `${field}.path`),
    old_path: expectNullableString(rec['old_path'], `${field}.old_path`),
    status: parseDiffStatus(rec['status'], `${field}.status`),
    insertions: expectNumber(rec['insertions'], `${field}.insertions`),
    deletions: expectNumber(rec['deletions'], `${field}.deletions`),
    is_binary: expectBoolean(rec['is_binary'], `${field}.is_binary`),
    is_image: expectBoolean(rec['is_image'], `${field}.is_image`),
    is_large_or_generated: expectBoolean(rec['is_large_or_generated'], `${field}.is_large_or_generated`),
    patch_hash: expectString(rec['patch_hash'], `${field}.patch_hash`),
    viewed: expectBoolean(rec['viewed'], `${field}.viewed`),
    hunks: hunks == null ? null : expectArray(hunks, `${field}.hunks`).map((h, i) => parseDiffHunk(h, `${field}.hunks[${String(i)}]`)),
  };
}

export function parseDiffSummary(value: unknown, field: string): DiffSummary {
  const rec = expectRecord(value, field);
  return {
    files: expectArray(rec['files'], `${field}.files`).map((v, i) => {
      const f = expectRecord(v, `${field}.files[${String(i)}]`);
      const at = `${field}.files[${String(i)}]`;
      return { path: expectString(f['path'], `${at}.path`), status: parseDiffStatus(f['status'], `${at}.status`), insertions: expectNumber(f['insertions'], `${at}.insertions`), deletions: expectNumber(f['deletions'], `${at}.deletions`) };
    }),
    insertions: expectNumber(rec['insertions'], `${field}.insertions`),
    deletions: expectNumber(rec['deletions'], `${field}.deletions`),
  };
}

export function parseCardDiffResponse(value: unknown, field: string = 'CardDiffResponse'): CardDiffResponse {
  const rec = expectRecord(value, field);
  return {
    base_sha: expectString(rec['base_sha'], `${field}.base_sha`),
    head_sha: expectString(rec['head_sha'], `${field}.head_sha`),
    since_last_review: expectBoolean(rec['since_last_review'], `${field}.since_last_review`),
    from_saved_artifact: expectBoolean(rec['from_saved_artifact'], `${field}.from_saved_artifact`),
    summary: parseDiffSummary(rec['summary'], `${field}.summary`),
    files: expectArray(rec['files'], `${field}.files`).map((f, i) => parseCardDiffFile(f, `${field}.files[${String(i)}]`)),
  };
}

export function parseDiffLinesResponse(value: unknown, field: string): DiffLinesResponse {
  const rec = expectRecord(value, field);
  return {
    path: expectString(rec['path'], `${field}.path`),
    start_line: expectNumber(rec['start_line'], `${field}.start_line`),
    lines: parseDiffLines(rec['lines'], `${field}.lines`),
    ...(rec['ended'] === undefined || rec['ended'] === null ? {} : { ended: expectBoolean(rec['ended'], `${field}.ended`) }),
  };
}

function parseCardRetest(value: unknown, field: string): CardRetest {
  const rec = expectRecord(value, field);
  const state = rec['state'];
  if (state !== 'Running' && state !== 'Failed') throw new Error(`${field}.state must be Running or Failed`);
  const summary = expectNullableString(rec['summary'] ?? null, `${field}.summary`);
  return {
    state,
    with_cards: expectStringArray(rec['with_cards'], `${field}.with_cards`),
    folder_id: expectString(rec['folder_id'], `${field}.folder_id`),
    ...(summary === null ? {} : { summary }),
    at_utc_ms: expectNumber(rec['at_utc_ms'], `${field}.at_utc_ms`),
  };
}

function parseCardFolderCommits(value: unknown, field: string): CardFolderCommits {
  const rec = expectRecord(value, field);
  return {
    folder_id: expectString(rec['folder_id'], `${field}.folder_id`),
    reviewed_sha: expectNullableString(rec['reviewed_sha'], `${field}.reviewed_sha`),
    merged_base_sha: expectNullableString(rec['merged_base_sha'], `${field}.merged_base_sha`),
    merged_head_sha: expectNullableString(rec['merged_head_sha'], `${field}.merged_head_sha`),
  };
}

const RECONNECT_BASE_MS = 250;
const RECONNECT_MAX_MS = 5_000;
const MAX_RECONNECT_ATTEMPTS = 8;

export function parseSessionEventFrame(value: unknown): SessionEventFrame {
  const rec = expectRecord(value, 'StoredEvent');
  const seq = expectNumber(rec['seq'], 'StoredEvent.seq');
  if (!Number.isInteger(seq) || seq < 1) {
    throw new Error('Expected positive integer for StoredEvent.seq');
  }
  const payload = expectRecord(rec['payload'], 'StoredEvent.payload');
  const stream = expectString(payload['stream'], 'StoredEvent.payload.stream');
  if (stream !== 'run' && stream !== 'session') {
    throw new Error(`Invalid StoredEvent.payload.stream: ${stream}`);
  }
  const event = expectRecord(payload['event'], 'StoredEvent.payload.event');
  const type = stream === 'session' ? expectString(event['type'], 'StoredEvent.payload.event.type') : 'run';
  const queue = stream === 'session' ? parseQueueChange(type, event) : undefined;
  const identityChanged = stream === 'session' ? parseIdentityChanged(type, event) : null;
  const cardGitUpdated = stream === 'session' ? parseCardGitUpdated(type, event) : undefined;
  const cardMoved = stream === 'session' ? parseCardMoved(type, event, rec['ts_utc_ms']) : undefined;
  return {
    seq, stream, type,
    ...(queue === undefined ? {} : { queue }),
    ...(identityChanged === null ? {} : { identityChanged }),
    ...(cardGitUpdated === undefined ? {} : { cardGitUpdated }),
    ...(cardMoved === undefined ? {} : { cardMoved }),
  };
}

function bindBuilderSocketListeners(
  socket: BuilderWebSocketLike,
  entries: ReadonlyArray<readonly [string, (event: unknown) => void]>,
): () => void {
  const controller = new AbortController();
  const { signal } = controller;
  const isEventTarget = typeof EventTarget !== 'undefined' && socket instanceof EventTarget;
  for (const [type, handler] of entries) {
    if (isEventTarget) {
      socket.addEventListener(type, handler, { signal });
    } else {
      const add: unknown = Reflect.get(socket, 'addEventListener');
      if (typeof add === 'function') Reflect.apply(add, socket, [type, handler, { signal }]);
    }
  }
  let detached = false;
  return (): void => {
    if (detached) return;
    detached = true;
    controller.abort();
    if (isEventTarget) {
      for (const [type, handler] of entries) socket.removeEventListener(type, handler);
      return;
    }
    const remove: unknown = Reflect.get(socket, 'removeEventListener');
    if (typeof remove === 'function') {
      for (const [type, handler] of entries) Reflect.apply(remove, socket, [type, handler]);
    }
  };
}

function connectSessionEventStream(
  wsBase: string,
  factory: (url: string) => BuilderWebSocketLike,
  sessionId: SessionId,
  handlers: SessionEventHandlers,
): () => void {
  let closed = false;
  let lastSeq = 0;
  let attempts = 0;
  let socket: BuilderWebSocketLike | null = null;
  let detachListeners: (() => void) | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const open = (): void => {
    detachListeners?.();
    detachListeners = null;
    handlers.onStateChange?.('connecting');
    const since = lastSeq > 0 ? `?since_seq=${String(lastSeq)}` : '';
    const current = factory(`${wsBase}/api/sessions/${encodeURIComponent(sessionId)}/ws${since}`);
    socket = current;
    const onOpen = (): void => {
      if (closed || socket !== current) return;
      attempts = 0;
      handlers.onStateChange?.('connected');
    };
    const onMessage = (event: unknown): void => {
      if (closed || socket !== current || !isRecord(event) || typeof event['data'] !== 'string') return;
      try {
        const frame = parseSessionEventFrame(JSON.parse(event['data']));
        if (frame.seq <= lastSeq) return;
        lastSeq = frame.seq;
        handlers.onEvent(frame);
      } catch {
        handlers.onStateChange?.('error');
      }
    };
    const onClose = (): void => {
      if (socket !== current) return;
      socket = null;
      detachListeners?.();
      detachListeners = null;
      if (closed) return;
      // Past its attempts it says it cannot reach the daemon and keeps trying at its longest delay.
      const spent = attempts >= MAX_RECONNECT_ATTEMPTS;
      handlers.onStateChange?.(spent ? 'error' : 'disconnected');
      const delay = spent ? RECONNECT_MAX_MS : Math.min(RECONNECT_BASE_MS * 2 ** attempts, RECONNECT_MAX_MS);
      if (!spent) attempts += 1;
      timer = setTimeout((): void => {
        timer = null;
        open();
      }, delay);
    };
    detachListeners = bindBuilderSocketListeners(current, [
      ['open', onOpen],
      ['message', onMessage],
      ['close', onClose],
    ]);
  };
  open();
  return (): void => {
    if (closed) return;
    closed = true;
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    detachListeners?.();
    detachListeners = null;
    if (socket !== null && (socket.readyState === 0 || socket.readyState === 1)) socket.close();
    socket = null;
    handlers.onStateChange?.('disconnected');
  };
}

function parseSessionStatus(value: unknown, field: string): SessionStatus {
  switch (value) {
    case 'Running':
    case 'NeedsYou':
    case 'BlockedNeedsYou':
    case 'Paused':
    case 'Completed':
    case 'Failed':
    case 'Stopped':
    case 'StoppedAtLimit':
    case 'Pausing':
    case 'Cancelled':
    case 'BetweenRounds':
      return value;
    default:
      throw new Error(`Invalid SessionStatus for ${field}`);
  }
}

function parseCommitAuthorMode(
  value: unknown,
  field: string,
): CommitAuthorMode {
  switch (value) {
    case 'KeepAgentName':
    case 'UseGitConfig':
      return value;
    default:
      throw new Error(`Invalid CommitAuthorMode for ${field}`);
  }
}

function parseTurnStatus(value: unknown, field: string): TurnStatus {
  switch (value) {
    case 'Pending':
    case 'Running':
    case 'WaitingForYou':
    case 'Done':
    case 'Skipped':
    case 'Failed':
      return value;
    default:
      throw new Error(`Invalid TurnStatus for ${field}`);
  }
}

function parseTurnOutputRequirement(
  value: unknown,
  field: string,
): TurnOutputRequirement {
  switch (value) {
    case 'None':
    case 'Optional':
    case 'Required':
      return value;
    default:
      throw new Error(`Invalid TurnOutputRequirement for ${field}`);
  }
}

function parseBoardColumn(value: unknown, field: string): BoardColumn {
  switch (value) {
    case 'Backlog':
    case 'InProgress':
    case 'ToTest':
    case 'HumanReview':
    case 'Done':
    case 'Blocked':
      return value;
    default:
      throw new Error(`Invalid BoardColumn for ${field}`);
  }
}

function parseStoppedBy(value: unknown, field: string): { readonly stopped_by?: AttemptEnd } {
  switch (value) {
    case undefined:
    case null:
      return {};
    case 'drained':
    case 'stop_now':
    case 'shutdown':
      return { stopped_by: value };
    default:
      throw new Error(`Invalid AttemptEnd for ${field}`);
  }
}

function parseCardSize(value: unknown, field: string): CardSize {
  switch (value) {
    case 'S':
    case 'M':
    case 'L':
      return value;
    default:
      throw new Error(`Invalid CardSize for ${field}`);
  }
}

function parseTimelineSpanKind(
  value: unknown,
  field: string,
): TimelineSpanKind {
  switch (value) {
    case 'Work':
    case 'QuestionAnswer':
    case 'Retry':
    case 'FallbackModel':
    case 'Stuck':
    case 'CodeNode':
    case 'GateWait':
    case 'InstructionUpdated':
    case 'QueueWait':
      return value;
    default:
      throw new Error(`Invalid TimelineSpanKind for ${field}`);
  }
}

/** An item's kind, or null for a word this build does not know (a newer daemon): the item is kept. */
const APPETITES: readonly AppetiteChoice[] = ['auto', 'small', 'medium', 'large'];

/** A missing or null appetite stays as sent; any other value must be one of the four. */
function parseAppetite(value: unknown, field: string): AppetiteChoice | null {
  if (value === null) return null;
  const found = APPETITES.find((a) => a === value);
  if (found === undefined) throw new Error(`Invalid AppetiteChoice for ${field}`);
  return found;
}

function parseFsShortcut(value: unknown, field: string): FsShortcut {
  const rec = expectRecord(value, field);
  return {
    label: expectString(rec['label'], `${field}.label`),
    path: expectString(rec['path'], `${field}.path`),
  };
}

function parseFsDirectoryEntry(
  value: unknown,
  field: string,
): FsDirectoryEntry {
  const rec = expectRecord(value, field);
  return {
    name: expectString(rec['name'], `${field}.name`),
    path: expectString(rec['path'], `${field}.path`),
    is_writable_on_disk: expectBoolean(
      rec['is_writable_on_disk'],
      `${field}.is_writable_on_disk`,
    ),
    git_branch: expectNullableString(rec['git_branch'], `${field}.git_branch`),
    is_hidden: expectBoolean(rec['is_hidden'], `${field}.is_hidden`),
  };
}

export function parseBrowseDirectoryResponse(
  value: unknown,
  field: string = 'BrowseDirectoryResponse',
): BrowseDirectoryResponse {
  const rec = expectRecord(value, field);
  return {
    current_path: expectString(rec['current_path'], `${field}.current_path`),
    parent_path: expectNullableString(
      rec['parent_path'],
      `${field}.parent_path`,
    ),
    is_writable_on_disk: expectBoolean(
      rec['is_writable_on_disk'],
      `${field}.is_writable_on_disk`,
    ),
    git_branch: expectNullableString(rec['git_branch'], `${field}.git_branch`),
    shortcuts: expectArray(rec['shortcuts'], `${field}.shortcuts`).map(
      (item, idx) => parseFsShortcut(item, `${field}.shortcuts[${String(idx)}]`),
    ),
    entries: expectArray(rec['entries'], `${field}.entries`).map(
      (item, idx) =>
        parseFsDirectoryEntry(item, `${field}.entries[${String(idx)}]`),
    ),
  };
}

export function parseCheckDirectoryResponse(
  value: unknown,
  field: string = 'CheckDirectoryResponse',
): CheckDirectoryResponse {
  const rec = expectRecord(value, field);
  return {
    canonical_path: expectString(
      rec['canonical_path'],
      `${field}.canonical_path`,
    ),
    is_writable_on_disk: expectBoolean(
      rec['is_writable_on_disk'],
      `${field}.is_writable_on_disk`,
    ),
    git_branch: expectNullableString(rec['git_branch'], `${field}.git_branch`),
  };
}

function parseTokenUsage(value: unknown, field: string): TokenUsage {
  const rec = expectRecord(value, field);
  return {
    input_tokens: expectNumber(rec['input_tokens'], `${field}.input_tokens`),
    output_tokens: expectNumber(rec['output_tokens'], `${field}.output_tokens`),
  };
}

function parseTurnOutputSpec(value: unknown, field: string): TurnOutputSpec {
  const rec = expectRecord(value, field);
  return {
    requirement: parseTurnOutputRequirement(
      rec['requirement'],
      `${field}.requirement`,
    ),
    expected_kind: parseNullableOutputKind(
      rec['expected_kind'],
      `${field}.expected_kind`,
    ),
    description: expectString(rec['description'], `${field}.description`),
  };
}

function parseTurnAgentExecution(
  value: unknown,
  field: string,
): TurnAgentExecution {
  const rec = expectRecord(value, field);
  return {
    agent_id: expectNullableString(rec['agent_id'], `${field}.agent_id`),
    agent_name: expectString(rec['agent_name'], `${field}.agent_name`),
    agent_role: expectString(rec['agent_role'], `${field}.agent_role`),
    model_label: expectString(rec['model_label'], `${field}.model_label`),
    status: parseTurnStatus(rec['status'], `${field}.status`),
    duration_ms: expectNumber(rec['duration_ms'], `${field}.duration_ms`),
    tokens: parseTokenUsage(rec['tokens'], `${field}.tokens`),
    cached_tokens: expectNumber(rec['cached_tokens'], `${field}.cached_tokens`),
    note: expectNullableString(rec['note'], `${field}.note`),
    consult_targets: expectStringArray(
      rec['consult_targets'],
      `${field}.consult_targets`,
    ),
    incomplete_metrics: expectBoolean(
      rec['incomplete_metrics'],
      `${field}.incomplete_metrics`,
    ),
    ...(rec['reported_tokens'] != null
      ? { reported_tokens: parseReportedTokens(rec['reported_tokens'], `${field}.reported_tokens`) }
      : {}),
    // Why this agent's run failed, when it did.
    ...failureField(rec['failure']),
  };
}

function parseTurnOutputRecord(
  value: unknown,
  field: string,
): TurnOutputRecord {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    label: expectString(rec['label'], `${field}.label`),
    kind: parseOutputKind(rec['kind'], `${field}.kind`),
    summary: expectString(rec['summary'], `${field}.summary`),
    card_code: expectNullableString(rec['card_code'], `${field}.card_code`),
    branch_or_path: expectNullableString(
      rec['branch_or_path'],
      `${field}.branch_or_path`,
    ),
    status_badge: expectNullableString(
      rec['status_badge'],
      `${field}.status_badge`,
    ),
    asset_hash: expectNullableString(rec['asset_hash'], `${field}.asset_hash`),
    created_at_utc_ms: expectNumber(
      rec['created_at_utc_ms'],
      `${field}.created_at_utc_ms`,
    ),
  };
}

function parseTurnConversationItem(
  value: unknown,
  field: string,
): TurnConversationItem {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    speaker: expectString(rec['speaker'], `${field}.speaker`),
    role: expectString(rec['role'], `${field}.role`),
    text: expectString(rec['text'], `${field}.text`),
    timestamp_utc_ms: expectNumber(
      rec['timestamp_utc_ms'],
      `${field}.timestamp_utc_ms`,
    ),
  };
}

function parseTurnActivityItem(
  value: unknown,
  field: string,
): TurnActivityItem {
  const rec = expectRecord(value, field);
  // A level this client does not know (a newer daemon) reads as none: the words decide.
  const level = ACTIVITY_LEVELS.find((l) => l === rec['level']);
  return {
    id: expectString(rec['id'], `${field}.id`),
    text: expectString(rec['text'], `${field}.text`),
    timestamp_utc_ms: expectNumber(
      rec['timestamp_utc_ms'],
      `${field}.timestamp_utc_ms`,
    ),
    ...(level === undefined ? {} : { level }),
  };
}

const ACTIVITY_LEVELS: readonly ActivityLevel[] = ['info', 'warning', 'held_up', 'error'];

function parseSessionTurn(value: unknown, field: string): SessionTurn {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    order_index: expectNumber(rec['order_index'], `${field}.order_index`),
    round: expectNumber(rec['round'], `${field}.round`),
    title: expectString(rec['title'], `${field}.title`),
    requires: expectString(rec['requires'], `${field}.requires`),
    output_spec: parseTurnOutputSpec(
      rec['output_spec'],
      `${field}.output_spec`,
    ),
    human_gate: expectBoolean(rec['human_gate'], `${field}.human_gate`),
    loop_label: expectNullableString(rec['loop_label'], `${field}.loop_label`),
    status: parseTurnStatus(rec['status'], `${field}.status`),
    started_at_utc_ms: expectNullableNumber(
      rec['started_at_utc_ms'],
      `${field}.started_at_utc_ms`,
    ),
    ended_at_utc_ms: expectNullableNumber(
      rec['ended_at_utc_ms'],
      `${field}.ended_at_utc_ms`,
    ),
    duration_ms: expectNumber(rec['duration_ms'], `${field}.duration_ms`),
    tokens: parseTokenUsage(rec['tokens'], `${field}.tokens`),
    agents: expectArray(rec['agents'], `${field}.agents`).map((item, idx) =>
      parseTurnAgentExecution(item, `${field}.agents[${String(idx)}]`),
    ),
    outputs: expectArray(rec['outputs'], `${field}.outputs`).map((item, idx) =>
      parseTurnOutputRecord(item, `${field}.outputs[${String(idx)}]`),
    ),
    conversation: expectArray(
      rec['conversation'],
      `${field}.conversation`,
    ).map((item, idx) =>
      parseTurnConversationItem(item, `${field}.conversation[${String(idx)}]`),
    ),
    activity: expectArray(rec['activity'], `${field}.activity`).map(
      (item, idx) =>
        parseTurnActivityItem(item, `${field}.activity[${String(idx)}]`),
    ),
    ...parseStoppedBy(rec['stopped_by'], `${field}.stopped_by`),
    ...(Array.isArray(rec['spec_checks']) ? { spec_checks: rec['spec_checks'].map((c, i) => parseSpecCheckAttempt(c, `${field}.spec_checks[${String(i)}]`)) } : {}),
    ...(typeof rec['spec_unchecked'] === 'boolean' ? { spec_unchecked: rec['spec_unchecked'] } : {}),
    ...(rec['card_progress'] != null ? { card_progress: parseTurnCardProgress(rec['card_progress'], `${field}.card_progress`) } : {}),
    // The flow step this turn runs: the Graph's handover chips find their step by it.
    ...(typeof rec['step_id'] === 'string' ? { step_id: rec['step_id'] } : {}),
    // Why the turn failed, when it did.
    ...failureField(rec['failure']),
  };
}

function parseTurnCardProgress(value: unknown, field: string): TurnCardProgress {
  const rec = expectRecord(value, field);
  return { moved_on: expectNumber(rec['moved_on'], `${field}.moved_on`), selected: expectNumber(rec['selected'], `${field}.selected`) };
}

function parseActiveNodeState(value: unknown, field: string): ActiveNodeState {
  const rec = expectRecord(value, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    card_ids: expectStringArray(rec['card_ids'], `${field}.card_ids`),
    active_count: expectNumber(rec['active_count'], `${field}.active_count`),
  };
}

function parseSpecCheckAttempt(value: unknown, field: string): SpecCheckAttempt {
  const rec = expectRecord(value, field);
  return {
    attempt: expectNumber(rec['attempt'], `${field}.attempt`),
    checker_node_id: expectString(rec['checker_node_id'], `${field}.checker_node_id`),
    passed: expectBoolean(rec['passed'], `${field}.passed`),
    findings: expectArray(rec['findings'], `${field}.findings`).map((item, i) => {
      const f = expectRecord(item, `${field}.findings[${String(i)}]`);
      const path = expectNullableString(f['path'], `${field}.findings[${String(i)}].path`);
      return {
        severity: f['severity'] === 'warning' ? 'warning' : 'error',
        message: expectString(f['message'], `${field}.findings[${String(i)}].message`),
        ...(path !== null ? { path } : {}),
      };
    }),
    checked_at_utc_ms: expectNumber(rec['checked_at_utc_ms'], `${field}.checked_at_utc_ms`),
  };
}

function parseCardKind(value: unknown, field: string): CardKind {
  switch (value) {
    case 'work':
    case 'integration':
    case 'regression':
    case 'conflict_fix':
    case 'follow_up':
      return value;
    default:
      throw new Error(`Invalid CardKind for ${field}`);
  }
}

function parseSessionCard(value: unknown, field: string): SessionCard {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    code: expectString(rec['code'], `${field}.code`),
    title: expectString(rec['title'], `${field}.title`),
    brief: expectString(rec['brief'], `${field}.brief`),
    acceptance_criteria: expectNullableString(
      rec['acceptance_criteria'],
      `${field}.acceptance_criteria`,
    ),
    column: parseBoardColumn(rec['column'], `${field}.column`),
    group_name: expectNullableString(rec['group_name'], `${field}.group_name`),
    ...(rec['folder_id'] !== undefined ? { folder_id: expectNullableString(rec['folder_id'], `${field}.folder_id`) } : {}),
    ...(rec['group_id'] !== undefined ? { group_id: expectNullableString(rec['group_id'], `${field}.group_id`) } : {}),
    tags: expectStringArray(rec['tags'], `${field}.tags`),
    depends_on_codes: expectStringArray(
      rec['depends_on_codes'],
      `${field}.depends_on_codes`,
    ),
    assigned_agent_name: expectNullableString(
      rec['assigned_agent_name'],
      `${field}.assigned_agent_name`,
    ),
    author_name: expectString(rec['author_name'], `${field}.author_name`),
    round: expectNumber(rec['round'], `${field}.round`),
    iteration: expectNumber(rec['iteration'], `${field}.iteration`),
    max_iterations: expectNumber(
      rec['max_iterations'],
      `${field}.max_iterations`,
    ),
    size: parseCardSize(rec['size'], `${field}.size`),
    branch_name: expectNullableString(
      rec['branch_name'],
      `${field}.branch_name`,
    ),
    commits_count: expectNumber(rec['commits_count'], `${field}.commits_count`),
    passed_qa_first_try: expectBoolean(
      rec['passed_qa_first_try'],
      `${field}.passed_qa_first_try`,
    ),
    sent_back_count: expectNumber(
      rec['sent_back_count'],
      `${field}.sent_back_count`,
    ),
    ...(rec['auto_approved'] !== undefined ? { auto_approved: parseNullableBoolean(rec['auto_approved'], `${field}.auto_approved`) } : {}),
    ...(rec['qa_passed'] !== undefined ? { qa_passed: parseNullableBoolean(rec['qa_passed'], `${field}.qa_passed`) } : {}),
    ...(rec['qa_not_passed_flag'] !== undefined ? { qa_not_passed_flag: parseNullableBoolean(rec['qa_not_passed_flag'], `${field}.qa_not_passed_flag`) } : {}),
    // What the card asks changed after its last run read it (filled on the read).
    ...(rec['asks_changed'] !== undefined ? { asks_changed: parseNullableBoolean(rec['asks_changed'], `${field}.asks_changed`) } : {}),
    total_tokens: expectNumber(rec['total_tokens'], `${field}.total_tokens`),
    updated_at_utc_ms: expectNumber(
      rec['updated_at_utc_ms'],
      `${field}.updated_at_utc_ms`,
    ),
    ...parseStoppedBy(rec['stopped_by'], `${field}.stopped_by`),
    ...(rec['keep_unfinished_branch'] !== undefined ? { keep_unfinished_branch: parseNullableBoolean(rec['keep_unfinished_branch'], `${field}.keep_unfinished_branch`) } : {}),
    ...(rec['taken_back_delivery_id'] !== undefined ? { taken_back_delivery_id: expectNullableString(rec['taken_back_delivery_id'], `${field}.taken_back_delivery_id`) } : {}),
    ...(rec['later'] !== undefined ? { later: parseNullableBoolean(rec['later'], `${field}.later`) } : {}),
    ...(rec['preselected'] !== undefined ? { preselected: parseNullableBoolean(rec['preselected'], `${field}.preselected`) } : {}),
    ...(rec['chat_draft'] !== undefined ? { chat_draft: parseNullableBoolean(rec['chat_draft'], `${field}.chat_draft`) } : {}),
    ...(rec['pending_chat_return'] !== undefined ? { pending_chat_return: expectNullableString(rec['pending_chat_return'], `${field}.pending_chat_return`) } : {}),
    ...(rec['owner_tag'] !== undefined ? { owner_tag: expectNullableString(rec['owner_tag'], `${field}.owner_tag`) } : {}),
    ...(rec['column_entered_at_utc_ms'] !== undefined ? { column_entered_at_utc_ms: expectNullableNumber(rec['column_entered_at_utc_ms'], `${field}.column_entered_at_utc_ms`) } : {}),
    ...(rec['conflict_retry_used'] !== undefined ? { conflict_retry_used: parseNullableBoolean(rec['conflict_retry_used'], `${field}.conflict_retry_used`) } : {}),
    ...(rec['chosen_for_round'] !== undefined ? { chosen_for_round: parseNullableBoolean(rec['chosen_for_round'], `${field}.chosen_for_round`) } : {}),
    ...(rec['folder_commits'] != null ? { folder_commits: expectArray(rec['folder_commits'], `${field}.folder_commits`).map((c, i) => parseCardFolderCommits(c, `${field}.folder_commits[${String(i)}]`)) } : {}),
    ...(rec['retest'] != null ? { retest: parseCardRetest(rec['retest'], `${field}.retest`) } : {}),
    ...(rec['kind'] != null ? { kind: parseCardKind(rec['kind'], `${field}.kind`) } : {}),
    ...(rec['related_card_ids'] != null ? { related_card_ids: expectStringArray(rec['related_card_ids'], `${field}.related_card_ids`) } : {}),
  };
}

function parseRouteTarget(value: unknown, field: string): RouteTarget {
  const rec = expectRecord(value, field);
  return {
    ...(rec['tag'] !== undefined ? { tag: expectNullableString(rec['tag'], `${field}.tag`) } : {}),
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    agent_name: expectString(rec['agent_name'], `${field}.agent_name`),
    ...(rec['step_id'] !== undefined ? { step_id: expectNullableString(rec['step_id'], `${field}.step_id`) } : {}),
  };
}

function parseRoundTeamRole(value: unknown, field: string): RoundTeamRole {
  switch (value) {
    case 'owner':
    case 'verifier':
      return value;
    default:
      throw new Error(`Invalid RoundTeamRole for ${field}`);
  }
}

function parseRoundTeam(value: unknown, field: string): RoundTeamSummary {
  const rec = expectRecord(value, field);
  return {
    round: expectNumber(rec['round'], `${field}.round`),
    members: expectArray(rec['members'], `${field}.members`).map((raw, i) => {
      const m = expectRecord(raw, `${field}.members[${String(i)}]`);
      return {
        node_id: expectString(m['node_id'], `${field}.members[${String(i)}].node_id`),
        agent_name: expectString(m['agent_name'], `${field}.members[${String(i)}].agent_name`),
        role: parseRoundTeamRole(m['role'], `${field}.members[${String(i)}].role`),
        ...(m['step_id'] !== undefined ? { step_id: expectNullableString(m['step_id'], `${field}.members[${String(i)}].step_id`) } : {}),
        ...(m['card_ids'] !== undefined ? { card_ids: expectStringArray(m['card_ids'], `${field}.members[${String(i)}].card_ids`) } : {}),
      };
    }),
    off_round_node_ids: expectStringArray(rec['off_round_node_ids'], `${field}.off_round_node_ids`),
    ...(rec['roster'] !== undefined ? {
      roster: expectArray(rec['roster'], `${field}.roster`).map((raw, i) => {
        const n = expectRecord(raw, `${field}.roster[${String(i)}]`);
        return {
          node_id: expectString(n['node_id'], `${field}.roster[${String(i)}].node_id`),
          agent_name: expectString(n['agent_name'], `${field}.roster[${String(i)}].agent_name`),
          ...(n['step_id'] !== undefined ? { step_id: expectNullableString(n['step_id'], `${field}.roster[${String(i)}].step_id`) } : {}),
          ...(n['checks'] !== undefined ? { checks: expectStringArray(n['checks'], `${field}.roster[${String(i)}].checks`) } : {}),
        };
      }),
    } : {}),
  };
}

function parseSessionPlan(value: unknown, field: string = 'SessionPlanResponse'): SessionPlanResponse {
  const rec = expectRecord(value, field);
  const codes = (key: string): string[] => expectStringArray(rec[key], `${field}.${key}`);
  return {
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    waves: expectArray(rec['waves'], `${field}.waves`).map((raw, i) => {
      const w = expectRecord(raw, `${field}.waves[${String(i)}]`);
      return { number: expectNumber(w['number'], `${field}.waves.number`), card_codes: expectStringArray(w['card_codes'], `${field}.waves.card_codes`) };
    }),
    edges: expectArray(rec['edges'], `${field}.edges`).map((raw, i) => {
      const e = expectRecord(raw, `${field}.edges[${String(i)}]`);
      return { prerequisite_code: expectString(e['prerequisite_code'], `${field}.edges.prerequisite_code`), card_code: expectString(e['card_code'], `${field}.edges.card_code`) };
    }),
    critical_path_codes: codes('critical_path_codes'),
    max_parallel_cards: expectNullableNumber(rec['max_parallel_cards'], `${field}.max_parallel_cards`),
    later_codes: codes('later_codes'),
    waiting_on_blocked_codes: codes('waiting_on_blocked_codes'),
    ...(rec['preselected_codes'] !== undefined ? { preselected_codes: codes('preselected_codes') } : {}),
  };
}

function parseSessionTimelineSpan(
  value: unknown,
  field: string,
): SessionTimelineSpan {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    agent_name: expectString(rec['agent_name'], `${field}.agent_name`),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    card_code: expectNullableString(rec['card_code'], `${field}.card_code`),
    kind: parseTimelineSpanKind(rec['kind'], `${field}.kind`),
    label: expectString(rec['label'], `${field}.label`),
    start_utc_ms: expectNumber(rec['start_utc_ms'], `${field}.start_utc_ms`),
    end_utc_ms: expectNumber(rec['end_utc_ms'], `${field}.end_utc_ms`),
  };
}

function parseSessionAssetRecord(
  value: unknown,
  field: string,
): SessionAssetRecord {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    filename: expectString(rec['filename'], `${field}.filename`),
    kind: readAssetKind(rec['kind']),
    mime: expectString(rec['mime'], `${field}.mime`),
    size_bytes: expectNumber(rec['size_bytes'], `${field}.size_bytes`),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    producer_agent: expectString(
      rec['producer_agent'],
      `${field}.producer_agent`,
    ),
    blake3_hash: expectNullableString(
      rec['blake3_hash'],
      `${field}.blake3_hash`,
    ),
    preview_url_or_path: expectNullableString(
      rec['preview_url_or_path'],
      `${field}.preview_url_or_path`,
    ),
    created_at_utc_ms: expectNumber(
      rec['created_at_utc_ms'],
      `${field}.created_at_utc_ms`,
    ),
  };
}

function parseSessionFolderBinding(value: unknown, field: string): SessionFolderBinding {
  const rec = expectRecord(value, field);
  return {
    folder_id: expectString(rec['folder_id'], `${field}.folder_id`),
    ...(rec['target_branch'] !== undefined ? { target_branch: expectNullableString(rec['target_branch'], `${field}.target_branch`) } : {}),
    ...(rec['session_branch'] !== undefined ? { session_branch: expectNullableString(rec['session_branch'], `${field}.session_branch`) } : {}),
  };
}

function parseDeliveryWaitInfo(value: unknown, field: string): DeliveryWaitInfo {
  const rec = expectRecord(value, field);
  const wait = rec['wait'];
  switch (wait) {
    case 'conflict': return { wait, files: expectStringArray(rec['files'], `${field}.files`) };
    case 'refused': return { wait, reason: expectString(rec['reason'], `${field}.reason`), files: expectStringArray(rec['files'], `${field}.files`) };
    case 'due': case 'round_integration': case 'final_turn': case 'you': return { wait };
    case 'review': return { wait, turn_id: expectString(rec['turn_id'], `${field}.turn_id`) };
    default: throw new Error(`${field}.wait is not a known delivery wait`);
  }
}

function parseFolderDeliveryStatus(value: unknown, field: string = 'FolderDeliveryStatus'): FolderDeliveryStatus {
  const rec = expectRecord(value, field);
  const waiting = rec['waiting'];
  const changes = rec['undelivered_change_sets'];
  const brought = rec['delivered_change_sets'];
  const last = rec['last_delivery'];
  const heads = rec['card_heads'];
  return {
    folder_id: expectString(rec['folder_id'], `${field}.folder_id`),
    delivered: expectStringArray(rec['delivered'], `${field}.delivered`),
    undelivered: expectStringArray(rec['undelivered'], `${field}.undelivered`),
    ...(changes !== undefined && changes !== null ? { undelivered_change_sets: expectStringArray(changes, `${field}.undelivered_change_sets`) } : {}),
    ...(brought !== undefined && brought !== null ? { delivered_change_sets: expectStringArray(brought, `${field}.delivered_change_sets`) } : {}),
    ...(waiting !== undefined && waiting !== null ? { waiting: parseDeliveryWaitInfo(waiting, `${field}.waiting`) } : {}),
    unverified_by_integration: expectBoolean(rec['unverified_by_integration'], `${field}.unverified_by_integration`),
    ...(last !== undefined && last !== null ? { last_delivery: parseFolderLastDelivery(last, `${field}.last_delivery`) } : {}),
    ...(heads !== undefined && heads !== null ? { card_heads: expectArray(heads, `${field}.card_heads`).map((h, i) => parseDeliveredCardHead(h, `${field}.card_heads[${String(i)}]`)) } : {}),
    ...(rec['check_offer'] != null ? { check_offer: expectString(rec['check_offer'], `${field}.check_offer`) } : {}),
  };
}

function parseDeliveredCardHead(value: unknown, field: string): DeliveredCardHead {
  const rec = expectRecord(value, field);
  return {
    card_id: expectString(rec['card_id'], `${field}.card_id`),
    delivered_head: expectString(rec['delivered_head'], `${field}.delivered_head`),
  };
}

function parseFolderLastDelivery(value: unknown, field: string): FolderLastDelivery {
  const rec = expectRecord(value, field);
  return {
    target_branch: expectString(rec['target_branch'], `${field}.target_branch`),
    delivered_head: expectString(rec['delivered_head'], `${field}.delivered_head`),
    delivered_at_utc_ms: expectNumber(rec['delivered_at_utc_ms'], `${field}.delivered_at_utc_ms`),
  };
}

function parseDeliveryOutcome(value: unknown, field: string): DeliveryOutcome {
  const rec = expectRecord(value, field);
  const outcome = rec['outcome'];
  switch (outcome) {
    case 'delivered': return { outcome, previous_head: expectString(rec['previous_head'], `${field}.previous_head`), delivered_head: expectString(rec['delivered_head'], `${field}.delivered_head`) };
    case 'conflict': return { outcome, files: expectStringArray(rec['files'], `${field}.files`) };
    case 'refused': return {
      outcome,
      reason: expectString(rec['reason'], `${field}.reason`),
      ...(rec['files'] !== undefined && rec['files'] !== null ? { files: expectStringArray(rec['files'], `${field}.files`) } : {}),
    };
    default: throw new Error(`${field}.outcome is not a known delivery outcome`);
  }
}

function parseDeliverResponse(value: unknown, field: string = 'DeliverResponse'): DeliverResponse {
  const rec = expectRecord(value, field);
  return {
    results: expectArray(rec['results'], `${field}.results`).map((v, i) => {
      const r = expectRecord(v, `${field}.results[${String(i)}]`);
      return {
        folder_id: expectString(r['folder_id'], `${field}.results.folder_id`),
        ...(typeof r['delivery_id'] === 'string' ? { delivery_id: r['delivery_id'] } : {}),
        outcome: parseDeliveryOutcome(r['outcome'], `${field}.results.outcome`),
      };
    }),
  };
}

function parseMergeOutcome(value: unknown, field: string = 'MergeOutcome'): MergeOutcome {
  const rec = expectRecord(value, field);
  const outcome = rec['outcome'];
  switch (outcome) {
    case 'merged': return { outcome, commit: expectString(rec['commit'], `${field}.commit`) };
    case 'conflict': return { outcome, files: expectStringArray(rec['files'], `${field}.files`) };
    case 'nothing_to_merge': return { outcome };
    default: throw new Error(`${field}.outcome is not a known merge outcome`);
  }
}

function parseReviseSessionSpecResponse(value: unknown, field: string = 'ReviseSessionSpecResponse'): ReviseSessionSpecResponse {
  const rec = expectRecord(value, field);
  return {
    session: parseSession(rec['session'], `${field}.session`),
    ...(rec['spec_version'] !== undefined ? { spec_version: expectNullableNumber(rec['spec_version'], `${field}.spec_version`) } : {}),
    ...(rec['reset_turn_id'] !== undefined ? { reset_turn_id: expectNullableString(rec['reset_turn_id'], `${field}.reset_turn_id`) } : {}),
    reopened_turn_ids: expectStringArray(rec['reopened_turn_ids'], `${field}.reopened_turn_ids`),
    preserved_card_ids: expectStringArray(rec['preserved_card_ids'], `${field}.preserved_card_ids`),
    replaced_card_ids: expectStringArray(rec['replaced_card_ids'], `${field}.replaced_card_ids`),
  };
}

function parseCardsBy(value: unknown, field: string): CardsBy {
  switch (value) {
    case 'agents':
    case 'user':
      return value;
    default:
      throw new Error(`Invalid CardsBy for ${field}`);
  }
}

function parseFolderPreflightStatus(value: unknown, field: string): SessionPreflightCheck['status'] {
  switch (value) {
    case 'Pass':
    case 'Warn':
    case 'Fail':
      return value;
    default:
      throw new Error(`Invalid FolderPreflightStatus for ${field}`);
  }
}

function parseNullableBoolean(value: unknown, field: string): boolean | null {
  return value === undefined || value === null ? null : expectBoolean(value, field);
}

function parseNodeOverride(value: unknown, field: string): SessionNodeOverride {
  const rec = expectRecord(value, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    changes: parseAgentOverride(rec['changes'], `${field}.changes`),
  };
}

function parseNamedInputs(value: unknown, field: string): { [key in string]: string } {
  const rec = expectRecord(value, field);
  return Object.fromEntries(Object.entries(rec).map(([k, v]) => [k, expectString(v, `${field}.${k}`)]));
}

/** The values a start gives what the flow takes (`given.<name>`); `null` as sent. */
function parseGivenValues(value: unknown, field: string): { [key in string]: string } | null {
  return value === null ? null : parseNamedInputs(value, field);
}

function parseStartNodeDisableReason(value: unknown, field: string): StartNodeDisableReason {
  switch (value) {
    case 'no_picture_maker':
    case 'no_library_tool':
    case 'cli_not_installed':
      return value;
    default:
      throw new Error(`Invalid StartNodeDisableReason for ${field}`);
  }
}

/** A node the start turns off because it cannot work on this computer. */
function parseAutoDisabledNode(value: unknown, field: string): AutoDisabledNode {
  const rec = expectRecord(value, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    ...(rec['step_id'] === undefined ? {} : { step_id: expectNullableString(rec['step_id'], `${field}.step_id`) }),
    reasons: expectArray(rec['reasons'], `${field}.reasons`).map((r, i) => parseStartNodeDisableReason(r, `${field}.reasons[${String(i)}]`)),
    summary: expectString(rec['summary'], `${field}.summary`),
    ...(rec['remediation'] === undefined ? {} : { remediation: expectNullableString(rec['remediation'], `${field}.remediation`) }),
  };
}

function parseCreateSessionTurnInput(value: unknown, field: string): CreateSessionTurnInput {
  const rec = expectRecord(value, field);
  return {
    title: expectString(rec['title'], `${field}.title`),
    round: expectNumber(rec['round'], `${field}.round`),
    requires: expectString(rec['requires'], `${field}.requires`),
    output_spec: parseTurnOutputSpec(rec['output_spec'], `${field}.output_spec`),
    human_gate: expectBoolean(rec['human_gate'], `${field}.human_gate`),
    loop_label: expectNullableString(rec['loop_label'], `${field}.loop_label`),
    agent_names: expectStringArray(rec['agent_names'], `${field}.agent_names`),
  };
}

function parseSessionAttachment(value: unknown, field: string): SessionAttachment {
  const rec = expectRecord(value, field);
  return {
    name: expectString(rec['name'], `${field}.name`),
    path: expectString(rec['path'], `${field}.path`),
    kind: readAssetKind(rec['kind']),
    ...(rec['hash'] !== undefined ? { hash: expectNullableString(rec['hash'], `${field}.hash`) } : {}),
  };
}

/** Parses the launch choices the daemon prefills; fields it never sends stay absent. */
function parseCreateSessionRequest(value: unknown, field: string): CreateSessionRequest {
  const rec = expectRecord(value, field);
  const has = (key: string): boolean => rec[key] !== undefined;
  const yolo = rec['yolo'];
  const folders = rec['selected_folder_ids'];
  const named = rec['named_inputs'];
  const overrides = rec['node_overrides'];
  const disabled = rec['disabled_node_ids'];
  const bindings = rec['folder_bindings'];
  const attachments = rec['attachments'];
  return {
    ...(has('project_id') ? { project_id: expectNullableString(rec['project_id'], `${field}.project_id`) } : {}),
    ...(has('flow_id') ? { flow_id: expectNullableString(rec['flow_id'], `${field}.flow_id`) } : {}),
    ...(has('project_name') ? { project_name: expectNullableString(rec['project_name'], `${field}.project_name`) } : {}),
    ...(has('spec_id') ? { spec_id: expectNullableString(rec['spec_id'], `${field}.spec_id`) } : {}),
    ...(has('spec_version') ? { spec_version: expectNullableNumber(rec['spec_version'], `${field}.spec_version`) } : {}),
    ...(has('skip_spec_turn') ? { skip_spec_turn: parseNullableBoolean(rec['skip_spec_turn'], `${field}.skip_spec_turn`) } : {}),
    ...(has('skip_optional_steps') ? { skip_optional_steps: parseNullableBoolean(rec['skip_optional_steps'], `${field}.skip_optional_steps`) } : {}),
    ...(bindings !== undefined
      ? { folder_bindings: bindings === null ? null : expectArray(bindings, `${field}.folder_bindings`).map((b, i) => parseSessionFolderBinding(b, `${field}.folder_bindings[${String(i)}]`)) }
      : {}),
    ...(attachments !== undefined
      ? { attachments: attachments === null ? null : expectArray(attachments, `${field}.attachments`).map((a, i) => parseSessionAttachment(a, `${field}.attachments[${String(i)}]`)) }
      : {}),
    title: expectString(rec['title'], `${field}.title`),
    brief: expectString(rec['brief'], `${field}.brief`),
    yolo_enabled: expectBoolean(rec['yolo_enabled'], `${field}.yolo_enabled`),
    turns: expectArray(rec['turns'], `${field}.turns`).map((t, i) => parseCreateSessionTurnInput(t, `${field}.turns[${String(i)}]`)),
    ...(has('delivery_policy') && rec['delivery_policy'] !== null ? { delivery_policy: parseDeliveryPolicy(rec['delivery_policy'], `${field}.delivery_policy`) } : {}),
    ...(has('commit_author_mode') && rec['commit_author_mode'] !== null ? { commit_author_mode: parseCommitAuthorMode(rec['commit_author_mode'], `${field}.commit_author_mode`) } : {}),
    ...(yolo !== undefined ? { yolo: yolo === null ? null : parseYoloConfig(yolo, `${field}.yolo`) } : {}),
    ...(has('max_rounds') ? { max_rounds: expectNullableNumber(rec['max_rounds'], `${field}.max_rounds`) } : {}),
    ...(has('repeat') ? { repeat: rec['repeat'] === null ? null : parseFlowRepeat(rec['repeat'], `${field}.repeat`) } : {}),
    ...(has('cards_by') && rec['cards_by'] !== null ? { cards_by: parseCardsBy(rec['cards_by'], `${field}.cards_by`) } : {}),
    ...(has('input_is_spec') ? { input_is_spec: parseNullableBoolean(rec['input_is_spec'], `${field}.input_is_spec`) } : {}),
    ...(folders !== undefined ? { selected_folder_ids: folders === null ? null : expectStringArray(folders, `${field}.selected_folder_ids`) } : {}),
    ...(named !== undefined ? { named_inputs: named === null ? null : parseNamedInputs(named, `${field}.named_inputs`) } : {}),
    ...(overrides !== undefined
      ? { node_overrides: overrides === null ? null : expectArray(overrides, `${field}.node_overrides`).map((o, i) => parseNodeOverride(o, `${field}.node_overrides[${String(i)}]`)) }
      : {}),
    ...(disabled !== undefined ? { disabled_node_ids: disabled === null ? null : expectStringArray(disabled, `${field}.disabled_node_ids`) } : {}),
    ...(has('appetite') ? { appetite: parseAppetite(rec['appetite'], `${field}.appetite`) } : {}),
    ...(has('given_values') ? { given_values: parseGivenValues(rec['given_values'], `${field}.given_values`) } : {}),
  };
}

function parseSessionPreflightCheck(value: unknown, field: string): SessionPreflightCheck {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    status: parseFolderPreflightStatus(rec['status'], `${field}.status`),
    summary: expectString(rec['summary'], `${field}.summary`),
    step_id: expectNullableString(rec['step_id'], `${field}.step_id`),
    node_id: expectNullableString(rec['node_id'], `${field}.node_id`),
    remediation: expectNullableString(rec['remediation'], `${field}.remediation`),
  };
}

export function parseSessionPreflightResponse(value: unknown, field: string = 'SessionPreflightResponse'): SessionPreflightResponse {
  const rec = expectRecord(value, field);
  const report = expectRecord(rec['report'], `${field}.report`);
  return {
    report: {
      can_launch: expectBoolean(report['can_launch'], `${field}.report.can_launch`),
      skipped_step_ids: expectStringArray(report['skipped_step_ids'], `${field}.report.skipped_step_ids`),
      checks: expectArray(report['checks'], `${field}.report.checks`).map((c, i) => parseSessionPreflightCheck(c, `${field}.report.checks[${String(i)}]`)),
      ...(report['auto_disabled_nodes'] === undefined
        ? {}
        : { auto_disabled_nodes: report['auto_disabled_nodes'] === null ? null : expectArray(report['auto_disabled_nodes'], `${field}.report.auto_disabled_nodes`).map((n, i) => parseAutoDisabledNode(n, `${field}.report.auto_disabled_nodes[${String(i)}]`)) }),
    },
    defaults: parseCreateSessionRequest(rec['defaults'], `${field}.defaults`),
    inputs: expectArray(rec['inputs'], `${field}.inputs`).map((d, i) => parseFlowInputBindingDef(d, `${field}.inputs[${String(i)}]`)),
    missing_git_identity: parseMissingGitIdentities(rec['missing_git_identity']),
  };
}

const LIMIT_KINDS: readonly LimitKind[] = ['rounds', 'wall_clock', 'token_budget', 'quota', 'conversation', 'billed_cost'];

function parsePauseReason(value: unknown, field: string): PauseReason {
  const rec = expectRecord(value, field);
  const kind = LIMIT_KINDS.find((k) => k === rec['kind']);
  switch (rec['reason']) {
    case 'user':
    case 'restart':
    case 'emergency_stop':
    case 'disclaimer_required':
      return { reason: rec['reason'] };
    case 'quota':
      return { reason: 'quota', status: parseQuotaStatus(rec['status'], `${field}.status`) };
    case 'failure':
      return { reason: 'failure', message: expectString(rec['message'], `${field}.message`) };
    case 'limit':
      if (kind !== undefined) return { reason: 'limit', kind };
      throw new Error(`Invalid LimitKind for ${field}.kind`);
    default:
      throw new Error(`Invalid PauseReason for ${field}`);
  }
}

function parseStopWhen(value: unknown, field: string): StopWhen {
  if (value === 'after_round' || value === 'now') return value;
  throw new Error(`Invalid StopWhen for ${field}`);
}

function parseStopCause(value: unknown, field: string): StopCause {
  const rec = expectRecord(value, field);
  const kind = LIMIT_KINDS.find((k) => k === rec['kind']);
  switch (rec['cause']) {
    case 'rule':
      return { cause: 'rule', index: expectNumber(rec['index'], `${field}.index`) };
    case 'limit':
      if (kind !== undefined) return { cause: 'limit', kind };
      throw new Error(`Invalid LimitKind for ${field}.kind`);
    case 'user':
      return { cause: 'user', when: parseStopWhen(rec['when'], `${field}.when`) };
    case 'gate':
      return { cause: 'gate' };
    default:
      throw new Error(`Invalid StopCause for ${field}`);
  }
}

/** Why and where a session stopped (`Session.stop`). */
function parseSessionStop(value: unknown, field: string): SessionStop {
  const rec = expectRecord(value, field);
  return {
    cause: parseStopCause(rec['cause'], `${field}.cause`),
    round: expectNumber(rec['round'], `${field}.round`),
    ...(rec['turn_id'] !== undefined ? { turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`) } : {}),
    reason: expectString(rec['reason'], `${field}.reason`),
    at_utc_ms: expectNumber(rec['at_utc_ms'], `${field}.at_utc_ms`),
  };
}

/** The session whose flow step started this one (`Session.child_of`). */
function parseChildSessionLink(value: unknown, field: string): ChildSessionLink {
  const rec = expectRecord(value, field);
  return {
    parent_session_id: expectString(rec['parent_session_id'], `${field}.parent_session_id`),
    top_session_id: expectString(rec['top_session_id'], `${field}.top_session_id`),
    parent_node_id: expectString(rec['parent_node_id'], `${field}.parent_node_id`),
    parent_run_key: expectString(rec['parent_run_key'], `${field}.parent_run_key`),
    attempt: expectNumber(rec['attempt'], `${field}.attempt`),
    depth: expectNumber(rec['depth'], `${field}.depth`),
    session_path: expectStringArray(rec['session_path'], `${field}.session_path`),
    start_commits: parseNamedInputs(rec['start_commits'], `${field}.start_commits`),
    ...(rec['card_code'] === undefined ? {} : { card_code: expectNullableString(rec['card_code'], `${field}.card_code`) }),
    ...(rec['paused_with_parent'] === undefined ? {} : { paused_with_parent: parseNullableBoolean(rec['paused_with_parent'], `${field}.paused_with_parent`) }),
    ...(rec['given_values'] === undefined ? {} : { given_values: parseGivenValues(rec['given_values'], `${field}.given_values`) }),
  };
}

/** One flow of a session tree as the top session froze it (`SessionLaunchSnapshot.tree_flows`). */
function parseFrozenTreeFlow(value: unknown, field: string): FrozenTreeFlow {
  const rec = expectRecord(value, field);
  return {
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    ...(rec['pinned_version'] === undefined ? {} : { pinned_version: expectNullableNumber(rec['pinned_version'], `${field}.pinned_version`) }),
    flow: parseFlowConfigFile(rec['flow'], `${field}.flow`),
  };
}

/** What changes while a session repeats (`Session.repeat_state`). */
function parseSessionRepeatState(value: unknown, field: string): SessionRepeatState {
  const rec = expectRecord(value, field);
  return {
    ...(rec['next_round_at_utc_ms'] !== undefined ? { next_round_at_utc_ms: expectNullableNumber(rec['next_round_at_utc_ms'], `${field}.next_round_at_utc_ms`) } : {}),
    ...(rec['stop_after_round'] !== undefined ? { stop_after_round: expectNullableNumber(rec['stop_after_round'], `${field}.stop_after_round`) } : {}),
  };
}

export function parseSession(
  value: unknown,
  field: string = 'Session',
): Session {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    project_id: expectNullableString(rec['project_id'], `${field}.project_id`),
    flow_id: expectNullableString(rec['flow_id'], `${field}.flow_id`),
    project_name: expectString(rec['project_name'], `${field}.project_name`),
    title: expectString(rec['title'], `${field}.title`),
    brief: expectString(rec['brief'], `${field}.brief`),
    status: parseSessionStatus(rec['status'], `${field}.status`),
    yolo_enabled: expectBoolean(rec['yolo_enabled'], `${field}.yolo_enabled`),
    delivered_round: expectNumber(
      rec['delivered_round'],
      `${field}.delivered_round`,
    ),
    current_round: expectNumber(rec['current_round'], `${field}.current_round`),
    delivery_policy: parseDeliveryPolicy(
      rec['delivery_policy'],
      `${field}.delivery_policy`,
    ),
    commit_author_mode: parseCommitAuthorMode(
      rec['commit_author_mode'],
      `${field}.commit_author_mode`,
    ),
    active_turn_id: expectNullableString(
      rec['active_turn_id'],
      `${field}.active_turn_id`,
    ),
    linked_run_id: expectNullableString(
      rec['linked_run_id'],
      `${field}.linked_run_id`,
    ),
    ...(rec['spec_id'] !== undefined ? { spec_id: expectNullableString(rec['spec_id'], `${field}.spec_id`) } : {}),
    ...(rec['spec_version'] !== undefined ? { spec_version: expectNullableNumber(rec['spec_version'], `${field}.spec_version`) } : {}),
    ...(rec['skip_spec_turn'] !== undefined ? { skip_spec_turn: rec['skip_spec_turn'] === null ? null : expectBoolean(rec['skip_spec_turn'], `${field}.skip_spec_turn`) } : {}),
    ...(rec['skip_optional_steps'] !== undefined ? { skip_optional_steps: rec['skip_optional_steps'] === null ? null : expectBoolean(rec['skip_optional_steps'], `${field}.skip_optional_steps`) } : {}),
    ...(rec['folder_bindings'] !== undefined
      ? {
          folder_bindings: rec['folder_bindings'] === null ? null : expectArray(rec['folder_bindings'], `${field}.folder_bindings`).map((item, idx) =>
            parseSessionFolderBinding(item, `${field}.folder_bindings[${String(idx)}]`),
          ),
        }
      : {}),
    ...(rec['pause_reason'] !== undefined ? { pause_reason: rec['pause_reason'] === null ? null : parsePauseReason(rec['pause_reason'], `${field}.pause_reason`) } : {}),
    ...(rec['paused_at_utc_ms'] !== undefined ? { paused_at_utc_ms: expectNullableNumber(rec['paused_at_utc_ms'], `${field}.paused_at_utc_ms`) } : {}),
    ...(rec['finishing_runs_count'] !== undefined ? { finishing_runs_count: expectNullableNumber(rec['finishing_runs_count'], `${field}.finishing_runs_count`) } : {}),
    ...(rec['finished_by_user_at_utc_ms'] !== undefined ? { finished_by_user_at_utc_ms: expectNullableNumber(rec['finished_by_user_at_utc_ms'], `${field}.finished_by_user_at_utc_ms`) } : {}),
    ...(rec['yolo'] !== undefined ? { yolo: rec['yolo'] === null ? null : parseYoloConfig(rec['yolo'], `${field}.yolo`) } : {}),
    ...(rec['first_version_at_utc_ms'] !== undefined ? { first_version_at_utc_ms: expectNullableNumber(rec['first_version_at_utc_ms'], `${field}.first_version_at_utc_ms`) } : {}),
    ...(rec['first_estimate'] !== undefined ? { first_estimate: rec['first_estimate'] === null ? null : parseSessionEstimate(rec['first_estimate'], `${field}.first_estimate`) } : {}),
    ...(rec['current_estimate'] !== undefined ? { current_estimate: rec['current_estimate'] === null ? null : parseSessionEstimate(rec['current_estimate'], `${field}.current_estimate`) } : {}),
    ...(rec['appetite'] !== undefined ? { appetite: parseAppetite(rec['appetite'], `${field}.appetite`) } : {}),
    ...(rec['resolved_appetite'] !== undefined ? { resolved_appetite: parseAppetite(rec['resolved_appetite'], `${field}.resolved_appetite`) } : {}),
    ...(rec['appetite_warned_at_utc_ms'] !== undefined ? { appetite_warned_at_utc_ms: expectNullableNumber(rec['appetite_warned_at_utc_ms'], `${field}.appetite_warned_at_utc_ms`) } : {}),
    ...(rec['repeat_state'] !== undefined ? { repeat_state: rec['repeat_state'] === null ? null : parseSessionRepeatState(rec['repeat_state'], `${field}.repeat_state`) } : {}),
    ...(rec['stop'] !== undefined ? { stop: rec['stop'] === null ? null : parseSessionStop(rec['stop'], `${field}.stop`) } : {}),
    ...(rec['child_of'] !== undefined ? { child_of: rec['child_of'] === null ? null : parseChildSessionLink(rec['child_of'], `${field}.child_of`) } : {}),
    ...(rec['blocked_by'] !== undefined ? { blocked_by: rec['blocked_by'] === null ? null : expectStringArray(rec['blocked_by'], `${field}.blocked_by`) } : {}),
    ...(Array.isArray(rec['breakpoints']) ? { breakpoints: rec['breakpoints'].map((t, i) => parseBreakpointTarget(t, `${field}.breakpoints[${String(i)}]`)) } : {}),
    ...(typeof rec['step_mode'] === 'boolean' ? { step_mode: rec['step_mode'] } : {}),
    ...(rec['round_team'] !== undefined ? { round_team: rec['round_team'] === null ? null : parseRoundTeam(rec['round_team'], `${field}.round_team`) } : {}),
    ...(typeof rec['spec_unchecked'] === 'boolean' ? { spec_unchecked: rec['spec_unchecked'] } : {}),
    // The number of cards at once the person chose on the Plan; missing or null: not chosen.
    ...(rec['max_parallel_cards'] != null ? { max_parallel_cards: parseCardsAtOnce(rec['max_parallel_cards'], `${field}.max_parallel_cards`) } : {}),
    // Kept, or Show archived lists nothing and an archived session's menu still offers Archive.
    ...(rec['archived_at_utc_ms'] !== undefined ? { archived_at_utc_ms: expectNullableNumber(rec['archived_at_utc_ms'], `${field}.archived_at_utc_ms`) } : {}),
    ...(rec['deleted_at_utc_ms'] !== undefined ? { deleted_at_utc_ms: expectNullableNumber(rec['deleted_at_utc_ms'], `${field}.deleted_at_utc_ms`) } : {}),
    ...(rec['launch_snapshot'] !== undefined && rec['launch_snapshot'] !== null ? parseLaunchSnapshot(rec['launch_snapshot'], `${field}.launch_snapshot`) : {}),
    ...(rec['active_nodes'] != null ? { active_nodes: expectArray(rec['active_nodes'], `${field}.active_nodes`).map((n, i) => parseActiveNodeState(n, `${field}.active_nodes[${String(i)}]`)) } : {}),
    // Why each failed card failed, filled on the read.
    ...parseCardFailures(rec['card_failures']),
    turns: expectArray(rec['turns'], `${field}.turns`).map((item, idx) =>
      parseSessionTurn(item, `${field}.turns[${String(idx)}]`),
    ),
    cards: expectArray(rec['cards'], `${field}.cards`).map((item, idx) =>
      parseSessionCard(item, `${field}.cards[${String(idx)}]`),
    ),
    timeline: expectArray(rec['timeline'], `${field}.timeline`).map(
      (item, idx) =>
        parseSessionTimelineSpan(item, `${field}.timeline[${String(idx)}]`),
    ),
    assets: expectArray(rec['assets'], `${field}.assets`).map((item, idx) =>
      parseSessionAssetRecord(item, `${field}.assets[${String(idx)}]`),
    ),
    created_at_utc_ms: expectNumber(
      rec['created_at_utc_ms'],
      `${field}.created_at_utc_ms`,
    ),
    updated_at_utc_ms: expectNumber(
      rec['updated_at_utc_ms'],
      `${field}.updated_at_utc_ms`,
    ),
  };
}

/** A number of cards at once: a whole number of at least 1. */
function parseCardsAtOnce(value: unknown, field: string): number {
  const n = expectNumber(value, field);
  if (!Number.isInteger(n) || n < 1) throw new Error(`${field} must be a whole number of at least 1`);
  return n;
}

export function parseBreakpointTarget(value: unknown, field: string): BreakpointTarget {
  const rec = expectRecord(value, field);
  if (rec['target'] === 'node') return { target: 'node', node_id: expectString(rec['node_id'], `${field}.node_id`) };
  if (rec['target'] === 'card') return { target: 'card', card_id: expectString(rec['card_id'], `${field}.card_id`) };
  throw new Error(`${field}.target must be 'node' or 'card'`);
}

/** The flow the session launched with; a snapshot this client cannot read is left out, never fatal. */
function parseLaunchSnapshot(value: unknown, field: string): { launch_snapshot?: SessionLaunchSnapshot } {
  try {
    const rec = expectRecord(value, field);
    // Each optional field is kept as sent (null included) and left out only when missing.
    const list = <T,>(parse: (v: unknown, f: string) => T) => (v: unknown, f: string): T[] =>
      expectArray(v, f).map((item, i) => parse(item, `${f}[${String(i)}]`));
    return {
      launch_snapshot: {
        flow: parseFlowConfigFile(rec['flow'], `${field}.flow`),
        skipped_step_ids: expectStringArray(rec['skipped_step_ids'], `${field}.skipped_step_ids`),
        ...(rec['yolo'] === undefined ? {} : { yolo: rec['yolo'] === null ? null : parseYoloConfig(rec['yolo'], `${field}.yolo`) }),
        ...(rec['max_rounds'] === undefined ? {} : { max_rounds: expectNullableNumber(rec['max_rounds'], `${field}.max_rounds`) }),
        ...(rec['repeat'] === undefined ? {} : { repeat: rec['repeat'] === null ? null : parseFlowRepeat(rec['repeat'], `${field}.repeat`) }),
        ...(rec['cards_by'] === undefined ? {} : { cards_by: rec['cards_by'] === null ? null : parseCardsBy(rec['cards_by'], `${field}.cards_by`) }),
        ...(rec['input_is_spec'] === undefined ? {} : { input_is_spec: parseNullableBoolean(rec['input_is_spec'], `${field}.input_is_spec`) }),
        ...(rec['selected_folder_ids'] === undefined ? {} : { selected_folder_ids: rec['selected_folder_ids'] === null ? null : expectStringArray(rec['selected_folder_ids'], `${field}.selected_folder_ids`) }),
        ...(rec['named_inputs'] === undefined ? {} : { named_inputs: rec['named_inputs'] === null ? null : parseNamedInputs(rec['named_inputs'], `${field}.named_inputs`) }),
        ...(rec['node_overrides'] === undefined ? {} : { node_overrides: rec['node_overrides'] === null ? null : list(parseNodeOverride)(rec['node_overrides'], `${field}.node_overrides`) }),
        ...(rec['disabled_node_ids'] === undefined ? {} : { disabled_node_ids: rec['disabled_node_ids'] === null ? null : expectStringArray(rec['disabled_node_ids'], `${field}.disabled_node_ids`) }),
        ...(rec['chosen_disabled_node_ids'] === undefined ? {} : { chosen_disabled_node_ids: rec['chosen_disabled_node_ids'] === null ? null : expectStringArray(rec['chosen_disabled_node_ids'], `${field}.chosen_disabled_node_ids`) }),
        ...(rec['attachments'] === undefined ? {} : { attachments: rec['attachments'] === null ? null : list(parseSessionAttachment)(rec['attachments'], `${field}.attachments`) }),
        ...(rec['tree_flows'] === undefined ? {} : { tree_flows: rec['tree_flows'] === null ? null : list(parseFrozenTreeFlow)(rec['tree_flows'], `${field}.tree_flows`) }),
        ...(rec['given_values'] === undefined ? {} : { given_values: parseGivenValues(rec['given_values'], `${field}.given_values`) }),
        launched_at_utc_ms: expectNumber(rec['launched_at_utc_ms'], `${field}.launched_at_utc_ms`),
      },
    };
  } catch {
    return {};
  }
}

export function parseHeldBreakpoint(value: unknown, field: string = 'HeldBreakpoint'): HeldBreakpoint {
  const rec = expectRecord(value, field);
  const held = expectRecord(rec['held'], `${field}.held`);
  const named = expectRecord(held['named_values'], `${field}.held.named_values`);
  return {
    breakpoint_id: expectString(rec['breakpoint_id'], `${field}.breakpoint_id`),
    run_id: expectString(rec['run_id'], `${field}.run_id`),
    held: {
      session_id: expectString(held['session_id'], `${field}.held.session_id`),
      target: parseBreakpointTarget(held['target'], `${field}.held.target`),
      node_id: expectString(held['node_id'], `${field}.held.node_id`),
      turn_id: expectNullableString(held['turn_id'] ?? null, `${field}.held.turn_id`),
      brief: expectString(held['brief'], `${field}.held.brief`),
      named_values: Object.fromEntries(Object.entries(named).map(([k, v]) => [k, expectString(v, `${field}.held.named_values.${k}`)])),
      resolved_prompt: expectString(held['resolved_prompt'], `${field}.held.resolved_prompt`),
      expected_output_kind: parseOutputKind(held['expected_output_kind'], `${field}.held.expected_output_kind`),
      can_manual_replace: expectBoolean(held['can_manual_replace'], `${field}.held.can_manual_replace`),
      held_at_utc_ms: expectNumber(held['held_at_utc_ms'], `${field}.held.held_at_utc_ms`),
    },
  };
}

export function parseRecoveryBannerSummary(value: unknown, field: string = 'RecoveryBannerSummary'): RecoveryBannerSummary {
  const rec = expectRecord(value, field);
  return {
    sessions: expectArray(rec['sessions'], `${field}.sessions`).map((item, idx) => {
      const at = `${field}.sessions[${String(idx)}]`;
      const notice = expectRecord(item, at);
      return {
        session_id: expectString(notice['session_id'], `${at}.session_id`),
        title: expectString(notice['title'], `${at}.title`),
        pause_reason: parsePauseReason(notice['pause_reason'], `${at}.pause_reason`),
        stopped_at_utc_ms: expectNumber(notice['stopped_at_utc_ms'], `${at}.stopped_at_utc_ms`),
        ...(notice['workspace'] !== undefined ? { workspace: expectNullableString(notice['workspace'], `${at}.workspace`) } : {}),
      };
    }),
    triggers_suspended: expectBoolean(rec['triggers_suspended'], `${field}.triggers_suspended`),
  };
}

export function parseEmergencyStopReport(value: unknown, field: string = 'EmergencyStopReport'): EmergencyStopReport {
  const rec = expectRecord(value, field);
  return {
    stopped_session_ids: expectStringArray(rec['stopped_session_ids'], `${field}.stopped_session_ids`),
    cut_run_count: expectNumber(rec['cut_run_count'], `${field}.cut_run_count`),
    triggers_suspended: expectBoolean(rec['triggers_suspended'], `${field}.triggers_suspended`),
    elapsed_ms: expectNumber(rec['elapsed_ms'], `${field}.elapsed_ms`),
    stopped_at_utc_ms: expectNumber(rec['stopped_at_utc_ms'], `${field}.stopped_at_utc_ms`),
    ...(rec['workspace_root'] !== undefined ? { workspace_root: expectNullableString(rec['workspace_root'], `${field}.workspace_root`) } : {}),
    ...(rec['unfinished_hooks'] !== undefined && rec['unfinished_hooks'] !== null
      ? { unfinished_hooks: expectStringArray(rec['unfinished_hooks'], `${field}.unfinished_hooks`) }
      : {}),
  };
}

const AFTER_RESTART_POLICIES: readonly AfterRestartPolicy[] = ['wait_paused', 'auto_resume'];

export function parseGeneralSettings(value: unknown, field: string = 'GeneralSettings'): GeneralSettings {
  const rec = expectRecord(value, field);
  const policy = AFTER_RESTART_POLICIES.find((p) => p === rec['after_restart_policy']);
  if (policy === undefined) throw new Error(`Invalid AfterRestartPolicy for ${field}.after_restart_policy`);
  return { after_restart_policy: policy };
}

function parseCap(value: unknown, field: string): number | undefined {
  return value === undefined || value === null ? undefined : expectNumber(value, field);
}

export function parseConcurrencySettings(value: unknown, field: string = 'ConcurrencySettings'): ConcurrencySettings {
  const rec = expectRecord(value, field);
  const global = parseCap(rec['global_max_workers'], `${field}.global_max_workers`);
  const local = parseCap(rec['local_model_max_workers'], `${field}.local_model_max_workers`);
  const caps = rec['per_harness_caps'] === undefined || rec['per_harness_caps'] === null
    ? undefined
    : Object.fromEntries(Object.entries(expectRecord(rec['per_harness_caps'], `${field}.per_harness_caps`))
      .map(([id, cap]) => [id, expectNumber(cap, `${field}.per_harness_caps.${id}`)]));
  return {
    ...(global !== undefined ? { global_max_workers: global } : {}),
    ...(local !== undefined ? { local_model_max_workers: local } : {}),
    ...(caps !== undefined ? { per_harness_caps: caps } : {}),
  };
}

const TRIGGER_OUTCOMES: readonly TriggerRunOutcome[] = ['started', 'queued', 'skipped_overlap', 'blocked_ceiling', 'blocked_preflight', 'failed', 'missed'];
const WEEKDAYS: readonly Weekday[] = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'];

function parseTriggerOutcome(value: unknown, field: string): TriggerRunOutcome {
  const outcome = TRIGGER_OUTCOMES.find((o) => o === value);
  if (outcome === undefined) throw new Error(`Invalid TriggerRunOutcome for ${field}`);
  return outcome;
}

function parseTriggerKind(value: unknown, field: string): TriggerKind {
  const rec = expectRecord(value, field);
  switch (rec['kind']) {
    case 'local_call':
      return { kind: 'local_call' };
    case 'file_watch':
      return {
        kind: 'file_watch',
        folder: expectString(rec['folder'], `${field}.folder`),
        pattern: expectNullableString(rec['pattern'] ?? null, `${field}.pattern`),
        include_existing: rec['include_existing'] === true,
      };
    case 'schedule': {
      const s = expectRecord(rec['schedule'], `${field}.schedule`);
      if (s['every'] === 'interval') {
        return { kind: 'schedule', schedule: { every: 'interval', minutes: expectNumber(s['minutes'], `${field}.schedule.minutes`) } };
      }
      const days = expectArray(s['weekdays'] ?? [], `${field}.schedule.weekdays`);
      return {
        kind: 'schedule',
        schedule: { every: 'daily', at_local: expectString(s['at_local'], `${field}.schedule.at_local`), weekdays: WEEKDAYS.filter((d) => days.includes(d)) },
      };
    }
    default:
      throw new Error(`Invalid TriggerKind for ${field}.kind`);
  }
}

function parseTriggerConfig(value: unknown, field: string = 'TriggerConfig'): TriggerConfig {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    project_id: expectString(rec['project_id'], `${field}.project_id`),
    name: expectString(rec['name'], `${field}.name`),
    enabled: expectBoolean(rec['enabled'], `${field}.enabled`),
    kind: parseTriggerKind(rec['kind'], `${field}.kind`),
    launch: parseCreateSessionRequest(rec['launch'], `${field}.launch`),
    overlap: rec['overlap'] === 'skip' ? 'skip' : 'queue',
    daily_ceiling: expectNumber(rec['daily_ceiling'], `${field}.daily_ceiling`),
    created_at_utc_ms: expectNumber(rec['created_at_utc_ms'], `${field}.created_at_utc_ms`),
    updated_at_utc_ms: expectNumber(rec['updated_at_utc_ms'], `${field}.updated_at_utc_ms`),
  };
}

function parseTriggerRunRecord(value: unknown, field: string = 'TriggerRunRecord'): TriggerRunRecord {
  const rec = expectRecord(value, field);
  return {
    trigger_id: expectString(rec['trigger_id'], `${field}.trigger_id`),
    idempotency_key: expectString(rec['idempotency_key'], `${field}.idempotency_key`),
    outcome: parseTriggerOutcome(rec['outcome'], `${field}.outcome`),
    session_id: expectNullableString(rec['session_id'] ?? null, `${field}.session_id`),
    detail: expectNullableString(rec['detail'] ?? null, `${field}.detail`),
    fired_at_utc_ms: expectNumber(rec['fired_at_utc_ms'], `${field}.fired_at_utc_ms`),
  };
}

function parseTriggerDryRun(value: unknown, field: string = 'TriggerDryRun'): TriggerDryRun {
  const rec = expectRecord(value, field);
  const outcome = rec['outcome'];
  return {
    next_fire_utc_ms: expectArray(rec['next_fire_utc_ms'], `${field}.next_fire_utc_ms`).map((n, i) => expectNumber(n, `${field}.next_fire_utc_ms[${String(i)}]`)),
    launch: parseCreateSessionRequest(rec['launch'], `${field}.launch`),
    outcome: outcome === undefined || outcome === null ? null : parseTriggerOutcome(outcome, `${field}.outcome`),
    detail: expectNullableString(rec['detail'] ?? null, `${field}.detail`),
  };
}

/** A gate decision the daemon refused with 409: stale, closed or of the wrong kind. */
export class GateConflictError extends Error {
  readonly conflict: GateConflict;
  constructor(conflict: GateConflict) {
    super(conflict.error);
    this.name = 'GateConflictError';
    this.conflict = conflict;
  }
}

function parseGateConflict(value: unknown): GateConflict | null {
  if (!isRecord(value)) return null;
  const reason = value['reason'];
  const version = value['current_version'];
  const error = value['error'];
  const known = reason === 'stale' || reason === 'closed' || reason === 'wrong_kind' || reason === 'open_comments' || reason === 'gate_round_stale';
  if (!known || typeof version !== 'number' || typeof error !== 'string') {
    return null;
  }
  return { error, reason, current_version: version };
}

async function postGate(url: string, body: GateDecisionRequest | SelectCardsRequest): Promise<void> {
  try {
    await fetchVoid(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  } catch (err: unknown) {
    if (err instanceof Spec002ApiError && err.status === 409) {
      let raw: unknown = null;
      try { raw = JSON.parse(err.detail); } catch { /* not a gate conflict body */ }
      const conflict = parseGateConflict(raw);
      if (conflict !== null) throw new GateConflictError(conflict);
    }
    throw err;
  }
}

const DASHBOARD_VALUE_KINDS: readonly DashboardValueKind[] = ['number', 'list', 'text', 'boolean', 'json'];

function parseDashboardValueKind(value: unknown, field: string): DashboardValueKind {
  const matched = DASHBOARD_VALUE_KINDS.find((k) => k === value);
  if (matched === undefined) throw new Error(`Invalid DashboardValueKind for ${field}`);
  return matched;
}

export function parseSessionDashboardResponse(value: unknown, field: string = 'SessionDashboardResponse'): SessionDashboardResponse {
  const rec = expectRecord(value, field);
  return {
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    pins: expectArray(rec['pins'], `${field}.pins`).map((item, i): SessionDashboardPin => {
      const p = expectRecord(item, `${field}.pins[${String(i)}]`);
      return {
        pin_name: expectString(p['pin_name'], `${field}.pins[${String(i)}].pin_name`),
        ...(p['label'] !== undefined ? { label: expectNullableString(p['label'], `${field}.pins[${String(i)}].label`) } : {}),
        ...(p['unit'] !== undefined ? { unit: expectNullableString(p['unit'], `${field}.pins[${String(i)}].unit`) } : {}),
        is_default: expectBoolean(p['is_default'], `${field}.pins[${String(i)}].is_default`),
        pinned_at_utc_ms: expectNumber(p['pinned_at_utc_ms'], `${field}.pins[${String(i)}].pinned_at_utc_ms`),
      };
    }),
    points: expectArray(rec['points'], `${field}.points`).map((item, i): DashboardPointRecord => {
      const p = expectRecord(item, `${field}.points[${String(i)}]`);
      return {
        session_id: expectString(p['session_id'], `${field}.points[${String(i)}].session_id`),
        round: expectNumber(p['round'], `${field}.points[${String(i)}].round`),
        pin_name: expectString(p['pin_name'], `${field}.points[${String(i)}].pin_name`),
        value_json: expectString(p['value_json'], `${field}.points[${String(i)}].value_json`),
        value_kind: parseDashboardValueKind(p['value_kind'], `${field}.points[${String(i)}].value_kind`),
        ...(p['unit'] !== undefined ? { unit: expectNullableString(p['unit'], `${field}.points[${String(i)}].unit`) } : {}),
        ...(p['flow_version_id'] !== undefined ? { flow_version_id: expectNullableString(p['flow_version_id'], `${field}.points[${String(i)}].flow_version_id`) } : {}),
        recorded_at_utc_ms: expectNumber(p['recorded_at_utc_ms'], `${field}.points[${String(i)}].recorded_at_utc_ms`),
      };
    }),
    ...(rec['available_unpinned_kpis'] !== undefined ? { available_unpinned_kpis: expectStringArray(rec['available_unpinned_kpis'], `${field}.available_unpinned_kpis`) } : {}),
  };
}

const TEST_CASE_STATES: readonly TestCaseState[] = ['failed', 'passed', 'skipped'];
const TEST_RUNNER_FORMATS: readonly TestRunnerFormat[] = ['junit_xml', 'pytest', 'vitest', 'jest', 'go_test', 'cargo_test'];

function parseTestCaseState(value: unknown, field: string): TestCaseState {
  const matched = TEST_CASE_STATES.find((s) => s === value);
  if (matched === undefined) throw new Error(`Invalid TestCaseState for ${field}`);
  return matched;
}

function parseTestRunnerFormat(value: unknown, field: string): TestRunnerFormat {
  const matched = TEST_RUNNER_FORMATS.find((f) => f === value);
  if (matched === undefined) throw new Error(`Invalid TestRunnerFormat for ${field}`);
  return matched;
}

function parseTestIterationDelta(value: unknown, field: string): TestIterationDelta {
  const rec = expectRecord(value, field);
  return {
    fixed: expectNumber(rec['fixed'], `${field}.fixed`),
    broken: expectNumber(rec['broken'], `${field}.broken`),
  };
}

function parseTestCaseEntry(value: unknown, field: string): TestCaseEntry {
  const rec = expectRecord(value, field);
  return {
    name: expectString(rec['name'], `${field}.name`),
    state: parseTestCaseState(rec['state'], `${field}.state`),
    ...(rec['duration_ms'] !== undefined ? { duration_ms: expectNullableNumber(rec['duration_ms'], `${field}.duration_ms`) } : {}),
    ...(rec['message'] !== undefined ? { message: expectNullableString(rec['message'], `${field}.message`) } : {}),
  };
}

function parseTestRunReport(value: unknown, field: string): TestRunReport {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    run_id: expectString(rec['run_id'], `${field}.run_id`),
    ...(rec['card_id'] !== undefined ? { card_id: expectNullableString(rec['card_id'], `${field}.card_id`) } : {}),
    turn_id: expectString(rec['turn_id'], `${field}.turn_id`),
    folder_id: expectString(rec['folder_id'], `${field}.folder_id`),
    iteration: expectNumber(rec['iteration'], `${field}.iteration`),
    command: expectString(rec['command'], `${field}.command`),
    ...(rec['runner_format'] !== undefined ? { runner_format: rec['runner_format'] === null ? null : parseTestRunnerFormat(rec['runner_format'], `${field}.runner_format`) } : {}),
    ...(rec['exit_code'] !== undefined ? { exit_code: expectNullableNumber(rec['exit_code'], `${field}.exit_code`) } : {}),
    passed: expectBoolean(rec['passed'], `${field}.passed`),
    parsed: expectBoolean(rec['parsed'], `${field}.parsed`),
    total_count: expectNumber(rec['total_count'], `${field}.total_count`),
    passed_count: expectNumber(rec['passed_count'], `${field}.passed_count`),
    failed_count: expectNumber(rec['failed_count'], `${field}.failed_count`),
    skipped_count: expectNumber(rec['skipped_count'], `${field}.skipped_count`),
    ...(rec['delta'] !== undefined ? { delta: rec['delta'] === null ? null : parseTestIterationDelta(rec['delta'], `${field}.delta`) } : {}),
    ...(rec['raw_output_hash'] !== undefined ? { raw_output_hash: expectNullableString(rec['raw_output_hash'], `${field}.raw_output_hash`) } : {}),
    ...(rec['raw_output'] !== undefined ? { raw_output: expectNullableString(rec['raw_output'], `${field}.raw_output`) } : {}),
    entries: expectArray(rec['entries'], `${field}.entries`).map((item, i) => parseTestCaseEntry(item, `${field}.entries[${String(i)}]`)),
    recorded_at_utc_ms: expectNumber(rec['recorded_at_utc_ms'], `${field}.recorded_at_utc_ms`),
  };
}

export function parseTestResultsResponse(value: unknown, field: string = 'TestResultsResponse'): TestResultsResponse {
  const rec = expectRecord(value, field);
  return {
    runs: expectArray(rec['runs'], `${field}.runs`).map((item, i) => parseTestRunReport(item, `${field}.runs[${String(i)}]`)),
  };
}

const ROUND_ENDINGS: readonly RoundEnding[] = ['completed', 'ended_by_rule', 'failed', 'stopped'];

function parseRoundSummary(value: unknown, field: string): RoundSummary {
  const rec = expectRecord(value, field);
  return { outputs: expectNumber(rec['outputs'], `${field}.outputs`), output_bytes: expectNumber(rec['output_bytes'], `${field}.output_bytes`) };
}

function parseSessionRoundRecord(value: unknown, field: string): SessionRoundRecord {
  const rec = expectRecord(value, field);
  const ending = rec['ending'];
  const matched = ROUND_ENDINGS.find((e) => e === ending);
  if (ending !== undefined && ending !== null && matched === undefined) throw new Error(`Invalid RoundEnding for ${field}.ending`);
  const summary = rec['summary'];
  return {
    number: expectNumber(rec['number'], `${field}.number`),
    started_at_utc_ms: expectNumber(rec['started_at_utc_ms'], `${field}.started_at_utc_ms`),
    ...(rec['ended_at_utc_ms'] !== undefined ? { ended_at_utc_ms: expectNullableNumber(rec['ended_at_utc_ms'], `${field}.ended_at_utc_ms`) } : {}),
    ...(ending !== undefined ? { ending: matched ?? null } : {}),
    ...(rec['reason'] !== undefined ? { reason: expectNullableString(rec['reason'], `${field}.reason`) } : {}),
    tokens: parseTokenUsage(rec['tokens'], `${field}.tokens`),
    ...(summary !== undefined ? { summary: summary === null ? null : parseRoundSummary(summary, `${field}.summary`) } : {}),
  };
}

/** The answer to `GET /api/sessions/{id}/rounds`. */
function parseTurnLineEntry(value: unknown, field: string): TurnLineEntry {
  const rec = expectRecord(value, field);
  const progress = expectRecord(rec['progress'], `${field}.progress`);
  const started = expectNullableNumber(rec['started_at_utc_ms'] ?? null, `${field}.started_at_utc_ms`);
  const ended = expectNullableNumber(rec['ended_at_utc_ms'] ?? null, `${field}.ended_at_utc_ms`);
  return {
    turn_id: expectString(rec['turn_id'], `${field}.turn_id`),
    order_index: expectNumber(rec['order_index'], `${field}.order_index`),
    round: expectNumber(rec['round'], `${field}.round`),
    title: expectString(rec['title'], `${field}.title`),
    status: parseTurnStatus(rec['status'], `${field}.status`),
    human_gate: expectBoolean(rec['human_gate'], `${field}.human_gate`),
    gate_waiting: expectBoolean(rec['gate_waiting'], `${field}.gate_waiting`),
    progress: { done: expectNumber(progress['done'], `${field}.progress.done`), total: expectNumber(progress['total'], `${field}.progress.total`) },
    facts: expectStringArray(rec['facts'], `${field}.facts`),
    ...(started === null ? {} : { started_at_utc_ms: started }),
    ...(ended === null ? {} : { ended_at_utc_ms: ended }),
    duration_ms: expectNumber(rec['duration_ms'], `${field}.duration_ms`),
    tokens: expectNumber(rec['tokens'], `${field}.tokens`),
  };
}

const CARD_TIMELINE_KINDS: readonly CardTimelineEntryKind[] = ['Moved', 'Invocation', 'Consult', 'Brief', 'OutputCheck', 'Artifact', 'HumanAction', 'Integration', 'Error', 'Merge', 'Limit', 'Retest'];

/** `null`: an entry of a kind this client does not know (a newer daemon); the others still show. */
function parseCardTimelineEntry(value: unknown, field: string): CardTimelineEntry | null {
  const rec = expectRecord(value, field);
  const kind = CARD_TIMELINE_KINDS.find((k) => k === rec['kind']);
  if (kind === undefined) return null;
  const errorClass = parseErrorClass(rec['error_class']);
  const agentName = expectNullableString(rec['agent_name'] ?? null, `${field}.agent_name`);
  const invocationId = expectNullableString(rec['invocation_id'] ?? null, `${field}.invocation_id`);
  const artifactId = expectNullableString(rec['artifact_id'] ?? null, `${field}.artifact_id`);
  const durationMs = expectNullableNumber(rec['duration_ms'] ?? null, `${field}.duration_ms`);
  const tokens = expectNullableNumber(rec['tokens'] ?? null, `${field}.tokens`);
  const succeeded = rec['succeeded'] ?? null;
  const column = rec['column'] ?? null;
  const reason = parseCardMoveReason(rec['reason'], `${field}.reason`);
  return {
    seq: expectNumber(rec['seq'], `${field}.seq`),
    at_utc_ms: expectNumber(rec['at_utc_ms'], `${field}.at_utc_ms`),
    kind,
    label: expectString(rec['label'], `${field}.label`),
    ...(agentName === null ? {} : { agent_name: agentName }),
    ...(invocationId === null ? {} : { invocation_id: invocationId }),
    ...(artifactId === null ? {} : { artifact_id: artifactId }),
    ...(column === null ? {} : { column: parseBoardColumn(column, `${field}.column`) }),
    ...(reason === null ? {} : { reason }),
    ...(succeeded === null ? {} : { succeeded: expectBoolean(succeeded, `${field}.succeeded`) }),
    ...(errorClass === null ? {} : { error_class: errorClass }),
    ...(durationMs === null ? {} : { duration_ms: durationMs }),
    ...(tokens === null ? {} : { tokens }),
  };
}

function oneOf<T extends string>(options: readonly T[], value: unknown, field: string): T {
  const found = options.find((o) => o === value);
  if (found === undefined) throw new Error(`${field} must be one of ${options.join(', ')}`);
  return found;
}

const NODE_RUN_STATUSES: readonly NodeRunStatus[] = ['Pending', 'Running', 'Succeeded', 'Skipped', 'Failed', 'Cancelled', 'RolledBack'];
const REPLAY_FRAME_KINDS: readonly ReplayFrameKind[] = ['NodeState', 'CardMoved', 'ValueEmitted', 'TurnStarted', 'TurnFinished', 'RoundLine'];
const TIMELINE_MARK_KINDS: readonly TimelineMarkKind[] = ['Delivery', 'Limit', 'Round', 'Asset'];

function parseTimelineLaneSpan(value: unknown, field: string): TimelineLaneSpan {
  const rec = expectRecord(value, field);
  const turnId = expectNullableString(rec['turn_id'] ?? null, `${field}.turn_id`);
  const cardId = expectNullableString(rec['card_id'] ?? null, `${field}.card_id`);
  const cardCode = expectNullableString(rec['card_code'] ?? null, `${field}.card_code`);
  const invocationId = expectNullableString(rec['invocation_id'] ?? null, `${field}.invocation_id`);
  const succeeded = rec['succeeded'] ?? null;
  const errorClass = parseErrorClass(rec['error_class']);
  return {
    kind: parseTimelineSpanKind(rec['kind'], `${field}.kind`),
    label: expectString(rec['label'], `${field}.label`),
    start_utc_ms: expectNumber(rec['start_utc_ms'], `${field}.start_utc_ms`),
    end_utc_ms: expectNumber(rec['end_utc_ms'], `${field}.end_utc_ms`),
    open: expectBoolean(rec['open'], `${field}.open`),
    ...(turnId === null ? {} : { turn_id: turnId }),
    ...(cardId === null ? {} : { card_id: cardId }),
    ...(cardCode === null ? {} : { card_code: cardCode }),
    ...(invocationId === null ? {} : { invocation_id: invocationId }),
    ...(succeeded === null ? {} : { succeeded: expectBoolean(succeeded, `${field}.succeeded`) }),
    ...(errorClass === null ? {} : { error_class: errorClass }),
  };
}

function parseTimelineArrow(value: unknown, field: string): TimelineArrow {
  const rec = expectRecord(value, field);
  const answered = expectNullableNumber(rec['answered_at_utc_ms'] ?? null, `${field}.answered_at_utc_ms`);
  return {
    thread_id: expectString(rec['thread_id'], `${field}.thread_id`),
    from_lane: expectString(rec['from_lane'], `${field}.from_lane`),
    to_lane: expectString(rec['to_lane'], `${field}.to_lane`),
    asked_at_utc_ms: expectNumber(rec['asked_at_utc_ms'], `${field}.asked_at_utc_ms`),
    ...(answered === null ? {} : { answered_at_utc_ms: answered }),
    preview: expectString(rec['preview'], `${field}.preview`),
  };
}

function parseTimelineMark(value: unknown, field: string): TimelineMark {
  const rec = expectRecord(value, field);
  const succeeded = rec['succeeded'] ?? null;
  return {
    kind: oneOf(TIMELINE_MARK_KINDS, rec['kind'], `${field}.kind`),
    at_utc_ms: expectNumber(rec['at_utc_ms'], `${field}.at_utc_ms`),
    label: expectString(rec['label'], `${field}.label`),
    ...(succeeded === null ? {} : { succeeded: expectBoolean(succeeded, `${field}.succeeded`) }),
  };
}

/** The answer to `GET /api/sessions/{id}/timeline`. */
export function parseSessionTimelineResponse(value: unknown, field: string = 'SessionTimelineResponse'): SessionTimelineResponse {
  const rec = expectRecord(value, field);
  return {
    lanes: expectArray(rec['lanes'], `${field}.lanes`).map((item, i) => {
      const lane = expectRecord(item, `${field}.lanes[${String(i)}]`);
      return {
        name: expectString(lane['name'], `${field}.lanes[${String(i)}].name`),
        spans: expectArray(lane['spans'], `${field}.lanes[${String(i)}].spans`).map((s, j) => parseTimelineLaneSpan(s, `${field}.lanes[${String(i)}].spans[${String(j)}]`)),
      };
    }),
    arrows: expectArray(rec['arrows'], `${field}.arrows`).map((item, i) => parseTimelineArrow(item, `${field}.arrows[${String(i)}]`)),
    marks: expectArray(rec['marks'], `${field}.marks`).map((item, i) => parseTimelineMark(item, `${field}.marks[${String(i)}]`)),
  };
}

function parseReplayFrame(value: unknown, field: string): ReplayFrame {
  const rec = expectRecord(value, field);
  const nodeId = expectNullableString(rec['node_id'] ?? null, `${field}.node_id`);
  const cardId = expectNullableString(rec['card_id'] ?? null, `${field}.card_id`);
  const turnId = expectNullableString(rec['turn_id'] ?? null, `${field}.turn_id`);
  const status = rec['node_status'] ?? null;
  const column = rec['column'] ?? null;
  const summary = rec['round_summary'] ?? null;
  return {
    seq: expectNumber(rec['seq'], `${field}.seq`),
    at_utc_ms: expectNumber(rec['at_utc_ms'], `${field}.at_utc_ms`),
    kind: oneOf(REPLAY_FRAME_KINDS, rec['kind'], `${field}.kind`),
    round: expectNumber(rec['round'], `${field}.round`),
    label: expectString(rec['label'], `${field}.label`),
    ...(nodeId === null ? {} : { node_id: nodeId }),
    ...(status === null ? {} : { node_status: oneOf(NODE_RUN_STATUSES, status, `${field}.node_status`) }),
    ...(cardId === null ? {} : { card_id: cardId }),
    ...(column === null ? {} : { column: parseBoardColumn(column, `${field}.column`) }),
    ...(turnId === null ? {} : { turn_id: turnId }),
    ...(summary === null ? {} : { round_summary: parseRoundSummary(summary, `${field}.round_summary`) }),
  };
}

const SUMMARY_FILE_STATUSES: Readonly<Record<DiffFileStatus, true>> = { added: true, modified: true, deleted: true, renamed: true };
const SUMMARY_ERROR_CLASSES: Readonly<Record<AdapterErrorClass, true>> = {
  timeout: true, rate_limit: true, model_not_found: true, local_server_unreachable: true,
  tool_server_unreachable: true, invalid_output: true, cancelled: true, provider_not_supported: true,
  stuck: true, internal_error: true,
};

function oneKey<T extends string>(keys: Readonly<Record<T, true>>, value: unknown, field: string): T {
  const found = Object.keys(keys).find((k): k is T => k === value);
  if (found === undefined) throw new Error(`${field} is not a known value`);
  return found;
}

function listOf<T>(value: unknown, field: string, parse: (rec: Record<string, unknown>, at: string) => T): T[] {
  return expectArray(value, field).map((item, i) => parse(expectRecord(item, `${field}[${String(i)}]`), `${field}[${String(i)}]`));
}

function parseSummaryCard(rec: Record<string, unknown>, at: string): SummaryCardLine {
  return {
    card_id: expectString(rec['card_id'], `${at}.card_id`),
    code: expectString(rec['code'], `${at}.code`),
    title: expectString(rec['title'], `${at}.title`),
    column: parseBoardColumn(rec['column'], `${at}.column`),
  };
}

const REPORT_PARTS: Readonly<Record<ShareableReportPart, true>> = { summary: true, documents: true, diffs: true, timeline: true, replay: true, screenshots: true };

/** The answer to `POST /api/sessions/{id}/shareable-report/preview`; a part this client does not know is left out. */
export function parseShareableReportPreview(value: unknown, field: string = 'ShareableReportPreview'): ShareableReportPreview {
  const sections = expectArray(expectRecord(value, field)['sections'], `${field}.sections`).flatMap((item, i) => {
    const rec = expectRecord(item, `${field}.sections[${String(i)}]`);
    const part = Object.keys(REPORT_PARTS).find((k): k is ShareableReportPart => k === rec['part']);
    return part === undefined ? [] : [{ part, items: expectNumber(rec['items'], 'section.items'), bytes: expectNumber(rec['bytes'], 'section.bytes') }];
  });
  return { sections };
}

/** The answer to `GET /api/sessions/{id}/summary`. */
function parseActivityLevels(rec: Record<string, unknown>, at: string): ActivityLevels {
  return {
    sessions: expectNumber(rec['sessions'], `${at}.sessions`),
    delivered_cards: expectNumber(rec['delivered_cards'], `${at}.delivered_cards`),
    tokens: expectNumber(rec['tokens'], `${at}.tokens`),
    plan_share: expectNumber(rec['plan_share'], `${at}.plan_share`),
  };
}

function parseActivityDay(rec: Record<string, unknown>, at: string): ActivityDay {
  const share = rec['plan_share_used'];
  return {
    day_iso: expectString(rec['day_iso'], `${at}.day_iso`),
    in_range: expectBoolean(rec['in_range'], `${at}.in_range`),
    sessions: expectNumber(rec['sessions'], `${at}.sessions`),
    delivered_cards: expectNumber(rec['delivered_cards'], `${at}.delivered_cards`),
    tokens: expectNumber(rec['tokens'], `${at}.tokens`),
    ...(share === undefined || share === null ? {} : { plan_share_used: expectNumber(share, `${at}.plan_share_used`) }),
    levels: parseActivityLevels(expectRecord(rec['levels'], `${at}.levels`), `${at}.levels`),
  };
}

/** Parses `GET /api/activity/calendar`. */
export function parseActivityCalendarResponse(value: unknown, field: string = 'ActivityCalendarResponse'): ActivityCalendarResponse {
  const rec = expectRecord(value, field);
  return {
    months: expectNumber(rec['months'], `${field}.months`),
    offset_minutes: expectNumber(rec['offset_minutes'], `${field}.offset_minutes`),
    from_day_iso: expectString(rec['from_day_iso'], `${field}.from_day_iso`),
    to_day_iso: expectString(rec['to_day_iso'], `${field}.to_day_iso`),
    days: listOf(rec['days'], `${field}.days`, parseActivityDay),
  };
}

/** Parses `GET /api/activity/calendar/{day}`. */
export function parseActivityDayDetail(value: unknown, field: string = 'ActivityDayDetail'): ActivityDayDetail {
  const rec = expectRecord(value, field);
  return {
    day: parseActivityDay(expectRecord(rec['day'], `${field}.day`), `${field}.day`),
    sessions: listOf(rec['sessions'], `${field}.sessions`, (s, at): ActivityDaySession => ({
      session_id: expectString(s['session_id'], `${at}.session_id`),
      title: expectString(s['title'], `${at}.title`),
      project_name: expectString(s['project_name'], `${at}.project_name`),
      status: parseSessionStatus(s['status'], `${at}.status`),
      started: expectBoolean(s['started'], `${at}.started`),
      delivered_cards: expectNumber(s['delivered_cards'], `${at}.delivered_cards`),
      tokens: expectNumber(s['tokens'], `${at}.tokens`),
    })),
  };
}

function optionalText(value: unknown, field: string): { readonly some: string } | null {
  return value === undefined || value === null ? null : { some: expectString(value, field) };
}

function parseCompareSide(rec: Record<string, unknown>, at: string): CompareSessionSide {
  return {
    session_id: expectString(rec['session_id'], `${at}.session_id`),
    title: expectString(rec['title'], `${at}.title`),
    status: parseSessionStatus(rec['status'], `${at}.status`),
    created_at_utc_ms: expectNumber(rec['created_at_utc_ms'], `${at}.created_at_utc_ms`),
    duration_ms: expectNumber(rec['duration_ms'], `${at}.duration_ms`),
    tokens: expectNumber(rec['tokens'], `${at}.tokens`),
    turns: expectNumber(rec['turns'], `${at}.turns`),
    cards_done: expectNumber(rec['cards_done'], `${at}.cards_done`),
  };
}

function parseCompareTurnSide(value: unknown, at: string): CompareTurnSide | undefined {
  if (value === undefined || value === null) return undefined;
  const rec = expectRecord(value, at);
  return {
    turn_id: expectString(rec['turn_id'], `${at}.turn_id`),
    title: expectString(rec['title'], `${at}.title`),
    status: parseTurnStatus(rec['status'], `${at}.status`),
    duration_ms: expectNumber(rec['duration_ms'], `${at}.duration_ms`),
    tokens: expectNumber(rec['tokens'], `${at}.tokens`),
    verdicts: expectStringArray(rec['verdicts'], `${at}.verdicts`),
    outputs: expectStringArray(rec['outputs'], `${at}.outputs`),
  };
}

/** Parses `GET /api/sessions/compare`. */
export function parseSessionCompareResponse(value: unknown, field: string = 'SessionCompareResponse'): SessionCompareResponse {
  const rec = expectRecord(value, field);
  const unknown = rec['settings_unknown'];
  return {
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    left: parseCompareSide(expectRecord(rec['left'], `${field}.left`), `${field}.left`),
    right: parseCompareSide(expectRecord(rec['right'], `${field}.right`), `${field}.right`),
    setting_differences: listOf(rec['setting_differences'], `${field}.setting_differences`, (d, at): SettingDifference => {
      const l = optionalText(d['left'], `${at}.left`);
      const r = optionalText(d['right'], `${at}.right`);
      return {
        key: expectString(d['key'], `${at}.key`),
        label: expectString(d['label'], `${at}.label`),
        ...(l === null ? {} : { left: l.some }),
        ...(r === null ? {} : { right: r.some }),
      };
    }),
    turns: listOf(rec['turns'], `${field}.turns`, (t, at) => {
      const l = parseCompareTurnSide(t['left'], `${at}.left`);
      const r = parseCompareTurnSide(t['right'], `${at}.right`);
      return {
        key: expectString(t['key'], `${at}.key`),
        round: expectNumber(t['round'], `${at}.round`),
        ...(l === undefined ? {} : { left: l }),
        ...(r === undefined ? {} : { right: r }),
        differs: expectBoolean(t['differs'], `${at}.differs`),
      };
    }),
    ...(unknown === true ? { settings_unknown: true } : {}),
  };
}

export function parseSessionSummaryResponse(value: unknown, field: string = 'SessionSummaryResponse'): SessionSummaryResponse {
  const top = expectRecord(value, field);
  const rec = expectRecord(top['report'], `${field}.report`);
  const at = `${field}.report`;
  const changes = expectRecord(rec['changes'], `${at}.changes`);
  const report: SessionSummaryReport = {
    session_id: expectString(rec['session_id'], `${at}.session_id`),
    title: expectString(rec['title'], `${at}.title`),
    brief: expectString(rec['brief'], `${at}.brief`),
    status: parseSessionStatus(rec['status'], `${at}.status`),
    completed_cards: listOf(rec['completed_cards'], `${at}.completed_cards`, parseSummaryCard),
    outputs: listOf(rec['outputs'], `${at}.outputs`, (o, p) => ({
      turn_title: expectString(o['turn_title'], `${p}.turn_title`),
      label: expectString(o['label'], `${p}.label`),
      kind: parseOutputKind(o['kind'], `${p}.kind`),
      summary: expectString(o['summary'], `${p}.summary`),
    })),
    changes: {
      files: listOf(changes['files'], `${at}.changes.files`, (f, p) => ({
        path: expectString(f['path'], `${p}.path`),
        status: oneKey(SUMMARY_FILE_STATUSES, f['status'], `${p}.status`),
        insertions: expectNumber(f['insertions'], `${p}.insertions`),
        deletions: expectNumber(f['deletions'], `${p}.deletions`),
      })),
      insertions: expectNumber(changes['insertions'], `${at}.changes.insertions`),
      deletions: expectNumber(changes['deletions'], `${at}.changes.deletions`),
    },
    disagreements: listOf(rec['disagreements'], `${at}.disagreements`, (d, p) => ({
      card_code: expectString(d['card_code'], `${p}.card_code`),
      approved_by: expectStringArray(d['approved_by'], `${p}.approved_by`),
      objections: listOf(d['objections'], `${p}.objections`, (o, q) => {
        const finding = expectNullableString(o['finding'] ?? null, `${q}.finding`);
        return { agent_label: expectString(o['agent_label'], `${q}.agent_label`), ...(finding === null ? {} : { finding }) };
      }),
    })),
    send_backs: listOf(rec['send_backs'], `${at}.send_backs`, (s, p) => ({
      card_code: expectString(s['card_code'], `${p}.card_code`),
      round: expectNumber(s['round'], `${p}.round`),
      note: expectString(s['note'], `${p}.note`),
    })),
    fallbacks: listOf(rec['fallbacks'], `${at}.fallbacks`, (m, p) => ({
      agent_name: expectString(m['agent_name'], `${p}.agent_name`),
      meant_harness_id: expectString(m['meant_harness_id'], `${p}.meant_harness_id`),
      meant_model: expectString(m['meant_model'], `${p}.meant_model`),
      harness_id: expectString(m['harness_id'], `${p}.harness_id`),
      model: expectString(m['model'], `${p}.model`),
      reason: oneKey(SUMMARY_ERROR_CLASSES, m['reason'], `${p}.reason`),
    })),
    agents: listOf(rec['agents'], `${at}.agents`, (a, p) => {
      const cost = expectNullableNumber(a['reported_cost_usd'] ?? null, `${p}.reported_cost_usd`);
      return {
        agent_name: expectString(a['agent_name'], `${p}.agent_name`),
        runs: expectNumber(a['runs'], `${p}.runs`),
        tokens: expectNumber(a['tokens'], `${p}.tokens`),
        duration_ms: expectNumber(a['duration_ms'], `${p}.duration_ms`),
        ...(cost === null ? {} : { reported_cost_usd: cost }),
      };
    }),
    unfinished: listOf(rec['unfinished'], `${at}.unfinished`, parseSummaryCard),
    deliveries: listOf(rec['deliveries'], `${at}.deliveries`, (d, p) => {
      const folder = expectNullableString(d['folder_id'] ?? null, `${p}.folder_id`);
      const delivery = expectNullableString(d['delivery_id'] ?? null, `${p}.delivery_id`);
      return {
        ...(delivery === null ? {} : { delivery_id: delivery }),
        target_branch: expectString(d['target_branch'], `${p}.target_branch`),
        ...(folder === null ? {} : { folder_id: folder }),
        delivered_head: expectString(d['delivered_head'], `${p}.delivered_head`),
        delivered_at_utc_ms: expectNumber(d['delivered_at_utc_ms'], `${p}.delivered_at_utc_ms`),
        taken_back: expectBoolean(d['taken_back'], `${p}.taken_back`),
      };
    }),
    images: listOf(rec['images'], `${at}.images`, (i, p) => {
      const card = expectNullableString(i['card_id'] ?? null, `${p}.card_id`);
      return {
        artifact_id: expectString(i['artifact_id'], `${p}.artifact_id`),
        name: expectString(i['name'], `${p}.name`),
        ...(card === null ? {} : { card_id: card }),
        mime: expectString(i['mime'], `${p}.mime`),
      };
    }),
  };
  // What ran inside the runs (INSIDE-06E); a line with a word this client does not know is left out.
  const inside = top['inside'] == null ? null : listOf(top['inside'], `${field}.inside`, (r, p): SummaryRunInside => ({
    invocation_id: expectString(r['invocation_id'], `${p}.invocation_id`),
    agent_name: expectString(r['agent_name'], `${p}.agent_name`),
    sub_agents: listOf(r['sub_agents'], `${p}.sub_agents`, (s, q) => ({ path: expectStringArray(s['path'], `${q}.path`), state: knownWord(SUB_RUN_STATES, s['state']) }))
      .flatMap(({ path, state }) => (state === null ? [] : [{ path, state }])),
    left_running: listOf(r['left_running'], `${p}.left_running`, (s, q) => ({ kind: knownWord(PROCESS_KINDS, s['kind']), program: expectString(s['program'], `${q}.program`) }))
      .flatMap(({ kind, program }) => (kind === null ? [] : [{ kind, program }])),
  }));
  return { report, markdown: expectString(top['markdown'], `${field}.markdown`), ...(inside === null ? {} : { inside }) };
}

/** The answer to `GET /api/sessions/{id}/replay`. */
export function parseSessionReplayResponse(value: unknown, field: string = 'SessionReplayResponse'): SessionReplayResponse {
  const rec = expectRecord(value, field);
  return { frames: expectArray(rec['frames'], `${field}.frames`).map((item, i) => parseReplayFrame(item, `${field}.frames[${String(i)}]`)) };
}

/** The answer to `GET /api/cards/{id}/timeline`. */
export function parseCardTimelineResponse(value: unknown, field: string = 'CardTimelineResponse'): CardTimelineResponse {
  const rec = expectRecord(value, field);
  return {
    card_id: expectString(rec['card_id'], `${field}.card_id`),
    iterations: expectArray(rec['iterations'], `${field}.iterations`).map((item, i) => {
      const it = expectRecord(item, `${field}.iterations[${String(i)}]`);
      return {
        iteration: expectNumber(it['iteration'], `${field}.iterations[${String(i)}].iteration`),
        entries: expectArray(it['entries'], `${field}.iterations[${String(i)}].entries`)
          .map((e, j) => parseCardTimelineEntry(e, `${field}.iterations[${String(i)}].entries[${String(j)}]`))
          .filter((e) => e !== null),
      };
    }),
  };
}

/** The answer to `GET /api/sessions/{id}/turn-line`. */
export function parseTurnLineResponse(value: unknown, field: string = 'TurnLineResponse'): TurnLineResponse {
  const rec = expectRecord(value, field);
  const live = expectNullableString(rec['live_turn_id'] ?? null, `${field}.live_turn_id`);
  const names = expectRecord(rec['agent_names'], `${field}.agent_names`);
  return {
    turns: expectArray(rec['turns'], `${field}.turns`).map((item, i) => parseTurnLineEntry(item, `${field}.turns[${String(i)}]`)),
    ...(live === null ? {} : { live_turn_id: live }),
    last_seq: expectNumber(rec['last_seq'], `${field}.last_seq`),
    agent_names: Object.fromEntries(Object.entries(names).map(([k, v]) => [k, expectString(v, `${field}.agent_names.${k}`)])),
  };
}

export function parseSessionRoundsResponse(value: unknown, field: string = 'SessionRoundsResponse'): SessionRoundsResponse {
  const rec = expectRecord(value, field);
  return {
    rounds: expectArray(rec['rounds'], `${field}.rounds`).map((item, i) => parseSessionRoundRecord(item, `${field}.rounds[${String(i)}]`)),
    kept_rounds: expectNumber(rec['kept_rounds'], `${field}.kept_rounds`),
  };
}

/** One session of a tree, with its own numbers only. */
function parseSessionTreeRow(value: unknown, field: string): SessionTreeRow {
  const rec = expectRecord(value, field);
  return {
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    ...(rec['parent_session_id'] === undefined ? {} : { parent_session_id: expectNullableString(rec['parent_session_id'], `${field}.parent_session_id`) }),
    ...(rec['parent_node_id'] === undefined ? {} : { parent_node_id: expectNullableString(rec['parent_node_id'], `${field}.parent_node_id`) }),
    ...(rec['attempt'] === undefined ? {} : { attempt: expectNullableNumber(rec['attempt'], `${field}.attempt`) }),
    ...(rec['round'] === undefined ? {} : { round: expectNullableNumber(rec['round'], `${field}.round`) }),
    ...(rec['card_code'] === undefined ? {} : { card_code: expectNullableString(rec['card_code'], `${field}.card_code`) }),
    depth: expectNumber(rec['depth'], `${field}.depth`),
    title: expectString(rec['title'], `${field}.title`),
    ...(rec['flow_id'] === undefined ? {} : { flow_id: expectNullableString(rec['flow_id'], `${field}.flow_id`) }),
    status: parseSessionStatus(rec['status'], `${field}.status`),
    waiting_count: expectNumber(rec['waiting_count'], `${field}.waiting_count`),
    cards_count: expectNumber(rec['cards_count'], `${field}.cards_count`),
    tokens: parseTokenUsage(rec['tokens'], `${field}.tokens`),
    ...(rec['tokens_not_reported'] === true ? { tokens_not_reported: true } : {}),
    active_ms: expectNumber(rec['active_ms'], `${field}.active_ms`),
  };
}

/** The answer to `GET /api/sessions/{id}/tree`: the top session first, each child after its parent, and the sums. */
export function parseSessionTreeResponse(value: unknown, field: string = 'SessionTreeResponse'): SessionTreeResponse {
  const rec = expectRecord(value, field);
  return {
    top_session_id: expectString(rec['top_session_id'], `${field}.top_session_id`),
    rows: expectArray(rec['rows'], `${field}.rows`).map((item, i) => parseSessionTreeRow(item, `${field}.rows[${String(i)}]`)),
    waiting_count: expectNumber(rec['waiting_count'], `${field}.waiting_count`),
    cards_count: expectNumber(rec['cards_count'], `${field}.cards_count`),
    tokens: parseTokenUsage(rec['tokens'], `${field}.tokens`),
    active_ms: expectNumber(rec['active_ms'], `${field}.active_ms`),
  };
}

/** One session of a tree as its pipeline draws it. */
function parseSessionPipelineNode(value: unknown, field: string): SessionPipelineNodeSummary {
  const rec = expectRecord(value, field);
  const ids = (key: string): string[] => expectArray(rec[key], `${field}.${key}`).map((item, i) => expectString(item, `${field}.${key}[${String(i)}]`));
  return {
    session: parseSessionTreeRow(rec['session'], `${field}.session`),
    ...(rec['pinned_version'] === undefined ? {} : { pinned_version: expectNullableNumber(rec['pinned_version'], `${field}.pinned_version`) }),
    ...(rec['card_code'] === undefined ? {} : { card_code: expectNullableString(rec['card_code'], `${field}.card_code`) }),
    ...(rec['current_turn_id'] === undefined ? {} : { current_turn_id: expectNullableString(rec['current_turn_id'], `${field}.current_turn_id`) }),
    active_node_ids: ids('active_node_ids'),
    waiting_node_ids: ids('waiting_node_ids'),
    summary: expectString(rec['summary'], `${field}.summary`),
    ...(rec['handover'] === undefined ? {} : { handover: rec['handover'] === null ? null : parseHandoverRecord(rec['handover'], `${field}.handover`) }),
    started_at_utc_ms: expectNumber(rec['started_at_utc_ms'], `${field}.started_at_utc_ms`),
    ...(rec['ended_at_utc_ms'] === undefined ? {} : { ended_at_utc_ms: expectNullableNumber(rec['ended_at_utc_ms'], `${field}.ended_at_utc_ms`) }),
  };
}

/** The answer to `GET /api/sessions/{id}/pipeline`: the flows the top session froze and each session of the tree. */
export function parseSessionPipelineResponse(value: unknown, field: string = 'SessionPipelineResponse'): SessionPipelineResponse {
  const rec = expectRecord(value, field);
  return {
    top_session_id: expectString(rec['top_session_id'], `${field}.top_session_id`),
    tree_flows: expectArray(rec['tree_flows'], `${field}.tree_flows`).map((item, i) => parseFrozenTreeFlow(item, `${field}.tree_flows[${String(i)}]`)),
    nodes: expectArray(rec['nodes'], `${field}.nodes`).map((item, i) => parseSessionPipelineNode(item, `${field}.nodes[${String(i)}]`)),
  };
}

export function createSpec003ApiClient(
  baseUrl: string,
  options?: Spec003ApiClientOptions,
): Spec003ApiClient {
  const normalizedBase = normalizeBaseUrl(baseUrl);
  const previewClient = createPreviewApiClient(normalizedBase);
  const wsBase = toWebSocketBaseUrl(normalizedBase);
  const socketFactory =
    options?.webSocketFactory ?? ((url: string): BuilderWebSocketLike => new WebSocket(url));
  const cardUrl = (sessionId: SessionId, cardId: CardId): string =>
    `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/cards/${encodeURIComponent(cardId)}`;

  return {
    browseDirectory(
      path?: string,
      includeHidden?: boolean,
    ): Promise<BrowseDirectoryResponse> {
      const params = new URLSearchParams();
      if (path !== undefined) {
        params.set('path', path);
      }
      if (includeHidden !== undefined) {
        params.set('include_hidden', includeHidden ? 'true' : 'false');
      }
      const qs = params.toString();
      const query = qs.length > 0 ? `?${qs}` : '';
      return fetchJson(
        `${normalizedBase}/api/fs/browse${query}`,
        { method: 'GET' },
        (raw) => parseBrowseDirectoryResponse(raw, 'BrowseDirectoryResponse'),
      );
    },

    checkDirectory(path: string): Promise<CheckDirectoryResponse> {
      return fetchJson(
        `${normalizedBase}/api/fs/check`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ path }),
        },
        (raw) => parseCheckDirectoryResponse(raw, 'CheckDirectoryResponse'),
      );
    },

    createDirectory(
      req: CreateDirectoryRequest,
    ): Promise<BrowseDirectoryResponse> {
      return fetchJson(
        `${normalizedBase}/api/fs/mkdir`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseBrowseDirectoryResponse(raw, 'BrowseDirectoryResponse'),
      );
    },

    listSessions(projectId?: ProjectId, filter?: { readonly top?: boolean; readonly includeArchived?: boolean }): Promise<Session[]> {
      const params = [
        ...(projectId !== undefined ? [`project_id=${encodeURIComponent(projectId)}`] : []),
        ...(filter?.top === true ? ['top=true'] : []),
        ...(filter?.includeArchived === true ? ['include_archived=true'] : []),
      ];
      const query = params.length > 0 ? `?${params.join('&')}` : '';
      return fetchJson(
        `${normalizedBase}/api/sessions${query}`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'Session[]').map((item, idx) =>
            parseSession(item, `Session[${String(idx)}]`),
          ),
      );
    },

    createSession(req: CreateSessionRequest): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    preflightSession(req: CreateSessionRequest): Promise<SessionPreflightResponse> {
      return fetchJson(
        `${normalizedBase}/api/sessions/preflight`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseSessionPreflightResponse(raw),
      );
    },

    getSessionTree(sessionId: SessionId): Promise<SessionTreeResponse> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/tree`,
        { method: 'GET' },
        (raw) => parseSessionTreeResponse(raw),
      );
    },

    getSessionPipeline(sessionId: SessionId): Promise<SessionPipelineResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/pipeline`, { method: 'GET' }, (raw) => parseSessionPipelineResponse(raw));
    },

    restartSubFlow(sessionId: SessionId, nodeId: NodeId): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/subflows/${encodeURIComponent(nodeId)}/restart`,
        { method: 'POST' },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    getSession(sessionId: SessionId, projectId?: string | null): Promise<Session> {
      const hint = projectId == null ? '' : `?project_id=${encodeURIComponent(projectId)}`;
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}${hint}`,
        { method: 'GET' },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    updateSession(
      sessionId: SessionId,
      req: UpdateSessionRequest,
    ): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}`,
        {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    updateSessionYolo(sessionId: SessionId, req: UpdateSessionYoloRequest): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/yolo`,
        { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    deleteSession(sessionId: SessionId, deleteBranches?: readonly ChosenBranch[]): Promise<void> {
      return fetchVoid(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}`, deleteWithBranches(deleteBranches));
    },

    addSessionTurn(
      sessionId: SessionId,
      req: CreateSessionTurnInput,
    ): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/turns`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    updateSessionStep(
      sessionId: SessionId,
      stepId: StepId,
      req: UpdateSessionStepRequest,
    ): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/steps/${encodeURIComponent(stepId)}`,
        {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    updateSessionTurn(
      sessionId: SessionId,
      turnId: TurnId,
      req: UpdateSessionTurnRequest,
    ): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/turns/${encodeURIComponent(turnId)}`,
        {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    deleteSessionTurn(sessionId: SessionId, turnId: TurnId): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/turns/${encodeURIComponent(turnId)}`,
        { method: 'DELETE' },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    createSessionCard(
      sessionId: SessionId,
      req: CreateSessionCardRequest,
    ): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/cards`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    updateSessionCard(
      sessionId: SessionId,
      cardId: CardId,
      req: UpdateSessionCardRequest,
    ): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/cards/${encodeURIComponent(cardId)}`,
        {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    deleteSessionCard(sessionId: SessionId, cardId: CardId, confirmDeleteCommits?: boolean): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/cards/${encodeURIComponent(cardId)}${confirmDeleteCommits === true ? '?confirm_delete_commits=true' : ''}`,
        { method: 'DELETE' },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    returnSessionCard(sessionId: SessionId, cardId: CardId, comment: string | null): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/cards/${encodeURIComponent(cardId)}/return`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(comment === null ? {} : { comment }) },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    getCardDiff(sessionId: SessionId, cardId: CardId, query: CardDiffQuery): Promise<CardDiffResponse> {
      const qs = queryOf([['folder', query.folder], ['since', query.sinceLastReview ? 'last_review' : null]]);
      const url = `${cardUrl(sessionId, cardId)}/diff${qs}`;
      const parse = (raw: unknown): CardDiffResponse => parseCardDiffResponse(raw);
      // A card diffed before diffs were kept, or changed since, has its diff made now, once.
      return fetchJson(url, { method: 'GET' }, parse).catch((err: unknown) => {
        if (diffRefusal(err).code !== 'diff_not_kept') throw err;
        return fetchJson(url, { method: 'POST' }, parse);
      });
    },

    getCardDiffFile(sessionId: SessionId, cardId: CardId, query: CardDiffFileQuery & CardDiffQuery): Promise<CardDiffFile> {
      const qs = queryOf([['folder', query.folder], ['since', query.sinceLastReview ? 'last_review' : null], ['path', query.path], ['commit', query.commit]]);
      return fetchJson(`${cardUrl(sessionId, cardId)}/diff${qs}`, { method: 'POST' }, (raw) => {
        const file = parseCardDiffResponse(raw).files.find((f) => f.path === query.path);
        if (file === undefined) throw new Error(`The daemon did not answer the file '${query.path}'.`);
        return file;
      });
    },

    getCardDiffLines(sessionId: SessionId, cardId: CardId, query: CardDiffFileQuery, start: number, count: number): Promise<DiffLinesResponse> {
      const qs = queryOf([['folder', query.folder], ['path', query.path], ['commit', query.commit], ['start', String(start)], ['count', String(count)]]);
      return fetchJson(`${cardUrl(sessionId, cardId)}/diff/lines${qs}`, { method: 'POST' }, (raw) => parseDiffLinesResponse(raw, 'DiffLinesResponse'));
    },

    cardDiffRawUrl(sessionId: SessionId, cardId: CardId, query: CardDiffFileQuery): string {
      return `${cardUrl(sessionId, cardId)}/diff/raw${queryOf([['folder', query.folder], ['path', query.path], ['commit', query.commit]])}`;
    },

    setCardViewedFiles(sessionId: SessionId, cardId: CardId, folder: string | null, files: readonly ViewedFile[]): Promise<void> {
      return fetchVoid(`${cardUrl(sessionId, cardId)}/viewed-files${queryOf([['folder', folder]])}`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ files }),
      });
    },

    getCardReviews(sessionId: SessionId, cardId: CardId): Promise<CardReviewEntry[]> {
      return fetchJson(`${cardUrl(sessionId, cardId)}/reviews`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'CardReviewEntry[]').map((e, i) => parseCardReviewEntry(e, `CardReviewEntry[${String(i)}]`)),
      );
    },

    getCardAdvice(sessionId: SessionId, cardId: CardId): Promise<CardAdvice[]> {
      return fetchJson(`${cardUrl(sessionId, cardId)}/advice`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'CardAdvice[]').map((e, i) => parseCardAdvice(e, `CardAdvice[${String(i)}]`)),
      );
    },

    listCardComments(sessionId: SessionId, cardId: CardId): Promise<ReviewComment[]> {
      return fetchJson(`${cardUrl(sessionId, cardId)}/comments`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'ReviewComment[]').map((c, i) => parseReviewComment(c, `ReviewComment[${String(i)}]`)),
      );
    },

    createCardComment(sessionId: SessionId, cardId: CardId, comment: NewReviewComment): Promise<ReviewComment> {
      return fetchJson(
        `${cardUrl(sessionId, cardId)}/comments`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(comment) },
        (raw) => parseReviewComment(raw, 'ReviewComment'),
      );
    },

    updateCardComment(sessionId: SessionId, cardId: CardId, commentId: ReviewCommentId, patch: ReviewCommentPatch): Promise<ReviewComment> {
      return fetchJson(
        `${cardUrl(sessionId, cardId)}/comments/${encodeURIComponent(commentId)}`,
        { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(patch) },
        (raw) => parseReviewComment(raw, 'ReviewComment'),
      );
    },

    deleteCardComment(sessionId: SessionId, cardId: CardId, commentId: ReviewCommentId): Promise<void> {
      return fetchVoid(`${cardUrl(sessionId, cardId)}/comments/${encodeURIComponent(commentId)}`, { method: 'DELETE' });
    },

    getGitIdentity(projectId?: ProjectId | null): Promise<IdentityOverview> {
      return fetchJson(`${normalizedBase}/api/git/identity${queryOf([['project_id', projectId ?? null]])}`, { method: 'GET' }, (raw) =>
        parseIdentityOverview(raw, 'IdentityOverview'),
      );
    },

    retryCardMerge(sessionId: SessionId, cardId: CardId): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/cards/${encodeURIComponent(cardId)}/retry-merge`,
        { method: 'POST' },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    syncTurnCards(
      sessionId: SessionId,
      turnId: TurnId,
      req: SyncTurnCardsRequest,
    ): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/turns/${encodeURIComponent(turnId)}/sync-cards`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    listSessionTemplates(): Promise<SessionTemplateDocument[]> {
      return fetchJson(
        `${normalizedBase}/api/session-templates`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'SessionTemplateDocument[]').map((item, idx) =>
            parseSessionTemplateDocument(
              item,
              `SessionTemplateDocument[${String(idx)}]`,
            ),
          ),
      );
    },

    importSessionTemplate(
      config: SessionTemplateConfigFile,
    ): Promise<SessionTemplateDocument> {
      return fetchJson(
        `${normalizedBase}/api/session-templates/import`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(config),
        },
        (raw) =>
          parseSessionTemplateDocument(raw, 'SessionTemplateDocument'),
      );
    },

    listAttention(): Promise<AttentionLists> {
      return fetchJson(`${normalizedBase}/api/attention`, { method: 'GET' }, (raw) => parseAttentionSnapshot(raw));
    },

    deliverSession(sessionId: SessionId): Promise<DeliverResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/deliver`, { method: 'POST' }, (raw) => parseDeliverResponse(raw));
    },

    bringTargetIn(sessionId: SessionId, folderId: string): Promise<MergeOutcome> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/folders/${encodeURIComponent(folderId)}/bring-target`,
        { method: 'POST' },
        (raw) => parseMergeOutcome(raw),
      );
    },

    getDeliveryStatus(sessionId: SessionId): Promise<FolderDeliveryStatus[]> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/delivery-status`,
        { method: 'GET' },
        (raw) => expectArray(raw, 'FolderDeliveryStatus[]').map((v, i) => parseFolderDeliveryStatus(v, `FolderDeliveryStatus[${String(i)}]`)),
      );
    },

    reviseSessionSpec(sessionId: SessionId, req: ReviseSessionSpecRequest): Promise<ReviseSessionSpecResponse> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/spec/revise`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseReviseSessionSpecResponse(raw, 'ReviseSessionSpecResponse'),
      );
    },

    getSessionPlan(sessionId: SessionId): Promise<SessionPlanResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/plan`, { method: 'GET' }, (raw) => parseSessionPlan(raw));
    },

    getSessionRoutes(sessionId: SessionId, folderId: string | null): Promise<AvailableRoutesResponse> {
      const query = folderId !== null ? `?folder=${encodeURIComponent(folderId)}` : '';
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/routes${query}`, { method: 'GET' }, (raw): AvailableRoutesResponse => {
        const rec = expectRecord(raw, 'AvailableRoutesResponse');
        return {
          session_id: expectString(rec['session_id'], 'AvailableRoutesResponse.session_id'),
          ...(rec['folder_id'] !== undefined ? { folder_id: expectNullableString(rec['folder_id'], 'AvailableRoutesResponse.folder_id') } : {}),
          routes: expectArray(rec['routes'], 'AvailableRoutesResponse.routes').map((r, i) => parseRouteTarget(r, `AvailableRoutesResponse.routes[${String(i)}]`)),
          ...(rec['owners_checked'] !== undefined ? { owners_checked: parseNullableBoolean(rec['owners_checked'], 'AvailableRoutesResponse.owners_checked') } : {}),
        };
      });
    },

    addCardDependency(sessionId: SessionId, cardId: CardId, prerequisiteCode: string): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/cards/${encodeURIComponent(cardId)}/dependencies`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ prerequisite_code: prerequisiteCode }) },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    removeCardDependency(sessionId: SessionId, cardId: CardId, code: string): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/cards/${encodeURIComponent(cardId)}/dependencies/${encodeURIComponent(code)}`,
        { method: 'DELETE' },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    retrySessionTurn(sessionId: SessionId, turnId: TurnId): Promise<void> {
      return fetchVoid(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/turns/${encodeURIComponent(turnId)}/retry`,
        { method: 'POST' },
      );
    },

    answerSpecCheck(sessionId: SessionId, turnId: TurnId, answer: SpecCheckAnswer): Promise<Session> {
      const body = answer.action === 'retry-with-comment'
        ? { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ comment: answer.comment }) }
        : {};
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/turns/${encodeURIComponent(turnId)}/${answer.action}`,
        { method: 'POST', ...body },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    decideGate(sessionId: SessionId, gateId: string, req: GateDecisionRequest): Promise<void> {
      return postGate(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/gates/${encodeURIComponent(gateId)}/decide`, req);
    },

    selectGateCards(sessionId: SessionId, gateId: string, req: SelectCardsRequest): Promise<void> {
      return postGate(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/gates/${encodeURIComponent(gateId)}/select-cards`, req);
    },

    controlSession(sessionId: SessionId, action: SessionControlAction): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/${action}`,
        { method: 'POST' },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    getSessionTimeline(sessionId: SessionId): Promise<SessionTimelineResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/timeline`, { method: 'GET' }, (raw) => parseSessionTimelineResponse(raw));
    },

    getActivityCalendar(months: number, offsetMinutes: number): Promise<ActivityCalendarResponse> {
      const query = `?months=${String(months)}&offset_minutes=${String(offsetMinutes)}`;
      return fetchJson(`${normalizedBase}/api/activity/calendar${query}`, { method: 'GET' }, (raw) => parseActivityCalendarResponse(raw));
    },

    getActivityDay(dayIso: string, offsetMinutes: number): Promise<ActivityDayDetail> {
      const url = `${normalizedBase}/api/activity/calendar/${encodeURIComponent(dayIso)}?offset_minutes=${String(offsetMinutes)}`;
      return fetchJson(url, { method: 'GET' }, (raw) => parseActivityDayDetail(raw));
    },

    compareSessions(left: SessionId, right: SessionId): Promise<SessionCompareResponse> {
      const query = `?left=${encodeURIComponent(left)}&right=${encodeURIComponent(right)}`;
      return fetchJson(`${normalizedBase}/api/sessions/compare${query}`, { method: 'GET' }, (raw) => parseSessionCompareResponse(raw));
    },

    getSessionSummary(sessionId: SessionId): Promise<SessionSummaryResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/summary`, { method: 'GET' }, (raw) => parseSessionSummaryResponse(raw));
    },

    getSessionReplay(sessionId: SessionId): Promise<SessionReplayResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/replay`, { method: 'GET' }, (raw) => parseSessionReplayResponse(raw));
    },

    getCardTimeline(cardId: CardId): Promise<CardTimelineResponse> {
      return fetchJson(`${normalizedBase}/api/cards/${encodeURIComponent(cardId)}/timeline`, { method: 'GET' }, (raw) => parseCardTimelineResponse(raw));
    },

    getTurnLine(sessionId: SessionId): Promise<TurnLineResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/turn-line`, { method: 'GET' }, (raw) => parseTurnLineResponse(raw));
    },

    getSessionRounds(sessionId: SessionId): Promise<SessionRoundsResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/rounds`, { method: 'GET' }, (raw) => parseSessionRoundsResponse(raw));
    },

    startRoundNow(sessionId: SessionId): Promise<Session> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/rounds/start-now`, { method: 'POST' }, (raw) => parseSession(raw, 'Session'));
    },

    stopRounds(sessionId: SessionId, req: StopRoundsRequest): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/rounds/stop`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseSession(raw, 'Session'),
      );
    },

    connectSessionEvents(sessionId: SessionId, handlers: SessionEventHandlers): () => void {
      return connectSessionEventStream(wsBase, socketFactory, sessionId, handlers);
    },

    getRecoveryBanner(): Promise<RecoveryBannerSummary> {
      return fetchJson(`${normalizedBase}/api/recovery/banner`, { method: 'GET' }, (raw) => parseRecoveryBannerSummary(raw));
    },

    resumeAllStopped(): Promise<RecoveryBannerSummary> {
      return fetchJson(`${normalizedBase}/api/recovery/resume-all`, { method: 'POST' }, (raw) => parseRecoveryBannerSummary(raw));
    },

    dismissRecoveryBanner(): Promise<RecoveryBannerSummary> {
      return fetchJson(`${normalizedBase}/api/recovery/dismiss`, { method: 'POST' }, (raw) => parseRecoveryBannerSummary(raw));
    },

    emergencyStop(): Promise<EmergencyStopReport> {
      return fetchJson(`${normalizedBase}/api/emergency-stop`, { method: 'POST' }, (raw) => parseEmergencyStopReport(raw));
    },

    resumeTriggers(): Promise<RecoveryBannerSummary> {
      return fetchJson(`${normalizedBase}/api/emergency-stop/resume-triggers`, { method: 'POST' }, (raw) => parseRecoveryBannerSummary(raw));
    },

    getGeneralSettings(): Promise<GeneralSettings> {
      return fetchJson(`${normalizedBase}/api/settings/general`, { method: 'GET' }, (raw) => parseGeneralSettings(raw));
    },

    updateGeneralSettings(settings: GeneralSettings): Promise<GeneralSettings> {
      return fetchJson(
        `${normalizedBase}/api/settings/general`,
        { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(settings) },
        (raw) => parseGeneralSettings(raw),
      );
    },

    getConcurrencySettings(): Promise<ConcurrencySettings> {
      return fetchJson(`${normalizedBase}/api/settings/concurrency`, { method: 'GET' }, (raw) => parseConcurrencySettings(raw));
    },

    updateConcurrencySettings(patch: ConcurrencySettings): Promise<ConcurrencySettings> {
      return fetchJson(
        `${normalizedBase}/api/settings/concurrency`,
        { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(patch) },
        (raw) => parseConcurrencySettings(raw),
      );
    },

    listProjectTriggers(projectId: ProjectId): Promise<TriggerConfig[]> {
      return fetchJson(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/triggers`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'TriggerConfig[]').map((t, i) => parseTriggerConfig(t, `TriggerConfig[${String(i)}]`)),
      );
    },

    createTrigger(projectId: ProjectId, draft: TriggerDraft): Promise<TriggerConfig> {
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/triggers`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(draft) },
        (raw) => parseTriggerConfig(raw),
      );
    },

    updateTrigger(triggerId: TriggerId, draft: TriggerDraft): Promise<TriggerConfig> {
      return fetchJson(
        `${normalizedBase}/api/triggers/${encodeURIComponent(triggerId)}`,
        { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(draft) },
        (raw) => parseTriggerConfig(raw),
      );
    },

    sessionToTrigger(sessionId: SessionId, req: SessionToTriggerRequest): Promise<TriggerConfig> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/to-trigger`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseTriggerConfig(raw),
      );
    },

    deleteTrigger(triggerId: TriggerId): Promise<void> {
      return fetchVoid(`${normalizedBase}/api/triggers/${encodeURIComponent(triggerId)}`, { method: 'DELETE' });
    },

    runTrigger(triggerId: TriggerId, req: RunTriggerRequest): Promise<TriggerRunRecord> {
      return fetchJson(
        `${normalizedBase}/api/triggers/${encodeURIComponent(triggerId)}/run`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseTriggerRunRecord(raw),
      );
    },

    dryRunTrigger(triggerId: TriggerId, req: RunTriggerRequest): Promise<TriggerDryRun> {
      return fetchJson(
        `${normalizedBase}/api/triggers/${encodeURIComponent(triggerId)}/dry-run`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseTriggerDryRun(raw),
      );
    },

    listTriggerRuns(triggerId: TriggerId, limit: number): Promise<TriggerRunRecord[]> {
      return fetchJson(`${normalizedBase}/api/triggers/${encodeURIComponent(triggerId)}/runs?limit=${String(limit)}`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'TriggerRunRecord[]').map((r, i) => parseTriggerRunRecord(r, `TriggerRunRecord[${String(i)}]`)),
      );
    },

    setSessionBreakpoints(sessionId: SessionId, req: SetBreakpointsRequest): Promise<Session> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/breakpoints`,
        { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseSession(raw),
      );
    },

    listHeldBreakpoints(sessionId: SessionId): Promise<HeldBreakpoint[]> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/breakpoints/held`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'HeldBreakpoint[]').map((h, i) => parseHeldBreakpoint(h, `HeldBreakpoint[${String(i)}]`)),
      );
    },

    resolveBreakpoint(sessionId: SessionId, breakpointId: string, action: BreakpointActionRequest): Promise<void> {
      return fetchVoid(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/breakpoints/${encodeURIComponent(breakpointId)}/resolve`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(action) },
      );
    },

    getSessionDashboard(sessionId: SessionId): Promise<SessionDashboardResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/dashboard`, { method: 'GET' }, parseSessionDashboardResponse);
    },

    updateSessionPins(sessionId: SessionId, body: UpdateSessionPinsRequest): Promise<SessionDashboardResponse> {
      return fetchJson(
        `${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/pins`,
        { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) },
        parseSessionDashboardResponse,
      );
    },

    getCardTestResults(sessionId: SessionId, cardId: CardId): Promise<TestResultsResponse> {
      return fetchJson(`${cardUrl(sessionId, cardId)}/test-results`, { method: 'GET' }, parseTestResultsResponse);
    },

    async exportSession(sessionId: SessionId): Promise<Blob> {
      const res = await fetch(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/export`, { method: 'POST' });
      if (!res.ok) throw new Spec002ApiError(res.status, `The session could not be exported (HTTP ${String(res.status)})`, []);
      return res.blob();
    },

    previewShareableReport(sessionId: SessionId): Promise<ShareableReportPreview> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/shareable-report/preview`, { method: 'POST' }, (raw) => parseShareableReportPreview(raw));
    },

    async writeShareableReport(sessionId: SessionId, request: ShareableReportRequest): Promise<Blob> {
      const res = await fetch(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/shareable-report`, {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(request),
      });
      if (!res.ok) throw new Spec002ApiError(res.status, `The report could not be made (HTTP ${String(res.status)})`, []);
      return res.blob();
    },

    getSessionTestResults(sessionId: SessionId): Promise<TestResultsResponse> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/test-results`, { method: 'GET' }, parseTestResultsResponse);
    },

    listPreviews: previewClient.listPreviews,
    startPreview: previewClient.startPreview,
    openPreview: previewClient.openPreview,
    stopPreview: previewClient.stopPreview,
    getPreviewLogs: previewClient.getPreviewLogs,
    acceptFolderPreview: previewClient.acceptFolderPreview,
    listSessionInvocations(sessionId: SessionId): Promise<InvocationRecord[]> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/invocations`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'InvocationRecord[]').map((item, i) => parseInvocationRecord(item, `InvocationRecord[${String(i)}]`)),
      );
    },

    listRunningInvocations(sessionId: SessionId): Promise<LiveRunningInvocation[]> {
      return fetchJson(`${normalizedBase}/api/sessions/${encodeURIComponent(sessionId)}/invocations/running`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'LiveRunningInvocation[]').map((item, i) => parseLiveRunningInvocation(item, `LiveRunningInvocation[${String(i)}]`)),
      );
    },

    getWatchActive(): Promise<WatchActiveResponse> {
      return fetchJson(`${normalizedBase}/api/watch/active`, { method: 'GET' }, (raw) => parseWatchActiveResponse(raw));
    },

    getInvocationDetail(invocationId: string, read?: { readonly signal?: AbortSignal }): Promise<InvocationDetailResponse> {
      const init: RequestInit = read?.signal === undefined ? { method: 'GET' } : { method: 'GET', signal: read.signal };
      return fetchJson(`${normalizedBase}/api/invocations/${encodeURIComponent(invocationId)}`, init, parseInvocationDetailResponse);
    },
    getInvocationInside(invocationId: string): Promise<InvocationInsideRead> {
      return fetchJson(`${normalizedBase}/api/invocations/${encodeURIComponent(invocationId)}/inside`, { method: 'GET' }, parseInvocationInsideResponse);
    },
    getSubRun(subRunId: SubRunId): Promise<SubRunDetailRead> {
      return fetchJson(`${normalizedBase}/api/sub-runs/${encodeURIComponent(subRunId)}`, { method: 'GET' }, parseSubRunDetailResponse);
    },
    async fetchBlobText(downloadUrlOrHash: string): Promise<string> {
      const trimmed = downloadUrlOrHash.trim();
      let url: string;
      if (trimmed.startsWith('/api/') && !trimmed.startsWith('//') && !trimmed.includes('://')) {
        url = `${normalizedBase}${trimmed}`;
      } else if (/^[a-zA-Z0-9._-]+$/.test(trimmed)) {
        url = `${normalizedBase}/api/assets/${encodeURIComponent(trimmed)}`;
      } else {
        throw new Spec002ApiError(400, 'Refused external or malformed blob URL', []);
      }
      const res = await fetch(url, { method: 'GET' });
      if (!res.ok) throw new Spec002ApiError(res.status, `Failed to load blob (HTTP ${String(res.status)})`, []);
      return res.text();
    },
  };
}

const PROMPT_PART_ORIGINS: readonly PromptPartOrigin[] = [
  'AgentSystem', 'ProjectInstruction', 'ProjectFolders', 'SkillsAndRules', 'LibrarySkills',
  'PinnedContext', 'PluginContext', 'PluginSkill', 'MainTemplate', 'HandoffBrief', 'CardContext', 'PeerQuestion', 'RuntimeFooter',
  'ArtDirection', 'HandedInput',
];
export function parsePromptPartOrigin(v: unknown, f: string): PromptPartOrigin {
  const origin = PROMPT_PART_ORIGINS.find((o) => o === v);
  if (origin === undefined) throw new Error(`Invalid PromptPartOrigin for ${f}`);
  return origin;
}
function parseBlobRef(v: unknown, f: string): InspectableBlobRef | null {
  if (v == null) return null;
  const r = expectRecord(v, f);
  return { blake3_hash: expectString(r['blake3_hash'], `${f}.blake3_hash`), size_bytes: expectNumber(r['size_bytes'], `${f}.size_bytes`), mime: expectString(r['mime'], `${f}.mime`), truncated: expectBoolean(r['truncated'], `${f}.truncated`), download_url: expectString(r['download_url'], `${f}.download_url`) };
}
function parsePromptPartRecord(v: unknown, f: string): PromptPartRecord {
  const r = expectRecord(v, f), sec = r['section'];
  if (sec !== 'system' && sec !== 'main') throw new Error(`Invalid PromptSection for ${f}.section`);
  return {
    section: sec, origin: parsePromptPartOrigin(r['origin'], `${f}.origin`), content: expectString(r['content'], `${f}.content`),
    ...(r['source'] !== undefined ? { source: expectNullableString(r['source'], `${f}.source`) } : {}), ...(r['truncated'] != null ? { truncated: expectBoolean(r['truncated'], `${f}.truncated`) } : {}),
    ...(r['size_bytes'] !== undefined ? { size_bytes: expectNullableNumber(r['size_bytes'], `${f}.size_bytes`) } : {}), ...(r['blob_hash'] !== undefined ? { blob_hash: expectNullableString(r['blob_hash'], `${f}.blob_hash`) } : {}),
  };
}
function parseComposedPromptBundle(v: unknown, f: string): ComposedPromptBundle {
  const r = expectRecord(v, f);
  const part = (item: unknown, p: string): ComposedPromptPart => { const rec = expectRecord(item, p); return { origin: parsePromptPartOrigin(rec['origin'], `${p}.origin`), content: expectString(rec['content'], `${p}.content`), ...(rec['source'] !== undefined ? { source: expectNullableString(rec['source'], `${p}.source`) } : {}) }; };
  return {
    system_parts: expectArray(r['system_parts'], `${f}.system_parts`).map((p, i) => part(p, `${f}.system_parts[${String(i)}]`)),
    main_parts: expectArray(r['main_parts'], `${f}.main_parts`).map((p, i) => part(p, `${f}.main_parts[${String(i)}]`)),
    ...(r['warnings'] != null ? { warnings: expectStringArray(r['warnings'], `${f}.warnings`) } : {}),
  };
}
function parseAgentDefinitionSnapshot(v: unknown, f: string): AgentDefinitionSnapshot {
  const r = expectRecord(v, f);
  return {
    agent_id: expectString(r['agent_id'], `${f}.agent_id`), name: expectString(r['name'], `${f}.name`), role: expectString(r['role'], `${f}.role`),
    harness_id: expectString(r['harness_id'], `${f}.harness_id`), model: expectString(r['model'], `${f}.model`),
    system_prompt: expectString(r['system_prompt'], `${f}.system_prompt`), main_prompt: expectString(r['main_prompt'], `${f}.main_prompt`),
    output_contract: parseOutputContract(r['output_contract'], `${f}.output_contract`),
    ...(r['effort'] !== undefined ? { effort: expectNullableString(r['effort'], `${f}.effort`) } : {}),
    ...(r['config'] !== undefined ? { config: r['config'] === null ? null : parseAgentConfigFile(r['config'], `${f}.config`) } : {}),
  };
}
function parseOutputValidationRecord(v: unknown, f: string): OutputValidationRecord {
  const r = expectRecord(v, f);
  const errors = expectArray(r['errors'], `${f}.errors`).map((item, i): OutputFinding => {
    const p = `${f}.errors[${String(i)}]`, e = expectRecord(item, p), sev = e['severity'];
    if (sev !== 'error' && sev !== 'warning') throw new Error(`Invalid FindingSeverity for ${p}.severity`);
    const severity: FindingSeverity = sev;
    return { severity, message: expectString(e['message'], `${p}.message`), ...(e['path'] !== undefined ? { path: expectNullableString(e['path'], `${p}.path`) } : {}) };
  });
  return { expected_kind: parseOutputKind(r['expected_kind'], `${f}.expected_kind`), ...(r['delivered_kind'] !== undefined ? { delivered_kind: parseNullableOutputKind(r['delivered_kind'], `${f}.delivered_kind`) } : {}), passed: expectBoolean(r['passed'], `${f}.passed`), errors, attempt: expectNumber(r['attempt'], `${f}.attempt`) };
}
export function parseInvocationDetailResponse(raw: unknown, field: string = 'InvocationDetailResponse'): InvocationDetailResponse {
  const r = expectRecord(raw, field), s = (k: string): string | null => expectNullableString(r[k], `${field}.${k}`);
  const kind = r['kind'] == null ? null : r['kind'] === 'work' || r['kind'] === 'consult' ? r['kind'] : ((): never => { throw new Error(`Invalid InvocationKind for ${field}.kind`); })();
  let sessionAgentNames: { [key in AgentId]: string } | undefined;
  if (r['session_agent_names'] != null) {
    sessionAgentNames = {};
    for (const [k, v] of Object.entries(expectRecord(r['session_agent_names'], `${field}.session_agent_names`))) sessionAgentNames[k] = expectString(v, `${field}.session_agent_names.${k}`);
  }
  return {
    ...parseInvocationRecord(r, field),
    ...(r['reasoning_text'] !== undefined ? { reasoning_text: s('reasoning_text') } : {}),
    ...(r['reported_tool_calls'] != null ? { reported_tool_calls: expectArray(r['reported_tool_calls'], `${field}.reported_tool_calls`).map((x, i): CustomAgentReportedToolCall => { const p = `${field}.reported_tool_calls[${String(i)}]`, c = expectRecord(x, p); return { name: expectString(c['name'], `${p}.name`), ...(c['summary'] !== undefined ? { summary: expectNullableString(c['summary'], `${p}.summary`) } : {}), ...(c['duration_ms'] !== undefined ? { duration_ms: expectNullableNumber(c['duration_ms'], `${p}.duration_ms`) } : {}) }; }) } : {}),
    ...(r['custom_kpis'] != null ? { custom_kpis: expectArray(r['custom_kpis'], `${field}.custom_kpis`).map((x, i): CustomAgentKpi => { const p = `${field}.custom_kpis[${String(i)}]`, k = expectRecord(x, p); return { label: expectString(k['label'], `${p}.label`), value: expectNumber(k['value'], `${p}.value`), ...(k['unit'] !== undefined ? { unit: expectNullableString(k['unit'], `${p}.unit`) } : {}) }; }) } : {}),
    ...(r['prompt'] !== undefined ? { prompt: r['prompt'] === null ? null : parseComposedPromptBundle(r['prompt'], `${field}.prompt`) } : {}),
    ...(r['output_validation'] != null ? { output_validation: expectArray(r['output_validation'], `${field}.output_validation`).map((v, i) => parseOutputValidationRecord(v, `${field}.output_validation[${String(i)}]`)) } : {}),
    ...(r['usage'] != null ? { usage: expectArray(r['usage'], `${field}.usage`).map((v, i): InvocationModelUsage => { const p = `${field}.usage[${String(i)}]`, rec = expectRecord(v, p), u = expectRecord(rec['usage'], `${p}.usage`); return { model: expectString(rec['model'], `${p}.model`), usage: { input_tokens: expectNumber(u['input_tokens'], `${p}.usage.input_tokens`), output_tokens: expectNumber(u['output_tokens'], `${p}.usage.output_tokens`) }, cached_input_tokens: expectNumber(rec['cached_input_tokens'], `${p}.cached_input_tokens`), cache_write_tokens: expectNumber(rec['cache_write_tokens'], `${p}.cache_write_tokens`), reasoning_tokens: expectNumber(rec['reasoning_tokens'], `${p}.reasoning_tokens`), ...(rec['cost_usd'] !== undefined ? { cost_usd: expectNullableNumber(rec['cost_usd'], `${p}.cost_usd`) } : {}) }; }) } : {}),
    ...(r['kind'] !== undefined ? { kind } : {}),
    ...(r['session_id'] !== undefined ? { session_id: s('session_id') } : {}), ...(r['turn_id'] !== undefined ? { turn_id: s('turn_id') } : {}),
    ...(r['card_id'] !== undefined ? { card_id: s('card_id') } : {}), ...(r['card_short_id'] !== undefined ? { card_short_id: s('card_short_id') } : {}),
    ...(r['parent_invocation_id'] !== undefined ? { parent_invocation_id: s('parent_invocation_id') } : {}), ...(r['conversation_id'] !== undefined ? { conversation_id: s('conversation_id') } : {}),
    ...(r['harness_id'] !== undefined ? { harness_id: s('harness_id') } : {}), ...(r['model'] !== undefined ? { model: s('model') } : {}), ...(r['effort'] !== undefined ? { effort: s('effort') } : {}),
    ...(r['agent_definition_snapshot'] !== undefined ? { agent_definition_snapshot: r['agent_definition_snapshot'] === null ? null : parseAgentDefinitionSnapshot(r['agent_definition_snapshot'], `${field}.agent_definition_snapshot`) } : {}),
    ...(sessionAgentNames !== undefined ? { session_agent_names: sessionAgentNames } : {}),
    ...(r['prompt_parts'] != null ? { prompt_parts: expectArray(r['prompt_parts'], `${field}.prompt_parts`).map((p, i) => parsePromptPartRecord(p, `${field}.prompt_parts[${String(i)}]`)) } : {}),
    ...(r['prompt_blob'] !== undefined ? { prompt_blob: parseBlobRef(r['prompt_blob'], `${field}.prompt_blob`) } : {}),
    ...(r['tool_calls'] != null ? { tool_calls: expectArray(r['tool_calls'], `${field}.tool_calls`).flatMap((c, i): InspectedToolCall[] => { const p = `${field}.tool_calls[${String(i)}]`, base = parseToolCallRecord(c, p); if (base === null) return []; const cr = expectRecord(c, p); return [{ ...base, ...(cr['consult_invocation_id'] !== undefined ? { consult_invocation_id: expectNullableString(cr['consult_invocation_id'], `${p}.consult_invocation_id`) } : {}), ...(cr['args_blob'] !== undefined ? { args_blob: parseBlobRef(cr['args_blob'], `${p}.args_blob`) } : {}), ...(cr['result_blob'] !== undefined ? { result_blob: parseBlobRef(cr['result_blob'], `${p}.result_blob`) } : {}) }]; }) } : {}),
    ...(r['consultation_messages'] != null ? { consultation_messages: expectArray(r['consultation_messages'], `${field}.consultation_messages`).map((m, i) => parseAgentMessageRecord(m, `${field}.consultation_messages[${String(i)}]`)) } : {}),
    ...(r['reasoning_blob'] !== undefined ? { reasoning_blob: parseBlobRef(r['reasoning_blob'], `${field}.reasoning_blob`) } : {}),
    ...(r['output_text'] !== undefined ? { output_text: s('output_text') } : {}),
    ...(r['output_blob'] !== undefined ? { output_blob: parseBlobRef(r['output_blob'], `${field}.output_blob`) } : {}),
    ...(r['log_blob'] !== undefined ? { log_blob: parseBlobRef(r['log_blob'], `${field}.log_blob`) } : {}),
    ...(r['env_audit'] != null ? { env_audit: parseEnvAuditSummary(r['env_audit'], `${field}.env_audit`) } : {}),
    ...(r['artifacts'] != null ? { artifacts: expectArray(r['artifacts'], `${field}.artifacts`).map((a, i) => parseArtifactRecord(a, `${field}.artifacts[${String(i)}]`)) } : {}),
  };
}

// The inside of a run (FTR-INSIDE). A word a newer daemon added reads as `null`; a word that is not a string is a wrong shape.
const PROCESS_ENDS: Readonly<Record<ProcessEndedBy, true>> = { run: true, orphan_cleanup: true };
const wordOf = <T extends string>(words: Readonly<Record<T, unknown>>, v: unknown, f: string): T | null => knownWord(words, expectString(v, f));

/** A count the CLI did not give is absent or `null`, never 0. */
function parseSubRunTokens(v: unknown, f: string): SubRunTokens {
  const r = expectRecord(v, f), n = (k: string): number | null => expectNullableNumber(r[k], `${f}.${k}`);
  return {
    ...(r['input_tokens'] !== undefined ? { input_tokens: n('input_tokens') } : {}), ...(r['output_tokens'] !== undefined ? { output_tokens: n('output_tokens') } : {}),
    ...(r['cached_input_tokens'] !== undefined ? { cached_input_tokens: n('cached_input_tokens') } : {}),
    ...(r['cache_write_tokens'] !== undefined ? { cache_write_tokens: n('cache_write_tokens') } : {}),
    ...(r['reasoning_tokens'] !== undefined ? { reasoning_tokens: n('reasoning_tokens') } : {}), ...(r['total_tokens'] !== undefined ? { total_tokens: n('total_tokens') } : {}),
    ...(r['cost_usd'] !== undefined ? { cost_usd: n('cost_usd') } : {}),
  };
}
export function parseSubRunRecord(v: unknown, f: string = 'SubRunRecord'): SubRunRead {
  const r = expectRecord(v, f), s = (k: string): string | null => expectNullableString(r[k], `${f}.${k}`);
  const n = (k: string): number | null => expectNullableNumber(r[k], `${f}.${k}`), tokens = r['tokens'];
  return {
    id: expectString(r['id'], `${f}.id`), invocation_id: expectString(r['invocation_id'], `${f}.invocation_id`), depth: expectNumber(r['depth'], `${f}.depth`),
    state: wordOf(SUB_RUN_STATES, r['state'], `${f}.state`), mode: wordOf(SUB_RUN_MODES, r['mode'], `${f}.mode`),
    started_at_utc_ms: expectNumber(r['started_at_utc_ms'], `${f}.started_at_utc_ms`), tokens_incomplete: expectBoolean(r['tokens_incomplete'], `${f}.tokens_incomplete`),
    ...(r['parent_sub_run_id'] !== undefined ? { parent_sub_run_id: s('parent_sub_run_id') } : {}), ...(r['cli_ref'] !== undefined ? { cli_ref: s('cli_ref') } : {}),
    ...(r['kind'] !== undefined ? { kind: s('kind') } : {}), ...(r['name'] !== undefined ? { name: s('name') } : {}),
    ...(r['library_item_id'] !== undefined ? { library_item_id: s('library_item_id') } : {}), ...(r['task'] !== undefined ? { task: s('task') } : {}),
    ...(r['prompt'] !== undefined ? { prompt: s('prompt') } : {}), ...(r['result'] !== undefined ? { result: s('result') } : {}),
    ...(r['ended_at_utc_ms'] !== undefined ? { ended_at_utc_ms: n('ended_at_utc_ms') } : {}), ...(r['model'] !== undefined ? { model: s('model') } : {}),
    ...(tokens !== undefined ? { tokens: tokens === null ? null : parseSubRunTokens(tokens, `${f}.tokens`) } : {}),
    ...(r['tool_calls'] !== undefined ? { tool_calls: n('tool_calls') } : {}),
  };
}
export function parseRunProcessRecord(v: unknown, f: string = 'RunProcessRecord'): RunProcessRead {
  const r = expectRecord(v, f), endedBy = r['ended_by'];
  return {
    pid: expectNumber(r['pid'], `${f}.pid`), kind: wordOf(PROCESS_KINDS, r['kind'], `${f}.kind`), command: expectString(r['command'], `${f}.command`),
    first_seen_utc_ms: expectNumber(r['first_seen_utc_ms'], `${f}.first_seen_utc_ms`), last_seen_utc_ms: expectNumber(r['last_seen_utc_ms'], `${f}.last_seen_utc_ms`),
    left_running: expectBoolean(r['left_running'], `${f}.left_running`),
    ...(r['parent_pid'] !== undefined ? { parent_pid: expectNullableNumber(r['parent_pid'], `${f}.parent_pid`) } : {}),
    ...(r['start_token'] !== undefined ? { start_token: expectNullableString(r['start_token'], `${f}.start_token`) } : {}),
    ...(endedBy !== undefined ? { ended_by: endedBy === null ? null : wordOf(PROCESS_ENDS, endedBy, `${f}.ended_by`) } : {}),
  };
}
function parseSubAgentUsage(v: unknown, f: string): SubAgentUsageRead {
  const r = expectRecord(v, f), tokens = r['tokens'];
  return {
    sub_agents: expectNumber(r['sub_agents'], `${f}.sub_agents`), reported: expectNumber(r['reported'], `${f}.reported`),
    accounting: wordOf(SUB_AGENT_TOKEN_ACCOUNTINGS, r['accounting'], `${f}.accounting`),
    ...(tokens !== undefined ? { tokens: tokens === null ? null : parseSubRunTokens(tokens, `${f}.tokens`) } : {}),
  };
}
export function parseInvocationInsideResponse(raw: unknown, f: string = 'InvocationInsideResponse'): InvocationInsideRead {
  const r = expectRecord(raw, f), usage = r['usage'];
  return {
    invocation_id: expectString(r['invocation_id'], `${f}.invocation_id`), recorded: expectBoolean(r['recorded'], `${f}.recorded`),
    cli_reports_sub_agents: expectBoolean(r['cli_reports_sub_agents'], `${f}.cli_reports_sub_agents`),
    started_while_off: expectBoolean(r['started_while_off'], `${f}.started_while_off`), processes_more: expectNumber(r['processes_more'], `${f}.processes_more`),
    ...(r['sub_runs'] !== undefined ? { sub_runs: expectArray(r['sub_runs'], `${f}.sub_runs`).map((x, i) => parseSubRunRecord(x, `${f}.sub_runs[${String(i)}]`)) } : {}),
    ...(usage !== undefined ? { usage: usage === null ? null : parseSubAgentUsage(usage, `${f}.usage`) } : {}),
    ...(r['consult_invocation_ids'] !== undefined ? { consult_invocation_ids: expectStringArray(r['consult_invocation_ids'], `${f}.consult_invocation_ids`) } : {}),
    ...(r['processes'] !== undefined ? { processes: expectArray(r['processes'], `${f}.processes`).map((x, i) => parseRunProcessRecord(x, `${f}.processes[${String(i)}]`)) } : {}),
  };
}
export function parseSubRunDetailResponse(raw: unknown, f: string = 'SubRunDetailResponse'): SubRunDetailRead {
  const r = expectRecord(raw, f);
  return {
    sub_run: parseSubRunRecord(r['sub_run'], `${f}.sub_run`),
    ...(r['prompt_blob'] !== undefined ? { prompt_blob: parseBlobRef(r['prompt_blob'], `${f}.prompt_blob`) } : {}),
    ...(r['result_blob'] !== undefined ? { result_blob: parseBlobRef(r['result_blob'], `${f}.result_blob`) } : {}),
    ...(r['tool_calls'] !== undefined ? { tool_calls: expectArray(r['tool_calls'], `${f}.tool_calls`).map((c, i) => parseLiveToolCall(c, `${f}.tool_calls[${String(i)}]`)) } : {}),
    ...(r['transcript'] !== undefined ? { transcript: expectNullableString(r['transcript'], `${f}.transcript`) } : {}),
    ...(r['transcript_blob'] !== undefined ? { transcript_blob: parseBlobRef(r['transcript_blob'], `${f}.transcript_blob`) } : {}),
  };
}
