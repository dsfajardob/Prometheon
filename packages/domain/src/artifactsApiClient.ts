import type { ArtifactFilter, ArtifactRecord, ArtifactType } from '@prometheon/contracts';
import {
  expectArray, expectNullableString, expectNumber, expectRecord, expectString,
  fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** Reads the artifacts of the workspace stores: a filtered list and each file's sandboxed content. */
export interface ArtifactsApiClient {
  readonly listArtifacts: (filter: ArtifactFilter) => Promise<readonly ArtifactRecord[]>;
  readonly contentUrl: (id: string) => string;
  readonly loadText: (id: string) => Promise<string>;
}

const ARTIFACT_TYPES: readonly ArtifactType[] = [
  'document', 'plan', 'brief', 'code_diff', 'test_report',
  'review', 'log_bundle', 'image', 'structured_output', 'attachment',
];

function parseArtifactType(value: unknown, field: string): ArtifactType {
  const found = ARTIFACT_TYPES.find((type) => type === value);
  if (found === undefined) {
    throw new Error(`${field} must be an artifact type`);
  }
  return found;
}

export function parseArtifactRecord(value: unknown, field: string): ArtifactRecord {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const num = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  const opt = (key: string): string | null => expectNullableString(rec[key], `${field}.${key}`);
  return {
    id: str('id'),
    session_id: str('session_id'),
    turn_id: str('turn_id'),
    ...(rec['card_id'] !== undefined ? { card_id: opt('card_id') } : {}),
    ...(rec['chat_id'] !== undefined ? { chat_id: opt('chat_id') } : {}),
    ...(rec['invocation_id'] !== undefined ? { invocation_id: opt('invocation_id') } : {}),
    producer: str('producer'),
    iteration: num('iteration'),
    name: str('name'),
    relative_path: str('relative_path'),
    type: parseArtifactType(rec['type'], `${field}.type`),
    mime: str('mime'),
    blake3_hash: str('blake3_hash'),
    size_bytes: num('size_bytes'),
    created_at_utc_ms: num('created_at_utc_ms'),
  };
}

export function createArtifactsApiClient(baseUrl: string): ArtifactsApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const contentUrl = (id: string): string => `${base}/api/artifacts/${encodeURIComponent(id)}/content`;
  return {
    listArtifacts: (filter) => {
      const query = new URLSearchParams();
      for (const [key, value] of Object.entries(filter)) {
        if (typeof value === 'string' && value.length > 0) {
          query.set(key, value);
        }
      }
      return fetchJson(`${base}/api/artifacts?${query.toString()}`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'artifacts').map((item, index) => parseArtifactRecord(item, `artifacts[${String(index)}]`)),
      );
    },
    contentUrl,
    loadText: async (id) => {
      const response = await fetch(contentUrl(id), { method: 'GET' });
      if (!response.ok) {
        throw new Error(`Failed to load artifact (HTTP ${String(response.status)})`);
      }
      return response.text();
    },
  };
}
