import type {
  CopySessionDocsRequest, CopySessionDocsResponse, FolderIdentity, GitIdentityReading, GitIdentitySource, IdentityOverview,
  MissingGitIdentity, ProjectId, SessionDocumentItem, SessionDocumentKind, SessionId,
} from '@prometheon/contracts';
import type {
  CardId, DeliveryId, DeliveryRecord, DiffFileStat, DiffFileStatus, Session, TakeBackBlocked, TakeBackPreview, TakenBackMark,
} from '@prometheon/contracts';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNullableString, expectRecord, expectString, expectStringArray, fetchJson, isRecord,
  normalizeBaseUrl, tryParseApiErrorEnvelope,
} from './wireHelpers';
import { expectNumber } from './wireHelpers';
import { parseSession } from './spec003ApiClient';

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

// ─── Take back a delivery and put its cards back on the Backlog ─────────────

/**
 * The session's deliveries and taking one back. `previewTakeBack` is a POST because it runs
 * read-only Git: ask it only when the person opens the take-back for one delivery.
 */
export interface TakeBackApiClient {
  /** `GET /api/sessions/{id}/deliveries`, oldest first. */
  readonly listDeliveries: (sessionId: SessionId) => Promise<DeliveryRecord[]>;
  readonly previewTakeBack: (sessionId: SessionId, deliveryId: DeliveryId) => Promise<TakeBackPreview>;
  /** Answers the delivery, marked taken back; a refusal throws its 409. */
  readonly takeBack: (sessionId: SessionId, deliveryId: DeliveryId) => Promise<DeliveryRecord>;
  /** `POST …/cards/requeue-taken-back`: every taken-back card when `cardIds` is missing. */
  readonly requeueTakenBack: (sessionId: SessionId, cardIds?: readonly CardId[]) => Promise<Session>;
}

function parseTakenBack(value: unknown, field: string): TakenBackMark | null {
  if (value === null || value === undefined) return null;
  const rec = expectRecord(value, field);
  return { revert_commit: expectString(rec['revert_commit'], `${field}.revert_commit`), taken_back_at_utc_ms: expectNumber(rec['taken_back_at_utc_ms'], `${field}.taken_back_at_utc_ms`) };
}

export function parseDeliveryRecord(value: unknown, field = 'DeliveryRecord'): DeliveryRecord {
  const rec = expectRecord(value, field);
  return {
    delivery_id: expectString(rec['delivery_id'], `${field}.delivery_id`),
    repo: expectString(rec['repo'], `${field}.repo`),
    target_branch: expectString(rec['target_branch'], `${field}.target_branch`),
    previous_head: expectString(rec['previous_head'], `${field}.previous_head`),
    delivered_head: expectString(rec['delivered_head'], `${field}.delivered_head`),
    delivered_at_utc_ms: expectNumber(rec['delivered_at_utc_ms'], `${field}.delivered_at_utc_ms`),
    folder_id: expectNullableString(rec['folder_id'], `${field}.folder_id`),
    cards: rec['cards'] == null ? null : expectStringArray(rec['cards'], `${field}.cards`),
    taken_back: parseTakenBack(rec['taken_back'], `${field}.taken_back`),
  };
}

function parseBlocked(value: unknown, field: string): TakeBackBlocked | null {
  if (value === null || value === undefined) return null;
  const rec = expectRecord(value, field);
  const files = (): string[] => (rec['files'] == null ? [] : expectStringArray(rec['files'], `${field}.files`));
  switch (rec['outcome']) {
    case 'refused': return { outcome: 'refused', reason: expectString(rec['reason'], `${field}.reason`), files: files() };
    case 'conflict': return { outcome: 'conflict', files: files() };
    case 'already_taken_back': return { outcome: 'already_taken_back', revert_commit: expectString(rec['revert_commit'], `${field}.revert_commit`) };
    default: throw new Error(`${field}.outcome is not a known take-back block`);
  }
}

export function parseTakeBackPreview(raw: unknown): TakeBackPreview {
  const rec = expectRecord(raw, 'TakeBackPreview');
  return {
    delivery_id: expectString(rec['delivery_id'], 'TakeBackPreview.delivery_id'),
    commits: expectStringArray(rec['commits'], 'TakeBackPreview.commits'),
    files: expectArray(rec['files'], 'TakeBackPreview.files').map((v, i): DiffFileStat => {
      const f = expectRecord(v, `TakeBackPreview.files[${String(i)}]`);
      const status = DIFF_STATUSES.find((s) => s === f['status']);
      if (status === undefined) throw new Error('TakeBackPreview.files.status is not a known change');
      return { path: expectString(f['path'], 'DiffFileStat.path'), status, insertions: expectNumber(f['insertions'], 'DiffFileStat.insertions'), deletions: expectNumber(f['deletions'], 'DiffFileStat.deletions') };
    }),
    cards: expectStringArray(rec['cards'], 'TakeBackPreview.cards'),
    blocked: parseBlocked(rec['blocked'], 'TakeBackPreview.blocked'),
  };
}

