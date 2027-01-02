import {
  KNOWN_AGENT_OVERRIDE_KEYS,
  extractLegacySwitchBooleans,
} from '@prometheon/contracts';
import type {
  AfterCadence,
  AgentNotRunnableReason,
  AgentOverride,
  AgentToolName,
  ApiErrorResponse,
  AssetHandle,
  Blake3Hash,
  BreakReason,
  CancelRunResponse,
  CodeLanguage,
  CodeNodeTestRunRequest,
  CodeNodeTestRunResponse,
  ComposedPromptPart,
  ComposedSystemPrompt,
  ConcurrencyConflictPayload,
  ContextMode,
  DashboardPinSource,
  DashboardValueKind,
  DataPredicate,
  EdgeInteraction,
  EdgeKind,
  BreakRule,
  FlowDefaultPinDef,
  FlowEdge,
  FlowRepeat,
  FlowInterfaceDef,
  FlowReturnDef,
  RepeatMode,
  FlowGateRole,
  FlowGraph,
  FlowGraphUiMeta,
  FlowId,
  FlowInputMediaKind,
  FlowNode,
  FlowNodeTurnTask,
  FlowNodeUiMeta,
  FlowOverviewResponse,
  FlowOverviewSubFlowSummary,
  FlowOverviewTurnSummary,
  FlowRoundDef,
  FlowSummary,
  FlowTalkLineDef,
  FlowTurnDef,
  FlowValue,
  GitSnapshot,
  HandoffMode,
  LogStream,
  LoopPolicy,
  NodeExecutionSnapshot,
  NodeId,
  NodeKind,
  NodePosition,
  NodeRunStatus,
  OutputKind,
  PortDataType,
  PortDirection,
  PortSpec,
  PromptPartOrigin,
  QuotaStatus,
  RouterBranchRule,
  RunDetailsResponse,
  RunEvent,
  RunId,
  RunResultBranch,
  RunStatus,
  RunSummary,
  SessionId,
  StartRunRequest,
  StartRunResponse,
  StepGateDef,
  QuestionAskingPolicy,
  StepInputDef,
  StepMode,
  StepSegment,
  StepSkipCondition,
  SessionGuardLimits,
  SubFlowFolderAccess,
  SubFlowGiven,
  SubFlowYolo,
  TalkDirection,
  TalkLineStepOverride,
  FieldValidationError,
  TokenUsage, ValidateFlowRequest, ValidateFlowResponse, ValidationDiagnostic, ValidationError, ValidationSeverity,
  YoloConfig,
} from '@prometheon/contracts';
import { readAssetKind } from '@prometheon/contracts';
import { createEventStreamClient } from './eventStreamClient';
import type { EventStreamClient, EventStreamListener, SessionStreamHandle } from './eventStreamClient';
import {
  parseCodeProgramDef,
  parseDataFieldDef,
  parseDataFieldType,
  parseFallbackEntry,
  parseGateKind,
  parseHarnessId,
  parseInvocationBudgets,
  parseJsonValue,
  parseLoopGuard,
  parseNullableEffortId,
  parsePluginOverrides,
  parseToolPermissions,
  toWebSocketBaseUrl,
} from './wireParsers';
import type { WebSocketConnectionState } from './wireParsers';
import {
  parseEtagRevision,
  tryParseApiErrorEnvelope,
  tryParseConcurrencyConflictPayload,
  archivedQuery,
  type ListArchivedOptions,
} from './wireHelpers';

export { parseFallbackEntry, parseGateKind, parsePluginOverrides } from './wireParsers';

export interface RunEventHandlers {
  readonly onEvent: (event: RunEvent, seq?: number) => void;
  /** Optional batched delivery for animation-frame-coalesced `NodeLogChunk` frames. */
  readonly onEventBatch?: ((events: readonly SequencedRunEventFrame[]) => void) | undefined;
  readonly onStateChange?: (state: WebSocketConnectionState) => void;
}

export interface SequencedRunEventFrame {
  readonly seq: number;
  readonly event: RunEvent;
}

export interface SaveFlowOptions {
  readonly ifMatchRevision?: number | undefined;
}

export type CreateFlowInput =
  | { readonly name: string; readonly description?: string }
  | FlowGraph;

export interface FlowApiClient {
  listFlows(opts?: ListArchivedOptions): Promise<FlowSummary[]>;
  getFlow(id: FlowId): Promise<FlowGraph>;
  createFlow?: ((input: CreateFlowInput) => Promise<FlowGraph>) | undefined;
  getFlowOverview?:
    | ((flowId: FlowId) => Promise<FlowOverviewResponse>)
    | undefined;
  saveFlow(graph: FlowGraph, options?: SaveFlowOptions): Promise<FlowGraph>;
  validateFlowDraft?: ((flowId: FlowId, graph?: FlowGraph) => Promise<ValidateFlowResponse>) | undefined;
  testRunCodeNode?:
    | ((
        flowId: FlowId,
        nodeId: NodeId,
        req?: CodeNodeTestRunRequest,
      ) => Promise<CodeNodeTestRunResponse>)
    | undefined;
  markCodeNodeReviewed?:
    | ((flowId: FlowId, nodeId: NodeId) => Promise<FlowGraph>)
    | undefined;
  startRun(flowId: FlowId, req?: StartRunRequest): Promise<StartRunResponse>;
  getRun(runId: RunId): Promise<RunDetailsResponse>;
  cancelRun(runId: RunId): Promise<CancelRunResponse>;
  assetUrl(hash: Blake3Hash): string;
  fetchAssetText(hash: Blake3Hash): Promise<string>;
  connectRunEvents(runId: RunId, handlers: RunEventHandlers): () => void;
  getFlowRevision?: ((id: FlowId) => number | null) | undefined;
  eventStreamClient?: (() => EventStreamClient) | undefined;
  openSessionStream?: ((sessionId: SessionId, listener: EventStreamListener) => SessionStreamHandle) | undefined;
  subscribeGlobalEvents?: ((listener: EventStreamListener) => () => void) | undefined;
  subscribeInvocationEvents?: ((invocationId: string, listener: EventStreamListener) => () => void) | undefined;
}

export interface FullFlowApiClient extends FlowApiClient {
  createFlow(input: CreateFlowInput): Promise<FlowGraph>;
  getFlowOverview(flowId: FlowId): Promise<FlowOverviewResponse>;
  validateFlowDraft(flowId: FlowId, graph?: FlowGraph): Promise<ValidateFlowResponse>;
  testRunCodeNode(
    flowId: FlowId,
    nodeId: NodeId,
    req?: CodeNodeTestRunRequest,
  ): Promise<CodeNodeTestRunResponse>;
  markCodeNodeReviewed(flowId: FlowId, nodeId: NodeId): Promise<FlowGraph>;
}

export class FlowApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly validationErrors: readonly ValidationError[];
  readonly detail: string;
  /** The field errors of a `{status, detail, fields}` body (e.g. a `DISCLAIMER_REQUIRED` refusal). */
  readonly fields: readonly FieldValidationError[];

  constructor(
    status: number,
    code: string,
    message: string,
    validationErrors: readonly ValidationError[] = [],
    fields: readonly FieldValidationError[] = [],
  ) {
    super(message);
    this.name = 'FlowApiError';
    this.status = status;
    this.code = code;
    this.validationErrors = validationErrors;
    this.detail = message;
    this.fields = fields;
  }
}

export class FlowConcurrencyConflictError extends FlowApiError {
  readonly conflict: ConcurrencyConflictPayload;
  constructor(conflict: ConcurrencyConflictPayload) { super(409, 'concurrency_conflict', conflict.summary, []); this.name = 'FlowConcurrencyConflictError'; this.conflict = conflict; }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function expectRecord(value: unknown, field: string): Record<string, unknown> {
  if (!isRecord(value)) {
    throw new Error(`Expected object for ${field}`);
  }
  return value;
}

function expectArray(value: unknown, field: string): unknown[] {
  if (!Array.isArray(value)) {
    throw new Error(`Expected array for ${field}`);
  }
  return value;
}

function expectString(value: unknown, field: string): string {
  if (typeof value !== 'string') {
    throw new Error(`Expected string for ${field}`);
  }
  return value;
}

function expectNumber(value: unknown, field: string): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    throw new Error(`Expected finite number for ${field}`);
  }
  return value;
}

function expectBoolean(value: unknown, field: string): boolean {
  if (typeof value !== 'boolean') {
    throw new Error(`Expected boolean for ${field}`);
  }
  return value;
}

function expectNullableString(value: unknown, field: string): string | null {
  if (value === undefined || value === null) {
    return null;
  }
  return expectString(value, field);
}

function expectNullableNumber(value: unknown, field: string): number | null {
  if (value === undefined || value === null) {
    return null;
  }
  return expectNumber(value, field);
}

function expectNullableBoolean(
  value: unknown,
  field: string,
): boolean | null {
  if (value === undefined || value === null) {
    return null;
  }
  return expectBoolean(value, field);
}

function expectStringArray(value: unknown, field: string): string[] {
  return expectArray(value, field).map((item, idx) =>
    expectString(item, `${field}[${String(idx)}]`),
  );
}

export function parseEdgeKind(value: unknown, field: string): EdgeKind {
  switch (value) {
    case 'Forward':
    case 'LoopBack':
      return value;
    default:
      throw new Error(`Invalid EdgeKind for ${field}`);
  }
}

function parseLogStream(value: unknown, field: string): LogStream {
  switch (value) {
    case 'Stdout':
    case 'Stderr':
    case 'System':
      return value;
    default:
      throw new Error(`Invalid LogStream for ${field}`);
  }
}

function parseNodeRunStatus(value: unknown, field: string): NodeRunStatus {
  switch (value) {
    case 'Pending':
    case 'Running':
    case 'Succeeded':
    case 'Skipped':
    case 'Failed':
    case 'Cancelled':
    case 'RolledBack':
      return value;
    default:
      throw new Error(`Invalid NodeRunStatus for ${field}`);
  }
}

function parsePortDataType(value: unknown, field: string): PortDataType {
  switch (value) {
    case 'Text':
    case 'Json':
    case 'Asset':
    case 'Workspace':
    case 'Any':
      return value;
    default:
      throw new Error(`Invalid PortDataType for ${field}`);
  }
}

function parsePortDirection(value: unknown, field: string): PortDirection {
  switch (value) {
    case 'Input':
    case 'Output':
      return value;
    default:
      throw new Error(`Invalid PortDirection for ${field}`);
  }
}

export function parseRunStatus(value: unknown, field: string): RunStatus {
  switch (value) {
    case 'Queued':
    case 'Running':
    case 'Succeeded':
    case 'Failed':
    case 'Cancelled':
    case 'Interrupted':
      return value;
    default:
      throw new Error(`Invalid RunStatus for ${field}`);
  }
}

function parseTokenUsage(value: unknown, field: string): TokenUsage {
  const rec = expectRecord(value, field);
  return {
    input_tokens: expectNumber(rec['input_tokens'], `${field}.input_tokens`),
    output_tokens: expectNumber(rec['output_tokens'], `${field}.output_tokens`),
  };
}

export function parseQuotaStatus(value: unknown, field: string): QuotaStatus {
  if (value === 'Healthy') {
    return 'Healthy';
  }
  const rec = expectRecord(value, field);
  if (Object.hasOwn(rec, 'Warning')) {
    const payload = expectRecord(rec['Warning'], `${field}.Warning`);
    return {
      Warning: {
        message: expectString(payload['message'], `${field}.Warning.message`),
      },
    };
  }
  if (Object.hasOwn(rec, 'Exhausted')) {
    const payload = expectRecord(rec['Exhausted'], `${field}.Exhausted`);
    return {
      Exhausted: {
        provider: expectString(payload['provider'], `${field}.Exhausted.provider`),
        reset_unix_ms: expectNullableNumber(
          payload['reset_unix_ms'],
          `${field}.Exhausted.reset_unix_ms`,
        ),
      },
    };
  }
  throw new Error(`Invalid QuotaStatus for ${field}`);
}

