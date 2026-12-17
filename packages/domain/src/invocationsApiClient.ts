import type {
  AdapterErrorClass, AgentToolName, Blake3Hash, InvocationMove, InvocationRecord, StuckDetails, ToolCallRecord,
} from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNumber, expectRecord, expectString, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** Reads what an invocation did through the tool service, and where a full tool result lives. */
export interface InvocationsApiClient {
  /** `GET /api/invocations/{id}`: the stored record of a finished invocation. */
  readonly getInvocation: (invocationId: string) => Promise<InvocationRecord>;
  readonly listToolCalls: (invocationId: string) => Promise<readonly ToolCallRecord[]>;
  /** The CAS route that serves the full bytes of a result kept outside its row. */
  readonly blobUrl: (hash: Blake3Hash) => string;
}

const AGENT_TOOL_NAMES: readonly AgentToolName[] = [
  'ask_agent', 'ask_user', 'submit_output', 'save_artifact',
  'get_artifact', 'state_get', 'state_set', 'open_context',
];

export function parseToolCallRecord(value: unknown, field: string): ToolCallRecord {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const num = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  const tool = AGENT_TOOL_NAMES.find((name) => name === rec['tool']);
  if (tool === undefined) {
    throw new Error(`${field}.tool must be an agent tool name`);
  }
  const blob = rec['result_blob_hash'];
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
  };
}

const ERROR_CLASSES: readonly AdapterErrorClass[] = [
  'timeout', 'rate_limit', 'model_not_found', 'local_server_unreachable', 'tool_server_unreachable',
  'invalid_output', 'cancelled', 'provider_not_supported', 'stuck', 'internal_error',
];

function parseErrorClass(value: unknown, field: string): AdapterErrorClass {
  const found = ERROR_CLASSES.find((c) => c === value);
  if (found === undefined) throw new Error(`${field} must be an error class`);
  return found;
}

function parseStuck(value: unknown, field: string): StuckDetails {
  const rec = expectRecord(value, field);
  const reason = rec['reason'];
  if (reason !== 'repeated_calls' && reason !== 'silence') throw new Error(`${field}.reason is invalid`);
  const calls = rec['repeated_calls'] == null ? [] : expectArray(rec['repeated_calls'], `${field}.repeated_calls`);
  const patch = rec['patch_artifact_id'];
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
    reason: parseErrorClass(rec['reason'], `${field}.reason`),
  };
}

/** The parts of an invocation record the node badge and inspector show; lists stay out. */
export function parseInvocationRecord(value: unknown, field = 'invocation'): InvocationRecord {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const num = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  const flag = (key: string): boolean => expectBoolean(rec[key], `${field}.${key}`);
  const { cost_usd: cost, error_class: errorClass, error_message: message, stuck, moved } = rec;
  return {
    id: str('id'), run_id: str('run_id'), node_id: str('node_id'), agent_id: str('agent_id'),
    iteration: num('iteration'), is_demo: flag('is_demo'), succeeded: flag('succeeded'),
    started_at_utc_ms: num('started_at_utc_ms'), duration_ms: num('duration_ms'),
    input_tokens: num('input_tokens'), output_tokens: num('output_tokens'),
    incomplete_metrics: flag('incomplete_metrics'),
    ...(cost != null ? { cost_usd: expectNumber(cost, `${field}.cost_usd`) } : {}),
    ...(errorClass != null ? { error_class: parseErrorClass(errorClass, `${field}.error_class`) } : {}),
    ...(message != null ? { error_message: expectString(message, `${field}.error_message`) } : {}),
    ...(stuck != null ? { stuck: parseStuck(stuck, `${field}.stuck`) } : {}),
    ...(moved != null ? { moved: parseMove(moved, `${field}.moved`) } : {}),
  };
}

export function createInvocationsApiClient(baseUrl: string): InvocationsApiClient {
  const base = normalizeBaseUrl(baseUrl);
  return {
    getInvocation: (invocationId) => fetchJson(
      `${base}/api/invocations/${encodeURIComponent(invocationId)}`,
      { method: 'GET' },
      (raw) => parseInvocationRecord(raw),
    ),
    listToolCalls: (invocationId) => fetchJson(
      `${base}/api/invocations/${encodeURIComponent(invocationId)}/tool-calls`,
      { method: 'GET' },
      (raw) => expectArray(raw, 'tool_calls').map((item, i) => parseToolCallRecord(item, `tool_calls[${String(i)}]`)),
    ),
    blobUrl: (hash) => `${base}/api/assets/${encodeURIComponent(hash)}`,
  };
}
