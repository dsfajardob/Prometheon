import type {
  AcceptPluginProposalRequest,
  ConfirmPluginRunBatchRequest,
  FieldValidationError,
  FindingSeverity,
  LimitHoldReason,
  OutputCheckResult,
  OutputFinding,
  PluginDefinitionLimit,
  PluginDefinitionTarget,
  PluginHostGrant,
  PluginHostProjectRequest,
  PluginHostRefusal,
  PluginId,
  PluginImpactRecord,
  PluginProposal,
  PluginProposalEvidence,
  PluginProposalId,
  PluginProposalImpact,
  PluginProposalStatus,
  PluginProposalView,
  PluginProposalsQuery,
  PluginProposalsResponse,
  PluginRunBatchEvent,
  PluginRunBatchId,
  PluginRunBatchStatus,
  PluginRunBatchView,
  PluginRunBatchesQuery,
  PluginRunBatchesResponse,
  PluginRunFlowNode,
  PluginRunLimitKind,
  PluginRunLimits,
  PluginRunOutput,
  PluginRunPreflight,
  PluginRunReservation,
  PluginRunState,
  PluginRunStopReason,
  PluginRunTools,
  PluginRunView,
  PluginRunsPerPlan,
  ProjectId,
  TokenUsage,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  expectArray,
  expectNumber,
  expectRecord,
  expectString,
  expectStringArray,
  isRecord,
  normalizeBaseUrl,
} from './wireHelpers';

/** A refusal of the user's plugin host API routes (`docs/PLUGINS.md` §7.9). */
export class PluginHostApiError extends Spec002ApiError {
  readonly hostRefusal: PluginHostRefusal | null;
  constructor(
    status: number,
    detail: string,
    fields: readonly FieldValidationError[],
    hostRefusal: PluginHostRefusal | null,
  ) {
    super(status, detail, fields);
    this.name = 'PluginHostApiError';
    this.hostRefusal = hostRefusal;
  }
}

/** The user's routes for plugin run batches and definition proposals (`docs/PLUGINS.md` §7.9). */
export interface PluginHostApiClient {
  readonly listRunBatches: (pluginId: PluginId, query: PluginRunBatchesQuery) => Promise<PluginRunBatchesResponse>;
  readonly listAllRunBatches: (query: PluginRunBatchesQuery) => Promise<PluginRunBatchesResponse>;
  readonly getRunBatch: (pluginId: PluginId, batchId: PluginRunBatchId, projectId: ProjectId) => Promise<PluginRunBatchView>;
  readonly confirmRunBatch: (pluginId: PluginId, batchId: PluginRunBatchId, req: ConfirmPluginRunBatchRequest) => Promise<PluginRunBatchView>;
  readonly declineRunBatch: (pluginId: PluginId, batchId: PluginRunBatchId, req: PluginHostProjectRequest) => Promise<PluginRunBatchView>;
  readonly cancelRunBatch: (pluginId: PluginId, batchId: PluginRunBatchId, req: PluginHostProjectRequest) => Promise<PluginRunBatchView>;
  readonly getRunOutput: (pluginId: PluginId, batchId: PluginRunBatchId, projectId: ProjectId, key: string) => Promise<PluginRunOutput>;
  readonly subscribeRunBatch: (
    pluginId: PluginId,
    batchId: PluginRunBatchId,
    projectId: ProjectId,
    onEvent: (event: PluginRunBatchEvent) => void,
  ) => () => void;
  readonly listProposals: (pluginId: PluginId, query: PluginProposalsQuery) => Promise<PluginProposalsResponse>;
  readonly listAllProposals: (query: PluginProposalsQuery) => Promise<PluginProposalsResponse>;
  readonly acceptProposal: (pluginId: PluginId, proposalId: PluginProposalId, req: AcceptPluginProposalRequest) => Promise<PluginProposalView>;
  readonly refuseProposal: (pluginId: PluginId, proposalId: PluginProposalId, req: PluginHostProjectRequest) => Promise<PluginProposalView>;
  readonly undoProposal: (pluginId: PluginId, proposalId: PluginProposalId, req: PluginHostProjectRequest) => Promise<PluginProposalView>;
}