function parseBreakReason(value: unknown, field: string): BreakReason {
  if (
    value === 'MaxIterationsReached' ||
    value === 'TimeoutReached' ||
    value === 'LoopTokenBudgetReached' ||
    value === 'RunTokenBudgetReached'
  ) {
    return value;
  }
  const rec = expectRecord(value, field);
  if (Object.hasOwn(rec, 'DataConditionMet')) {
    const payload = expectRecord(
      rec['DataConditionMet'],
      `${field}.DataConditionMet`,
    );
    return {
      DataConditionMet: {
        predicate_index: expectNumber(
          payload['predicate_index'],
          `${field}.DataConditionMet.predicate_index`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'QuotaTriggered')) {
    const payload = expectRecord(rec['QuotaTriggered'], `${field}.QuotaTriggered`);
    return {
      QuotaTriggered: {
        status: parseQuotaStatus(
          payload['status'],
          `${field}.QuotaTriggered.status`,
        ),
      },
    };
  }
  throw new Error(`Invalid BreakReason for ${field}`);
}

export function parseAssetHandle(value: unknown, field: string): AssetHandle {
  const rec = expectRecord(value, field);
  return {
    hash: expectString(rec['hash'], `${field}.hash`),
    kind: readAssetKind(rec['kind']),
    mime: expectString(rec['mime'], `${field}.mime`),
    size_bytes: expectNumber(rec['size_bytes'], `${field}.size_bytes`),
    filename: expectString(rec['filename'], `${field}.filename`),
    producer_node: expectString(rec['producer_node'], `${field}.producer_node`),
  };
}

function parseGitSnapshot(value: unknown, field: string): GitSnapshot {
  const rec = expectRecord(value, field);
  return {
    repo_root: expectString(rec['repo_root'], `${field}.repo_root`),
    commit_sha: expectString(rec['commit_sha'], `${field}.commit_sha`),
    hidden_ref: expectString(rec['hidden_ref'], `${field}.hidden_ref`),
    diff_asset:
      rec['diff_asset'] === undefined || rec['diff_asset'] === null
        ? null
        : parseAssetHandle(rec['diff_asset'], `${field}.diff_asset`),
  };
}

const PROMPT_PART_ORIGINS: Readonly<Record<PromptPartOrigin, true>> = {
  AgentSystem: true,
  ProjectInstruction: true,
  ProjectFolders: true,
  SkillsAndRules: true,
  LibrarySkills: true,
  PinnedContext: true,
  PluginContext: true,
  PluginSkill: true,
  MainTemplate: true,
  HandoffBrief: true,
  CardContext: true,
  PeerQuestion: true,
  RuntimeFooter: true,
  ArtDirection: true,
  HandedInput: true,
};

function isPromptPartOrigin(value: unknown): value is PromptPartOrigin {
  return typeof value === 'string' && Object.hasOwn(PROMPT_PART_ORIGINS, value);
}

function parsePromptPartOrigin(value: unknown, field: string): PromptPartOrigin {
  if (isPromptPartOrigin(value)) {
    return value;
  }
  throw new Error(`Invalid PromptPartOrigin for ${field}`);
}

function parseComposedPromptPart(value: unknown, field: string): ComposedPromptPart {
  const rec = expectRecord(value, field);
  return {
    origin: parsePromptPartOrigin(rec['origin'], `${field}.origin`),
    source: expectNullableString(rec['source'], `${field}.source`),
    content: expectString(rec['content'], `${field}.content`),
  };
}

function parseComposedSystemPrompt(value: unknown, field: string): ComposedSystemPrompt {
  const rec = expectRecord(value, field);
  return {
    parts: expectArray(rec['parts'], `${field}.parts`).map((item, idx) =>
      parseComposedPromptPart(item, `${field}.parts[${String(idx)}]`),
    ),
    rendered: expectString(rec['rendered'], `${field}.rendered`),
  };
}

export function parseFlowValue(value: unknown, field: string): FlowValue {
  if (value === 'Skip') {
    return 'Skip';
  }
  const rec = expectRecord(value, field);
  if (Object.hasOwn(rec, 'Text')) {
    return { Text: expectString(rec['Text'], `${field}.Text`) };
  }
  if (Object.hasOwn(rec, 'Json')) {
    return { Json: parseJsonValue(rec['Json'], `${field}.Json`) };
  }
  if (Object.hasOwn(rec, 'Asset')) {
    return { Asset: parseAssetHandle(rec['Asset'], `${field}.Asset`) };
  }
  if (Object.hasOwn(rec, 'Workspace')) {
    return { Workspace: parseGitSnapshot(rec['Workspace'], `${field}.Workspace`) };
  }
  throw new Error(`Invalid FlowValue for ${field}`);
}

function parseDataPredicate(value: unknown, field: string): DataPredicate {
  const rec = expectRecord(value, field);
  if (Object.hasOwn(rec, 'Equals')) {
    const payload = expectRecord(rec['Equals'], `${field}.Equals`);
    return {
      Equals: {
        port: expectString(payload['port'], `${field}.Equals.port`),
        expected: parseJsonValue(payload['expected'], `${field}.Equals.expected`),
      },
    };
  }
  if (Object.hasOwn(rec, 'JsonPointerTruthy')) {
    const payload = expectRecord(
      rec['JsonPointerTruthy'],
      `${field}.JsonPointerTruthy`,
    );
    return {
      JsonPointerTruthy: {
        port: expectString(payload['port'], `${field}.JsonPointerTruthy.port`),
        pointer: expectString(
          payload['pointer'],
          `${field}.JsonPointerTruthy.pointer`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'NumberAtLeast')) {
    const payload = expectRecord(rec['NumberAtLeast'], `${field}.NumberAtLeast`);
    return {
      NumberAtLeast: {
        port: expectString(payload['port'], `${field}.NumberAtLeast.port`),
        pointer: expectString(
          payload['pointer'],
          `${field}.NumberAtLeast.pointer`,
        ),
        min: expectNumber(payload['min'], `${field}.NumberAtLeast.min`),
      },
    };
  }
  throw new Error(`Invalid DataPredicate for ${field}`);
}

export function parseLoopPolicy(value: unknown, field: string): LoopPolicy {
  const rec = expectRecord(value, field);
  return {
    max_iterations: expectNumber(rec['max_iterations'], `${field}.max_iterations`),
    max_duration_ms: expectNullableNumber(
      rec['max_duration_ms'],
      `${field}.max_duration_ms`,
    ),
    max_loop_tokens: expectNullableNumber(
      rec['max_loop_tokens'],
      `${field}.max_loop_tokens`,
    ),
    max_run_tokens: expectNullableNumber(
      rec['max_run_tokens'],
      `${field}.max_run_tokens`,
    ),
    break_on_quota_warning: expectBoolean(
      rec['break_on_quota_warning'],
      `${field}.break_on_quota_warning`,
    ),
    until_data: expectArray(rec['until_data'], `${field}.until_data`).map(
      (item, idx) =>
        parseDataPredicate(item, `${field}.until_data[${String(idx)}]`),
    ),
    ...(rec['exit_when'] !== undefined
      ? {
          exit_when: expectNullableString(rec['exit_when'], `${field}.exit_when`),
        }
      : {}),
  };
}

function parseNullableContextMode(
  value: unknown,
  field: string,
): ContextMode | null {
  if (value === undefined || value === null) {
    return null;
  }
  if (typeof value !== 'string') {
    throw new Error(`Invalid ContextMode for ${field}`);
  }
  switch (value) {
    case 'fresh':
    case 'resume':
      return value;
    default:
      throw new Error(`Invalid ContextMode for ${field}`);
  }
}

export function parseAgentOverride(value: unknown, field: string): AgentOverride {
  const rec = expectRecord(value, field);
  const out: AgentOverride = {};
  const nullableStrings = (raw: unknown, at: string): string[] | null => (raw === null ? null : expectStringArray(raw, at));
  if (rec['provider'] !== undefined) out.provider = rec['provider'] === null ? null : parseHarnessId(rec['provider'], `${field}.provider`);
  if (rec['model'] !== undefined) out.model = expectNullableString(rec['model'], `${field}.model`);
  if (rec['temperature'] !== undefined) out.temperature = expectNullableNumber(rec['temperature'], `${field}.temperature`);
  if (rec['sub_agents'] !== undefined) out.sub_agents = expectNullableBoolean(rec['sub_agents'], `${field}.sub_agents`);
  if (rec['multi_agent'] !== undefined) out.multi_agent = expectNullableBoolean(rec['multi_agent'], `${field}.multi_agent`);
  if (rec['items_added'] !== undefined) out.items_added = nullableStrings(rec['items_added'], `${field}.items_added`);
  if (rec['items_removed'] !== undefined) out.items_removed = nullableStrings(rec['items_removed'], `${field}.items_removed`);
  if (rec['fallbacks'] !== undefined) {
    out.fallbacks = rec['fallbacks'] === null ? null
      : expectArray(rec['fallbacks'], `${field}.fallbacks`).map((item, idx) => parseFallbackEntry(item, `${field}.fallbacks[${String(idx)}]`));
  }
  if (rec['fallback_when_judging'] !== undefined) out.fallback_when_judging = expectNullableBoolean(rec['fallback_when_judging'], `${field}.fallback_when_judging`);
  if (rec['plugins'] !== undefined) out.plugins = parsePluginOverrides(rec['plugins'], `${field}.plugins`);
  if (rec['effort'] !== undefined) out.effort = parseNullableEffortId(rec['effort'], `${field}.effort`);
  if (rec['system_prompt'] !== undefined) out.system_prompt = expectNullableString(rec['system_prompt'], `${field}.system_prompt`);
  if (rec['main_prompt'] !== undefined) out.main_prompt = expectNullableString(rec['main_prompt'], `${field}.main_prompt`);
  if (rec['tools'] !== undefined) out.tools = rec['tools'] === null ? null : parseToolPermissions(rec['tools'], `${field}.tools`);
  if (rec['budgets'] !== undefined) out.budgets = rec['budgets'] === null ? null : parseInvocationBudgets(rec['budgets'], `${field}.budgets`);
  if (rec['fallback_models'] !== undefined) out.fallback_models = rec['fallback_models'] === null ? null : expectStringArray(rec['fallback_models'], `${field}.fallback_models`);
  if (rec['context_mode'] !== undefined) out.context_mode = parseNullableContextMode(rec['context_mode'], `${field}.context_mode`);
  if (rec['env_names'] !== undefined) out.env_names = rec['env_names'] === null ? null : expectStringArray(rec['env_names'], `${field}.env_names`);
  if (rec['enabled'] !== undefined) out.enabled = expectNullableBoolean(rec['enabled'], `${field}.enabled`);
  if (rec['asset_output_path'] !== undefined) out.asset_output_path = expectNullableString(rec['asset_output_path'], `${field}.asset_output_path`);
  const legacySwitches = extractLegacySwitchBooleans(rec, KNOWN_AGENT_OVERRIDE_KEYS);
  if (Object.keys(legacySwitches).length > 0) {
    Object.assign(out, legacySwitches);
  }
  return out;
}

export function parseNodeKind(value: unknown, field: string): NodeKind {
  const rec = expectRecord(value, field);
  if (Object.hasOwn(rec, 'Start')) {
    return { Start: {} };
  }
  if (Object.hasOwn(rec, 'End')) {
    return { End: {} };
  }
  if (Object.hasOwn(rec, 'Input')) {
    const payload = expectRecord(rec['Input'], `${field}.Input`);
    return {
      Input: {
        value: parseFlowValue(payload['value'], `${field}.Input.value`),
      },
    };
  }
  if (Object.hasOwn(rec, 'Agent')) {
    const payload = expectRecord(rec['Agent'], `${field}.Agent`);
    return {
      Agent: {
        agent_id: expectNullableString(
          payload['agent_id'],
          `${field}.Agent.agent_id`,
        ),
        overrides:
          payload['overrides'] === undefined || payload['overrides'] === null
            ? null
            : parseAgentOverride(payload['overrides'], `${field}.Agent.overrides`),
        output_globs:
          payload['output_globs'] === undefined || payload['output_globs'] === null
            ? []
            : expectStringArray(
                payload['output_globs'],
                `${field}.Agent.output_globs`,
              ),
        required_output: parseNullableOutputKindForNode(
          payload['required_output'],
          `${field}.Agent.required_output`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'Code')) {
    const payload = expectRecord(rec['Code'], `${field}.Code`);
    const lang = payload['language'];
    if (lang !== 'Python' && lang !== 'Shell') {
      throw new Error(`Invalid CodeLanguage for ${field}.Code.language`);
    }
    const language: CodeLanguage = lang;
    const outputKind = parseNullableOutputKindForNode(
      payload['output_kind'],
      `${field}.Code.output_kind`,
    );
    if (outputKind === null) {
      throw new Error(`Expected OutputKind for ${field}.Code.output_kind`);
    }
    const writesCode = expectNullableBoolean(
      payload['writes_code'],
      `${field}.Code.writes_code`,
    );
    const timeoutSecs = expectNullableNumber(
      payload['timeout_secs'],
      `${field}.Code.timeout_secs`,
    );
    const reviewed = expectNullableBoolean(
      payload['reviewed'],
      `${field}.Code.reviewed`,
    );
    return {
      Code: {
        language,
        script: expectString(payload['script'], `${field}.Code.script`),
        output_kind: outputKind,
        ...(writesCode !== null ? { writes_code: writesCode } : {}),
        ...(timeoutSecs !== null ? { timeout_secs: timeoutSecs } : {}),
        ...(payload['env_names'] !== undefined && payload['env_names'] !== null
          ? { env_names: expectStringArray(payload['env_names'], `${field}.Code.env_names`) }
          : {}),
        ...(reviewed !== null ? { reviewed } : {}),
        ...(payload['data_fields'] !== undefined && payload['data_fields'] !== null
          ? { data_fields: expectArray(payload['data_fields'], `${field}.Code.data_fields`).map((item, idx) => parseDataFieldDef(item, `${field}.Code.data_fields[${String(idx)}]`)) }
          : {}),
        ...(payload['program'] !== undefined && payload['program'] !== null
          ? { program: parseCodeProgramDef(payload['program'], `${field}.Code.program`) }
          : {}),
      },
    };
  }
  if (Object.hasOwn(rec, 'Harness')) {
    const payload = expectRecord(rec['Harness'], `${field}.Harness`);
    const agentId = expectNullableString(
      payload['agent_id'],
      `${field}.Harness.agent_id`,
    );
    const at = `${field}.Harness`;
    const present = (raw: unknown): boolean => raw !== undefined && raw !== null;
    // `env` is dropped on purpose: `EnvChanges.set` can hold values, the UI never shows them and
    // no path writes a bound node back, so the UI holds no secret it does not need.
    return {
      Harness: {
        cli_bin: expectString(payload['cli_bin'], `${field}.Harness.cli_bin`),
        args_template: expectStringArray(
          payload['args_template'],
          `${field}.Harness.args_template`,
        ),
        prompt_template: expectString(
          payload['prompt_template'],
          `${field}.Harness.prompt_template`,
        ),
        output_globs: expectStringArray(
          payload['output_globs'],
          `${field}.Harness.output_globs`,
        ),
        ...(agentId !== null ? { agent_id: agentId } : {}),
        ...(present(payload['harness_id']) ? { harness_id: parseHarnessId(payload['harness_id'], `${at}.harness_id`) } : {}),
        ...(present(payload['scratch_files'])
          ? {
              scratch_files: expectArray(payload['scratch_files'], `${at}.scratch_files`).map((item, idx) => {
                const file = expectRecord(item, `${at}.scratch_files[${String(idx)}]`);
                return {
                  relative_path: expectString(file['relative_path'], `${at}.scratch_files[${String(idx)}].relative_path`),
                  contents: expectString(file['contents'], `${at}.scratch_files[${String(idx)}].contents`),
                };
              }),
            }
          : {}),
        ...(present(payload['stdin']) ? { stdin: expectString(payload['stdin'], `${at}.stdin`) } : {}),
        ...(present(payload['static_vars'])
          ? {
              static_vars: Object.fromEntries(
                Object.entries(expectRecord(payload['static_vars'], `${at}.static_vars`)).map(([k, v]) => [
                  k,
                  expectString(v, `${at}.static_vars.${k}`),
                ]),
              ),
            }
          : {}),
      },
    };
  }
  if (Object.hasOwn(rec, 'LoopController')) {
    const payload = expectRecord(rec['LoopController'], `${field}.LoopController`);
    return {
      LoopController: {
        policy: parseLoopPolicy(payload['policy'], `${field}.LoopController.policy`),
      },
    };
  }
  if (Object.hasOwn(rec, 'Router')) {
    const payload = expectRecord(rec['Router'], `${field}.Router`);
    const routeField = expectNullableString(
      payload['route_field'],
      `${field}.Router.route_field`,
    );
    const routes: RouterBranchRule[] =
      payload['routes'] === undefined || payload['routes'] === null
        ? []
        : expectArray(payload['routes'], `${field}.Router.routes`).map(
            (item, idx) =>
              parseRouterBranchRule(item, `${field}.Router.routes[${String(idx)}]`),
          );
    return {
      Router: {
        ...(routeField !== null ? { route_field: routeField } : {}),
        routes,
      },
    };
  }
  if (Object.hasOwn(rec, 'SubFlow')) {
    const at = `${field}.SubFlow`;
    return { SubFlow: parseSubFlowFields(expectRecord(rec['SubFlow'], at), at) };
  }
  throw new Error(`Invalid NodeKind for ${field}`);
}

/** The fields of a flow step (`NodeKind.SubFlow`), which `FlowSubFlowBindingDef` repeats. */
export type SubFlowFields = Extract<NodeKind, { SubFlow: unknown }>['SubFlow'];

function parseSubFlowGiven(value: unknown, field: string): SubFlowGiven {
  const rec = expectRecord(value, field);
  const raw = expectRecord(rec['value'], `${field}.value`);
  const from = raw['from'];
  const name = expectString(rec['name'], `${field}.name`);
  if (from === 'context') return { name, value: { from, source: expectString(raw['source'], `${field}.value.source`) } };
  if (from === 'text') return { name, value: { from, text: expectString(raw['text'], `${field}.value.text`) } };
  throw new Error(`Invalid SubFlowGivenValue for ${field}.value`);
}

function parseSubFlowFolderAccess(value: unknown, field: string): SubFlowFolderAccess {
  const rec = expectRecord(value, field);
  const access = rec['access'];
  if (access !== 'ReadWrite' && access !== 'ReadOnly') throw new Error(`Invalid FolderAccessMode for ${field}.access`);
  return { folder_id: expectString(rec['folder_id'], `${field}.folder_id`), access };
}

function parseSubFlowYolo(value: unknown, field: string): SubFlowYolo {
  if (value === 'AsSession' || value === 'On' || value === 'Off') return value;
  throw new Error(`Invalid SubFlowYolo for ${field}`);
}

function parseSessionGuardLimits(value: unknown, field: string): SessionGuardLimits {
  const rec = expectRecord(value, field);
  const out: SessionGuardLimits = {};
  for (const key of ['max_rounds', 'max_duration_ms', 'max_tokens', 'stall_warn_minutes', 'stall_stop_minutes'] as const) {
    const raw = rec[key];
    if (raw !== undefined && raw !== null) out[key] = expectNumber(raw, `${field}.${key}`);
  }
  if (rec['loop_guard'] !== undefined && rec['loop_guard'] !== null) out.loop_guard = parseLoopGuard(rec['loop_guard'], `${field}.loop_guard`);
  return out;
}

/** Reads the fields of a flow step from `rec`, a `SubFlow` node kind or a `subflow_nodes` entry. */
export function parseSubFlowFields(rec: Record<string, unknown>, field: string): SubFlowFields {
  const has = (key: string): boolean => rec[key] !== undefined && rec[key] !== null;
  const list = <T>(key: string, parse: (item: unknown, at: string) => T): T[] =>
    expectArray(rec[key], `${field}.${key}`).map((item, idx) => parse(item, `${field}.${key}[${String(idx)}]`));
  const outputKind = parseNullableOutputKindForNode(rec['output_kind'], `${field}.output_kind`);
  if (outputKind === null) throw new Error(`Missing OutputKind for ${field}.output_kind`);
  return {
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    ...(has('pinned_version') ? { pinned_version: expectWholeNumber(rec['pinned_version'], `${field}.pinned_version`, 1) } : {}),
    output_kind: outputKind,
    ...(has('input_template') ? { input_template: expectString(rec['input_template'], `${field}.input_template`) } : {}),
    ...(has('given_bindings') ? { given_bindings: list('given_bindings', parseSubFlowGiven) } : {}),
    ...(has('folder_access') ? { folder_access: list('folder_access', parseSubFlowFolderAccess) } : {}),
    ...(has('yolo') ? { yolo: parseSubFlowYolo(rec['yolo'], `${field}.yolo`) } : {}),
    ...(has('limits') ? { limits: parseSessionGuardLimits(rec['limits'], `${field}.limits`) } : {}),
    ...(has('skip_spec_if_card_is_spec')
      ? { skip_spec_if_card_is_spec: expectBoolean(rec['skip_spec_if_card_is_spec'], `${field}.skip_spec_if_card_is_spec`) }
      : {}),
  };
}

export function parseRouterBranchRule(
  value: unknown,
  field: string,
): RouterBranchRule {
  const rec = expectRecord(value, field);
  const label = expectNullableString(rec['label'], `${field}.label`);
  const when = expectNullableString(rec['when'], `${field}.when`);
  const targetPort = expectNullableString(
    rec['target_port'],
    `${field}.target_port`,
  );
  return {
    id: expectString(rec['id'], `${field}.id`),
    ...(label !== null ? { label } : {}),
    ...(when !== null ? { when } : {}),
    is_default: expectBoolean(rec['is_default'], `${field}.is_default`),
    ...(targetPort !== null ? { target_port: targetPort } : {}),
  };
}

function parsePortSpec(value: unknown, field: string): PortSpec {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    label: expectString(rec['label'], `${field}.label`),
    data_type: parsePortDataType(rec['data_type'], `${field}.data_type`),
    required: expectBoolean(rec['required'], `${field}.required`),
    is_loop_feedback: expectBoolean(
      rec['is_loop_feedback'],
      `${field}.is_loop_feedback`,
    ),
  };
}

export function parseNodePosition(value: unknown, field: string): NodePosition {
  const rec = expectRecord(value, field);
  return {
    x: expectNumber(rec['x'], `${field}.x`),
    y: expectNumber(rec['y'], `${field}.y`),
  };
}

function parseNullableOutputKindForNode(
  value: unknown,
  field: string,
): OutputKind | null {
  if (value === undefined || value === null) {
    return null;
  }
  if (typeof value !== 'string') {
    throw new Error(`Invalid OutputKind for ${field}`);
  }
  switch (value) {
    case 'Any':
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Verdict':
    case 'Asset':
    case 'Cards':
      return value;
    default:
      throw new Error(`Invalid OutputKind for ${field}`);
  }
}

export function parseFlowInputMediaKind(
  value: unknown,
  field: string,
): FlowInputMediaKind {
  if (typeof value !== 'string') {
    throw new Error(`Invalid FlowInputMediaKind for ${field}`);
  }
  switch (value) {
    case 'Workspace':
    case 'Text':
    case 'Code':
    case 'Image':
    case 'Video':
      return value;
    default:
      throw new Error(`Invalid FlowInputMediaKind for ${field}`);
  }
}

function parseNullableFlowInputMediaKind(
  value: unknown,
  field: string,
): FlowInputMediaKind | null {
  if (value === undefined || value === null) {
    return null;
  }
  return parseFlowInputMediaKind(value, field);
}

export function parseNullableFlowGateRole(
  value: unknown,
  field: string,
): FlowGateRole | null {
  if (value === undefined || value === null) {
    return null;
  }
  if (typeof value !== 'string') {
    throw new Error(`Invalid FlowGateRole for ${field}`);
  }
  switch (value) {
    case 'AutoDecision':
    case 'LoopRouter':
    case 'HumanReview':
      return value;
    default:
      throw new Error(`Invalid FlowGateRole for ${field}`);
  }
}

const HANDOFF_MODES = {
  brief: true,
  pass_through: true,
  full: true,
  summary: true,
  workspace_only: true,
  data_only: true,
} as const satisfies Record<HandoffMode, true>;

function isHandoffMode(value: string): value is HandoffMode {
  return Object.hasOwn(HANDOFF_MODES, value);
}

export function parseHandoffMode(value: unknown, field: string): HandoffMode {
  if (typeof value === 'string' && isHandoffMode(value)) return value;
  throw new Error(`Invalid HandoffMode for ${field}`);
}

const TALK_DIRECTIONS = {
  one_way: true,
  two_way: true,
  reverse: true,
} as const satisfies Record<TalkDirection, true>;

function isTalkDirection(value: string): value is TalkDirection {
  return Object.hasOwn(TALK_DIRECTIONS, value);
}

export function parseTalkDirection(value: unknown, field: string): TalkDirection {
  if (typeof value === 'string' && isTalkDirection(value)) return value;
  throw new Error(`Invalid TalkDirection for ${field}`);
}

export function parseYoloConfig(value: unknown, field: string): YoloConfig {
  const rec = expectRecord(value, field);
  const gates = rec['auto_resolve_gates'];
  return {
    ...(gates !== undefined
      ? { auto_resolve_gates: gates === null ? null : expectArray(gates, `${field}.auto_resolve_gates`).map((g, i) => parseGateKind(g, `${field}.auto_resolve_gates[${String(i)}]`)) }
      : {}),
    ...(rec['auto_answer_questions'] !== undefined ? { auto_answer_questions: expectNullableBoolean(rec['auto_answer_questions'], `${field}.auto_answer_questions`) } : {}),
  };
}

export function parseStepGateDef(value: unknown, field: string): StepGateDef {
  const rec = expectRecord(value, field);
  return {
    kind: parseGateKind(rec['kind'], `${field}.kind`),
    ...(rec['prompt'] !== undefined ? { prompt: expectNullableString(rec['prompt'], `${field}.prompt`) } : {}),
  };
}

/** Reads one entry of a step's `inputs`: how much the step takes of one value in its reach. */
export function parseStepInputDef(value: unknown, field: string): StepInputDef {
  const rec = expectRecord(value, field);
  const source = expectString(rec['source'], `${field}.source`);
  switch (rec['mode']) {
    case 'whole':
    case 'none':
      return { mode: rec['mode'], source };
    case 'selected_fields':
      return { mode: 'selected_fields', source, fields: expectStringArray(rec['fields'], `${field}.fields`) };
    default:
      throw new Error(`Invalid mode for ${field}`);
  }
}

export function parseFlowTalkLineDef(value: unknown, field: string): FlowTalkLineDef {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    from_node: expectString(rec['from_node'], `${field}.from_node`),
    to_node: expectString(rec['to_node'], `${field}.to_node`),
    ...(rec['direction'] !== undefined
      ? { direction: rec['direction'] === null ? null : parseTalkDirection(rec['direction'], `${field}.direction`) }
      : {}),
    ...(rec['turn_id'] !== undefined ? { turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`) } : {}),
    ...(rec['enabled'] !== undefined ? { enabled: expectNullableBoolean(rec['enabled'], `${field}.enabled`) } : {}),
    ...(rec['max_messages'] !== undefined ? { max_messages: expectNullableNumber(rec['max_messages'], `${field}.max_messages`) } : {}),
    ...(rec['purpose'] !== undefined ? { purpose: expectNullableString(rec['purpose'], `${field}.purpose`) } : {}),
    ...(rec['step_overrides'] !== undefined
      ? {
          step_overrides:
            rec['step_overrides'] === null
              ? null
              : expectArray(rec['step_overrides'], `${field}.step_overrides`).map((item, idx) =>
                  parseTalkLineStepOverride(item, `${field}.step_overrides[${String(idx)}]`),
                ),
        }
      : {}),
  };
}

function parseTalkLineStepOverride(value: unknown, field: string): TalkLineStepOverride {
  const rec = expectRecord(value, field);
  return {
    turn_id: expectString(rec['turn_id'], `${field}.turn_id`),
    ...(rec['enabled'] !== undefined ? { enabled: expectNullableBoolean(rec['enabled'], `${field}.enabled`) } : {}),
    ...(rec['max_messages'] !== undefined ? { max_messages: expectNullableNumber(rec['max_messages'], `${field}.max_messages`) } : {}),
  };
}

export function parseFlowNodeTurnTask(value: unknown, field: string): FlowNodeTurnTask {
  const rec = expectRecord(value, field);
  return {
    turn_id: expectString(rec['turn_id'], `${field}.turn_id`),
    ...(rec['task_prompt'] !== undefined ? { task_prompt: expectNullableString(rec['task_prompt'], `${field}.task_prompt`) } : {}),
    ...(rec['output_kind'] !== undefined ? { output_kind: parseNullableOutputKindForNode(rec['output_kind'], `${field}.output_kind`) } : {}),
    ...(rec['position'] !== undefined ? { position: rec['position'] === null ? null : parseNodePosition(rec['position'], `${field}.position`) } : {}),
    ...(rec['parent_loop_id'] !== undefined ? { parent_loop_id: expectNullableString(rec['parent_loop_id'], `${field}.parent_loop_id`) } : {}),
  };
}

function parseFlowNodeUiMeta(value: unknown, field: string): FlowNodeUiMeta {
  const rec = expectRecord(value, field);
  return {
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    round_id: expectNullableString(rec['round_id'], `${field}.round_id`),
    parent_loop_id: expectNullableString(rec['parent_loop_id'], `${field}.parent_loop_id`),
    gate_role: parseNullableFlowGateRole(rec['gate_role'], `${field}.gate_role`),
    consult_agent_names:
      rec['consult_agent_names'] === undefined || rec['consult_agent_names'] === null
        ? null
        : expectStringArray(rec['consult_agent_names'], `${field}.consult_agent_names`),
    input_media_kind: parseNullableFlowInputMediaKind(rec['input_media_kind'], `${field}.input_media_kind`),
    loop_member_ids:
      rec['loop_member_ids'] === undefined || rec['loop_member_ids'] === null
        ? null
        : expectStringArray(rec['loop_member_ids'], `${field}.loop_member_ids`),
    ...(rec['override_patch'] !== undefined
      ? { override_patch: rec['override_patch'] === null ? null : parseAgentOverride(rec['override_patch'], `${field}.override_patch`) }
      : {}),
    ...(rec['enabled'] !== undefined ? { enabled: expectNullableBoolean(rec['enabled'], `${field}.enabled`) } : {}),
    ...(rec['turn_tasks'] !== undefined
      ? {
          turn_tasks:
            rec['turn_tasks'] === null
              ? null
              : expectArray(rec['turn_tasks'], `${field}.turn_tasks`).map((item, idx) =>
                  parseFlowNodeTurnTask(item, `${field}.turn_tasks[${String(idx)}]`),
                ),
        }
      : {}),
    ...(rec['owned_paths'] !== undefined
      ? { owned_paths: rec['owned_paths'] === null ? null : expectStringArray(rec['owned_paths'], `${field}.owned_paths`) }
      : {}),
    ...(rec['stops_yolo'] !== undefined
      ? { stops_yolo: expectNullableBoolean(rec['stops_yolo'], `${field}.stops_yolo`) }
      : {}),
  };
}

export function parseEdgeInteraction(
  value: unknown,
  field: string,
): EdgeInteraction {
  if (typeof value !== 'string') {
    throw new Error(`Invalid EdgeInteraction for ${field}`);
  }
  switch (value) {
    case 'OutputHandoff':
    case 'Conversation':
    case 'NextRound':
      return value;
    default:
      throw new Error(`Invalid EdgeInteraction for ${field}`);
  }
}

function parseNullableEdgeInteraction(
  value: unknown,
  field: string,
): EdgeInteraction | null {
  if (value === undefined || value === null) {
    return null;
  }
  return parseEdgeInteraction(value, field);
}

export function parseFlowRoundDef(value: unknown, field: string): FlowRoundDef {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    order_index: expectNumber(rec['order_index'], `${field}.order_index`),
    short_label: expectString(rec['short_label'], `${field}.short_label`),
    title: expectString(rec['title'], `${field}.title`),
    turn_ids: expectStringArray(rec['turn_ids'], `${field}.turn_ids`),
    auto_advance: expectBoolean(rec['auto_advance'], `${field}.auto_advance`),
  };
}

function parseProtectedDocuments(value: unknown, field: string): string[] {
  if (!Array.isArray(value)) throw new Error(`${field} must be a list of paths`);
  return expectStringArray(value, field).map((path) => path.trim());
}

export function parseFlowTurnDef(value: unknown, field: string): FlowTurnDef {
  const rec = expectRecord(value, field);
  const rawConversationTurns = expectNullableNumber(rec['conversation_turns'], `${field}.conversation_turns`);
  if (rawConversationTurns !== null && (!Number.isInteger(rawConversationTurns) || rawConversationTurns < 1)) {
    throw new Error(`Invalid conversation_turns for ${field}`);
  }
  return {
    id: expectString(rec['id'], `${field}.id`),
    order_index: expectNumber(rec['order_index'], `${field}.order_index`),
    title: expectString(rec['title'], `${field}.title`),
    description: expectString(rec['description'], `${field}.description`),
    output_name: expectNullableString(rec['output_name'], `${field}.output_name`),
    output_kind: parseNullableOutputKindForNode(rec['output_kind'], `${field}.output_kind`),
    conversation_turns: rawConversationTurns,
    ...(rec['gate'] !== undefined ? { gate: rec['gate'] === null ? null : parseStepGateDef(rec['gate'], `${field}.gate`) } : {}),
    ...(rec['wait_for_me'] !== undefined ? { wait_for_me: expectNullableBoolean(rec['wait_for_me'], `${field}.wait_for_me`) } : {}),
    ...(rec['inputs'] !== undefined
      ? { inputs: rec['inputs'] === null ? null : expectArray(rec['inputs'], `${field}.inputs`).map((item, idx) => parseStepInputDef(item, `${field}.inputs[${String(idx)}]`)) }
      : {}),
    ...(rec['allow_subflow'] !== undefined ? { allow_subflow: expectNullableBoolean(rec['allow_subflow'], `${field}.allow_subflow`) } : {}),
    ...(rec['requires'] !== undefined ? { requires: rec['requires'] === null ? null : expectStringArray(rec['requires'], `${field}.requires`) } : {}),
    ...(rec['optional'] !== undefined ? { optional: expectNullableBoolean(rec['optional'], `${field}.optional`) } : {}),
    ...(rec['parallel_fan_out'] !== undefined ? { parallel_fan_out: expectNullableBoolean(rec['parallel_fan_out'], `${field}.parallel_fan_out`) } : {}),
    ...(rec['conversations_allowed'] !== undefined
      ? { conversations_allowed: expectNullableBoolean(rec['conversations_allowed'], `${field}.conversations_allowed`) }
      : {}),
    ...(rec['app_tools'] !== undefined
      ? { app_tools: rec['app_tools'] === null ? null : expectStringArray(rec['app_tools'], `${field}.app_tools`).map((t) => parseAgentToolName(t, `${field}.app_tools`)) }
      : {}),
    ...(rec['skippable_when'] !== undefined ? { skippable_when: parseStepSkipCondition(rec['skippable_when'], `${field}.skippable_when`) } : {}),
    ...(rec['step_mode'] !== undefined ? { step_mode: parseStepMode(rec['step_mode'], `${field}.step_mode`) } : {}),
    ...(rec['prerequisite_outputs'] !== undefined
      ? { prerequisite_outputs: rec['prerequisite_outputs'] === null ? null : expectStringArray(rec['prerequisite_outputs'], `${field}.prerequisite_outputs`) }
      : {}),
    ...(rec['max_parallel_cards'] !== undefined ? { max_parallel_cards: expectNullableNumber(rec['max_parallel_cards'], `${field}.max_parallel_cards`) } : {}),
    ...(rec['check_by'] !== undefined ? { check_by: expectNullableString(rec['check_by'], `${field}.check_by`) } : {}),
    ...(rec['max_check_retries'] !== undefined ? { max_check_retries: expectNullableNumber(rec['max_check_retries'], `${field}.max_check_retries`) } : {}),
    ...(rec['protected_documents'] !== undefined
      ? { protected_documents: rec['protected_documents'] === null ? null : parseProtectedDocuments(rec['protected_documents'], `${field}.protected_documents`) }
      : {}),
    ...(rec['forbid_protected_doc_edits'] !== undefined
      ? { forbid_protected_doc_edits: expectNullableBoolean(rec['forbid_protected_doc_edits'], `${field}.forbid_protected_doc_edits`) }
      : {}),
    ...(rec['allow_off_round_consults'] !== undefined
      ? { allow_off_round_consults: expectNullableBoolean(rec['allow_off_round_consults'], `${field}.allow_off_round_consults`) }
      : {}),
    ...(rec['question_policy'] !== undefined ? { question_policy: parseQuestionAskingPolicy(rec['question_policy'], `${field}.question_policy`) } : {}),
    ...(rec['segment'] !== undefined ? { segment: parseStepSegment(rec['segment'], `${field}.segment`) } : {}),
    ...(rec['after_cadence'] !== undefined ? { after_cadence: parseAfterCadence(rec['after_cadence'], `${field}.after_cadence`) } : {}),
  };
}

/** Where a step stands against the card rounds (`segment`). */
function parseStepSegment(value: unknown, field: string): StepSegment | null {
  const raw = expectNullableString(value, field);
  if (raw === null || raw === 'before' || raw === 'main' || raw === 'after') return raw;
  throw new Error(`Invalid ${field}: ${raw}`);
}

/** When an after step runs (`after_cadence`). */
function parseAfterCadence(value: unknown, field: string): AfterCadence | null {
  const raw = expectNullableString(value, field);
  if (raw === null || raw === 'each_round' || raw === 'session_end') return raw;
  throw new Error(`Invalid ${field}: ${raw}`);
}

/** Whether a flow's or a step's agents may ask the person (`question_policy`). */
export function parseQuestionAskingPolicy(value: unknown, field: string): QuestionAskingPolicy | null {
  const raw = expectNullableString(value, field);
  if (raw === null || raw === 'never' || raw === 'when_unclear' || raw === 'always') return raw;
  throw new Error(`Invalid ${field}: ${raw}`);
}

/** Every tool name, keyed so the compiler refuses this list when the union gains or loses one. */
const AGENT_TOOL_NAMES: { readonly [K in AgentToolName]: true } = {
  ask_agent: true, ask_user: true, submit_output: true, save_artifact: true, get_artifact: true,
  state_get: true, state_set: true, open_context: true, report_kpi: true, host_module_tool: true, plugin_tool: true,
  list_templates: true, fill_template: true, make_picture: true, ask_for_picture: true, save_asset: true,
  coordinator_command: true,
};

function isAgentToolName(value: string): value is AgentToolName {
  return Object.hasOwn(AGENT_TOOL_NAMES, value);
}

function parseAgentToolName(value: string, field: string): AgentToolName {
  if (isAgentToolName(value)) return value;
  throw new Error(`Invalid ${field}: ${value}`);
}

function parseStepSkipCondition(value: unknown, field: string): StepSkipCondition | null {
  const raw = expectNullableString(value, field);
  if (raw === null || raw === 'input_is_spec' || raw === 'user_authored_cards') return raw;
  throw new Error(`Invalid ${field}: ${raw}`);
}

function parseStepMode(value: unknown, field: string): StepMode | null {
  const raw = expectNullableString(value, field);
  if (raw === null || raw === 'standard' || raw === 'per_card_loop') return raw;
  throw new Error(`Invalid ${field}: ${raw}`);
}

const DASHBOARD_VALUE_KINDS: { readonly [K in DashboardValueKind]: true } = {
  number: true,
  list: true,
  text: true,
  boolean: true,
  json: true,
};

function isDashboardValueKind(value: string): value is DashboardValueKind {
  return Object.hasOwn(DASHBOARD_VALUE_KINDS, value);
}

function parseNullableDashboardValueKind(
  value: unknown,
  field: string,
): DashboardValueKind | null {
  const raw = expectNullableString(value, field);
  if (raw === null) return null;
  if (isDashboardValueKind(raw)) return raw;
  throw new Error(`Invalid ${field}: ${raw}`);
}

function parseDashboardPinSource(value: unknown, field: string): DashboardPinSource {
  const rec = expectRecord(value, field);
  const kind = expectString(rec['kind'], `${field}.kind`);
  switch (kind) {
    case 'kpi':
      return { kind: 'kpi', kpi_name: expectString(rec['kpi_name'], `${field}.kpi_name`) };
    case 'step_output':
      return {
        kind: 'step_output',
        step_id: expectString(rec['step_id'], `${field}.step_id`),
        field_path: expectString(rec['field_path'], `${field}.field_path`),
      };
    case 'node_output':
      return {
        kind: 'node_output',
        node_id: expectString(rec['node_id'], `${field}.node_id`),
        field_path: expectString(rec['field_path'], `${field}.field_path`),
      };
    default:
      throw new Error(`Invalid ${field}.kind: ${kind}`);
  }
}

export function parseFlowDefaultPinDef(
  value: unknown,
  field: string,
): FlowDefaultPinDef {
  const rec = expectRecord(value, field);
  return {
    name: expectString(rec['name'], `${field}.name`),
    ...(rec['label'] !== undefined ? { label: expectNullableString(rec['label'], `${field}.label`) } : {}),
    source: parseDashboardPinSource(rec['source'], `${field}.source`),
    ...(rec['value_kind'] !== undefined
      ? { value_kind: parseNullableDashboardValueKind(rec['value_kind'], `${field}.value_kind`) }
      : {}),
    ...(rec['unit'] !== undefined ? { unit: expectNullableString(rec['unit'], `${field}.unit`) } : {}),
  };
}

/** A whole number of `min` or more: a count of rounds is never 0, and no limit or wait is negative. */
function expectWholeNumber(value: unknown, field: string, min: number): number {
  const n = expectNumber(value, field);
  if (Number.isInteger(n) && n >= min) return n;
  throw new Error(`Expected a whole number of ${String(min)} or more for ${field}`);
}

function parseRepeatMode(value: unknown, field: string): RepeatMode {
  const rec = expectRecord(value, field);
  const kind = expectString(rec['kind'], `${field}.kind`);
  switch (kind) {
    case 'once':
      return { kind: 'once' };
    case 'rounds':
      return { kind: 'rounds', count: expectWholeNumber(rec['count'], `${field}.count`, 1) };
    case 'until_stopped':
      return { kind: 'until_stopped', max_rounds: expectWholeNumber(rec['max_rounds'], `${field}.max_rounds`, 1) };
    default:
      throw new Error(`Invalid ${field}.kind: ${kind}`);
  }
}

function parseBreakRule(value: unknown, field: string): BreakRule {
  const rec = expectRecord(value, field);
  const when = expectString(rec['when'], `${field}.when`);
  const reason = rec['reason'] !== undefined ? { reason: expectNullableString(rec['reason'], `${field}.reason`) } : {};
  switch (rec['ends']) {
    case 'round':
      return { when, ends: 'round', ...reason };
    case 'session':
      return { when, ends: 'session', ...reason };
    default:
      throw new Error(`Invalid ${field}.ends`);
  }
}

/** How a flow repeats its rounds (`FlowConfigFile.repeat`, `FlowGraphUiMeta.repeat`, a start's). */
export function parseFlowRepeat(value: unknown, field: string): FlowRepeat {
  const rec = expectRecord(value, field);
  const whole = (raw: unknown, name: string): number | null =>
    raw === null ? null : expectWholeNumber(raw, `${field}.${name}`, 0);
  const onFailed = rec['on_failed_step'];
  if (onFailed !== undefined && onFailed !== null && onFailed !== 'wait_for_me' && onFailed !== 'go_on') {
    throw new Error(`Invalid ${field}.on_failed_step`);
  }
  return {
    mode: parseRepeatMode(rec['mode'], `${field}.mode`),
    ...(rec['delay_secs'] !== undefined ? { delay_secs: whole(rec['delay_secs'], 'delay_secs') } : {}),
    ...(onFailed !== undefined ? { on_failed_step: onFailed } : {}),
    ...(rec['rules'] !== undefined
      ? {
          rules:
            rec['rules'] === null
              ? null
              : expectArray(rec['rules'], `${field}.rules`).map((item, idx) => parseBreakRule(item, `${field}.rules[${String(idx)}]`)),
        }
      : {}),
    ...(rec['max_duration_ms'] !== undefined ? { max_duration_ms: whole(rec['max_duration_ms'], 'max_duration_ms') } : {}),
    ...(rec['max_tokens'] !== undefined ? { max_tokens: whole(rec['max_tokens'], 'max_tokens') } : {}),
  };
}

function parseFlowReturnDef(value: unknown, field: string): FlowReturnDef {
  const rec = expectRecord(value, field);
  return {
    name: expectString(rec['name'], `${field}.name`),
    source: expectString(rec['source'], `${field}.source`),
    field_type: parseDataFieldType(rec['field_type'], `${field}.field_type`),
    ...(rec['description'] !== undefined ? { description: expectNullableString(rec['description'], `${field}.description`) } : {}),
  };
}

/** What a flow takes and returns (`FlowConfigFile.interface`, `FlowGraphUiMeta.interface`). */
export function parseFlowInterfaceDef(value: unknown, field: string): FlowInterfaceDef {
  const rec = expectRecord(value, field);
  return {
    ...(rec['takes'] !== undefined
      ? { takes: expectArray(rec['takes'], `${field}.takes`).map((item, idx) => parseDataFieldDef(item, `${field}.takes[${String(idx)}]`)) }
      : {}),
    ...(rec['returns'] !== undefined
      ? { returns: expectArray(rec['returns'], `${field}.returns`).map((item, idx) => parseFlowReturnDef(item, `${field}.returns[${String(idx)}]`)) }
      : {}),
  };
}

function parseFlowGraphUiMeta(value: unknown, field: string): FlowGraphUiMeta {
  const rec = expectRecord(value, field);
  return {
    turns: expectArray(rec['turns'], `${field}.turns`).map((item, idx) => parseFlowTurnDef(item, `${field}.turns[${String(idx)}]`)),
    is_template: expectBoolean(rec['is_template'], `${field}.is_template`),
    template_badge: expectNullableString(rec['template_badge'], `${field}.template_badge`),
    rounds:
      rec['rounds'] === undefined || rec['rounds'] === null
        ? null
        : expectArray(rec['rounds'], `${field}.rounds`).map((item, idx) => parseFlowRoundDef(item, `${field}.rounds[${String(idx)}]`)),
    active_round_id: expectNullableString(rec['active_round_id'], `${field}.active_round_id`),
    engine_class: expectNullableString(rec['engine_class'], `${field}.engine_class`),
    config_file_path: expectNullableString(rec['config_file_path'], `${field}.config_file_path`),
    ...(rec['talk_lines'] !== undefined
      ? {
          talk_lines:
            rec['talk_lines'] === null
              ? null
              : expectArray(rec['talk_lines'], `${field}.talk_lines`).map((item, idx) =>
                  parseFlowTalkLineDef(item, `${field}.talk_lines[${String(idx)}]`),
                ),
        }
      : {}),
    ...(rec['prerequisites'] !== undefined
      ? { prerequisites: rec['prerequisites'] === null ? null : expectStringArray(rec['prerequisites'], `${field}.prerequisites`) }
      : {}),
    ...(rec['sort_index'] !== undefined ? { sort_index: expectNullableNumber(rec['sort_index'], `${field}.sort_index`) } : {}),
    ...(rec['default_yolo'] !== undefined
      ? { default_yolo: rec['default_yolo'] === null ? null : parseYoloConfig(rec['default_yolo'], `${field}.default_yolo`) }
      : {}),
    // Dropped here, saving a flow from the editor would remove the flow's chat default responder.
    ...(rec['default_responder_agent_id'] !== undefined
      ? { default_responder_agent_id: expectNullableString(rec['default_responder_agent_id'], `${field}.default_responder_agent_id`) }
      : {}),
    // Dropped here, saving a flow from the editor would remove who may ask the person, and how much.
    ...(rec['question_policy'] !== undefined ? { question_policy: parseQuestionAskingPolicy(rec['question_policy'], `${field}.question_policy`) } : {}),
    ...(rec['max_questions_per_asking'] !== undefined
      ? { max_questions_per_asking: expectNullableNumber(rec['max_questions_per_asking'], `${field}.max_questions_per_asking`) }
      : {}),
    ...(rec['default_pins'] !== undefined
      ? {
          default_pins:
            rec['default_pins'] === null
              ? null
              : expectArray(rec['default_pins'], `${field}.default_pins`).map((item, idx) =>
                  parseFlowDefaultPinDef(item, `${field}.default_pins[${String(idx)}]`),
                ),
        }
      : {}),
    ...(rec['repeat'] !== undefined
      ? { repeat: rec['repeat'] === null ? null : parseFlowRepeat(rec['repeat'], `${field}.repeat`) }
      : {}),
    ...(rec['interface'] !== undefined
      ? { interface: rec['interface'] === null ? null : parseFlowInterfaceDef(rec['interface'], `${field}.interface`) }
      : {}),
    // Dropped here, saving a flow from the editor would bring an archived flow back.
    ...(rec['archived_at_utc_ms'] !== undefined
      ? { archived_at_utc_ms: expectNullableNumber(rec['archived_at_utc_ms'], `${field}.archived_at_utc_ms`) }
      : {}),
  };
}

function parseFlowNode(value: unknown, field: string): FlowNode {
  const rec = expectRecord(value, field);
  const base: FlowNode = {
    id: expectString(rec['id'], `${field}.id`),
    label: expectString(rec['label'], `${field}.label`),
    position: parseNodePosition(rec['position'], `${field}.position`),
    kind: parseNodeKind(rec['kind'], `${field}.kind`),
    inputs: expectArray(rec['inputs'], `${field}.inputs`).map((item, idx) =>
      parsePortSpec(item, `${field}.inputs[${String(idx)}]`),
    ),
    outputs: expectArray(rec['outputs'], `${field}.outputs`).map((item, idx) =>
      parsePortSpec(item, `${field}.outputs[${String(idx)}]`),
    ),
  };
  if (rec['ui_meta'] !== undefined && rec['ui_meta'] !== null) {
    return {
      ...base,
      ui_meta: parseFlowNodeUiMeta(rec['ui_meta'], `${field}.ui_meta`),
    };
  }
  return base;
}

function parseFlowEdge(value: unknown, field: string): FlowEdge {
  const rec = expectRecord(value, field);
  const interaction = parseNullableEdgeInteraction(rec['interaction'], `${field}.interaction`);
  return {
    id: expectString(rec['id'], `${field}.id`),
    source_node: expectString(rec['source_node'], `${field}.source_node`),
    source_port: expectString(rec['source_port'], `${field}.source_port`),
    target_node: expectString(rec['target_node'], `${field}.target_node`),
    target_port: expectString(rec['target_port'], `${field}.target_port`),
    kind: parseEdgeKind(rec['kind'], `${field}.kind`),
    ...(interaction !== null ? { interaction } : {}),
    ...(rec['when'] !== undefined ? { when: expectNullableString(rec['when'], `${field}.when`) } : {}),
    ...(rec['is_default'] !== undefined ? { is_default: expectNullableBoolean(rec['is_default'], `${field}.is_default`) } : {}),
    ...(rec['fan_out'] !== undefined ? { fan_out: expectNullableBoolean(rec['fan_out'], `${field}.fan_out`) } : {}),
    ...(rec['handoff_mode'] !== undefined
      ? { handoff_mode: rec['handoff_mode'] === null ? null : parseHandoffMode(rec['handoff_mode'], `${field}.handoff_mode`) }
      : {}),
  };
}

export function parseFlowGraph(value: unknown, field: string): FlowGraph {
  const rec = expectRecord(value, field);
  const base: FlowGraph = {
    id: expectString(rec['id'], `${field}.id`),
    name: expectString(rec['name'], `${field}.name`),
    description: expectString(rec['description'], `${field}.description`),
    nodes: expectArray(rec['nodes'], `${field}.nodes`).map((item, idx) =>
      parseFlowNode(item, `${field}.nodes[${String(idx)}]`),
    ),
    edges: expectArray(rec['edges'], `${field}.edges`).map((item, idx) =>
      parseFlowEdge(item, `${field}.edges[${String(idx)}]`),
    ),
  };
  if (rec['ui_meta'] !== undefined && rec['ui_meta'] !== null) {
    return {
      ...base,
      ui_meta: parseFlowGraphUiMeta(rec['ui_meta'], `${field}.ui_meta`),
    };
  }
  return base;
}

export function parseFlowSummary(value: unknown, field: string): FlowSummary {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    name: expectString(rec['name'], `${field}.name`),
    description: expectString(rec['description'], `${field}.description`),
    node_count: expectNumber(rec['node_count'], `${field}.node_count`),
    edge_count: expectNumber(rec['edge_count'], `${field}.edge_count`),
    updated_at_ms: expectNumber(rec['updated_at_ms'], `${field}.updated_at_ms`),
    ...(rec['current_version_id'] !== undefined
      ? { current_version_id: expectNullableString(rec['current_version_id'], `${field}.current_version_id`) }
      : {}),
    ...(rec['session_count'] !== undefined
      ? { session_count: expectNullableNumber(rec['session_count'], `${field}.session_count`) }
      : {}),
    ...(rec['last_run_at_utc_ms'] !== undefined
      ? { last_run_at_utc_ms: expectNullableNumber(rec['last_run_at_utc_ms'], `${field}.last_run_at_utc_ms`) }
      : {}),
    ...(rec['archived_at_utc_ms'] !== undefined
      ? { archived_at_utc_ms: expectNullableNumber(rec['archived_at_utc_ms'], `${field}.archived_at_utc_ms`) }
      : {}),
  };
}

function parseFlowOverviewTurnSummary(value: unknown, field: string): FlowOverviewTurnSummary {
  const rec = expectRecord(value, field);
  return {
    turn_id: expectString(rec['turn_id'], `${field}.turn_id`),
    title: expectString(rec['title'], `${field}.title`),
    active_node_ids: expectStringArray(rec['active_node_ids'], `${field}.active_node_ids`),
    entry_node_ids: expectStringArray(rec['entry_node_ids'], `${field}.entry_node_ids`),
    ...(rec['output_name'] !== undefined ? { output_name: expectNullableString(rec['output_name'], `${field}.output_name`) } : {}),
    ...(rec['output_kind'] !== undefined ? { output_kind: parseNullableOutputKindForNode(rec['output_kind'], `${field}.output_kind`) } : {}),
    ...(rec['gate'] !== undefined ? { gate: rec['gate'] === null ? null : parseStepGateDef(rec['gate'], `${field}.gate`) } : {}),
  };
}

/** A flow step in `FlowOverviewResponse.subflow_nodes`: the flow it runs and what that flow takes and returns. */
function parseFlowOverviewSubFlowSummary(value: unknown, field: string): FlowOverviewSubFlowSummary {
  const rec = expectRecord(value, field);
  const { flow_id, pinned_version, output_kind } = parseSubFlowFields(rec, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    flow_id,
    ...(pinned_version !== undefined ? { pinned_version } : {}),
    ...(rec['turn_id'] !== undefined && rec['turn_id'] !== null ? { turn_id: expectString(rec['turn_id'], `${field}.turn_id`) } : {}),
    output_kind,
    ...(rec['interface'] !== undefined && rec['interface'] !== null
      ? { interface: parseFlowInterfaceDef(rec['interface'], `${field}.interface`) }
      : {}),
  };
}

export function parseFlowOverviewResponse(value: unknown, field: string = 'FlowOverviewResponse'): FlowOverviewResponse {
  const rec = expectRecord(value, field);
  return {
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    name: expectString(rec['name'], `${field}.name`),
    description: expectString(rec['description'], `${field}.description`),
    turns: expectArray(rec['turns'], `${field}.turns`).map((item, idx) =>
      parseFlowOverviewTurnSummary(item, `${field}.turns[${String(idx)}]`),
    ),
    active_node_ids: expectStringArray(rec['active_node_ids'], `${field}.active_node_ids`),
    entry_node_ids: expectStringArray(rec['entry_node_ids'], `${field}.entry_node_ids`),
    input_node_ids: expectStringArray(rec['input_node_ids'], `${field}.input_node_ids`),
    loop_node_ids: expectStringArray(rec['loop_node_ids'], `${field}.loop_node_ids`),
    router_node_ids: expectStringArray(rec['router_node_ids'], `${field}.router_node_ids`),
    talk_lines: expectArray(rec['talk_lines'], `${field}.talk_lines`).map((item, idx) =>
      parseFlowTalkLineDef(item, `${field}.talk_lines[${String(idx)}]`),
    ),
    ...(rec['subflow_nodes'] !== undefined && rec['subflow_nodes'] !== null
      ? {
          subflow_nodes: expectArray(rec['subflow_nodes'], `${field}.subflow_nodes`).map((item, idx) =>
            parseFlowOverviewSubFlowSummary(item, `${field}.subflow_nodes[${String(idx)}]`),
          ),
        }
      : {}),
  };
}

function parseValidationError(value: unknown, field: string): ValidationError {
  const rec = expectRecord(value, field);
  if (Object.hasOwn(rec, 'DuplicateNodeId')) {
    const payload = expectRecord(
      rec['DuplicateNodeId'],
      `${field}.DuplicateNodeId`,
    );
    return {
      DuplicateNodeId: {
        node_id: expectString(
          payload['node_id'],
          `${field}.DuplicateNodeId.node_id`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'DuplicateEdgeId')) {
    const payload = expectRecord(
      rec['DuplicateEdgeId'],
      `${field}.DuplicateEdgeId`,
    );
    return {
      DuplicateEdgeId: {
        edge_id: expectString(
          payload['edge_id'],
          `${field}.DuplicateEdgeId.edge_id`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'MissingNode')) {
    const payload = expectRecord(rec['MissingNode'], `${field}.MissingNode`);
    return {
      MissingNode: {
        edge_id: expectString(payload['edge_id'], `${field}.MissingNode.edge_id`),
        node_id: expectString(payload['node_id'], `${field}.MissingNode.node_id`),
      },
    };
  }
  if (Object.hasOwn(rec, 'MissingPort')) {
    const payload = expectRecord(rec['MissingPort'], `${field}.MissingPort`);
    return {
      MissingPort: {
        edge_id: expectString(payload['edge_id'], `${field}.MissingPort.edge_id`),
        node_id: expectString(payload['node_id'], `${field}.MissingPort.node_id`),
        port_id: expectString(payload['port_id'], `${field}.MissingPort.port_id`),
        direction: parsePortDirection(
          payload['direction'],
          `${field}.MissingPort.direction`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'IncompatiblePortTypes')) {
    const payload = expectRecord(
      rec['IncompatiblePortTypes'],
      `${field}.IncompatiblePortTypes`,
    );
    return {
      IncompatiblePortTypes: {
        edge_id: expectString(
          payload['edge_id'],
          `${field}.IncompatiblePortTypes.edge_id`,
        ),
        source_type: parsePortDataType(
          payload['source_type'],
          `${field}.IncompatiblePortTypes.source_type`,
        ),
        target_type: parsePortDataType(
          payload['target_type'],
          `${field}.IncompatiblePortTypes.target_type`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'InvalidLoopBackTarget')) {
    const payload = expectRecord(
      rec['InvalidLoopBackTarget'],
      `${field}.InvalidLoopBackTarget`,
    );
    return {
      InvalidLoopBackTarget: {
        edge_id: expectString(
          payload['edge_id'],
          `${field}.InvalidLoopBackTarget.edge_id`,
        ),
        target_node: expectString(
          payload['target_node'],
          `${field}.InvalidLoopBackTarget.target_node`,
        ),
        target_port: expectString(
          payload['target_port'],
          `${field}.InvalidLoopBackTarget.target_port`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'InvalidEndConnection')) {
    const payload = expectRecord(
      rec['InvalidEndConnection'],
      `${field}.InvalidEndConnection`,
    );
    return {
      InvalidEndConnection: {
        edge_id: expectString(
          payload['edge_id'],
          `${field}.InvalidEndConnection.edge_id`,
        ),
        node_id: expectString(
          payload['node_id'],
          `${field}.InvalidEndConnection.node_id`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'UnguardedCycle')) {
    const payload = expectRecord(rec['UnguardedCycle'], `${field}.UnguardedCycle`);
    return {
      UnguardedCycle: {
        nodes: expectStringArray(payload['nodes'], `${field}.UnguardedCycle.nodes`),
      },
    };
  }
  if (Object.hasOwn(rec, 'AgentNotChosen')) {
    const payload = expectRecord(rec['AgentNotChosen'], `${field}.AgentNotChosen`);
    return {
      AgentNotChosen: {
        node_id: expectString(payload['node_id'], `${field}.AgentNotChosen.node_id`),
      },
    };
  }
  if (Object.hasOwn(rec, 'UnknownAgent')) {
    const payload = expectRecord(rec['UnknownAgent'], `${field}.UnknownAgent`);
    return {
      UnknownAgent: {
        node_id: expectString(payload['node_id'], `${field}.UnknownAgent.node_id`),
        agent_id: expectString(
          payload['agent_id'],
          `${field}.UnknownAgent.agent_id`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'AgentNotRunnable')) {
    const payload = expectRecord(
      rec['AgentNotRunnable'],
      `${field}.AgentNotRunnable`,
    );
    return {
      AgentNotRunnable: {
        node_id: expectString(
          payload['node_id'],
          `${field}.AgentNotRunnable.node_id`,
        ),
        agent_id: expectString(
          payload['agent_id'],
          `${field}.AgentNotRunnable.agent_id`,
        ),
        reason: parseAgentNotRunnableReason(
          payload['reason'],
          `${field}.AgentNotRunnable.reason`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'RawCommandNode')) {
    const payload = expectRecord(rec['RawCommandNode'], `${field}.RawCommandNode`);
    return {
      RawCommandNode: {
        node_id: expectString(
          payload['node_id'],
          `${field}.RawCommandNode.node_id`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'InvalidOutputGlob')) {
    const payload = expectRecord(
      rec['InvalidOutputGlob'],
      `${field}.InvalidOutputGlob`,
    );
    return {
      InvalidOutputGlob: {
        node_id: expectString(
          payload['node_id'],
          `${field}.InvalidOutputGlob.node_id`,
        ),
        pattern: expectString(
          payload['pattern'],
          `${field}.InvalidOutputGlob.pattern`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'InvalidStopsYolo')) {
    const payload = expectRecord(
      rec['InvalidStopsYolo'],
      `${field}.InvalidStopsYolo`,
    );
    return {
      InvalidStopsYolo: {
        node_id: expectString(
          payload['node_id'],
          `${field}.InvalidStopsYolo.node_id`,
        ),
      },
    };
  }
  throw new Error(`Invalid ValidationError for ${field}`);
}

function parseAgentNotRunnableReason(
  value: unknown,
  field: string,
): AgentNotRunnableReason {
  if (value === 'CustomProgram') {
    return 'CustomProgram';
  }
  const rec = expectRecord(value, field);
  if (Object.hasOwn(rec, 'HarnessNotInstalled')) {
    const payload = expectRecord(
      rec['HarnessNotInstalled'],
      `${field}.HarnessNotInstalled`,
    );
    return {
      HarnessNotInstalled: {
        harness_id: parseHarnessId(
          payload['harness_id'],
          `${field}.HarnessNotInstalled.harness_id`,
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'UnknownHarness')) {
    const payload = expectRecord(
      rec['UnknownHarness'],
      `${field}.UnknownHarness`,
    );
    return {
      UnknownHarness: {
        harness_id: parseHarnessId(
          payload['harness_id'],
          `${field}.UnknownHarness.harness_id`,
        ),
      },
    };
  }
  throw new Error(`Invalid AgentNotRunnableReason for ${field}`);
}

function tryParseApiErrorResponse(value: unknown): ApiErrorResponse | null {
  if (!isRecord(value)) {
    return null;
  }
  if (typeof value['code'] !== 'string' || typeof value['message'] !== 'string') {
    return null;
  }
  const rawErrors = value['validation_errors'];
  if (rawErrors === undefined) {
    return {
      code: value['code'],
      message: value['message'],
      validation_errors: [],
    };
  }
  if (!Array.isArray(rawErrors)) {
    return null;
  }
  try {
    const validationErrors = rawErrors.map((item, idx) =>
      parseValidationError(item, `validation_errors[${String(idx)}]`),
    );
    return {
      code: value['code'],
      message: value['message'],
      validation_errors: validationErrors,
    };
  } catch {
    return null;
  }
}

export function parseStartRunResponse(value: unknown): StartRunResponse {
  const rec = expectRecord(value, 'StartRunResponse');
  return {
    run_id: expectString(rec['run_id'], 'StartRunResponse.run_id'),
    flow_id: expectString(rec['flow_id'], 'StartRunResponse.flow_id'),
    status: parseRunStatus(rec['status'], 'StartRunResponse.status'),
  };
}

function parseCancelRunResponse(value: unknown): CancelRunResponse {
  const rec = expectRecord(value, 'CancelRunResponse');
  return {
    run_id: expectString(rec['run_id'], 'CancelRunResponse.run_id'),
    cancelled: expectBoolean(rec['cancelled'], 'CancelRunResponse.cancelled'),
  };
}

function parseRunSummary(value: unknown, field: string): RunSummary {
  const rec = expectRecord(value, field);
  return {
    run_id: expectString(rec['run_id'], `${field}.run_id`),
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    status: parseRunStatus(rec['status'], `${field}.status`),
    started_at_ms: expectNumber(rec['started_at_ms'], `${field}.started_at_ms`),
    finished_at_ms: expectNullableNumber(
      rec['finished_at_ms'],
      `${field}.finished_at_ms`,
    ),
    total_tokens: parseTokenUsage(rec['total_tokens'], `${field}.total_tokens`),
  };
}

function parseNodeExecutionSnapshot(
  value: unknown,
  field: string,
): NodeExecutionSnapshot {
  const rec = expectRecord(value, field);
  const rawOutputs = expectRecord(rec['outputs'], `${field}.outputs`);
  const outputs: Record<string, FlowValue> = {};
  for (const [portId, rawVal] of Object.entries(rawOutputs)) {
    if (rawVal !== undefined) {
      outputs[portId] = parseFlowValue(rawVal, `${field}.outputs.${portId}`);
    }
  }
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    status: parseNodeRunStatus(rec['status'], `${field}.status`),
    iteration: expectNumber(rec['iteration'], `${field}.iteration`),
    token_usage: parseTokenUsage(rec['token_usage'], `${field}.token_usage`),
    quota_status: parseQuotaStatus(rec['quota_status'], `${field}.quota_status`),
    break_reason:
      rec['break_reason'] === undefined || rec['break_reason'] === null
        ? null
        : parseBreakReason(rec['break_reason'], `${field}.break_reason`),
    outputs,
    log_asset:
      rec['log_asset'] === undefined || rec['log_asset'] === null
        ? null
        : parseAssetHandle(rec['log_asset'], `${field}.log_asset`),
    error: expectNullableString(rec['error'], `${field}.error`),
    composed_prompt:
      rec['composed_prompt'] === undefined || rec['composed_prompt'] === null
        ? null
        : parseComposedSystemPrompt(rec['composed_prompt'], `${field}.composed_prompt`),
  };
}

function parseRunResultBranch(value: unknown, field: string): RunResultBranch {
  const rec = expectRecord(value, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    branch: expectString(rec['branch'], `${field}.branch`),
    commit: expectString(rec['commit'], `${field}.commit`),
  };
}

export function parseRunDetailsResponse(value: unknown): RunDetailsResponse {
  const rec = expectRecord(value, 'RunDetailsResponse');
  const rawBranches = rec['result_branches'];
  const resultBranches =
    rawBranches === undefined || rawBranches === null
      ? null
      : expectArray(rawBranches, 'RunDetailsResponse.result_branches').map(
          (item, idx) =>
            parseRunResultBranch(
              item,
              `RunDetailsResponse.result_branches[${String(idx)}]`,
            ),
        );
  return {
    summary: parseRunSummary(rec['summary'], 'RunDetailsResponse.summary'),
    nodes: expectArray(rec['nodes'], 'RunDetailsResponse.nodes').map((item, idx) =>
      parseNodeExecutionSnapshot(
        item,
        `RunDetailsResponse.nodes[${String(idx)}]`,
      ),
    ),
    ...(resultBranches !== null ? { result_branches: resultBranches } : {}),
  };
}

export function parseRunEvent(value: unknown): RunEvent {
  const rec = expectRecord(value, 'RunEvent');
  if (Object.hasOwn(rec, 'RunStateChanged')) {
    const payload = expectRecord(
      rec['RunStateChanged'],
      'RunEvent.RunStateChanged',
    );
    return {
      RunStateChanged: {
        run_id: expectString(payload['run_id'], 'RunStateChanged.run_id'),
        status: parseRunStatus(payload['status'], 'RunStateChanged.status'),
        timestamp_unix_ms: expectNumber(
          payload['timestamp_unix_ms'],
          'RunStateChanged.timestamp_unix_ms',
        ),
        error: expectNullableString(payload['error'], 'RunStateChanged.error'),
      },
    };
  }
  if (Object.hasOwn(rec, 'NodeStateChanged')) {
    const payload = expectRecord(
      rec['NodeStateChanged'],
      'RunEvent.NodeStateChanged',
    );
    return {
      NodeStateChanged: {
        run_id: expectString(payload['run_id'], 'NodeStateChanged.run_id'),
        node_id: expectString(payload['node_id'], 'NodeStateChanged.node_id'),
        status: parseNodeRunStatus(payload['status'], 'NodeStateChanged.status'),
        iteration: expectNumber(payload['iteration'], 'NodeStateChanged.iteration'),
        timestamp_unix_ms: expectNumber(
          payload['timestamp_unix_ms'],
          'NodeStateChanged.timestamp_unix_ms',
        ),
        error: expectNullableString(payload['error'], 'NodeStateChanged.error'),
        ...(typeof payload['invocation_id'] === 'string' ? { invocation_id: payload['invocation_id'] } : {}),
      },
    };
  }
  if (Object.hasOwn(rec, 'NodeTelemetry')) {
    const payload = expectRecord(rec['NodeTelemetry'], 'RunEvent.NodeTelemetry');
    return {
      NodeTelemetry: {
        run_id: expectString(payload['run_id'], 'NodeTelemetry.run_id'),
        node_id: expectString(payload['node_id'], 'NodeTelemetry.node_id'),
        iteration: expectNumber(payload['iteration'], 'NodeTelemetry.iteration'),
        token_usage: parseTokenUsage(
          payload['token_usage'],
          'NodeTelemetry.token_usage',
        ),
        run_tokens: parseTokenUsage(
          payload['run_tokens'],
          'NodeTelemetry.run_tokens',
        ),
        quota_status: parseQuotaStatus(
          payload['quota_status'],
          'NodeTelemetry.quota_status',
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'NodeLogChunk')) {
    const payload = expectRecord(rec['NodeLogChunk'], 'RunEvent.NodeLogChunk');
    return {
      NodeLogChunk: {
        run_id: expectString(payload['run_id'], 'NodeLogChunk.run_id'),
        node_id: expectString(payload['node_id'], 'NodeLogChunk.node_id'),
        stream: parseLogStream(payload['stream'], 'NodeLogChunk.stream'),
        text: expectString(payload['text'], 'NodeLogChunk.text'),
        timestamp_unix_ms: expectNumber(
          payload['timestamp_unix_ms'],
          'NodeLogChunk.timestamp_unix_ms',
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'NodeOutputProduced')) {
    const payload = expectRecord(
      rec['NodeOutputProduced'],
      'RunEvent.NodeOutputProduced',
    );
    return {
      NodeOutputProduced: {
        run_id: expectString(payload['run_id'], 'NodeOutputProduced.run_id'),
        node_id: expectString(payload['node_id'], 'NodeOutputProduced.node_id'),
        port_id: expectString(payload['port_id'], 'NodeOutputProduced.port_id'),
        value: parseFlowValue(payload['value'], 'NodeOutputProduced.value'),
      },
    };
  }
  if (Object.hasOwn(rec, 'LoopBreakTriggered')) {
    const payload = expectRecord(
      rec['LoopBreakTriggered'],
      'RunEvent.LoopBreakTriggered',
    );
    return {
      LoopBreakTriggered: {
        run_id: expectString(payload['run_id'], 'LoopBreakTriggered.run_id'),
        node_id: expectString(payload['node_id'], 'LoopBreakTriggered.node_id'),
        iteration: expectNumber(
          payload['iteration'],
          'LoopBreakTriggered.iteration',
        ),
        reason: parseBreakReason(payload['reason'], 'LoopBreakTriggered.reason'),
        rolled_back_to_ref: expectNullableString(
          payload['rolled_back_to_ref'],
          'LoopBreakTriggered.rolled_back_to_ref',
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'NodeLogSealed')) {
    const payload = expectRecord(rec['NodeLogSealed'], 'RunEvent.NodeLogSealed');
    return {
      NodeLogSealed: {
        run_id: expectString(payload['run_id'], 'NodeLogSealed.run_id'),
        node_id: expectString(payload['node_id'], 'NodeLogSealed.node_id'),
        log_asset: parseAssetHandle(
          payload['log_asset'],
          'NodeLogSealed.log_asset',
        ),
      },
    };
  }
  if (Object.hasOwn(rec, 'GuardWarning')) {
    const payload = expectRecord(rec['GuardWarning'], 'RunEvent.GuardWarning');
    const reason = payload['reason'];
    if (reason !== 'repeated_calls' && reason !== 'silence') {
      throw new Error('Invalid GuardWarning.reason');
    }
    return {
      GuardWarning: {
        run_id: expectString(payload['run_id'], 'GuardWarning.run_id'),
        node_id: expectString(payload['node_id'], 'GuardWarning.node_id'),
        invocation_id: expectString(
          payload['invocation_id'],
          'GuardWarning.invocation_id',
        ),
        reason,
        count: expectNumber(payload['count'], 'GuardWarning.count'),
        limit: expectNumber(payload['limit'], 'GuardWarning.limit'),
        at_utc_ms: expectNumber(payload['at_utc_ms'], 'GuardWarning.at_utc_ms'),
        ...(typeof payload['tool_name'] === 'string' ? { tool_name: payload['tool_name'] } : {}),
      },
    };
  }
  throw new Error('Invalid RunEvent payload');
}

export function parseRunStreamFrame(
  value: unknown,
): SequencedRunEventFrame | null {
  const rec = expectRecord(value, 'StoredEvent');
  const seq = expectNumber(rec['seq'], 'StoredEvent.seq');
  if (!Number.isInteger(seq) || seq < 1) {
    throw new Error('Expected positive integer for StoredEvent.seq');
  }
  expectNumber(rec['ts_utc_ms'], 'StoredEvent.ts_utc_ms');
  expectNullableString(rec['session_id'], 'StoredEvent.session_id');
  expectNullableString(rec['run_id'], 'StoredEvent.run_id');
  const payload = expectRecord(rec['payload'], 'StoredEvent.payload');
  const stream = expectString(payload['stream'], 'StoredEvent.payload.stream');
  if (stream === 'session') {
    return null;
  }
  if (stream !== 'run') {
    throw new Error(`Invalid StoredEvent.payload.stream: ${stream}`);
  }
  return {
    seq,
    event: parseRunEvent(payload['event']),
  };
}

function isTerminalRunEvent(event: RunEvent): boolean {
  if (!('RunStateChanged' in event)) {
    return false;
  }
  const status = event.RunStateChanged.status;
  return (
    status === 'Succeeded' ||
    status === 'Failed' ||
    status === 'Cancelled' ||
    status === 'Interrupted'
  );
}

const WS_NORMAL_CLOSE_CODE = 1000;
const INITIAL_RECONNECT_DELAY_MS = 25;
const MAX_RECONNECT_DELAY_MS = 1_000;
const MAX_RECONNECT_ATTEMPTS = 10;

function normalizeBaseUrl(baseUrl: string): string {
  return baseUrl.replace(/\/+$/, '');
}

async function throwForErrorResponse(response: Response): Promise<never> {
  const status = response.status;
  const fallbackMessage = response.statusText || `HTTP ${String(status)}`;
  let rawText = '';
  try {
    rawText = await response.text();
  } catch {
    throw new FlowApiError(status, 'http_error', fallbackMessage, []);
  }

  if (rawText.trim().length > 0) {
    try {
      const parsedJson: unknown = JSON.parse(rawText);
      if (status === 409) {
        const conflict = tryParseConcurrencyConflictPayload(parsedJson);
        if (conflict !== null) {
          throw new FlowConcurrencyConflictError(conflict);
        }
      }
      const apiError = tryParseApiErrorResponse(parsedJson);
      if (apiError !== null) {
        throw new FlowApiError(
          status,
          apiError.code,
          apiError.message,
          apiError.validation_errors,
        );
      }
      const envelope = tryParseApiErrorEnvelope(parsedJson, status);
      if (envelope !== null) {
        throw new FlowApiError(status, 'http_error', envelope.detail, [], envelope.fields);
      }
    } catch (err: unknown) {
      if (err instanceof FlowApiError) {
        throw err;
      }
    }
    throw new FlowApiError(status, 'http_error', rawText, []);
  }

  throw new FlowApiError(status, 'http_error', fallbackMessage, []);
}

function parseValidationDiagnostic(value: unknown, field: string): ValidationDiagnostic {
  const rec = expectRecord(value, field);
  const sev = rec['severity'];
  if (sev !== 'error' && sev !== 'warning') throw new Error(`Invalid ValidationSeverity for ${field}.severity`);
  const severity: ValidationSeverity = sev;
  const nodeId = expectNullableString(rec['node_id'], `${field}.node_id`);
  const edgeId = expectNullableString(rec['edge_id'], `${field}.edge_id`);
  const turnId = expectNullableString(rec['turn_id'], `${field}.turn_id`);
  const loopId = expectNullableString(rec['loop_id'], `${field}.loop_id`);
  return {
    severity, code: expectString(rec['code'], `${field}.code`), message: expectString(rec['message'], `${field}.message`),
    ...(nodeId !== null ? { node_id: nodeId } : {}), ...(edgeId !== null ? { edge_id: edgeId } : {}),
    ...(turnId !== null ? { turn_id: turnId } : {}), ...(loopId !== null ? { loop_id: loopId } : {}),
  };
}

function parseValidateFlowResponse(value: unknown, field: string): ValidateFlowResponse {
  const rec = expectRecord(value, field);
  return {
    valid: expectBoolean(rec['valid'], `${field}.valid`),
    errors: expectArray(rec['errors'], `${field}.errors`).map((x, i) => parseValidationDiagnostic(x, `${field}.errors[${String(i)}]`)),
    warnings: expectArray(rec['warnings'], `${field}.warnings`).map((x, i) => parseValidationDiagnostic(x, `${field}.warnings[${String(i)}]`)),
  };
}

function parseCodeNodeTestRunResponse(
  value: unknown,
  field: string,
): CodeNodeTestRunResponse {
  const rec = expectRecord(value, field);
  const exitCode = expectNullableNumber(rec['exit_code'], `${field}.exit_code`);
  const parsedOutput =
    rec['parsed_output'] === undefined || rec['parsed_output'] === null
      ? null
      : parseFlowValue(rec['parsed_output'], `${field}.parsed_output`);
  const brief = expectNullableString(rec['brief'], `${field}.brief`);
  const error = expectNullableString(rec['error'], `${field}.error`);
  return {
    ok: expectBoolean(rec['ok'], `${field}.ok`),
    ...(exitCode !== null ? { exit_code: exitCode } : {}),
    timed_out: expectBoolean(rec['timed_out'], `${field}.timed_out`),
    duration_ms: expectNumber(rec['duration_ms'], `${field}.duration_ms`),
    ...(parsedOutput !== null ? { parsed_output: parsedOutput } : {}),
    ...(brief !== null ? { brief } : {}),
    stdout: expectString(rec['stdout'], `${field}.stdout`),
    stderr: expectString(rec['stderr'], `${field}.stderr`),
    ...(error !== null ? { error } : {}),
  };
}

async function fetchJsonWithEtag<T>(url: string, init: RequestInit, parser: (raw: unknown) => T): Promise<{ readonly data: T; readonly revision: number | null }> {
  const response = await fetch(url, init);
  if (!response.ok) return throwForErrorResponse(response);
  const revision = parseEtagRevision(response.headers?.get?.('etag') ?? null);
  try { return { data: parser(JSON.parse(await response.text())), revision }; } catch (err: unknown) {
    throw new FlowApiError(response.status, 'invalid_response', err instanceof Error ? err.message : 'Failed to parse JSON response', []);
  }
}

async function fetchJson<T>(url: string, init: RequestInit, parser: (raw: unknown) => T): Promise<T> {
  return (await fetchJsonWithEtag(url, init, parser)).data;
}

export function createFlowApiClient(baseUrl: string): FullFlowApiClient {
  const normalizedBase = normalizeBaseUrl(baseUrl);
  const wsBase = toWebSocketBaseUrl(normalizedBase);
  const flowRevisions = new Map<FlowId, number>();
  const recordFlowEtag = (id: FlowId, rev: number | null): void => { if (rev !== null) flowRevisions.set(id, rev); };
  let sharedEventStreamClient: EventStreamClient | null = null;
  const getEventStreamClient = (): EventStreamClient =>
    (sharedEventStreamClient ??= createEventStreamClient({
      baseUrl: normalizedBase,
      coalesceEphemerals: true,
    }));

  const assetUrl = (hash: Blake3Hash): string =>
    `${normalizedBase}/api/assets/${encodeURIComponent(hash)}`;

  return {
    listFlows(opts?: ListArchivedOptions): Promise<FlowSummary[]> {
      return fetchJson(
        `${normalizedBase}/api/flows${archivedQuery(opts)}`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'FlowSummary[]').map((item, idx) =>
            parseFlowSummary(item, `FlowSummary[${String(idx)}]`),
          ),
      );
    },

    async getFlow(id: FlowId): Promise<FlowGraph> {
      const res = await fetchJsonWithEtag(`${normalizedBase}/api/flows/${encodeURIComponent(id)}`, { method: 'GET' }, (raw) => parseFlowGraph(raw, 'FlowGraph'));
      recordFlowEtag(res.data.id, res.revision);
      return res.data;
    },

    async createFlow(input: CreateFlowInput): Promise<FlowGraph> {
      const res = await fetchJsonWithEtag(
        `${normalizedBase}/api/flows`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(input),
        },
        (raw) => parseFlowGraph(raw, 'FlowGraph'),
      );
      recordFlowEtag(res.data.id, res.revision);
      return res.data;
    },

    getFlowOverview(flowId: FlowId): Promise<FlowOverviewResponse> {
      return fetchJson(
        `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/overview`,
        { method: 'GET' },
        (raw) => parseFlowOverviewResponse(raw, 'FlowOverviewResponse'),
      );
    },

    async saveFlow(graph: FlowGraph, options?: SaveFlowOptions): Promise<FlowGraph> {
      const headers: Record<string, string> = { 'Content-Type': 'application/json' };
      if (options?.ifMatchRevision !== undefined) headers['If-Match'] = `"${String(options.ifMatchRevision)}"`;
      const res = await fetchJsonWithEtag(`${normalizedBase}/api/flows/${encodeURIComponent(graph.id)}`, { method: 'PUT', headers, body: JSON.stringify(graph) }, (raw) => parseFlowGraph(raw, 'FlowGraph'));
      recordFlowEtag(res.data.id, res.revision);
      return res.data;
    },

    getFlowRevision(id: FlowId): number | null { return flowRevisions.get(id) ?? null; },

    validateFlowDraft(flowId: FlowId, graph?: FlowGraph): Promise<ValidateFlowResponse> {
      const body: ValidateFlowRequest = graph !== undefined ? { graph } : { graph: null };
      return fetchJson(`${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/validate`, {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
      }, (raw) => parseValidateFlowResponse(raw, 'ValidateFlowResponse'));
    },

    testRunCodeNode(
      flowId: FlowId,
      nodeId: NodeId,
      req?: CodeNodeTestRunRequest,
    ): Promise<CodeNodeTestRunResponse> {
      const init: RequestInit =
        req !== undefined
          ? {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify(req),
            }
          : { method: 'POST' };
      return fetchJson(
        `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/nodes/${encodeURIComponent(nodeId)}/test-run`,
        init,
        (raw) => parseCodeNodeTestRunResponse(raw, 'CodeNodeTestRunResponse'),
      );
    },

    async markCodeNodeReviewed(flowId: FlowId, nodeId: NodeId): Promise<FlowGraph> {
      const res = await fetchJsonWithEtag(
        `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/nodes/${encodeURIComponent(nodeId)}/review-code`,
        { method: 'POST' },
        (raw) => parseFlowGraph(raw, 'FlowGraph'),
      );
      recordFlowEtag(res.data.id, res.revision);
      return res.data;
    },

    startRun(flowId: FlowId, req?: StartRunRequest): Promise<StartRunResponse> {
      const workspaceRoot = req?.workspace_root?.trim();
      const projectId = req?.project_id?.trim();
      const payload: StartRunRequest = {
        ...(workspaceRoot !== undefined && workspaceRoot.length > 0 ? { workspace_root: workspaceRoot } : {}),
        ...(projectId !== undefined && projectId.length > 0 ? { project_id: projectId } : {}),
      };
      const init: RequestInit =
        payload.workspace_root !== undefined || payload.project_id !== undefined
          ? { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(payload) }
          : { method: 'POST' };
      return fetchJson(`${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/runs`, init, parseStartRunResponse);
    },

    getRun(runId: RunId): Promise<RunDetailsResponse> {
      return fetchJson(
        `${normalizedBase}/api/runs/${encodeURIComponent(runId)}`,
        { method: 'GET' },
        parseRunDetailsResponse,
      );
    },

    cancelRun(runId: RunId): Promise<CancelRunResponse> {
      return fetchJson(
        `${normalizedBase}/api/runs/${encodeURIComponent(runId)}/cancel`,
        { method: 'POST' },
        parseCancelRunResponse,
      );
    },

    assetUrl,

    async fetchAssetText(hash: Blake3Hash): Promise<string> {
      const response = await fetch(assetUrl(hash), { method: 'GET' });
      if (!response.ok) {
        return throwForErrorResponse(response);
      }
      return response.text();
    },

    connectRunEvents(runId: RunId, handlers: RunEventHandlers): () => void {
      let closedByCaller = false;
      let sawTerminal = false;
      let lastSeq = 0;
      let activeSocket: WebSocket | null = null;
      let detachSocketListeners: (() => void) | null = null;
      let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
      let reconnectAttempts = 0;
      let reconnectDelayMs = INITIAL_RECONNECT_DELAY_MS;
      let lastNotifiedState: WebSocketConnectionState | null = null;
      let pendingLogFrames: SequencedRunEventFrame[] = [];
      let logFlushHandle:
        | { readonly kind: 'raf'; readonly id: number }
        | { readonly kind: 'timeout'; readonly id: ReturnType<typeof setTimeout> }
        | null = null;

      const cancelLogFlush = (): void => {
        if (logFlushHandle === null) return;
        if (logFlushHandle.kind === 'raf' && typeof cancelAnimationFrame === 'function') {
          cancelAnimationFrame(logFlushHandle.id);
        } else if (logFlushHandle.kind === 'timeout') {
          clearTimeout(logFlushHandle.id);
        }
        logFlushHandle = null;
      };

      const flushPendingLogs = (): void => {
        cancelLogFlush();
        if (pendingLogFrames.length === 0) return;
        const batch = pendingLogFrames;
        pendingLogFrames = [];
        if (closedByCaller) return;
        if (handlers.onEventBatch !== undefined) {
          handlers.onEventBatch(batch);
          return;
        }
        for (const item of batch) {
          if (closedByCaller) return;
          handlers.onEvent(item.event, item.seq);
        }
      };

      const scheduleLogFlush = (): void => {
        if (logFlushHandle !== null) return;
        const run = (): void => {
          logFlushHandle = null;
          flushPendingLogs();
        };
        logFlushHandle = typeof requestAnimationFrame === 'function'
          ? { kind: 'raf', id: requestAnimationFrame(run) }
          : { kind: 'timeout', id: setTimeout(run, 16) };
      };

      const notifyState = (next: WebSocketConnectionState): void => {
        if (lastNotifiedState === next) {
          return;
        }
        lastNotifiedState = next;
        handlers.onStateChange?.(next);
      };

      const buildWsUrl = (): string => {
        const base = `${wsBase}/api/runs/${encodeURIComponent(runId)}/ws`;
        return lastSeq > 0 ? `${base}?since_seq=${String(lastSeq)}` : base;
      };

      const openSocket = (): void => {
        if (closedByCaller) {
          return;
        }
        detachSocketListeners?.();
        detachSocketListeners = null;
        notifyState('connecting');
        const socket = new WebSocket(buildWsUrl());
        activeSocket = socket;
        const listenerAbort = new AbortController();
        const listenerOptions = { signal: listenerAbort.signal };

        const onOpen = (): void => {
          if (closedByCaller || activeSocket !== socket) {
            return;
          }
          notifyState('connected');
        };

        const onMessage = (messageEvent: MessageEvent): void => {
          if (closedByCaller || activeSocket !== socket) {
            return;
          }
          const rawData: unknown = messageEvent.data;
          if (typeof rawData !== 'string') {
            return;
          }
          try {
            const parsed: unknown = JSON.parse(rawData);
            const frame = parseRunStreamFrame(parsed);
            if (frame === null || frame.seq <= lastSeq) {
              return;
            }
            lastSeq = frame.seq;
            reconnectAttempts = 0;
            reconnectDelayMs = INITIAL_RECONNECT_DELAY_MS;
            if ('NodeLogChunk' in frame.event) {
              pendingLogFrames.push(frame);
              scheduleLogFlush();
              return;
            }
            flushPendingLogs();
            if (isTerminalRunEvent(frame.event)) {
              sawTerminal = true;
            }
            handlers.onEvent(frame.event, frame.seq);
          } catch {
            flushPendingLogs();
            notifyState('error');
          }
        };

        const onError = (): void => {
          if (!closedByCaller && activeSocket === socket) {
            flushPendingLogs();
            notifyState('error');
          }
        };

        const onClose = (closeEvent: CloseEvent): void => {
          if (activeSocket !== socket) {
            return;
          }
          activeSocket = null;
          detachSocketListeners?.();
          detachSocketListeners = null;
          if (!closedByCaller) {
            flushPendingLogs();
          }
          if (
            closedByCaller ||
            sawTerminal ||
            closeEvent.code === WS_NORMAL_CLOSE_CODE
          ) {
            notifyState('disconnected');
            return;
          }
          if (reconnectAttempts >= MAX_RECONNECT_ATTEMPTS) {
            notifyState('error');
            return;
          }
          reconnectAttempts += 1;
          const delay = reconnectDelayMs;
          reconnectDelayMs = Math.min(
            reconnectDelayMs * 2,
            MAX_RECONNECT_DELAY_MS,
          );
          reconnectTimer = setTimeout((): void => {
            reconnectTimer = null;
            openSocket();
          }, delay);
        };

        socket.addEventListener('open', onOpen, listenerOptions);
        socket.addEventListener('message', onMessage, listenerOptions);
        socket.addEventListener('error', onError, listenerOptions);
        socket.addEventListener('close', onClose, listenerOptions);
        let detached = false;
        detachSocketListeners = (): void => {
          if (detached) return;
          detached = true;
          listenerAbort.abort();
          if (typeof socket.removeEventListener === 'function') {
            socket.removeEventListener('open', onOpen);
            socket.removeEventListener('message', onMessage);
            socket.removeEventListener('error', onError);
            socket.removeEventListener('close', onClose);
          }
        };
      };

      openSocket();

      return (): void => {
        if (closedByCaller) {
          return;
        }
        closedByCaller = true;
        cancelLogFlush();
        pendingLogFrames = [];
        if (reconnectTimer !== null) {
          clearTimeout(reconnectTimer);
          reconnectTimer = null;
        }
        detachSocketListeners?.();
        detachSocketListeners = null;
        const socket = activeSocket;
        activeSocket = null;
        if (
          socket !== null &&
          (socket.readyState === WebSocket.OPEN ||
            socket.readyState === WebSocket.CONNECTING)
        ) {
          socket.close();
        }
        notifyState('disconnected');
      };
    },

    eventStreamClient: getEventStreamClient,
    openSessionStream: (sessionId: SessionId, listener: EventStreamListener): SessionStreamHandle =>
      getEventStreamClient().openSessionStream(sessionId, listener),
    subscribeGlobalEvents: (listener: EventStreamListener): (() => void) =>
      getEventStreamClient().subscribeGlobal(listener),
    subscribeInvocationEvents: (invocationId: string, listener: EventStreamListener): (() => void) =>
      getEventStreamClient().subscribeInvocation(invocationId, listener),
  };
}
