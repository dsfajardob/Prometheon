import type {
  CardId, LinkedFolder, PreviewInstance, PreviewLogResponse, PreviewMode, PreviewStatus, SessionId, StartPreviewRequest,
} from '@prometheon/contracts';
import { parseLinkedFolder } from './spec002ApiClient';
import {
  expectArray, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

export interface PreviewListQuery {
  readonly session_id?: SessionId | undefined;
  readonly card_id?: CardId | undefined;
  readonly folder_id?: string | undefined;
}

export interface PreviewApiClient {
  readonly listPreviews: (query?: PreviewListQuery) => Promise<PreviewInstance[]>;
  readonly startPreview: (request: StartPreviewRequest) => Promise<PreviewInstance>;
  readonly openPreview: (previewId: string) => Promise<PreviewInstance>;
  readonly stopPreview: (previewId: string) => Promise<PreviewInstance>;
  readonly getPreviewLogs: (previewId: string) => Promise<PreviewLogResponse>;
  readonly acceptFolderPreview: (folderId: string) => Promise<LinkedFolder>;
}

function parsePreviewMode(value: unknown, field: string): PreviewMode {
  if (value === 'command' || value === 'static_files') return value;
  throw new Error(`Invalid PreviewMode for ${field}`);
}

function parsePreviewStatus(value: unknown, field: string): PreviewStatus {
  if (value === 'starting' || value === 'running' || value === 'stopped' || value === 'failed') return value;
  throw new Error(`Invalid PreviewStatus for ${field}`);
}

export function parsePreviewInstance(value: unknown, field: string = 'PreviewInstance'): PreviewInstance {
  const r = expectRecord(value, field);
  return {
    id: expectString(r['id'], `${field}.id`),
    folder_id: expectString(r['folder_id'], `${field}.folder_id`),
    ...(r['session_id'] !== undefined ? { session_id: expectNullableString(r['session_id'], `${field}.session_id`) } : {}),
    ...(r['card_id'] !== undefined ? { card_id: expectNullableString(r['card_id'], `${field}.card_id`) } : {}),
    worktree_key: expectString(r['worktree_key'], `${field}.worktree_key`),
    url: expectString(r['url'], `${field}.url`),
    ...(r['port'] !== undefined ? { port: expectNullableNumber(r['port'], `${field}.port`) } : {}),
    mode: parsePreviewMode(r['mode'], `${field}.mode`),
    started_at_utc_ms: expectNumber(r['started_at_utc_ms'], `${field}.started_at_utc_ms`),
    last_active_utc_ms: expectNumber(r['last_active_utc_ms'], `${field}.last_active_utc_ms`),
    status: parsePreviewStatus(r['status'], `${field}.status`),
    ...(r['exit_code'] !== undefined ? { exit_code: expectNullableNumber(r['exit_code'], `${field}.exit_code`) } : {}),
    ...(r['error'] !== undefined ? { error: expectNullableString(r['error'], `${field}.error`) } : {}),
  };
}

export function parsePreviewLogResponse(value: unknown, field: string = 'PreviewLogResponse'): PreviewLogResponse {
  const r = expectRecord(value, field);
  return { preview: parsePreviewInstance(r['preview'], `${field}.preview`), logs: expectString(r['logs'], `${field}.logs`) };
}

export function createPreviewApiClient(baseUrl: string = ''): PreviewApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const jsonHeaders = { 'Content-Type': 'application/json' };
  const parseOne = (raw: unknown): PreviewInstance => parsePreviewInstance(raw, 'PreviewInstance');
  return {
    listPreviews: (query?: PreviewListQuery): Promise<PreviewInstance[]> => {
      const p = new URLSearchParams();
      if (query?.session_id) p.set('session_id', query.session_id);
      if (query?.card_id) p.set('card_id', query.card_id);
      if (query?.folder_id) p.set('folder_id', query.folder_id);
      const qs = p.toString();
      return fetchJson(`${base}/api/previews${qs ? `?${qs}` : ''}`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'PreviewInstance[]').map((item, i) => parsePreviewInstance(item, `PreviewInstance[${String(i)}]`)));
    },
    startPreview: (req: StartPreviewRequest): Promise<PreviewInstance> =>
      fetchJson(`${base}/api/previews/start`, { method: 'POST', headers: jsonHeaders, body: JSON.stringify(req) }, parseOne),
    openPreview: (id: string): Promise<PreviewInstance> =>
      fetchJson(`${base}/api/previews/${encodeURIComponent(id)}/open`, { method: 'POST' }, parseOne),
    stopPreview: (id: string): Promise<PreviewInstance> =>
      fetchJson(`${base}/api/previews/${encodeURIComponent(id)}/stop`, { method: 'POST' }, parseOne),
    getPreviewLogs: (id: string): Promise<PreviewLogResponse> =>
      fetchJson(`${base}/api/previews/${encodeURIComponent(id)}/logs`, { method: 'GET' }, (raw) => parsePreviewLogResponse(raw, 'PreviewLogResponse')),
    acceptFolderPreview: (folderId: string): Promise<LinkedFolder> =>
      fetchJson(`${base}/api/folders/${encodeURIComponent(folderId)}/preview/accept`, { method: 'POST' }, (raw) => parseLinkedFolder(raw, 'LinkedFolder')),
  };
}

export const defaultPreviewApiClient: PreviewApiClient = createPreviewApiClient('');
