import type {
  AssetCatalogId, AssetDiffPair, AssetDiffSide, AssetMeasures, AssetUsedBy, CandidateSwap, CardId,
  MediaCommentAnchor, ReportAssetEntry, ReviewComment, SelectCandidateRequest, SelectCandidateResponse,
  SessionId, SessionReportAssetManifest,
} from '@prometheon/contracts';
import { readAssetKind } from '@prometheon/contracts';
// spec003ApiClient's `parseReviewComment` calls `parseReviewCommentMediaFields` below;
// both call each other only from inside functions.
import { parseReviewComment } from './spec003ApiClient';
import { expectArray, expectBoolean, expectNumber, expectRecord, expectString, fetchJson, normalizeBaseUrl } from './wireHelpers';

/** Daemon API client for media review diffs, zero-regeneration candidate swaps, and report asset manifests. */
export interface MediaReviewApiClient {
  /** `GET /api/sessions/{id}/assets/{asset_id}/diff-pair`. */
  readonly getAssetDiffPair: (sessionId: SessionId, assetId: AssetCatalogId) => Promise<AssetDiffPair>;
  /** `POST /api/sessions/{id}/cards/{card_id}/select-candidate`. */
  readonly selectCandidate: (sessionId: SessionId, cardId: CardId, req: SelectCandidateRequest) => Promise<SelectCandidateResponse>;
  /** `GET /api/sessions/{id}/assets/report-manifest`. */
  readonly getSessionReportAssetManifest: (sessionId: SessionId) => Promise<SessionReportAssetManifest>;
}

type Parse<T> = (value: unknown, field: string) => T;

function optionalNullable<K extends string, T>(
  rec: Record<string, unknown>,
  key: K,
  field: string,
  parse: Parse<T>,
): { [P in K]?: T | null } {
  const out: { [P in K]?: T | null } = {};
  const raw = rec[key];
  if (raw !== undefined) out[key] = raw === null ? null : parse(raw, `${field}.${key}`);
  return out;
}

function expectNonNegInt(value: unknown, field: string): number {
  const n = expectNumber(value, field);
  if (!Number.isInteger(n) || n < 0) throw new Error(`Expected non-negative integer for ${field}`);
  return n;
}

function parseAssetMeasures(value: unknown, field: string): AssetMeasures {
  const rec = expectRecord(value, field);
  return {
    ...optionalNullable(rec, 'width_px', field, expectNonNegInt),
    ...optionalNullable(rec, 'height_px', field, expectNonNegInt),
    ...optionalNullable(rec, 'duration_ms', field, expectNonNegInt),
    ...optionalNullable(rec, 'file_count', field, expectNonNegInt),
    ...optionalNullable(rec, 'total_bytes', field, expectNonNegInt),
  };
}

export function parseMediaCommentAnchor(value: unknown, field: string = 'MediaCommentAnchor'): MediaCommentAnchor {
  const rec = expectRecord(value, field);
  switch (rec['kind']) {
    case 'image_point':
      return { kind: 'image_point', x_norm: expectNumber(rec['x_norm'], `${field}.x_norm`), y_norm: expectNumber(rec['y_norm'], `${field}.y_norm`) };
    case 'image_box':
      return {
        kind: 'image_box',
        x_norm: expectNumber(rec['x_norm'], `${field}.x_norm`),
        y_norm: expectNumber(rec['y_norm'], `${field}.y_norm`),
        width_norm: expectNumber(rec['width_norm'], `${field}.width_norm`),
        height_norm: expectNumber(rec['height_norm'], `${field}.height_norm`),
      };
    case 'media_timestamp':
      return {
        kind: 'media_timestamp',
        start_ms: expectNonNegInt(rec['start_ms'], `${field}.start_ms`),
        ...optionalNullable(rec, 'end_ms', field, expectNonNegInt),
      };
    case 'candidate_choice':
      return {
        kind: 'candidate_choice',
        try_id: expectString(rec['try_id'], `${field}.try_id`),
        candidate_index: expectNonNegInt(rec['candidate_index'], `${field}.candidate_index`),
      };
    default:
      throw new Error(`Invalid MediaCommentAnchor.kind for ${field}`);
  }
}

/** Parses optional `asset_id` and `media_anchor` fields on a `ReviewComment` wire record. */
export function parseReviewCommentMediaFields(
  rec: Record<string, unknown>,
  field: string,
): Pick<ReviewComment, 'asset_id' | 'media_anchor'> {
  return {
    ...optionalNullable(rec, 'asset_id', field, expectString),
    ...optionalNullable(rec, 'media_anchor', field, parseMediaCommentAnchor),
  };
}

export function parseAssetDiffSide(value: unknown, field: string = 'AssetDiffSide'): AssetDiffSide {
  const rec = expectRecord(value, field);
  return {
    ...optionalNullable(rec, 'asset_id', field, expectString),
    ...optionalNullable(rec, 'commit_sha', field, expectString),
    ...optionalNullable(rec, 'folder_id', field, expectString),
    relative_path: expectString(rec['relative_path'], `${field}.relative_path`),
    kind: readAssetKind(expectString(rec['kind'], `${field}.kind`)),
    mime: expectString(rec['mime'], `${field}.mime`),
    size_bytes: expectNonNegInt(rec['size_bytes'], `${field}.size_bytes`),
    ...optionalNullable(rec, 'version', field, expectNonNegInt),
    ...optionalNullable(rec, 'measures', field, parseAssetMeasures),
    ...optionalNullable(rec, 'svg_text', field, expectString),
  };
}

