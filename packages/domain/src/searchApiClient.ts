import type {
  PageMonth, PagedResponse, ProjectId, SearchEntityKind, SearchHit, SearchIndexStatus, SearchQuery, SearchResponse,
  SearchTarget, Session,
} from '@prometheon/contracts';
import { parseSession } from './spec003ApiClient';
import {
  expectArray, expectBoolean, expectNumber, expectRecord, expectString, fetchJson, isRecord, normalizeBaseUrl,
} from './wireHelpers';

/** `GET /api/search`, `POST /api/search/rebuild` and the paged `GET /api/sessions` (EPC-011 FTR-SEARCH). */
export interface SearchApiClient {
  readonly search: (query: SearchQuery) => Promise<SearchResponse>;
  readonly rebuild: () => Promise<SearchIndexStatus>;
  /** One page of sessions, newest change first; `listSessions` answers them all. */
  readonly listSessionsPage: (page: { readonly projectId?: ProjectId; readonly cursor?: string }) => Promise<PagedResponse<Session>>;
}

const KINDS: readonly SearchEntityKind[] = ['project', 'session', 'flow', 'agent', 'turn', 'card', 'document', 'chat', 'summary', 'setting'];
const TARGET_KEYS = [
  'project_id', 'session_id', 'flow_id', 'agent_id', 'turn_id', 'card_id', 'spec_id', 'document_path', 'chat_id', 'setting_section',
] as const satisfies readonly (keyof SearchTarget)[];

/** A hit of a kind this build does not know is dropped (`null`), never shown under a wrong one. */
function parseHit(value: unknown, field: string): SearchHit | null {
  const rec = expectRecord(value, field);
  const kind = KINDS.find((k) => k === rec['kind']);
  if (kind === undefined) return null;
  const rawTarget = isRecord(rec['target']) ? rec['target'] : {};
  const target: SearchTarget = {};
  for (const key of TARGET_KEYS) {
    const id = rawTarget[key];
    if (typeof id === 'string' && id.length > 0) target[key] = id;
  }
  return {
    kind,
    title: expectString(rec['title'], `${field}.title`),
    snippet: expectString(rec['snippet'], `${field}.snippet`),
    matches: expectArray(rec['matches'], `${field}.matches`).map((m, i) => {
      const r = expectRecord(m, `${field}.matches[${String(i)}]`);
      return { start: expectNumber(r['start'], `${field}.matches.start`), end: expectNumber(r['end'], `${field}.matches.end`) };
    }),
    location_label: expectString(rec['location_label'], `${field}.location_label`),
    target,
    updated_at_utc_ms: expectNumber(rec['updated_at_utc_ms'], `${field}.updated_at_utc_ms`),
  };
}

export function parseSearchIndexStatus(value: unknown, field: string = 'SearchIndexStatus'): SearchIndexStatus {
  const rec = expectRecord(value, field);
  const built = rec['last_rebuilt_utc_ms'];
  return {
    stale: expectBoolean(rec['stale'], `${field}.stale`),
    behind_count: expectNumber(rec['behind_count'], `${field}.behind_count`),
    rebuilding: expectBoolean(rec['rebuilding'], `${field}.rebuilding`),
    last_rebuilt_utc_ms: typeof built === 'number' ? built : null,
  };
}

export function parseSearchResponse(value: unknown): SearchResponse {
  const rec = expectRecord(value, 'SearchResponse');
  const hits = expectArray(rec['hits'], 'SearchResponse.hits')
    .map((h, i) => parseHit(h, `SearchResponse.hits[${String(i)}]`))
    .filter((h): h is SearchHit => h !== null);
  const next = rec['next_cursor'];
  return { hits, next_cursor: typeof next === 'string' ? next : null, index: parseSearchIndexStatus(rec['index']) };
}

function parseMonths(value: unknown): PageMonth[] | null {
  if (!Array.isArray(value)) return null;
  return value.map((m, i) => {
    const r = expectRecord(m, `months[${String(i)}]`);
    return { month: expectString(r['month'], 'month'), first_index: expectNumber(r['first_index'], 'first_index'), count: expectNumber(r['count'], 'count') };
  });
}

/** The query string of a search: only the fields that are set. */
export function searchQueryString(query: SearchQuery): string {
  const params = new URLSearchParams({ q: query.q });
  for (const key of ['project_id', 'kind', 'from_utc_ms', 'to_utc_ms', 'cursor', 'limit'] as const) {
    const value = query[key];
    if (value !== null && value !== undefined) params.set(key, String(value));
  }
  return params.toString();
}

export function createSearchApiClient(baseUrl: string): SearchApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  return {
    search: (query) => fetchJson(`${root}/search?${searchQueryString(query)}`, { method: 'GET' }, parseSearchResponse),
    rebuild: () => fetchJson(`${root}/search/rebuild`, { method: 'POST' }, (raw) => parseSearchIndexStatus(raw)),
    listSessionsPage: ({ projectId, cursor }) => {
      const params = new URLSearchParams({ limit: '50' });
      if (projectId !== undefined) params.set('project_id', projectId);
      if (cursor !== undefined) params.set('cursor', cursor);
      return fetchJson(`${root}/sessions?${params.toString()}`, { method: 'GET' }, (raw) => {
        const rec = expectRecord(raw, 'PagedResponse<Session>');
        const next = rec['next_cursor'];
        return {
          items: expectArray(rec['items'], 'items').map((s, i) => parseSession(s, `items[${String(i)}]`)),
          next_cursor: typeof next === 'string' ? next : null,
          months: parseMonths(rec['months']),
        };
      });
    },
  };
}
