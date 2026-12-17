import type { AgentToolName, Blake3Hash, ToolCallRecord } from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNumber, expectRecord, expectString, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** Reads what an invocation did through the tool service, and where a full tool result lives. */
export interface InvocationsApiClient {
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

export function createInvocationsApiClient(baseUrl: string): InvocationsApiClient {
  const base = normalizeBaseUrl(baseUrl);
  return {
    listToolCalls: (invocationId) => fetchJson(
      `${base}/api/invocations/${encodeURIComponent(invocationId)}/tool-calls`,
      { method: 'GET' },
      (raw) => expectArray(raw, 'tool_calls').map((item, i) => parseToolCallRecord(item, `tool_calls[${String(i)}]`)),
    ),
    blobUrl: (hash) => `${base}/api/assets/${encodeURIComponent(hash)}`,
  };
}