export function parseAssetDiffPair(value: unknown, field: string = 'AssetDiffPair'): AssetDiffPair {
  const rec = expectRecord(value, field);
  switch (rec['change']) {
    case 'added':
      return { change: 'added', after: parseAssetDiffSide(rec['after'], `${field}.after`) };
    case 'modified':
      return {
        change: 'modified',
        before: parseAssetDiffSide(rec['before'], `${field}.before`),
        after: parseAssetDiffSide(rec['after'], `${field}.after`),
      };
    case 'removed':
      return { change: 'removed', before: parseAssetDiffSide(rec['before'], `${field}.before`) };
    default:
      throw new Error(`Invalid AssetDiffPair.change for ${field}`);
  }
}

export function parseCandidateSwap(value: unknown, field: string = 'CandidateSwap'): CandidateSwap {
  const rec = expectRecord(value, field);
  return {
    comment_id: expectString(rec['comment_id'], `${field}.comment_id`),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    card_id: expectString(rec['card_id'], `${field}.card_id`),
    asset_id: expectString(rec['asset_id'], `${field}.asset_id`),
    try_id: expectString(rec['try_id'], `${field}.try_id`),
    candidate_index: expectNonNegInt(rec['candidate_index'], `${field}.candidate_index`),
    created_at_ms: expectNumber(rec['created_at_ms'], `${field}.created_at_ms`),
    ...optionalNullable(rec, 'applied_at_ms', field, expectNumber),
  };
}

export function parseSelectCandidateResponse(value: unknown, field: string = 'SelectCandidateResponse'): SelectCandidateResponse {
  const rec = expectRecord(value, field);
  return { comment: parseReviewComment(rec['comment'], `${field}.comment`), swap: parseCandidateSwap(rec['swap'], `${field}.swap`) };
}

export function parseAssetUsedBy(value: unknown, field: string = 'AssetUsedBy'): AssetUsedBy {
  const rec = expectRecord(value, field);
  switch (rec['by']) {
    case 'card':
      return { by: 'card', card_id: expectString(rec['card_id'], `${field}.card_id`) };
    case 'turn':
      return { by: 'turn', turn_id: expectString(rec['turn_id'], `${field}.turn_id`) };
    case 'art_direction_reference':
      return { by: 'art_direction_reference', project_id: expectString(rec['project_id'], `${field}.project_id`) };
    default:
      throw new Error(`Invalid AssetUsedBy.by for ${field}`);
  }
}

export function parseReportAssetEntry(value: unknown, field: string = 'ReportAssetEntry'): ReportAssetEntry {
  const rec = expectRecord(value, field);
  return {
    asset_id: expectString(rec['asset_id'], `${field}.asset_id`),
    relative_path: expectString(rec['relative_path'], `${field}.relative_path`),
    kind: readAssetKind(expectString(rec['kind'], `${field}.kind`)),
    mime: expectString(rec['mime'], `${field}.mime`),
    size_bytes: expectNonNegInt(rec['size_bytes'], `${field}.size_bytes`),
    ...optionalNullable(rec, 'measures', field, parseAssetMeasures),
    ...optionalNullable(rec, 'description', field, expectString),
    ...optionalNullable(rec, 'inline_base64', field, expectString),
    omitted_large_binary: expectBoolean(rec['omitted_large_binary'], `${field}.omitted_large_binary`),
  };
}

export function parseSessionReportAssetManifest(value: unknown, field: string = 'SessionReportAssetManifest'): SessionReportAssetManifest {
  const rec = expectRecord(value, field);
  return {
    entries: expectArray(rec['entries'], `${field}.entries`).map((e, i) => parseReportAssetEntry(e, `${field}.entries[${String(i)}]`)),
    inlined_bytes: expectNonNegInt(rec['inlined_bytes'], `${field}.inlined_bytes`),
    truncated: expectBoolean(rec['truncated'], `${field}.truncated`),
  };
}

export function createMediaReviewApiClient(baseUrl: string): MediaReviewApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const ses = (sessionId: SessionId): string => `${base}/api/sessions/${encodeURIComponent(sessionId)}`;
  return {
    getAssetDiffPair: (sessionId, assetId) =>
      fetchJson(`${ses(sessionId)}/assets/${encodeURIComponent(assetId)}/diff-pair`, { method: 'GET' }, parseAssetDiffPair),
    selectCandidate: (sessionId, cardId, req) =>
      fetchJson(
        `${ses(sessionId)}/cards/${encodeURIComponent(cardId)}/select-candidate`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        parseSelectCandidateResponse,
      ),
    getSessionReportAssetManifest: (sessionId) =>
      fetchJson(`${ses(sessionId)}/assets/report-manifest`, { method: 'GET' }, parseSessionReportAssetManifest),
  };
}