const HOST_GRANTS: readonly PluginHostGrant[] = ['runs.start', 'records.read', 'definitions.propose'];
const LIMIT_KINDS: readonly PluginRunLimitKind[] = ['runs', 'tokens', 'cost'];
const HOLD_REASONS: readonly LimitHoldReason[] = ['quota', 'outage', 'login_gone'];
const RUN_TOOLS: readonly PluginRunTools[] = ['agent', 'read_only', 'none'];
const PROPOSAL_STATUSES: readonly PluginProposalStatus[] = ['pending', 'accepted', 'accepted_after_edit', 'refused', 'undone'];

const str = (r: Record<string, unknown>, k: string, f: string): string => expectString(r[k], `${f}.${k}`);
const num = (r: Record<string, unknown>, k: string, f: string): number => expectNumber(r[k], `${f}.${k}`);
const optStr = (r: Record<string, unknown>, k: string, f: string): string | null => (r[k] == null ? null : str(r, k, f));
const optNum = (r: Record<string, unknown>, k: string, f: string): number | null => (r[k] == null ? null : num(r, k, f));
const strs = (r: Record<string, unknown>, k: string, f: string): string[] => (r[k] == null ? [] : expectStringArray(r[k], `${f}.${k}`));

function pick<T extends string>(allowed: readonly T[], value: unknown, field: string): T {
  const hit = allowed.find((x) => x === value);
  if (hit === undefined) throw new Error(`Invalid enum value for ${field}`);
  return hit;
}

function parseTokenUsage(v: unknown, f: string): TokenUsage {
  const r = expectRecord(v, f);
  return { input_tokens: num(r, 'input_tokens', f), output_tokens: num(r, 'output_tokens', f) };
}

function parseFlowNode(v: unknown, f: string): PluginRunFlowNode {
  const r = expectRecord(v, f);
  return { flow_id: str(r, 'flow_id', f), node_id: str(r, 'node_id', f) };
}

function parseStopReason(v: unknown, f: string): PluginRunStopReason {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'limit': return { kind: 'limit', limit: pick(LIMIT_KINDS, r['limit'], `${f}.limit`) };
    case 'user_stopped': return { kind: 'user_stopped' };
    case 'plugin_off': return { kind: 'plugin_off' };
    case 'plugin_cancelled': return { kind: 'plugin_cancelled' };
    case 'app_stopped': return { kind: 'app_stopped' };
    default: throw new Error(`Invalid PluginRunStopReason for ${f}`);
  }
}

function parseBatchStatus(r: Record<string, unknown>, f: string): PluginRunBatchStatus {
  switch (r['state']) {
    case 'awaiting_confirmation': return { state: 'awaiting_confirmation' };
    case 'running': return { state: 'running' };
    case 'paused': return { state: 'paused', reason: pick(HOLD_REASONS, r['reason'], `${f}.reason`) };
    case 'finished': return { state: 'finished' };
    case 'stopped': return { state: 'stopped', reason: parseStopReason(r['reason'], `${f}.reason`) };
    case 'declined': return { state: 'declined' };
    default: throw new Error(`Invalid PluginRunBatchStatus for ${f}`);
  }
}

function parseRunState(r: Record<string, unknown>, f: string): PluginRunState {
  switch (r['state']) {
    case 'queued': return { state: 'queued' };
    case 'running': return { state: 'running' };
    case 'succeeded': return { state: 'succeeded' };
    case 'failed': {
      const reason = optStr(r, 'reason', f);
      return { state: 'failed', ...(reason !== null ? { reason } : {}) };
    }
    case 'timed_out': return { state: 'timed_out' };
    case 'skipped': return { state: 'skipped', reason: parseStopReason(r['reason'], `${f}.reason`) };
    default: throw new Error(`Invalid PluginRunState for ${f}`);
  }
}

