import type {
  BrowseFileEntry, BrowseWithFilesResponse, CodeLogLine, LogStream, NodeRunStatus, SessionCodeNodeView, SessionCodeNodesResponse,
} from '@prometheon/contracts';
import { parseBrowseDirectoryResponse } from './spec003ApiClient';
import { parseJsonValue } from './wireParsers';
import { expectArray, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString, fetchJson, isRecord, normalizeBaseUrl } from './wireHelpers';

/**
 * The two reads of the Code node's screens: a session's Code nodes with their time, lines and
 * result (`GET /api/sessions/{id}/code-nodes`), and a folder with its files for picking a
 * program (`GET /api/fs/browse?include_files=true`). Each is one function here, so a change of
 * route or answer is one change.
 */
export interface CodeNodesApiClient {
  readonly listSessionCodeNodes: (sessionId: string) => Promise<SessionCodeNodesResponse>;
  readonly browseFiles: (path?: string, includeHidden?: boolean) => Promise<BrowseWithFilesResponse>;
}

const NODE_RUN_STATUSES: readonly NodeRunStatus[] = ['Pending', 'Running', 'Succeeded', 'Skipped', 'Failed', 'Cancelled', 'RolledBack'];
const LOG_STREAMS: readonly LogStream[] = ['Stdout', 'Stderr', 'System'];

function oneOf<T extends string>(allowed: readonly T[], value: unknown, field: string): T {
  const found = allowed.find((item) => item === value);
  if (found === undefined) throw new Error(`${field} is not one of ${allowed.join(', ')}`);
  return found;
}

function parseLogLine(value: unknown, field: string): CodeLogLine {
  const rec = expectRecord(value, field);
  return { stream: oneOf(LOG_STREAMS, rec['stream'], `${field}.stream`), text: expectString(rec['text'], `${field}.text`) };
}

/** One Code node of a session as the route answers it. */
export function parseSessionCodeNodeView(value: unknown, field: string = 'SessionCodeNodeView'): SessionCodeNodeView {
  const rec = expectRecord(value, field);
  const turnId = expectNullableString(rec['turn_id'], `${field}.turn_id`);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    turn_id: turnId,
    status: oneOf(NODE_RUN_STATUSES, rec['status'], `${field}.status`),
    round: expectNumber(rec['round'], `${field}.round`),
    max_rounds: expectNullableNumber(rec['max_rounds'], `${field}.max_rounds`),
    started_at_utc_ms: expectNullableNumber(rec['started_at_utc_ms'], `${field}.started_at_utc_ms`),
    last_ms: expectNullableNumber(rec['last_ms'], `${field}.last_ms`),
    typical_ms: expectNullableNumber(rec['typical_ms'], `${field}.typical_ms`),
    samples: rec['samples'] == null ? 0 : expectNumber(rec['samples'], `${field}.samples`),
    result: rec['result'] == null ? null : parseJsonValue(rec['result'], `${field}.result`),
    error: expectNullableString(rec['error'], `${field}.error`),
    log: rec['log'] == null ? [] : expectArray(rec['log'], `${field}.log`).map((line, i) => parseLogLine(line, `${field}.log[${String(i)}]`)),
    ...(typeof rec['not_kept'] === 'string' ? { not_kept: rec['not_kept'] } : {}),
  };
}

/** `GET /api/sessions/{id}/code-nodes`. */
export function parseSessionCodeNodesResponse(value: unknown, field: string = 'SessionCodeNodesResponse'): SessionCodeNodesResponse {
  const rec = expectRecord(value, field);
  return { nodes: expectArray(rec['nodes'], `${field}.nodes`).map((node, i) => parseSessionCodeNodeView(node, `${field}.nodes[${String(i)}]`)) };
}

/** A file of the answer: an object with a name and a path (anything else is left out). */
function parseFileEntry(value: unknown): BrowseFileEntry | null {
  if (!isRecord(value)) return null;
  const { name, path, is_hidden: hidden } = value;
  return typeof name === 'string' && typeof path === 'string' ? { name, path, is_hidden: hidden === true } : null;
}

/** A folder's answer with the files it lists; an answer without `files` lists none. */
export function parseBrowseWithFilesResponse(value: unknown): BrowseWithFilesResponse {
  const folder = parseBrowseDirectoryResponse(value);
  const files = isRecord(value) && Array.isArray(value['files'])
    ? value['files'].flatMap((entry) => { const file = parseFileEntry(entry); return file === null ? [] : [file]; })
    : null;
  return { ...folder, files };
}

export function createCodeNodesApiClient(baseUrl: string): CodeNodesApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  return {
    listSessionCodeNodes: (sessionId) => fetchJson(
      `${root}/sessions/${encodeURIComponent(sessionId)}/code-nodes`, { method: 'GET' }, (raw) => parseSessionCodeNodesResponse(raw),
    ),
    browseFiles: (path, includeHidden) => {
      const params = new URLSearchParams({ include_files: 'true' });
      if (path !== undefined) params.set('path', path);
      if (includeHidden !== undefined) params.set('include_hidden', includeHidden ? 'true' : 'false');
      return fetchJson(`${root}/fs/browse?${params.toString()}`, { method: 'GET' }, parseBrowseWithFilesResponse);
    },
  };
}