const DIFF_STATUSES: readonly DiffFileStatus[] = ['added', 'modified', 'deleted', 'renamed'];

export function createTakeBackApiClient(baseUrl: string): TakeBackApiClient {
  const sessions = `${normalizeBaseUrl(baseUrl)}/api/sessions`;
  const delivery = (sid: SessionId, did: DeliveryId): string => `${sessions}/${encodeURIComponent(sid)}/deliveries/${encodeURIComponent(did)}/take-back`;
  const post = (body: unknown): RequestInit => ({ method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  return {
    listDeliveries: (sid) => fetchJson(`${sessions}/${encodeURIComponent(sid)}/deliveries`, { method: 'GET' }, (raw) =>
      expectArray(raw, 'deliveries').map((v, i) => parseDeliveryRecord(v, `deliveries[${String(i)}]`))),
    previewTakeBack: (sid, did) => fetchJson(`${delivery(sid, did)}/preview`, { method: 'POST' }, parseTakeBackPreview),
    takeBack: (sid, did) => fetchJson(delivery(sid, did), { method: 'POST' }, (raw) => parseDeliveryRecord(raw)),
    requeueTakenBack: (sid, cardIds) =>
      fetchJson(`${sessions}/${encodeURIComponent(sid)}/cards/requeue-taken-back`, post(cardIds === undefined ? {} : { card_ids: [...cardIds] }), (raw) => parseSession(raw)),
  };
}

const TAKE_BACK_SENTENCES = {
  already_taken_back: 'This delivery was already taken back.',
  changes_in_the_way: 'Uncommitted changes in the checkout of the target branch are in the way. Commit or put them aside, then try again.',
  later_commits_conflict: 'Later commits change the same lines, so this delivery cannot be taken back cleanly.',
  take_back_refused: 'This delivery cannot be taken back now.',
  session_busy: 'A step of the session is running. Take it back once it has finished.',
} as const;

const BACK_TO_BACKLOG_SENTENCES = {
  not_taken_back: 'Only cards whose delivery was taken back can go back to the Backlog.',
  card_running: 'The card is running. Stop it first, then send it back to the Backlog.',
  card_has_commits: 'The card branch has commits that are not in the session. Delete or merge them first.',
  uncommitted_changes: 'The card folder has uncommitted changes.',
  card_branch_moved: 'The card branch changed since it was read. Reload the session and try again.',
  card_branch_in_use: 'The card branch is open in another checkout. Close it there, then try again.',
  session_ended: 'This session has ended. Start a new session to redo these cards.',
  no_round_left: 'This session has used all its rounds. Start a new session to redo these cards.',
  session_branch_gone: 'The session branch was tidied away. Start a new session to redo these cards.',
  session_not_reverted: 'The session branch still holds the work that was taken back, so the cards cannot start again from it.',
} as const;

/**
 * Whether a session in round `currentRound` of `maxRounds` has a round left for cards sent back
 * to the Backlog: they never run past its limit. `null` (the limit is not known): the daemon answers.
 */
export function hasRoundLeft(currentRound: number, maxRounds: number | null): boolean {
  return maxRounds === null || currentRound < maxRounds;
}

export type TakeBackRefusalCode = keyof typeof TAKE_BACK_SENTENCES;
export type BackToBacklogRefusalCode = keyof typeof BACK_TO_BACKLOG_SENTENCES;

/** A 409 the daemon answered with a known refusal code: one plain sentence, and the daemon's own words. */
export interface DeliveryRefusal<C extends string> {
  readonly code: C;
  readonly sentence: string;
  readonly detail: string;
}

function parseRefusal<C extends string>(err: unknown, sentences: Readonly<Record<C, string>>): DeliveryRefusal<C> | null {
  if (!(err instanceof Spec002ApiError) || err.status !== 409) return null;
  const code = err.fields[0]?.code;
  const isKnown = (k: string | undefined): k is C => k !== undefined && Object.keys(sentences).includes(k);
  return isKnown(code) ? { code, sentence: sentences[code], detail: err.detail } : null;
}

export function parseTakeBackRefusal(err: unknown): DeliveryRefusal<TakeBackRefusalCode> | null {
  return parseRefusal(err, TAKE_BACK_SENTENCES);
}

export function parseBackToBacklogRefusal(err: unknown): DeliveryRefusal<BackToBacklogRefusalCode> | null {
  return parseRefusal(err, BACK_TO_BACKLOG_SENTENCES);
}

/** What to show for a failed action: the known refusal's sentence with the daemon's detail, else the daemon's message. */
export interface RefusalText {
  readonly sentence: string;
  readonly detail: string | null;
}

export function refusalText(err: unknown, refusal: DeliveryRefusal<string> | null): RefusalText {
  if (refusal !== null) return { sentence: refusal.sentence, detail: refusal.detail.trim().length > 0 && refusal.detail !== refusal.sentence ? refusal.detail : null };
  if (err instanceof Spec002ApiError) return { sentence: err.detail, detail: null };
  return { sentence: err instanceof Error ? err.message : 'The daemon did not answer.', detail: null };
}