const FINDING_SEVERITIES: readonly FindingSeverity[] = ['error', 'warning'];

function parseOutputCheck(v: unknown, f: string): OutputCheckResult {
  const r = expectRecord(v, f);
  const findings: OutputFinding[] = expectArray(r['findings'] ?? [], `${f}.findings`).map((item, i) => {
    const x = expectRecord(item, `${f}.findings[${String(i)}]`);
    const p = optStr(x, 'path', `${f}.findings[${String(i)}]`);
    return {
      severity: pick(FINDING_SEVERITIES, x['severity'], `${f}.findings[${String(i)}].severity`),
      message: str(x, 'message', `${f}.findings[${String(i)}]`),
      ...(p !== null ? { path: p } : {}),
    };
  });
  return { findings };
}

function parseLimits(v: unknown, f: string): PluginRunLimits {
  const r = expectRecord(v, f);
  const maxTokens = optNum(r, 'max_tokens', f);
  const maxCost = optNum(r, 'max_cost_usd', f);
  const timeout = optNum(r, 'run_timeout_secs', f);
  return {
    max_runs: num(r, 'max_runs', f),
    ...(maxTokens !== null ? { max_tokens: maxTokens } : {}),
    ...(maxCost !== null ? { max_cost_usd: maxCost } : {}),
    ...(timeout !== null ? { run_timeout_secs: timeout } : {}),
  };
}

function parseReservation(v: unknown, f: string): PluginRunReservation {
  const r = expectRecord(v, f);
  const model = optStr(r, 'model', f);
  const label = optStr(r, 'label', f);
  return {
    agent_id: str(r, 'agent_id', f),
    runs: num(r, 'runs', f),
    ...(model !== null ? { model } : {}),
    ...(r['tools'] != null ? { tools: pick(RUN_TOOLS, r['tools'], `${f}.tools`) } : {}),
    ...(r['flow_node'] != null ? { flow_node: parseFlowNode(r['flow_node'], `${f}.flow_node`) } : {}),
    ...(r['reads_records'] === true ? { reads_records: true } : {}),
    ...(label !== null ? { label } : {}),
  };
}

function parseRunsPerPlan(v: unknown, f: string): PluginRunsPerPlan {
  const r = expectRecord(v, f);
  const plan = optStr(r, 'plan_label', f);
  return {
    harness_id: str(r, 'harness_id', f),
    ...(plan !== null ? { plan_label: plan } : {}),
    runs: num(r, 'runs', f),
  };
}

function parsePreflight(v: unknown, f: string): PluginRunPreflight {
  const r = expectRecord(v, f);
  const cost = optNum(r, 'estimated_cost_usd', f);
  const fromPast = optNum(r, 'estimated_from_past_runs', f);
  const fileAccess = strs(r, 'file_access', f);
  return {
    runs: num(r, 'runs', f),
    follow_up_runs: num(r, 'follow_up_runs', f),
    runs_with_write_tools: num(r, 'runs_with_write_tools', f),
    runs_reading_records: num(r, 'runs_reading_records', f),
    runs_per_plan: expectArray(r['runs_per_plan'] ?? [], `${f}.runs_per_plan`).map((p, i) => parseRunsPerPlan(p, `${f}.runs_per_plan[${String(i)}]`)),
    estimated_tokens: parseTokenUsage(r['estimated_tokens'], `${f}.estimated_tokens`),
    ...(cost !== null ? { estimated_cost_usd: cost } : {}),
    ...(fromPast !== null ? { estimated_from_past_runs: fromPast } : {}),
    exceeded_limits: expectArray(r['exceeded_limits'] ?? [], `${f}.exceeded_limits`).map((l, i) => pick(LIMIT_KINDS, l, `${f}.exceeded_limits[${String(i)}]`)),
    ...(fileAccess.length > 0 ? { file_access: fileAccess } : {}),
    preflight_hash: str(r, 'preflight_hash', f),
  };
}

