import type {
  AgentProfile,
  EntityVersionDetail,
  EntityVersionSummary,
  FlowGraph,
  PromptTarget,
  RecentlyDeletedItem,
  Value,
  VersionDiffResponse,
  VersionOrigin,
  VersionedEntityKind,
} from '@prometheon/contracts';
import { parseFlowGraph } from './apiClient';
import { parseAgentProfile } from './spec002ApiClient';
import {
  expectArray,
  expectNullableNumber,
  expectNumber,
  expectRecord,
  expectString,
  extractConcurrencyConflict,
  fetchJson,
  fetchVoid,
  isRecord,
  normalizeBaseUrl,
  parseConcurrencyConflictPayload,
  parseVersionDiffEntry,
  tryParseConcurrencyConflictPayload,
} from './wireHelpers';

export {
  extractConcurrencyConflict,
  parseConcurrencyConflictPayload,
  tryParseConcurrencyConflictPayload,
};

export interface VersionsApiClient {
  listVersions(
    kind: VersionedEntityKind,
    id: string,
  ): Promise<EntityVersionSummary[]>;
  listPromptHistory?(target: PromptTarget): Promise<EntityVersionSummary[]>;
  getVersion(
    kind: VersionedEntityKind,
    id: string,
    revision: number,
  ): Promise<EntityVersionDetail>;
  diffVersions(
    kind: VersionedEntityKind,
    id: string,
    from: number,
    to: number,
  ): Promise<VersionDiffResponse>;
  /** With `ifMatch`, refused (409) when the definition was saved since that revision. */
  restoreVersion(
    kind: VersionedEntityKind,
    id: string,
    revision: number,
    ifMatch?: number,
  ): Promise<EntityVersionDetail>;
  listDeletedItems(): Promise<RecentlyDeletedItem[]>;
  restoreDeletedItem(
    kind: VersionedEntityKind,
    id: string,
  ): Promise<AgentProfile | FlowGraph>;
  purgeDeletedItem(kind: VersionedEntityKind, id: string): Promise<void>;
}

function entityCollectionPath(kind: VersionedEntityKind): 'agents' | 'flows' {
  switch (kind) {
    case 'agent':
      return 'agents';
    case 'flow':
      return 'flows';
    default:
      return kind satisfies never;
  }
}

function parseVersionedEntityKind(
  value: unknown,
  field: string,
): VersionedEntityKind {
  switch (value) {
    case 'agent':
    case 'flow':
      return value;
    default:
      throw new Error(`Invalid VersionedEntityKind for ${field}`);
  }
}

function parseJsonValue(value: unknown, field: string): Value {
  if (
    value === null ||
    typeof value === 'boolean' ||
    typeof value === 'string'
  ) {
    return value;
  }
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) {
      throw new Error(`Expected finite number for ${field}`);
    }
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item, idx) =>
      parseJsonValue(item, `${field}[${String(idx)}]`),
    );
  }
  if (isRecord(value)) {
    const out: { [key in string]: Value } = {};
    for (const [k, v] of Object.entries(value)) {
      out[k] = parseJsonValue(v, `${field}.${k}`);
    }
    return out;
  }
  throw new Error(`Invalid JSON value for ${field}`);
}

function parseVersionOrigin(
  value: unknown,
  field: string,
): VersionOrigin | null {
  if (value == null) return null;
  const r = expectRecord(value, field);
  switch (r['kind']) {
    case 'manual_edit':
    case 'restore':
    case 'original':
      return { kind: r['kind'] };
    case 'lab_experiment':
      return {
        kind: 'lab_experiment',
        experiment_id: expectString(r['experiment_id'], `${field}.experiment_id`),
      };
    case 'accepted_proposal':
      return {
        kind: 'accepted_proposal',
        proposal_id: expectString(r['proposal_id'], `${field}.proposal_id`),
      };
    default:
      return null;
  }
}

export function parseEntityVersionSummary(
  value: unknown,
  field: string,
): EntityVersionSummary {
  const r = expectRecord(value, field);
  const restoredFrom = expectNullableNumber(
    r['restored_from'],
    `${field}.restored_from`,
  );
  const origin = parseVersionOrigin(r['origin'], `${field}.origin`);
  const promptChange =
    r['prompt_change'] == null
      ? null
      : parseVersionDiffEntry(r['prompt_change'], `${field}.prompt_change`);
  return {
    revision: expectNumber(r['revision'], `${field}.revision`),
    saved_at_utc_ms: expectNumber(
      r['saved_at_utc_ms'],
      `${field}.saved_at_utc_ms`,
    ),
    summary: expectString(r['summary'], `${field}.summary`),
    ...(restoredFrom !== null ? { restored_from: restoredFrom } : {}),
    ...(origin !== null ? { origin } : {}),
    ...(promptChange !== null ? { prompt_change: promptChange } : {}),
  };
}

