import type {
  CopySessionDocsRequest, CopySessionDocsResponse, FolderIdentity, GitIdentityReading, GitIdentitySource, IdentityOverview,
  MissingGitIdentity, ProjectId, SessionDocumentItem, SessionDocumentKind, SessionId,
} from '@prometheon/contracts';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNullableString, expectRecord, expectString, expectStringArray, fetchJson, isRecord,
  normalizeBaseUrl, tryParseApiErrorEnvelope,
} from './wireHelpers';

export { parseMissingGitIdentities } from './wireHelpers';

/**
 * `GET /api/git/identity` and `POST /api/git/identity/read`. The GET answers what the daemon
 * last read and never runs Git; only the POST reads again. The app never writes Git config.
 */
export interface GitDeliveryApiClient {
  readonly getIdentity: (projectId?: ProjectId) => Promise<IdentityOverview>;
  readonly readIdentity: (projectId?: ProjectId) => Promise<IdentityOverview>;
  /** `GET /api/projects/{id}/folders/{folder_id}/branches`: the folder's local branches, without the app's own. */
  readonly listFolderBranches?: ((projectId: ProjectId, folderId: string) => Promise<readonly string[]>) | undefined;
  /** `GET /api/sessions/{id}/documents`: the documents, cards and reports a session can copy to the project. */
  readonly listSessionDocuments?: ((sessionId: SessionId) => Promise<readonly SessionDocumentItem[]>) | undefined;
  /**
   * `POST /api/sessions/{id}/copy-to-project`, all or nothing. A 409 is answered, not thrown: its
   * `existing_paths` are the files that would be replaced, and nothing was written.
   */
  readonly copySessionDocuments?: ((sessionId: SessionId, req: CopySessionDocsRequest) => Promise<CopySessionDocsResponse>) | undefined;
}

const DOCUMENT_KINDS: readonly SessionDocumentKind[] = ['spec', 'card', 'report'];

function parseSessionDocuments(raw: unknown): readonly SessionDocumentItem[] {
  return expectArray(raw, 'SessionDocumentItem[]').map((v, i): SessionDocumentItem => {
    const rec = expectRecord(v, `SessionDocumentItem[${String(i)}]`);
    const kind = DOCUMENT_KINDS.find((k) => k === rec['kind']);
    if (kind === undefined) throw new Error(`SessionDocumentItem[${String(i)}].kind is not a known document kind`);
    return { relative_path: expectString(rec['relative_path'], 'SessionDocumentItem.relative_path'), kind, title: expectString(rec['title'], 'SessionDocumentItem.title') };
  });
}

function parseCopyResponse(raw: unknown): CopySessionDocsResponse {
  const rec = expectRecord(raw, 'CopySessionDocsResponse');
  const existing = rec['existing_paths'];
  return {
    folder_id: expectString(rec['folder_id'], 'CopySessionDocsResponse.folder_id'),
    written_paths: expectStringArray(rec['written_paths'], 'CopySessionDocsResponse.written_paths'),
    ...(existing == null ? {} : { existing_paths: expectStringArray(existing, 'CopySessionDocsResponse.existing_paths') }),
  };
}

async function postCopy(url: string, req: CopySessionDocsRequest): Promise<CopySessionDocsResponse> {
  const response = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) });
  const text = await response.text();
  let raw: unknown = null;
  try { raw = JSON.parse(text); } catch { raw = null; }
  // Only a 409 that lists the existing files is the copy's answer; any other 409 (a locked store,
  // a missing folder) is the daemon's error and keeps its reason.
  const listsExisting = response.status === 409 && isRecord(raw) && Array.isArray(raw['existing_paths']);
  if (response.ok || listsExisting) return parseCopyResponse(raw);
  const envelope = tryParseApiErrorEnvelope(raw, response.status);
  throw new Spec002ApiError(response.status, envelope?.detail ?? (text.length > 0 ? text : `HTTP ${String(response.status)}`), envelope?.fields ?? []);
}

const SOURCES: readonly GitIdentitySource[] = ['environment', 'worktree', 'local', 'global', 'system'];

export function parseGitIdentitySource(value: unknown, field: string): GitIdentitySource {
  const found = SOURCES.find((s) => s === value);
  if (found === undefined) throw new Error(`${field} is not a known Git identity source`);
  return found;
}

function parseReading(value: unknown, field: string): GitIdentityReading | null {
  if (value === null || value === undefined) return null;
  const rec = expectRecord(value, field);
  const identity = expectRecord(rec['identity'], `${field}.identity`);
  return {
    identity: { name: expectString(identity['name'], `${field}.name`), email: expectString(identity['email'], `${field}.email`) },
    source: parseGitIdentitySource(rec['source'], `${field}.source`),
    origin: expectNullableString(rec['origin'], `${field}.origin`),
  };
}