function parseRunView(v: unknown, f: string): PluginRunView {
  const r = expectRecord(v, f);
  const label = optStr(r, 'label', f);
  const harness = optStr(r, 'harness_id', f);
  const model = optStr(r, 'model', f);
  const runId = optStr(r, 'run_id', f);
  const duration = optNum(r, 'duration_ms', f);
  const cost = optNum(r, 'estimated_cost_usd', f);
  const finished = optNum(r, 'finished_at_utc_ms', f);
  return {
    key: str(r, 'key', f),
    agent_id: str(r, 'agent_id', f),
    starts: num(r, 'starts', f),
    ...(label !== null ? { label } : {}),
    ...(harness !== null ? { harness_id: harness } : {}),
    ...(model !== null ? { model } : {}),
    ...(runId !== null ? { run_id: runId } : {}),
    ...(r['output_check'] != null ? { output_check: parseOutputCheck(r['output_check'], `${f}.output_check`) } : {}),
    ...(duration !== null ? { duration_ms: duration } : {}),
    ...(r['usage'] != null ? { usage: parseTokenUsage(r['usage'], `${f}.usage`) } : {}),
    ...(cost !== null ? { estimated_cost_usd: cost } : {}),
    ...(finished !== null ? { finished_at_utc_ms: finished } : {}),
    ...parseRunState(r, f),
  };
}

/** Parses one `PluginRunBatchView` returned by the daemon. */
export function parsePluginRunBatchView(v: unknown, f = 'PluginRunBatchView'): PluginRunBatchView {
  const r = expectRecord(v, f);
  const group = optStr(r, 'group', f);
  const cost = optNum(r, 'spent_cost_usd', f);
  const confirmed = optNum(r, 'confirmed_at_utc_ms', f);
  const ended = optNum(r, 'ended_at_utc_ms', f);
  const followUps = r['follow_ups_left'] == null ? []
    : expectArray(r['follow_ups_left'], `${f}.follow_ups_left`).map((x, i) => parseReservation(x, `${f}.follow_ups_left[${String(i)}]`));
  const notes = strs(r, 'notes', f);
  return {
    batch_id: str(r, 'batch_id', f),
    plugin_id: str(r, 'plugin_id', f),
    title: str(r, 'title', f),
    ...(group !== null ? { group } : {}),
    limits: parseLimits(r['limits'], `${f}.limits`),
    preflight: parsePreflight(r['preflight'], `${f}.preflight`),
    runs: expectArray(r['runs'] ?? [], `${f}.runs`).map((x, i) => parseRunView(x, `${f}.runs[${String(i)}]`)),
    ...(followUps.length > 0 ? { follow_ups_left: followUps } : {}),
    starts: num(r, 'starts', f),
    spent_tokens: parseTokenUsage(r['spent_tokens'], `${f}.spent_tokens`),
    ...(cost !== null ? { spent_cost_usd: cost } : {}),
    requested_at_utc_ms: num(r, 'requested_at_utc_ms', f),
    ...(confirmed !== null ? { confirmed_at_utc_ms: confirmed } : {}),
    ...(ended !== null ? { ended_at_utc_ms: ended } : {}),
    ...(notes.length > 0 ? { notes } : {}),
    ...parseBatchStatus(r, f),
  };
}

/** Parses one `PluginRunBatchEvent` pushed over the batch WebSocket. */
export function parsePluginRunBatchEvent(v: unknown, f = 'PluginRunBatchEvent'): PluginRunBatchEvent {
  const r = expectRecord(v, f);
  if (r['kind'] === 'changed') return { kind: 'changed', batch: parsePluginRunBatchView(r['batch'], `${f}.batch`) };
  if (r['kind'] === 'data_changed') return { kind: 'data_changed', plugin_id: str(r, 'plugin_id', f) };
  throw new Error(`Invalid PluginRunBatchEvent for ${f}`);
}

