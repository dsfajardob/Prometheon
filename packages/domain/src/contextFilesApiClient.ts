import type {
  ContextFileId, ContextFileListResponse, ContextFileRecord, ContextFileSource, ContextFileType, ProjectId,
  UpdateContextFileRequest,
} from '@prometheon/contracts';
import { expectArray, expectBoolean, expectNumber, expectRecord, expectString, fetchJson, fetchVoid, normalizeBaseUrl } from './wireHelpers';

/** The most bytes one context file may have (the daemon refuses more). */
export const CONTEXT_FILE_MAX_BYTES: number = 20 * 1024 * 1024;

/** The file endings the Attach file picker offers; the daemon decides the type from the name. */
export const CONTEXT_FILE_ACCEPT: string = [
  '.md', '.markdown', '.txt', '.text', '.log', '.pdf', '.csv', '.json',
  '.rs', '.ts', '.tsx', '.js', '.jsx', '.mjs', '.py', '.go', '.java', '.kt', '.swift', '.rb', '.c', '.h', '.cpp', '.hpp',
  '.cs', '.php', '.sh', '.sql', '.toml', '.yaml', '.yml', '.html', '.css', '.xml',
].join(',');

/** `GET/POST /api/projects/{id}/context-files`, `PATCH/DELETE /api/context-files/{id}` (EPC-010 FTR-FILES). */
export interface ContextFilesApiClient {
  readonly list: (projectId: ProjectId) => Promise<ContextFileListResponse>;
  /** Uploads the file under its own name; a file of the same name is replaced and keeps its pin. */
  readonly upload: (projectId: ProjectId, file: Blob, filename: string) => Promise<ContextFileRecord>;
  readonly update: (id: ContextFileId, req: UpdateContextFileRequest) => Promise<ContextFileRecord>;
  readonly remove: (id: ContextFileId) => Promise<void>;
}

const FILE_TYPES: readonly ContextFileType[] = ['markdown', 'text', 'pdf', 'code', 'csv', 'json'];

function parseSource(value: unknown, field: string): ContextFileSource {
  const rec = expectRecord(value, field);
  if (rec['kind'] === 'session') return { kind: 'session', session_id: expectString(rec['session_id'], `${field}.session_id`) };
  return { kind: 'upload' };
}

export function parseContextFileRecord(value: unknown, field: string = 'ContextFileRecord'): ContextFileRecord {
  const rec = expectRecord(value, field);
  const fileType = FILE_TYPES.find((t) => t === rec['file_type']) ?? 'text';
  const error = rec['extraction_error'];
  return {
    id: expectString(rec['id'], `${field}.id`),
    project_id: expectString(rec['project_id'], `${field}.project_id`),
    filename: expectString(rec['filename'], `${field}.filename`),
    file_type: fileType,
    source: parseSource(rec['source'], `${field}.source`),
    size_bytes: expectNumber(rec['size_bytes'], `${field}.size_bytes`),
    text_bytes: expectNumber(rec['text_bytes'], `${field}.text_bytes`),
    pinned: expectBoolean(rec['pinned'], `${field}.pinned`),
    ...(typeof error === 'string' ? { extraction_error: error } : {}),
    created_at_utc_ms: expectNumber(rec['created_at_utc_ms'], `${field}.created_at_utc_ms`),
    updated_at_utc_ms: expectNumber(rec['updated_at_utc_ms'], `${field}.updated_at_utc_ms`),
  };
}

export function parseContextFileListResponse(value: unknown): ContextFileListResponse {
  const rec = expectRecord(value, 'ContextFileListResponse');
  return {
    files: expectArray(rec['files'], 'ContextFileListResponse.files').map((f, i) => parseContextFileRecord(f, `files[${String(i)}]`)),
    pinned_text_bytes: expectNumber(rec['pinned_text_bytes'], 'pinned_text_bytes'),
    pinned_text_cap_bytes: expectNumber(rec['pinned_text_cap_bytes'], 'pinned_text_cap_bytes'),
    include_specs_as_context: expectBoolean(rec['include_specs_as_context'], 'include_specs_as_context'),
  };
}

export function createContextFilesApiClient(baseUrl: string): ContextFilesApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const json = { 'Content-Type': 'application/json' };
  return {
    list: (projectId) =>
      fetchJson(`${base}/api/projects/${encodeURIComponent(projectId)}/context-files`, { method: 'GET' }, parseContextFileListResponse),
    upload: (projectId, file, filename) =>
      fetchJson(
        `${base}/api/projects/${encodeURIComponent(projectId)}/context-files?${new URLSearchParams({ filename }).toString()}`,
        { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: file },
        (raw) => parseContextFileRecord(raw),
      ),
    update: (id, req) =>
      fetchJson(
        `${base}/api/context-files/${encodeURIComponent(id)}`,
        { method: 'PATCH', headers: json, body: JSON.stringify(req) },
        (raw) => parseContextFileRecord(raw),
      ),
    remove: (id) => fetchVoid(`${base}/api/context-files/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  };
}
