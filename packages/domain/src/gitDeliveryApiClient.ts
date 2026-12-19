import type {
  FolderIdentity, GitIdentityReading, GitIdentitySource, IdentityOverview, MissingGitIdentity, ProjectId,
} from '@prometheon/contracts';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNullableString, expectRecord, expectString, expectStringArray, fetchJson, isRecord,
  normalizeBaseUrl,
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