function parseRunOutput(v: unknown, f = 'PluginRunOutput'): PluginRunOutput {
  const r = expectRecord(v, f);
  return {
    batch_id: str(r, 'batch_id', f),
    key: str(r, 'key', f),
    run_id: str(r, 'run_id', f),
    text: str(r, 'text', f),
    ...(r['truncated'] === true ? { truncated: true } : {}),
  };
}

function parseDefinitionLimit(v: unknown, f: string): PluginDefinitionLimit {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'agent_timeout_secs': return { kind: 'agent_timeout_secs', agent_id: str(r, 'agent_id', f) };
    case 'agent_max_turns': return { kind: 'agent_max_turns', agent_id: str(r, 'agent_id', f) };
    case 'agent_max_consults': return { kind: 'agent_max_consults', agent_id: str(r, 'agent_id', f) };
    case 'loop_max_iterations': return { kind: 'loop_max_iterations', flow_id: str(r, 'flow_id', f), node_id: str(r, 'node_id', f) };
    case 'talk_line_max_messages': return { kind: 'talk_line_max_messages', flow_id: str(r, 'flow_id', f), talk_line_id: str(r, 'talk_line_id', f) };
    default: throw new Error(`Invalid PluginDefinitionLimit for ${f}`);
  }
}

function parseDefinitionTarget(v: unknown, f: string): PluginDefinitionTarget {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'agent_system_prompt': return { kind: 'agent_system_prompt', agent_id: str(r, 'agent_id', f) };
    case 'agent_main_prompt': return { kind: 'agent_main_prompt', agent_id: str(r, 'agent_id', f) };
    case 'flow_node_task': return { kind: 'flow_node_task', flow_id: str(r, 'flow_id', f), node_id: str(r, 'node_id', f) };
    case 'talk_line': return { kind: 'talk_line', flow_id: str(r, 'flow_id', f), talk_line_id: str(r, 'talk_line_id', f) };
    case 'limit': return { kind: 'limit', limit: parseDefinitionLimit(r['limit'], `${f}.limit`) };
    case 'agent_model': return { kind: 'agent_model', agent_id: str(r, 'agent_id', f) };
    case 'agent_effort': return { kind: 'agent_effort', agent_id: str(r, 'agent_id', f) };
    default: throw new Error(`Invalid PluginDefinitionTarget for ${f}`);
  }
}

function parseEvidence(v: unknown, f: string): PluginProposalEvidence {
  const r = expectRecord(v, f);
  const sessionId = optStr(r, 'session_id', f);
  const runIds = strs(r, 'run_ids', f);
  const note = optStr(r, 'note', f);
  return {
    ...(sessionId !== null ? { session_id: sessionId } : {}),
    ...(runIds.length > 0 ? { run_ids: runIds } : {}),
    ...(note !== null ? { note } : {}),
  };
}

