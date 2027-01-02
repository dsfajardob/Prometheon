import type {
  AssetCatalogId, AssetHandle, Blake3Hash, ProjectId, AssetCatalogRecord, AssetDetailResponse, AssetInProject, AssetMadeBy, AssetMeasures,
  AssetSource, AssetTaken, AssetTry, SceneFile, SceneManifest, SessionAssetsResponse, SessionId,
} from '@prometheon/contracts';
import { parseAssetHandle } from './apiClient';
import { parseAssetUsedBy } from './mediaReviewApiClient';
import {
  expectArray, expectBoolean, expectNumber, expectRecord, expectString, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** Reads a session's collected files: a page of the list, one file with its versions, and its bytes. */
export interface AssetCatalogApiClient {
  readonly listSessionAssets: (sessionId: SessionId, page?: AssetsPage) => Promise<SessionAssetsResponse>;
  readonly getSessionAsset: (sessionId: SessionId, assetId: AssetCatalogId) => Promise<AssetDetailResponse>;
  /** Where the kept bytes are served, with the type the daemon read from them. */
  readonly assetContentUrl: (sessionId: SessionId, assetId: AssetCatalogId) => string;
  /** `POST /api/assets`: a pasted or picked PNG, JPEG or WebP picture into the project's CAS; a 413 or 422 rejects with the daemon's sentence. */
  readonly uploadProjectPicture?: ((projectId: ProjectId, file: File) => Promise<AssetHandle>) | undefined;
  /** Where a picture of the workspace CAS is served. */
  readonly pictureUrl?: ((hash: Blake3Hash) => string) | undefined;
}

export interface AssetsPage {
  /** The `next_before` of the page before. */
  readonly before?: AssetCatalogId | undefined;
  readonly limit?: number | undefined;
  /** When true, includes assets collected by child sessions in this session's tree (`?tree=true`). */
  readonly tree?: boolean | undefined;
}

type Parse<T> = (value: unknown, field: string) => T;

/** `key?: T | null`: missing stays missing, null stays null, anything else must parse. */
function optionalNullable<K extends string, T>(rec: Record<string, unknown>, key: K, field: string, parse: Parse<T>): { [P in K]?: T | null } {
  const out: { [P in K]?: T | null } = {};
  const raw = rec[key];
  if (raw !== undefined) out[key] = raw === null ? null : parse(raw, `${field}.${key}`);
  return out;
}

const list = <T>(parse: Parse<T>): Parse<T[]> => (value, field) =>
  expectArray(value, field).map((item, index) => parse(item, `${field}[${String(index)}]`));

function parseMeasures(value: unknown, field: string): AssetMeasures {
  const rec = expectRecord(value, field);
  return {
    ...optionalNullable(rec, 'width_px', field, expectNumber),
    ...optionalNullable(rec, 'height_px', field, expectNumber),
    ...optionalNullable(rec, 'duration_ms', field, expectNumber),
    ...optionalNullable(rec, 'file_count', field, expectNumber),
    ...optionalNullable(rec, 'total_bytes', field, expectNumber),
  };
}

// Read strictly: a page that does not know a new way of making must not guess one.
function parseMadeBy(value: unknown, field: string): AssetMadeBy {
  const rec = expectRecord(value, field);
  if (rec['by'] === 'try') return { by: 'try', try_id: expectString(rec['try_id'], `${field}.try_id`) };
  if (rec['by'] === 'not_reported') return { by: 'not_reported' };
  throw new Error(`Invalid AssetMadeBy for ${field}`);
}

const IN_PROJECT: readonly AssetInProject[] = ['same', 'changed', 'not_there', 'not_checked'];

function parseInProject(value: unknown, field: string): AssetInProject {
  const found = IN_PROJECT.find((entry) => entry === value);
  if (found === undefined) throw new Error(`Invalid AssetInProject for ${field}`);
  return found;
}

/** One kept content of one path, as the daemon wrote it; its kind is read by `readAssetKind`. */
export function parseAssetCatalogRecord(value: unknown, field: string): AssetCatalogRecord {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const num = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  return {
    id: str('id'),
    ...optionalNullable(rec, 'session_id', field, expectString),
    ...optionalNullable(rec, 'turn_id', field, expectString),
    ...optionalNullable(rec, 'card_id', field, expectString),
    run_id: str('run_id'),
    node_id: str('node_id'),
    iteration: num('iteration'),
    ...optionalNullable(rec, 'invocation_id', field, expectString),
    ...optionalNullable(rec, 'agent_id', field, expectString),
    ...optionalNullable(rec, 'folder_id', field, expectString),
    relative_path: str('relative_path'),
    file: parseAssetHandle(rec['file'], `${field}.file`),
    ...optionalNullable(rec, 'measures', field, parseMeasures),
    ...optionalNullable(rec, 'description', field, expectString),
    made_by: parseMadeBy(rec['made_by'], `${field}.made_by`),
    version: num('version'),
    ...optionalNullable(rec, 'in_lfs', field, expectBoolean),
    collected_at_utc_ms: num('collected_at_utc_ms'),
    ...optionalNullable(rec, 'source_path', field, expectString),
    ...optionalNullable(rec, 'preview_file', field, parseAssetHandle),
  };
}

export function parseSessionAssetsResponse(value: unknown, field = 'SessionAssetsResponse'): SessionAssetsResponse {
  const rec = expectRecord(value, field);
  return {
    assets: list(parseAssetCatalogRecord)(rec['assets'], `${field}.assets`),
    ...optionalNullable(rec, 'next_before', field, expectString),
  };
}

function parseSource(value: unknown, field: string): AssetSource {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  switch (rec['from']) {
    case 'template': {
      const values = Object.entries(expectRecord(rec['values'], `${field}.values`))
        .map(([key, raw]): [string, string] => [key, expectString(raw, `${field}.values.${key}`)]);
      return { from: 'template', template_id: str('template_id'), values: Object.fromEntries(values) };
    }
    case 'picture': return {
      from: 'picture',
      prompt: str('prompt'),
      ...optionalNullable(rec, 'size', field, (raw, at) => {
        const size = expectRecord(raw, at);
        return { width: expectNumber(size['width'], `${at}.width`), height: expectNumber(size['height'], `${at}.height`) };
      }),
      ...optionalNullable(rec, 'seed', field, expectString),
      ...(rec['references'] !== undefined ? { references: list(parseAssetHandle)(rec['references'], `${field}.references`) } : {}),
    };
    case 'by_hand': return { from: 'by_hand', request_id: str('request_id') };
    case 'code': return { from: 'code' };
    case 'tool': return { from: 'tool' };
    default: throw new Error(`Invalid AssetSource for ${field}`);
  }
}

function parseTaken(value: unknown, field: string): AssetTaken {
  const rec = expectRecord(value, field);
  return {
    relative_path: expectString(rec['relative_path'], `${field}.relative_path`),
    candidates: list(parseAssetHandle)(rec['candidates'], `${field}.candidates`),
    taken_index: expectNumber(rec['taken_index'], `${field}.taken_index`),
    ...optionalNullable(rec, 'notice', field, expectString),
    at_utc_ms: expectNumber(rec['at_utc_ms'], `${field}.at_utc_ms`),
    ...optionalNullable(rec, 'description', field, expectString),
  };
}

function parseTry(value: unknown, field: string): AssetTry {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  return {
    id: str('id'),
    ...optionalNullable(rec, 'session_id', field, expectString),
    ...optionalNullable(rec, 'turn_id', field, expectString),
    ...optionalNullable(rec, 'card_id', field, expectString),
    run_id: str('run_id'),
    node_id: str('node_id'),
    invocation_id: str('invocation_id'),
    agent_id: str('agent_id'),
    name: str('name'),
    try_number: expectNumber(rec['try_number'], `${field}.try_number`),
    source: parseSource(rec['source'], `${field}.source`),
    ...optionalNullable(rec, 'taken', field, parseTaken),
    started_at_utc_ms: expectNumber(rec['started_at_utc_ms'], `${field}.started_at_utc_ms`),
  };
}

function parseSceneFile(value: unknown, field: string): SceneFile {
  const rec = expectRecord(value, field);
  return {
    path: expectString(rec['path'], `${field}.path`),
    hash: expectString(rec['hash'], `${field}.hash`),
    mime: expectString(rec['mime'], `${field}.mime`),
    size_bytes: expectNumber(rec['size_bytes'], `${field}.size_bytes`),
  };
}

function parseScene(value: unknown, field: string): SceneManifest {
  const rec = expectRecord(value, field);
  return { entry: expectString(rec['entry'], `${field}.entry`), files: list(parseSceneFile)(rec['files'], `${field}.files`) };
}

export function parseAssetDetailResponse(value: unknown, field = 'AssetDetailResponse'): AssetDetailResponse {
  const rec = expectRecord(value, field);
  return {
    asset: parseAssetCatalogRecord(rec['asset'], `${field}.asset`),
    versions: list(parseAssetCatalogRecord)(rec['versions'], `${field}.versions`),
    ...optionalNullable(rec, 'made', field, parseTry),
    ...optionalNullable(rec, 'scene', field, parseScene),
    in_project: parseInProject(rec['in_project'], `${field}.in_project`),
    ...optionalNullable(rec, 'used_by', field, list(parseAssetUsedBy)),
  };
}

export function createAssetCatalogApiClient(baseUrl: string): AssetCatalogApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const assetsOf = (sessionId: SessionId): string => `${base}/api/sessions/${encodeURIComponent(sessionId)}/assets`;
  return {
    listSessionAssets: (sessionId, page) => {
      const query = new URLSearchParams();
      if (page?.before !== undefined) query.set('before', page.before);
      if (page?.limit !== undefined) query.set('limit', String(page.limit));
      if (page?.tree === true) query.set('tree', 'true');
      const qs = query.toString();
      return fetchJson(`${assetsOf(sessionId)}${qs.length > 0 ? `?${qs}` : ''}`, { method: 'GET' }, parseSessionAssetsResponse);
    },
    getSessionAsset: (sessionId, assetId) =>
      fetchJson(`${assetsOf(sessionId)}/${encodeURIComponent(assetId)}`, { method: 'GET' }, parseAssetDetailResponse),
    assetContentUrl: (sessionId, assetId) => `${assetsOf(sessionId)}/${encodeURIComponent(assetId)}/content`,
    uploadProjectPicture: (projectId, file) => {
      const query = new URLSearchParams({ project_id: projectId });
      if (file.name.trim().length > 0) query.set('name', file.name);
      return fetchJson(`${base}/api/assets?${query.toString()}`, { method: 'POST', body: file }, (raw) => parseAssetHandle(raw, 'asset'));
    },
    pictureUrl: (hash) => `${base}/api/assets/${encodeURIComponent(hash)}`,
  };
}
