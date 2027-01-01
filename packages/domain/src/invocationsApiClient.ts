import type {
  AdapterErrorClass,
  AgentToolName,
  Blake3Hash,
  InvocationMove,
  InvocationRecord,
  RunId,
  SessionId,
  StuckDetails,
  ToolCallRecord,
} from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNumber, expectRecord, expectString, fetchJson, normalizeBaseUrl,
} from './wireHelpers';
import { parseReportedTokens } from './usageApiClient';

export interface InvocationRequestOptions {
  readonly signal?: AbortSignal | undefined;
}

/** Reads what an invocation did through the tool service, and where a full tool result lives. */
export interface InvocationsApiClient {
  /** `GET /api/invocations/{id}`: the stored record of a finished invocation. */
  readonly getInvocation: (invocationId: string) => Promise<InvocationRecord>;
  /** `GET /api/projects/{id}/invocations`: recent non-demo invocations of one project, newest first. */
  readonly listProjectInvocations?: ((
    projectId: string,
    opts?: { readonly agentId?: string | null; readonly limit?: number },
  ) => Promise<readonly InvocationRecord[]>) | undefined;
  /** `GET /api/sessions/{id}/invocations`: historical invocations recorded across a session. */
  readonly listSessionInvocations?: ((
    sessionId: SessionId,
    opts?: InvocationRequestOptions,
  ) => Promise<readonly InvocationRecord[]>) | undefined;
  /** `GET /api/runs/{id}/invocations`: historical invocations recorded for a single flow run. */
  readonly listRunInvocations?: ((
    runId: RunId,
    opts?: InvocationRequestOptions,
  ) => Promise<readonly InvocationRecord[]>) | undefined;
  readonly listToolCalls: (invocationId: string) => Promise<readonly ToolCallRecord[]>;
  /** The CAS route that serves the full bytes of a result kept outside its row. */
  readonly blobUrl: (hash: Blake3Hash) => string;
}

const AGENT_TOOL_NAMES: { readonly [K in AgentToolName]: true } = {
  ask_agent: true, ask_user: true, submit_output: true, save_artifact: true,
  get_artifact: true, state_get: true, state_set: true, open_context: true,
  report_kpi: true, host_module_tool: true, plugin_tool: true, coordinator_command: true,
  list_templates: true, fill_template: true, make_picture: true, ask_for_picture: true, save_asset: true,
};

function isAgentToolName(value: string): value is AgentToolName {
  return Object.hasOwn(AGENT_TOOL_NAMES, value);
}

/** A tool name this client does not know (a newer daemon) reads as no record, so one row never fails the list. */
export function parseToolCallRecord(value: unknown, field: string): ToolCallRecord | null {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const num = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  const tool = rec['tool'];
  if (typeof tool !== 'string' || !isAgentToolName(tool)) {
    return null;
  }
  const blob = rec['result_blob_hash'];
  const moduleTool = rec['module_tool'];
  const pluginTool = rec['plugin_tool'];
  const coordinatorCommand = rec['coordinator_command'];
  return {
    id: str('id'),
    invocation_id: str('invocation_id'),
    seq: num('seq'),
    tool,
    args_json: str('args_json'),
    result_preview: str('result_preview'),
    ...(blob != null ? { result_blob_hash: expectString(blob, `${field}.result_blob_hash`) } : {}),
    is_error: expectBoolean(rec['is_error'], `${field}.is_error`),
    started_at_utc_ms: num('started_at_utc_ms'),
    duration_ms: num('duration_ms'),
    ...(moduleTool != null ? { module_tool: expectString(moduleTool, `${field}.module_tool`) } : {}),
    ...(pluginTool != null ? { plugin_tool: expectString(pluginTool, `${field}.plugin_tool`) } : {}),
    ...(coordinatorCommand != null ? { coordinator_command: expectString(coordinatorCommand, `${field}.coordinator_command`) } : {}),
  };
}

/** The logged calls of an invocation, leaving out those whose tool this client does not know. */
export function parseToolCallRecords(raw: unknown): ToolCallRecord[] {
  return expectArray(raw, 'tool_calls').flatMap((item, i) => {
    const record = parseToolCallRecord(item, `tool_calls[${String(i)}]`);
    return record === null ? [] : [record];
  });
}

/** Every class, checked complete by the compiler. */
const ERROR_CLASSES: Readonly<Record<AdapterErrorClass, true>> = {
  timeout: true, rate_limit: true, model_not_found: true, local_server_unreachable: true,
  tool_server_unreachable: true, invalid_output: true, cancelled: true, provider_not_supported: true,
  stuck: true, internal_error: true,
};

/** A class this client does not know yet (a newer daemon) is not an error: it reads as none. */
export function parseErrorClass(value: unknown): AdapterErrorClass | null {
  return Object.keys(ERROR_CLASSES).find((c): c is AdapterErrorClass => c === value) ?? null;
}

function parseStuck(value: unknown, field: string): StuckDetails {
  const rec = expectRecord(value, field);
  const reason = rec['reason'];
  if (reason !== 'repeated_calls' && reason !== 'silence') throw new Error(`${field}.reason is invalid`);
  const calls = rec['repeated_calls'] == null ? [] : expectArray(rec['repeated_calls'], `${field}.repeated_calls`);
  const patch = rec['patch_artifact_id'];
  const previous = rec['previous_patch_artifact_ids'];
  return {
    reason,
    repeated_calls: calls.map((item, i) => {
      const call = expectRecord(item, `${field}.repeated_calls[${String(i)}]`);
      return {
        name: expectString(call['name'], 'call.name'),
        summary: expectString(call['summary'], 'call.summary'),
        count: expectNumber(call['count'], 'call.count'),
      };
    }),
    ...(patch != null ? { patch_artifact_id: expectString(patch, `${field}.patch_artifact_id`) } : {}),
    ...(previous != null ? {
      previous_patch_artifact_ids: expectArray(previous, `${field}.previous_patch_artifact_ids`)
        .map((id, i) => expectString(id, `${field}.previous_patch_artifact_ids[${String(i)}]`)),
    } : {}),
  };
}