function parseProposal(v: unknown, f: string): PluginProposal {
  const r = expectRecord(v, f);
  const before = optStr(r, 'before', f);
  const applied = optStr(r, 'applied', f);
  const group = optStr(r, 'group', f);
  const authorAgent = optStr(r, 'author_agent_id', f);
  const producedRev = optNum(r, 'produced_revision', f);
  const undoRev = optNum(r, 'undo_revision', f);
  const acceptedAt = optNum(r, 'accepted_at_utc_ms', f);
  const settledAt = optNum(r, 'settled_at_utc_ms', f);
  return {
    proposal_id: str(r, 'proposal_id', f),
    plugin_id: str(r, 'plugin_id', f),
    target: parseDefinitionTarget(r['target'], `${f}.target`),
    ...(before !== null ? { before } : {}),
    proposed: str(r, 'proposed', f),
    ...(applied !== null ? { applied } : {}),
    diff: str(r, 'diff', f),
    reason: str(r, 'reason', f),
    ...(group !== null ? { group } : {}),
    ...(r['evidence'] != null ? { evidence: parseEvidence(r['evidence'], `${f}.evidence`) } : {}),
    ...(authorAgent !== null ? { author_agent_id: authorAgent } : {}),
    status: pick(PROPOSAL_STATUSES, r['status'], `${f}.status`),
    ...(r['app_wide'] === true ? { app_wide: true } : {}),
    ...(producedRev !== null ? { produced_revision: producedRev } : {}),
    ...(undoRev !== null ? { undo_revision: undoRev } : {}),
    created_at_utc_ms: num(r, 'created_at_utc_ms', f),
    ...(acceptedAt !== null ? { accepted_at_utc_ms: acceptedAt } : {}),
    ...(settledAt !== null ? { settled_at_utc_ms: settledAt } : {}),
  };
}

function parseImpactRecord(v: unknown, f: string): PluginImpactRecord {
  const r = expectRecord(v, f);
  return {
    runs: num(r, 'runs', f),
    succeeded: num(r, 'succeeded', f),
    outputs_refused: num(r, 'outputs_refused', f),
    stuck: num(r, 'stuck', f),
    fallback_moves: num(r, 'fallback_moves', f),
  };
}

function parseImpact(v: unknown, f: string): PluginProposalImpact {
  const r = expectRecord(v, f);
  return {
    before: parseImpactRecord(r['before'], `${f}.before`),
    after: parseImpactRecord(r['after'], `${f}.after`),
    min_runs_threshold: num(r, 'min_runs_threshold', f),
    ...(r['runs_around'] === true ? { runs_around: true } : {}),
  };
}

/** Parses one `PluginProposalView` returned by the daemon. */
export function parsePluginProposalView(v: unknown, f = 'PluginProposalView'): PluginProposalView {
  const r = expectRecord(v, f);
  return {
    proposal: parseProposal(r['proposal'], `${f}.proposal`),
    ...(r['impact'] != null ? { impact: parseImpact(r['impact'], `${f}.impact`) } : {}),
  };
}

/** Parses the typed `PluginHostRefusal` carried inside `ApiErrorEnvelope.plugin_refusal`. */
export function parsePluginHostRefusal(v: unknown): PluginHostRefusal | null {
  if (!isRecord(v) || typeof v['code'] !== 'string') return null;
  try {
    switch (v['code']) {
      case 'ticket_refused':
      case 'plugin_not_enabled':
      case 'wrong_caller':
      case 'unknown_batch':
      case 'unknown_run':
      case 'unknown_target':
      case 'target_changed':
      case 'too_many_pending':
      case 'unknown_proposal':
        return { code: v['code'] };
      case 'grant_missing':
        return { code: 'grant_missing', grant: pick(HOST_GRANTS, v['grant'], 'refusal.grant') };
      case 'invalid':
        return { code: 'invalid', field: str(v, 'field', 'refusal'), reason: str(v, 'reason', 'refusal') };
      case 'secret_found':
        return { code: 'secret_found', field: str(v, 'field', 'refusal'), pattern_id: str(v, 'pattern_id', 'refusal') };
      case 'too_many_runs':
        return { code: 'too_many_runs', asked: num(v, 'asked', 'refusal'), allowed: num(v, 'allowed', 'refusal') };
      case 'not_reserved':
        return { code: 'not_reserved', key: str(v, 'key', 'refusal') };
      case 'batch_open':
        return { code: 'batch_open', batch_id: str(v, 'batch_id', 'refusal') };
      case 'batch_state':
        return { code: 'batch_state', status: parseBatchStatus(expectRecord(v['status'], 'refusal.status'), 'refusal.status') };
      case 'preflight_changed':
        return { code: 'preflight_changed', preflight_hash: str(v, 'preflight_hash', 'refusal') };
      case 'over_limits':
        return { code: 'over_limits', limits: expectArray(v['limits'], 'refusal.limits').map((l, i) => pick(LIMIT_KINDS, l, `refusal.limits[${String(i)}]`)) };
      case 'agent_not_runnable':
        return { code: 'agent_not_runnable', agent_id: str(v, 'agent_id', 'refusal') };
      case 'proposal_state':
        return { code: 'proposal_state', status: pick(PROPOSAL_STATUSES, v['status'], 'refusal.status') };
      default:
        return null;
    }
  } catch {
    return null;
  }
}