export function parseEntityVersionDetail(
  value: unknown,
  field: string,
): EntityVersionDetail {
  const r = expectRecord(value, field);
  return {
    version: parseEntityVersionSummary(r['version'], `${field}.version`),
    definition: parseJsonValue(r['definition'], `${field}.definition`),
  };
}

export function parseVersionDiffResponse(
  value: unknown,
  field: string,
): VersionDiffResponse {
  const r = expectRecord(value, field);
  const entries = expectArray(r['entries'], `${field}.entries`).map(
    (entry, idx) => parseVersionDiffEntry(entry, `${field}.entries[${String(idx)}]`),
  );
  return {
    from: expectNumber(r['from'], `${field}.from`),
    to: expectNumber(r['to'], `${field}.to`),
    entries,
  };
}

function parseRecentlyDeletedItem(
  value: unknown,
  field: string,
): RecentlyDeletedItem {
  const r = expectRecord(value, field);
  return {
    kind: parseVersionedEntityKind(r['kind'], `${field}.kind`),
    id: expectString(r['id'], `${field}.id`),
    name: expectString(r['name'], `${field}.name`),
    deleted_at_utc_ms: expectNumber(
      r['deleted_at_utc_ms'],
      `${field}.deleted_at_utc_ms`,
    ),
  };
}

export function createVersionsApiClient(baseUrl: string): VersionsApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const versionBase = (kind: VersionedEntityKind, id: string): string =>
    `${base}/api/${entityCollectionPath(kind)}/${encodeURIComponent(id)}/versions`;

  return {
    listVersions: (kind, id) =>
      fetchJson(versionBase(kind, id), { method: 'GET' }, (raw) =>
        expectArray(raw, 'EntityVersionSummary[]').map((item, idx) =>
          parseEntityVersionSummary(item, `versions[${String(idx)}]`),
        ),
      ),

    listPromptHistory: (target) => {
      const kind: VersionedEntityKind =
        target.kind === 'flow_node_task' ? 'flow' : 'agent';
      const id =
        target.kind === 'flow_node_task' ? target.flow_id : target.agent_id;
      const qs = new URLSearchParams(
        target.kind === 'flow_node_task'
          ? { prompt_target: target.kind, node_id: target.node_id }
          : { prompt_target: target.kind },
      ).toString();
      return fetchJson(`${versionBase(kind, id)}?${qs}`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'EntityVersionSummary[]').map((item, idx) =>
          parseEntityVersionSummary(item, `versions[${String(idx)}]`),
        ),
      );
    },

    getVersion: (kind, id, revision) =>
      fetchJson(
        `${versionBase(kind, id)}/${encodeURIComponent(String(revision))}`,
        { method: 'GET' },
        (raw) => parseEntityVersionDetail(raw, 'EntityVersionDetail'),
      ),

    diffVersions: (kind, id, from, to) => {
      const qs = new URLSearchParams({
        from: String(from),
        to: String(to),
      }).toString();
      return fetchJson(
        `${versionBase(kind, id)}/diff?${qs}`,
        { method: 'GET' },
        (raw) => parseVersionDiffResponse(raw, 'VersionDiffResponse'),
      );
    },

    restoreVersion: (kind, id, revision, ifMatch) =>
      fetchJson(
        `${versionBase(kind, id)}/${encodeURIComponent(String(revision))}/restore`,
        ifMatch === undefined
          ? { method: 'POST' }
          : { method: 'POST', headers: { 'If-Match': `"${String(ifMatch)}"` } },
        (raw) => parseEntityVersionDetail(raw, 'EntityVersionDetail'),
      ),

    listDeletedItems: () =>
      fetchJson(`${base}/api/deleted-items`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'RecentlyDeletedItem[]').map((item, idx) =>
          parseRecentlyDeletedItem(item, `deletedItems[${String(idx)}]`),
        ),
      ),

    restoreDeletedItem: (kind, id) =>
      fetchJson(
        `${base}/api/deleted-items/${encodeURIComponent(kind)}/${encodeURIComponent(id)}/restore`,
        { method: 'POST' },
        (raw) =>
          kind === 'agent'
            ? parseAgentProfile(raw, 'AgentProfile')
            : parseFlowGraph(raw, 'FlowGraph'),
      ),

    purgeDeletedItem: (kind, id) =>
      fetchVoid(
        `${base}/api/deleted-items/${encodeURIComponent(kind)}/${encodeURIComponent(id)}`,
        { method: 'DELETE' },
      ),
  };
}