export function parseIdentityOverview(raw: unknown): IdentityOverview {
  const rec = expectRecord(raw, 'IdentityOverview');
  return {
    global: parseReading(rec['global'], 'IdentityOverview.global'),
    stale: expectBoolean(rec['stale'], 'IdentityOverview.stale'),
    read: rec['read'] === true,
    commands: rec['commands'] === undefined ? [] : expectStringArray(rec['commands'], 'IdentityOverview.commands'),
    folders: expectArray(rec['folders'], 'IdentityOverview.folders').map((v, i): FolderIdentity => {
      const f = expectRecord(v, `IdentityOverview.folders[${String(i)}]`);
      return {
        folder_id: expectString(f['folder_id'], 'FolderIdentity.folder_id'),
        path: expectString(f['path'], 'FolderIdentity.path'),
        reading: parseReading(f['reading'], 'FolderIdentity.reading'),
        differs_from_global: expectBoolean(f['differs_from_global'], 'FolderIdentity.differs_from_global'),
        stale: expectBoolean(f['stale'], 'FolderIdentity.stale'),
        read: f['read'] === true,
      };
    }),
  };
}

export function createGitDeliveryApiClient(baseUrl: string): GitDeliveryApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const root = `${base}/api/git/identity`;
  const query = (projectId?: ProjectId): string => (projectId === undefined ? '' : `?project_id=${encodeURIComponent(projectId)}`);
  return {
    getIdentity: (projectId) => fetchJson(`${root}${query(projectId)}`, { method: 'GET' }, parseIdentityOverview),
    readIdentity: (projectId) => fetchJson(`${root}/read${query(projectId)}`, { method: 'POST' }, parseIdentityOverview),
    listFolderBranches: (projectId, folderId) =>
      fetchJson(
        `${base}/api/projects/${encodeURIComponent(projectId)}/folders/${encodeURIComponent(folderId)}/branches`,
        { method: 'GET' },
        (raw) => expectStringArray(raw, 'branches'),
      ),
    listSessionDocuments: (sessionId) =>
      fetchJson(`${base}/api/sessions/${encodeURIComponent(sessionId)}/documents`, { method: 'GET' }, parseSessionDocuments),
    copySessionDocuments: (sessionId, req) => postCopy(`${base}/api/sessions/${encodeURIComponent(sessionId)}/copy-to-project`, req),
  };
}

/** `unknown`: never read; `missing`: read (however long ago), and Git has no identity there. */
export type FolderIdentityState = 'unknown' | 'missing' | 'differs' | 'same';

/** A null reading is missing once Git was read (`read`), however long ago, and unknown before. */
export function identityState(reading: GitIdentityReading | null | undefined, read: boolean | undefined): 'unknown' | 'missing' | 'found' {
  if (reading != null) return 'found';
  return read === true ? 'missing' : 'unknown';
}

export function folderIdentityState(folder: FolderIdentity): FolderIdentityState {
  const state = identityState(folder.reading, folder.read);
  if (state !== 'found') return state;
  return folder.differs_from_global ? 'differs' : 'same';
}

/** The folders that commit as someone other than the global identity (or as no one), at most `max`. */
export function differingFolders(
  overview: IdentityOverview | undefined,
  max: number,
): { readonly shown: readonly FolderIdentity[]; readonly more: number } {
  const all = (overview?.folders ?? []).filter((f) => {
    const state = folderIdentityState(f);
    return state === 'differs' || state === 'missing';
  });
  return { shown: all.slice(0, max), more: Math.max(0, all.length - max) };
}

/** `Name <email>`, as Git writes it into a commit. */
export function formatGitIdentity(reading: GitIdentityReading): string {
  return `${reading.identity.name} <${reading.identity.email}>`;
}

export function describeIdentitySource(reading: GitIdentityReading): string {
  const where = reading.origin != null && reading.origin.length > 0 ? ` (${reading.origin})` : '';
  return `${reading.source === 'environment' ? 'Environment variables' : `${reading.source} Git config`}${where}`;
}

/** A launch refusal about the Git identity: the message and the commands it offers to copy. */
export interface GitIdentityBlocker {
  readonly message: string;
  readonly commands: readonly string[];
}

/** The identity blockers of a refused launch (422 `missing_git_identity` / `git_identity_unreadable`); the commands come as data. */
export function gitIdentityBlockers(err: unknown): readonly GitIdentityBlocker[] {
  if (!(err instanceof Spec002ApiError)) return [];
  const unreadable = err.fields
    .filter((f) => f.code === 'git_identity_unreadable')
    .map((f): GitIdentityBlocker => ({ message: f.message, commands: [] }));
  return [...blockersFromPreflight(err.missingGitIdentity), ...unreadable];
}

/** The preflight's folders without an identity, as blockers with their commands. */
export function blockersFromPreflight(missing: readonly MissingGitIdentity[] | null | undefined): readonly GitIdentityBlocker[] {
  return (missing ?? []).map((m) => ({ message: `Git has no name and email to commit with in ${m.path}.`, commands: m.commands }));
}

/** `folder_id` and `source` of a `git_identity_changed` session event; null for any other event. */
export function parseIdentityChanged(
  type: string,
  event: unknown,
): { readonly folderId: string; readonly source: GitIdentitySource } | null {
  if (type !== 'git_identity_changed' || !isRecord(event)) return null;
  return {
    folderId: expectString(event['folder_id'], 'git_identity_changed.folder_id'),
    source: parseGitIdentitySource(event['source'], 'git_identity_changed.source'),
  };
}