function parseFields(v: unknown): FieldValidationError[] {
  if (!Array.isArray(v)) return [];
  return v.flatMap((e): FieldValidationError[] => (
    isRecord(e) && typeof e['field'] === 'string' && typeof e['message'] === 'string'
      ? [{ field: e['field'], code: typeof e['code'] === 'string' ? e['code'] : 'invalid', message: e['message'] }]
      : []
  ));
}

function readJson(text: string): unknown {
  try { return text.trim().length > 0 ? JSON.parse(text) : null; } catch { return null; }
}

function toError(res: Response, parsed: unknown): PluginHostApiError {
  const env = isRecord(parsed) ? parsed : {};
  const detail = typeof env['detail'] === 'string' ? env['detail'] : res.statusText || `HTTP ${String(res.status)}`;
  const pr = env['plugin_refusal'];
  const hostRefusal = isRecord(pr) && pr['code'] === 'host' ? parsePluginHostRefusal(pr['refusal']) : null;
  return new PluginHostApiError(res.status, detail, parseFields(env['fields']), hostRefusal);
}

async function send(url: string, method: 'GET' | 'POST', body?: unknown): Promise<unknown> {
  const init: RequestInit = body === undefined
    ? { method }
    : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
  const res = await fetch(url, init);
  const parsed = readJson(await res.text());
  if (res.ok) return parsed;
  throw toError(res, parsed);
}

function batchesQueryString(query: PluginRunBatchesQuery): string {
  const params = new URLSearchParams();
  params.set('project_id', query.project_id);
  if (query.group != null && query.group.length > 0) params.set('group', query.group);
  if (query.open_only === true) params.set('open_only', 'true');
  return params.toString();
}

function proposalsQueryString(query: PluginProposalsQuery): string {
  const params = new URLSearchParams();
  params.set('project_id', query.project_id);
  if (query.group != null && query.group.length > 0) params.set('group', query.group);
  if (query.status != null) params.set('status', query.status);
  return params.toString();
}

function parseBatchesResponse(raw: unknown): PluginRunBatchesResponse {
  const r = expectRecord(raw, 'PluginRunBatchesResponse');
  return {
    batches: expectArray(r['batches'] ?? [], 'batches').map((b, i) => parsePluginRunBatchView(b, `batches[${String(i)}]`)),
  };
}

function parseProposalsResponse(raw: unknown): PluginProposalsResponse {
  const r = expectRecord(raw, 'PluginProposalsResponse');
  return {
    proposals: expectArray(r['proposals'] ?? [], 'proposals').map((p, i) => parsePluginProposalView(p, `proposals[${String(i)}]`)),
  };
}

function wsUrl(httpUrl: string): string {
  if (httpUrl.startsWith('https://')) return `wss://${httpUrl.slice('https://'.length)}`;
  if (httpUrl.startsWith('http://')) return `ws://${httpUrl.slice('http://'.length)}`;
  return httpUrl;
}

