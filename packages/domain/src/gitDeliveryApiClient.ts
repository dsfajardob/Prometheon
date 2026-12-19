import type {
  FolderIdentity, GitIdentityReading, GitIdentitySource, IdentityOverview, MissingGitIdentity, ProjectId,
} from '@prometheon/contracts';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNullableString, expectRecord, expectString, expectStringArray, fetchJson, isRecord,
  normalizeBaseUrl,
} from './wireHelpers';

/**
 * `GET /api/git/identity` and `POST /api/git/identity/read`. The GET answers what the daemon
 * last read and never runs Git; only the POST reads again. The app never writes Git config.
 */
export interface GitDeliveryApiClient {
  readonly getIdentity: (projectId?: ProjectId) => Promise<IdentityOverview>;
  readonly readIdentity: (projectId?: ProjectId) => Promise<IdentityOverview>;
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
    folders: expectArray(rec['folders'], 'IdentityOverview.folders').map((v, i): FolderIdentity => {
      const f = expectRecord(v, `IdentityOverview.folders[${String(i)}]`);
      return {
        folder_id: expectString(f['folder_id'], 'FolderIdentity.folder_id'),
        path: expectString(f['path'], 'FolderIdentity.path'),
        reading: parseReading(f['reading'], 'FolderIdentity.reading'),
        differs_from_global: expectBoolean(f['differs_from_global'], 'FolderIdentity.differs_from_global'),
        stale: expectBoolean(f['stale'], 'FolderIdentity.stale'),
      };
    }),
  };
}

export function createGitDeliveryApiClient(baseUrl: string): GitDeliveryApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api/git/identity`;
  const query = (projectId?: ProjectId): string => (projectId === undefined ? '' : `?project_id=${encodeURIComponent(projectId)}`);
  return {
    getIdentity: (projectId) => fetchJson(`${root}${query(projectId)}`, { method: 'GET' }, parseIdentityOverview),
    readIdentity: (projectId) => fetchJson(`${root}/read${query(projectId)}`, { method: 'POST' }, parseIdentityOverview),
  };
}

/** Commands to copy that set the global identity; placeholders, never values. */
export const GLOBAL_IDENTITY_COMMANDS: readonly string[] = [
  'git config --global user.name "<your name>"',
  'git config --global user.email "<your email>"',
];

/** `unknown`: never read; `missing`: read, and Git has no identity there. */
export type FolderIdentityState = 'unknown' | 'missing' | 'differs' | 'same';

export function folderIdentityState(folder: FolderIdentity): FolderIdentityState {
  if (folder.reading == null) return folder.stale ? 'unknown' : 'missing';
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

/** The identity blockers of a refused launch (422 `missing_git_identity` / `git_identity_unreadable`). */
export function gitIdentityBlockers(err: unknown): readonly GitIdentityBlocker[] {
  if (!(err instanceof Spec002ApiError)) return [];
  return err.fields
    .filter((f) => f.code === 'missing_git_identity' || f.code === 'git_identity_unreadable')
    .map((f) => {
      const [message = '', ...commands] = f.message.split('\n');
      return { message, commands: commands.filter((c) => c.trim().length > 0) };
    });
}

/** `SessionPreflightResponse.missing_git_identity`; null when the daemon sent none. */
export function parseMissingGitIdentities(value: unknown): MissingGitIdentity[] | null {
  if (value === null || value === undefined) return null;
  return expectArray(value, 'missing_git_identity').map((v, i) => {
    const m = expectRecord(v, `missing_git_identity[${String(i)}]`);
    return { folder_id: expectString(m['folder_id'], 'folder_id'), path: expectString(m['path'], 'path'), commands: expectStringArray(m['commands'], 'commands') };
  });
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
