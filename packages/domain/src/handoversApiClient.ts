import type {
  AgentAttribution, AssetHandle, AssetKind, ChildHandoverStatus, FlowId, FlowUsageRef, HandoverRecord, SessionId, Value,
} from '@prometheon/contracts';
import { parseJsonValue } from './libraryApiClient';
import { expectArray, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString, expectStringArray, fetchJson, normalizeBaseUrl } from './wireHelpers';

// Team handovers from the daemon: where a flow is used ("Used by", read from the app's index), what
// each child session handed its flow step (read from the workspace store) and the note an agent
// writes as prose ("Write it as text"). Every answer is parsed by hand: nothing unread reaches a screen.

export interface HandoversApiClient {
  /** Every flow step of another flow that runs `flowId` (`GET /api/flows/{id}/used-by`). */
  readonly listFlowUsages: (flowId: FlowId) => Promise<FlowUsageRef[]>;
  /** What each child session of `sessionId` handed back (`GET /api/sessions/{id}/handovers`). */
  readonly listHandovers: (sessionId: SessionId) => Promise<HandoverRecord[]>;
  /** What the child session `childSessionId` handed back (`GET /api/sessions/{child_id}/handover`). */
  readonly getHandover: (childSessionId: SessionId) => Promise<HandoverRecord>;
  /** Has an agent write the note as prose and returns the record with it (`POST .../handover/text`). */
  readonly writeHandoverText: (childSessionId: SessionId) => Promise<HandoverRecord>;
}

const ASSET_KINDS: readonly AssetKind[] = ['Text', 'Code', 'Image', 'Video', 'Model3d', 'Log', 'Binary'];
const STATUSES: readonly ChildHandoverStatus[] = ['completed', 'stopped'];

function oneOf<T>(allowed: readonly T[], value: unknown, field: string): T {
  const found = allowed.find((known) => known === value);
  if (found === undefined) throw new Error(`Invalid value for ${field}`);
  return found;
}

function parseAsset(value: unknown, field: string): AssetHandle {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  return {
    hash: str('hash'), kind: oneOf(ASSET_KINDS, rec['kind'], `${field}.kind`), mime: str('mime'),
    size_bytes: expectNumber(rec['size_bytes'], `${field}.size_bytes`), filename: str('filename'), producer_node: str('producer_node'),
  };
}

function parseAttribution(value: unknown, field: string): AgentAttribution {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  return {
    agent_id: str('agent_id'), agent_name: str('agent_name'), harness_id: str('harness_id'), harness_display_name: str('harness_display_name'),
    ...(rec['model_id'] !== undefined ? { model_id: expectNullableString(rec['model_id'], `${field}.model_id`) } : {}),
  };
}

export function parseFlowUsageRef(value: unknown, field: string = 'FlowUsageRef'): FlowUsageRef {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  return {
    flow_id: str('flow_id'), flow_name: str('flow_name'), node_id: str('node_id'), node_label: str('node_label'),
    ...(rec['pinned_version'] !== undefined ? { pinned_version: expectNullableNumber(rec['pinned_version'], `${field}.pinned_version`) } : {}),
  };
}

export function parseHandoverRecord(value: unknown, field: string = 'HandoverRecord'): HandoverRecord {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const num = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  const items = <T>(key: string, parse: (item: unknown, at: string) => T): T[] =>
    expectArray(rec[key], `${field}.${key}`).map((item, i) => parse(item, `${field}.${key}[${String(i)}]`));
  const values: { [key in string]: Value } = {};
  for (const [name, item] of Object.entries(expectRecord(rec['values'], `${field}.values`))) values[name] = parseJsonValue(item, `${field}.values.${name}`);
  return {
    child_session_id: str('child_session_id'), parent_session_id: str('parent_session_id'), top_session_id: str('top_session_id'),
    parent_node_id: str('parent_node_id'), parent_round: num('parent_round'), parent_iteration: num('parent_iteration'), attempt: num('attempt'),
    flow_id: str('flow_id'), status: oneOf(STATUSES, rec['status'], `${field}.status`),
    ...(rec['reason'] !== undefined ? { reason: expectNullableString(rec['reason'], `${field}.reason`) } : {}),
    values,
    deliveries: items('deliveries', (item, at) => {
      const d = expectRecord(item, at);
      const s = (key: string): string => expectString(d[key], `${at}.${key}`);
      return { folder_id: s('folder_id'), branch: s('branch'), start_commit: s('start_commit'), head_commit: s('head_commit') };
    }),
    assets: items('assets', (item, at) => {
      const a = expectRecord(item, at);
      return { asset: parseAsset(a['asset'], `${at}.asset`), path: expectString(a['path'], `${at}.path`) };
    }),
    deterministic_note: str('deterministic_note'),
    open_items: expectStringArray(rec['open_items'], `${field}.open_items`),
    ...(rec['note_text'] !== undefined ? { note_text: expectNullableString(rec['note_text'], `${field}.note_text`) } : {}),
    ...(rec['note_attribution'] !== undefined
      ? { note_attribution: rec['note_attribution'] === null ? null : parseAttribution(rec['note_attribution'], `${field}.note_attribution`) }
      : {}),
    created_at_utc_ms: num('created_at_utc_ms'),
  };
}

export function createHandoversApiClient(baseUrl: string): HandoversApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  const session = (id: SessionId): string => `${root}/sessions/${encodeURIComponent(id)}`;
  const records = (raw: unknown): HandoverRecord[] => expectArray(raw, 'handovers').map((item, i) => parseHandoverRecord(item, `handovers[${String(i)}]`));
  return {
    listFlowUsages: (flowId) => fetchJson(`${root}/flows/${encodeURIComponent(flowId)}/used-by`, { method: 'GET' }, (raw) =>
      expectArray(raw, 'used_by').map((item, i) => parseFlowUsageRef(item, `used_by[${String(i)}]`))),
    listHandovers: (sessionId) => fetchJson(`${session(sessionId)}/handovers`, { method: 'GET' }, records),
    getHandover: (childSessionId) => fetchJson(`${session(childSessionId)}/handover`, { method: 'GET' }, (raw) => parseHandoverRecord(raw)),
    writeHandoverText: (childSessionId) => fetchJson(`${session(childSessionId)}/handover/text`, { method: 'POST' }, (raw) => parseHandoverRecord(raw)),
  };
}