/** Creates the HTTP + WebSocket client for the user's plugin host API routes (`docs/PLUGINS.md` §7.9). */
export function createPluginHostApiClient(baseUrl: string): PluginHostApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  const pluginPath = (id: PluginId): string => `${root}/plugins/${encodeURIComponent(id)}`;
  const batchPath = (id: PluginId, batchId: PluginRunBatchId): string =>
    `${pluginPath(id)}/run-batches/${encodeURIComponent(batchId)}`;
  const proposalPath = (id: PluginId, proposalId: PluginProposalId): string =>
    `${pluginPath(id)}/proposals/${encodeURIComponent(proposalId)}`;

  return {
    listRunBatches: async (pluginId, query) =>
      parseBatchesResponse(await send(`${pluginPath(pluginId)}/run-batches?${batchesQueryString(query)}`, 'GET')),
    listAllRunBatches: async (query) =>
      parseBatchesResponse(await send(`${root}/plugin-run-batches?${batchesQueryString(query)}`, 'GET')),
    getRunBatch: async (pluginId, batchId, projectId) =>
      parsePluginRunBatchView(await send(`${batchPath(pluginId, batchId)}?project_id=${encodeURIComponent(projectId)}`, 'GET')),
    confirmRunBatch: async (pluginId, batchId, req) =>
      parsePluginRunBatchView(await send(`${batchPath(pluginId, batchId)}/confirm`, 'POST', req)),
    declineRunBatch: async (pluginId, batchId, req) =>
      parsePluginRunBatchView(await send(`${batchPath(pluginId, batchId)}/decline`, 'POST', req)),
    cancelRunBatch: async (pluginId, batchId, req) =>
      parsePluginRunBatchView(await send(`${batchPath(pluginId, batchId)}/cancel`, 'POST', req)),
    getRunOutput: async (pluginId, batchId, projectId, key) => {
      const params = new URLSearchParams({ project_id: projectId, key });
      return parseRunOutput(await send(`${batchPath(pluginId, batchId)}/output?${params.toString()}`, 'GET'));
    },
    subscribeRunBatch: (pluginId, batchId, projectId, onEvent) => {
      if (typeof WebSocket === 'undefined') return (): void => undefined;
      let closed = false;
      const url = `${wsUrl(batchPath(pluginId, batchId))}/ws?project_id=${encodeURIComponent(projectId)}`;
      const socket = new WebSocket(url);
      const controller = new AbortController();
      const listenerOptions = { signal: controller.signal };
      let detached = false;
      const detach = (): void => {
        if (detached) return;
        detached = true;
        controller.abort();
        if (typeof socket.removeEventListener === 'function') {
          socket.removeEventListener('message', onMessage);
          socket.removeEventListener('close', onClose);
        }
      };
      const onMessage = (event: MessageEvent): void => {
        if (closed || typeof event.data !== 'string') return;
        try {
          onEvent(parsePluginRunBatchEvent(JSON.parse(event.data)));
        } catch {
          // Ignore malformed frames so one bad frame never breaks the live view.
        }
      };
      const onClose = (): void => { detach(); };
      socket.addEventListener('message', onMessage, listenerOptions);
      socket.addEventListener('close', onClose, listenerOptions);
      return (): void => {
        if (closed) return;
        closed = true;
        detach();
        if (socket.readyState === WebSocket.OPEN || socket.readyState === WebSocket.CONNECTING) socket.close();
      };
    },
    listProposals: async (pluginId, query) =>
      parseProposalsResponse(await send(`${pluginPath(pluginId)}/proposals?${proposalsQueryString(query)}`, 'GET')),
    listAllProposals: async (query) =>
      parseProposalsResponse(await send(`${root}/plugin-proposals?${proposalsQueryString(query)}`, 'GET')),
    acceptProposal: async (pluginId, proposalId, req) =>
      parsePluginProposalView(await send(`${proposalPath(pluginId, proposalId)}/accept`, 'POST', req)),
    refuseProposal: async (pluginId, proposalId, req) =>
      parsePluginProposalView(await send(`${proposalPath(pluginId, proposalId)}/refuse`, 'POST', req)),
    undoProposal: async (pluginId, proposalId, req) =>
      parsePluginProposalView(await send(`${proposalPath(pluginId, proposalId)}/undo`, 'POST', req)),
  };
}
