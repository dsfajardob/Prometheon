import type {
  BlobSweepReport, ChosenBranch, DeleteImpactCounts, DeleteImpactPreview, PurgeRequest, RetentionDeletedItem, RetentionItemKind, UndeliveredBranch,
} from '@prometheon/contracts';
import { expectArray, expectNumber, expectRecord, expectString, fetchJson, fetchVoid, normalizeBaseUrl } from './wireHelpers';

const KINDS: readonly RetentionItemKind[] = ['project', 'session', 'flow', 'agent'];

/** A Recently Deleted entry, with the ticked branches its purge also takes away. */
export type RecentlyDeletedEntry = RetentionDeletedItem;

/** The delete preview, with the flows that still run this flow: the daemon refuses the delete while any does. */
export type DeletePreview = DeleteImpactPreview;

/**
 * Archive and the delete preview (FTR-RETENTION). Renames and deletes go through each thing's
 * own update and delete routes; lists leave archived things out unless asked.
 */
export interface RetentionApiClient {
  /** `POST /api/retention/delete-preview/{kind}/{id}`: what a delete removes and keeps; changes nothing. */
  readonly previewDelete: (kind: RetentionItemKind, id: string) => Promise<DeletePreview>;
  /** `POST /api/retention/archive/{kind}/{id}`: archives (`true`) or brings back. */
  readonly setArchived: (kind: RetentionItemKind, id: string, archived: boolean) => Promise<void>;
  /** `GET /api/retention/recently-deleted`: what waits in the bin, the newest first. */
  readonly listRecentlyDeleted: () => Promise<RecentlyDeletedEntry[]>;
  /** `POST /api/retention/restore/{kind}/{id}`: puts a deleted thing back as it was. */
  readonly restore: (kind: RetentionItemKind, id: string) => Promise<void>;
  /**
   * `DELETE /api/retention/purge/{kind}/{id}`: deletes it for good now, with the branches ticked at its delete (the daemon keeps that choice).
   * `deleteRecords` (a project only, asked by the person) also deletes its `<folder>/.prometheon`; without it no body is sent and the records stay.
   */
  readonly purge: (kind: RetentionItemKind, id: string, deleteRecords?: boolean) => Promise<void>;
  /** `POST /api/storage/gc`: removes the stored files no record names any more. */
  readonly cleanUpBlobs: () => Promise<BlobSweepReport>;
}

const optionalNames = (value: unknown, field: string): string[] | undefined =>
  Array.isArray(value) ? value.map((v, i) => expectString(v, `${field}[${String(i)}]`)) : undefined;

function parseChosen(value: unknown, field: string): ChosenBranch {
  const r = expectRecord(value, field);
  return { folder: expectString(r['folder'], `${field}.folder`), branch: expectString(r['branch'], `${field}.branch`) };
}

export function parseRetentionDeletedItem(raw: unknown, field: string): RecentlyDeletedEntry {
  const r = expectRecord(raw, field);
  const kind = KINDS.find((k) => k === r['kind']);
  if (kind === undefined) throw new Error(`Invalid RetentionItemKind for ${field}.kind`);
  const projectId = r['project_id'];
  const folder = r['folder'];
  const chosen = r['delete_branches'];
  const branches = Array.isArray(chosen) ? chosen.map((b, i) => parseChosen(b, `${field}.delete_branches[${String(i)}]`)) : undefined;
  return {
    ...(branches !== undefined ? { delete_branches: branches } : {}),
    kind,
    id: expectString(r['id'], `${field}.id`),
    name: expectString(r['name'], `${field}.name`),
    ...(typeof projectId === 'string' ? { project_id: projectId } : {}),
    ...(typeof folder === 'string' ? { folder } : {}),
    deleted_at_utc_ms: expectNumber(r['deleted_at_utc_ms'], `${field}.deleted_at_utc_ms`),
    restorable_until_utc_ms: expectNumber(r['restorable_until_utc_ms'], `${field}.restorable_until_utc_ms`),
  };
}

export function parseBlobSweepReport(raw: unknown): BlobSweepReport {
  const r = expectRecord(raw, 'BlobSweepReport');
  return { blobs_removed: expectNumber(r['blobs_removed'], 'blobs_removed'), bytes_removed: expectNumber(r['bytes_removed'], 'bytes_removed') };
}

function parseCounts(value: unknown): DeleteImpactCounts {
  const r = expectRecord(value, 'removed');
  const n = (k: keyof DeleteImpactCounts): number => expectNumber(r[k], `removed.${k}`);
  return { sessions: n('sessions'), runs: n('runs'), cards: n('cards'), flows: n('flows'), agents: n('agents'), assets: n('assets') };
}

function parseBranch(value: unknown, field: string): UndeliveredBranch {
  const r = expectRecord(value, field);
  return { folder: expectString(r['folder'], `${field}.folder`), branch: expectString(r['branch'], `${field}.branch`), undelivered_commits: expectNumber(r['undelivered_commits'], `${field}.undelivered_commits`) };
}

export function parseDeleteImpactPreview(raw: unknown): DeletePreview {
  const r = expectRecord(raw, 'DeleteImpactPreview');
  const usedBy = optionalNames(r['used_by_flows'], 'used_by_flows');
  return {
    ...(usedBy !== undefined ? { used_by_flows: usedBy } : {}),
    removed: parseCounts(r['removed']),
    kept_folders: expectArray(r['kept_folders'], 'kept_folders').map((f, i) => expectString(f, `kept_folders[${String(i)}]`)),
    kept_delivered_commits: expectNumber(r['kept_delivered_commits'], 'kept_delivered_commits'),
    undelivered_branches: expectArray(r['undelivered_branches'], 'undelivered_branches').map((b, i) => parseBranch(b, `undelivered_branches[${String(i)}]`)),
    restorable_until_utc_ms: expectNumber(r['restorable_until_utc_ms'], 'restorable_until_utc_ms'),
  };
}

export function createRetentionApiClient(baseUrl: string): RetentionApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const at = (route: string, kind: RetentionItemKind, id: string): string => `${base}/api/retention/${route}/${kind}/${encodeURIComponent(id)}`;
  return {
    previewDelete: (kind, id) => fetchJson(at('delete-preview', kind, id), { method: 'POST' }, parseDeleteImpactPreview),
    setArchived: (kind, id, archived) =>
      fetchVoid(at('archive', kind, id), { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ archived }) }),
    listRecentlyDeleted: () => fetchJson(`${base}/api/retention/recently-deleted`, { method: 'GET' }, (raw) =>
      expectArray(raw, 'RetentionDeletedItem[]').map((d, i) => parseRetentionDeletedItem(d, `RetentionDeletedItem[${String(i)}]`))),
    restore: (kind, id) => fetchVoid(at('restore', kind, id), { method: 'POST' }),
    purge: (kind, id, deleteRecords) => {
      if (deleteRecords !== true) return fetchVoid(at('purge', kind, id), { method: 'DELETE' });
      const body: PurgeRequest = { delete_records: true };
      return fetchVoid(at('purge', kind, id), { method: 'DELETE', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    },
    cleanUpBlobs: () => fetchJson(`${base}/api/storage/gc`, { method: 'POST' }, parseBlobSweepReport),
  };
}
