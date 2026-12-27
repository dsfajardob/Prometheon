import type {
  AgentProfile, BlobSweepReport, DeleteImpactCounts, DeleteImpactPreview, FlowSummary, ProjectId, RetentionDeletedItem,
  RetentionItemKind, UndeliveredBranch,
} from '@prometheon/contracts';
import { parseFlowSummary } from './apiClient';
import { parseAgentProfile } from './spec002ApiClient';
import { expectArray, expectNumber, expectRecord, expectString, fetchJson, fetchVoid, normalizeBaseUrl } from './wireHelpers';

const KINDS: readonly RetentionItemKind[] = ['project', 'session', 'flow', 'agent'];

/**
 * Archive and the delete preview (FTR-RETENTION). Renames and deletes go through each thing's
 * own update and delete routes; lists leave archived things out unless asked.
 */
export interface RetentionApiClient {
  /** `POST /api/retention/delete-preview/{kind}/{id}`: what a delete removes and keeps; changes nothing. */
  readonly previewDelete: (kind: RetentionItemKind, id: string) => Promise<DeleteImpactPreview>;
  /** `POST /api/retention/archive/{kind}/{id}`: archives (`true`) or brings back. */
  readonly setArchived: (kind: RetentionItemKind, id: string, archived: boolean) => Promise<void>;
  /** The archived agents the everyday list leaves out. */
  readonly listArchivedAgents: (projectId?: ProjectId) => Promise<AgentProfile[]>;
  /** The archived flows the everyday list leaves out. */
  readonly listArchivedFlows: () => Promise<FlowSummary[]>;
  /** `GET /api/retention/recently-deleted`: what waits in the bin, the newest first. */
  readonly listRecentlyDeleted: () => Promise<RetentionDeletedItem[]>;
  /** `POST /api/retention/restore/{kind}/{id}`: puts a deleted thing back as it was. */
  readonly restore: (kind: RetentionItemKind, id: string) => Promise<void>;
  /** `DELETE /api/retention/purge/{kind}/{id}`: deletes it for good now. */
  readonly purge: (kind: RetentionItemKind, id: string) => Promise<void>;
  /** `POST /api/storage/gc`: removes the stored files no record names any more. */
  readonly cleanUpBlobs: () => Promise<BlobSweepReport>;
}

export function parseRetentionDeletedItem(raw: unknown, field: string): RetentionDeletedItem {
  const r = expectRecord(raw, field);
  const kind = KINDS.find((k) => k === r['kind']);
  if (kind === undefined) throw new Error(`Invalid RetentionItemKind for ${field}.kind`);
  const projectId = r['project_id'];
  return {
    kind,
    id: expectString(r['id'], `${field}.id`),
    name: expectString(r['name'], `${field}.name`),
    ...(typeof projectId === 'string' ? { project_id: projectId } : {}),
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

export function parseDeleteImpactPreview(raw: unknown): DeleteImpactPreview {
  const r = expectRecord(raw, 'DeleteImpactPreview');
  return {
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
    listArchivedAgents: async (projectId) => {
      const scope = projectId !== undefined ? `&project_id=${encodeURIComponent(projectId)}` : '';
      const all = await fetchJson(`${base}/api/agents?include_archived=true${scope}`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'AgentProfile[]').map((a, i) => parseAgentProfile(a, `AgentProfile[${String(i)}]`)));
      return all.filter((a) => a.archived_at_utc_ms != null || a.ui_meta?.archived === true);
    },
    listArchivedFlows: async () => {
      const all = await fetchJson(`${base}/api/flows?include_archived=true`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'FlowSummary[]').map((f, i) => parseFlowSummary(f, `FlowSummary[${String(i)}]`)));
      return all.filter((f) => f.archived_at_utc_ms != null);
    },
    listRecentlyDeleted: () => fetchJson(`${base}/api/retention/recently-deleted`, { method: 'GET' }, (raw) =>
      expectArray(raw, 'RetentionDeletedItem[]').map((d, i) => parseRetentionDeletedItem(d, `RetentionDeletedItem[${String(i)}]`))),
    restore: (kind, id) => fetchVoid(at('restore', kind, id), { method: 'POST' }),
    purge: (kind, id) => fetchVoid(at('purge', kind, id), { method: 'DELETE' }),
    cleanUpBlobs: () => fetchJson(`${base}/api/storage/gc`, { method: 'POST' }, parseBlobSweepReport),
  };
}