function parseMove(value: unknown, field: string): InvocationMove {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  return {
    meant_harness_id: str('meant_harness_id'),
    meant_model: str('meant_model'),
    harness_id: str('harness_id'),
    model: str('model'),
    // An unknown reason still shows the move, without a reason.
    reason: parseErrorClass(rec['reason']) ?? 'internal_error',
  };
}

function withErrorClass(errorClass: AdapterErrorClass | null): { error_class?: AdapterErrorClass } {
  return errorClass !== null ? { error_class: errorClass } : {};
}

/** The parts of an invocation record the node badge and inspector show; lists stay out. */
export function parseInvocationRecord(value: unknown, field = 'invocation'): InvocationRecord {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const num = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  const flag = (key: string): boolean => expectBoolean(rec[key], `${field}.${key}`);
  const { cost_usd: cost, error_class: errorClass, error_message: message, stuck, moved, kind, session_id: sessionId, turn_id: turnId, card_id: cardId, sub_agent_count: subAgents, sub_agents_failed: subFailed, reported_tokens: reported } = rec;
  const parsedKind = kind === 'work' || kind === 'consult' ? kind : null;
  return {
    id: str('id'), run_id: str('run_id'), node_id: str('node_id'), agent_id: str('agent_id'),
    iteration: num('iteration'), is_demo: flag('is_demo'), succeeded: flag('succeeded'),
    started_at_utc_ms: num('started_at_utc_ms'), duration_ms: num('duration_ms'),
    input_tokens: num('input_tokens'), output_tokens: num('output_tokens'),
    incomplete_metrics: flag('incomplete_metrics'),
    ...(reported != null ? { reported_tokens: parseReportedTokens(reported, `${field}.reported_tokens`) } : {}),
    ...(cost != null ? { cost_usd: expectNumber(cost, `${field}.cost_usd`) } : {}),
    ...withErrorClass(parseErrorClass(errorClass)),
    ...(message != null ? { error_message: expectString(message, `${field}.error_message`) } : {}),
    ...(stuck != null ? { stuck: parseStuck(stuck, `${field}.stuck`) } : {}),
    ...(moved != null ? { moved: parseMove(moved, `${field}.moved`) } : {}),
    ...(parsedKind !== null ? { kind: parsedKind } : {}),
    ...(sessionId != null ? { session_id: expectString(sessionId, `${field}.session_id`) } : {}),
    ...(turnId != null ? { turn_id: expectString(turnId, `${field}.turn_id`) } : {}),
    ...(cardId != null ? { card_id: expectString(cardId, `${field}.card_id`) } : {}),
    ...(subAgents != null ? { sub_agent_count: expectNumber(subAgents, `${field}.sub_agent_count`) } : {}),
    ...(subFailed != null ? { sub_agents_failed: expectNumber(subFailed, `${field}.sub_agents_failed`) } : {}),
  };
}

function parseInvocationRecords(raw: unknown): InvocationRecord[] {
  return expectArray(raw, 'invocations').map((item, i) =>
    parseInvocationRecord(item, `invocations[${String(i)}]`),
  );
}

function getInit(opts?: InvocationRequestOptions): RequestInit {
  return opts?.signal !== undefined ? { method: 'GET', signal: opts.signal } : { method: 'GET' };
}

export function createInvocationsApiClient(baseUrl: string): InvocationsApiClient {
  const base = normalizeBaseUrl(baseUrl);
  return {
    getInvocation: (invocationId) => fetchJson(
      `${base}/api/invocations/${encodeURIComponent(invocationId)}`,
      { method: 'GET' },
      (raw) => parseInvocationRecord(raw),
    ),
    listProjectInvocations: (projectId, opts) => {
      const params = new URLSearchParams();
      if (opts?.agentId != null && opts.agentId.length > 0) params.set('agent_id', opts.agentId);
      if (opts?.limit !== undefined) params.set('limit', String(opts.limit));
      const q = params.toString();
      return fetchJson(
        `${base}/api/projects/${encodeURIComponent(projectId)}/invocations${q.length > 0 ? `?${q}` : ''}`,
        { method: 'GET' },
        parseInvocationRecords,
      );
    },
    listSessionInvocations: (sessionId, opts) => fetchJson(
      `${base}/api/sessions/${encodeURIComponent(sessionId)}/invocations`,
      getInit(opts),
      parseInvocationRecords,
    ),
    listRunInvocations: (runId, opts) => fetchJson(
      `${base}/api/runs/${encodeURIComponent(runId)}/invocations`,
      getInit(opts),
      parseInvocationRecords,
    ),
    listToolCalls: (invocationId) => fetchJson(
      `${base}/api/invocations/${encodeURIComponent(invocationId)}/tool-calls`,
      { method: 'GET' },
      (raw) => parseToolCallRecords(raw),
    ),
    blobUrl: (hash) => `${base}/api/assets/${encodeURIComponent(hash)}`,
  };
}
