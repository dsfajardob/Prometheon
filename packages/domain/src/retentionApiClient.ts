import type {
  AgentProfile, DeleteImpactCounts, DeleteImpactPreview, FlowSummary, ProjectId, RetentionItemKind, UndeliveredBranch,
} from '@prometheon/contracts';
import { parseFlowSummary } from './apiClient';
import { parseAgentProfile } from './spec002ApiClient';
import { expectArray, expectNumber, expectRecord, expectString, fetchJson, fetchVoid, normalizeBaseUrl } from './wireHelpers';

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
  };
}
