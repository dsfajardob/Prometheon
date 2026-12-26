import type {
  ArtDirection, ArtDirectionResponse, ArtReference, ArtReferenceId, PaletteColor, PictureSize,
  ProjectId, SaveArtDirectionRequest, UseAsReferenceRequest, UsualSize,
} from '@prometheon/contracts';
import { normalizeHexColor } from '@prometheon/contracts';
import { parseAssetHandle } from './apiClient';
import {
  Spec002ApiError, expectArray, expectNumber, expectRecord, expectString, expectStringArray,
  fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** Plain sentence shown when the daemon answers 409 (stale revision). */
export const ART_DIRECTION_CONFLICT_MESSAGE: string =
  'The art direction was changed in the meantime. Read it again.';
/** Plain sentence shown when the daemon answers 413 to a reference picture upload. */
export const ART_REFERENCE_TOO_LARGE_MESSAGE: string = 'The picture is larger than 10 MB.';
/** Plain sentence shown when the daemon answers 422 without field errors for a reference picture. */
export const ART_REFERENCE_NOT_SUPPORTED_MESSAGE: string = 'Use a PNG, JPEG, WebP or GIF picture.';
/** Plain sentence shown when the daemon answers 422 without field errors when saving art direction. */
export const ART_DIRECTION_INVALID_MESSAGE: string = 'Check the art direction and try again.';

/** Project art direction routes under `/api/projects/{id}/art-direction`. */
export interface ArtDirectionApiClient {
  readonly getArtDirection: (projectId: ProjectId) => Promise<ArtDirectionResponse>;
  readonly saveArtDirection: (projectId: ProjectId, request: SaveArtDirectionRequest) => Promise<ArtDirectionResponse>;
  /** Uploads raw picture bytes; `name` and optional `note` travel as query parameters. */
  readonly uploadReference: (
    projectId: ProjectId,
    file: Blob,
    name: string,
    note?: string,
  ) => Promise<ArtDirectionResponse>;
  /** Promotes an existing workspace asset blob into a reference picture without copying bytes. */
  readonly useAssetAsReference: (
    projectId: ProjectId,
    request: UseAsReferenceRequest,
  ) => Promise<ArtDirectionResponse>;
  readonly deleteReference: (projectId: ProjectId, referenceId: ArtReferenceId) => Promise<ArtDirectionResponse>;
  /** Address of a reference picture's bytes, for an `<img>`. */
  readonly referenceContentUrl: (projectId: ProjectId, referenceId: ArtReferenceId) => string;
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

function expectNonNegativeInt(value: unknown, field: string): number {
  const n = expectNumber(value, field);
  if (!Number.isInteger(n) || n < 0) throw new Error(`Expected non-negative integer for ${field}`);
  return n;
}

function parsePaletteColor(value: unknown, field: string): PaletteColor {
  const rec = expectRecord(value, field);
  const rawHex = expectString(rec['hex'], `${field}.hex`);
  const hex = normalizeHexColor(rawHex);
  if (hex === null) throw new Error(`Invalid HexColor for ${field}.hex`);
  return { hex, ...optionalNullable(rec, 'name', field, expectString) };
}

function parsePictureSize(value: unknown, field: string): PictureSize {
  const rec = expectRecord(value, field);
  return {
    width: expectNonNegativeInt(rec['width'], `${field}.width`),
    height: expectNonNegativeInt(rec['height'], `${field}.height`),
  };
}

function parseUsualSize(value: unknown, field: string): UsualSize {
  const rec = expectRecord(value, field);
  return {
    label: expectString(rec['label'], `${field}.label`),
    size: parsePictureSize(rec['size'], `${field}.size`),
  };
}

function parseArtReference(value: unknown, field: string): ArtReference {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    file: parseAssetHandle(rec['file'], `${field}.file`),
    ...optionalNullable(rec, 'note', field, expectString),
    added_at_utc_ms: expectNumber(rec['added_at_utc_ms'], `${field}.added_at_utc_ms`),
  };
}

export function parseArtDirection(value: unknown, field: string = 'ArtDirection'): ArtDirection {
  const rec = expectRecord(value, field);
  return {
    style: rec['style'] === undefined ? '' : expectString(rec['style'], `${field}.style`),
    palette: rec['palette'] === undefined
      ? []
      : expectArray(rec['palette'], `${field}.palette`).map((item, i) =>
          parsePaletteColor(item, `${field}.palette[${String(i)}]`),
        ),
    avoid: rec['avoid'] === undefined ? [] : expectStringArray(rec['avoid'], `${field}.avoid`),
    sizes: rec['sizes'] === undefined
      ? []
      : expectArray(rec['sizes'], `${field}.sizes`).map((item, i) =>
          parseUsualSize(item, `${field}.sizes[${String(i)}]`),
        ),
    references: rec['references'] === undefined
      ? []
      : expectArray(rec['references'], `${field}.references`).map((item, i) =>
          parseArtReference(item, `${field}.references[${String(i)}]`),
        ),
  };
}

export function parseArtDirectionResponse(
  value: unknown,
  field: string = 'ArtDirectionResponse',
): ArtDirectionResponse {
  const rec = expectRecord(value, field);
  return {
    art_direction: parseArtDirection(rec['art_direction'], `${field}.art_direction`),
    revision: expectNonNegativeInt(rec['revision'], `${field}.revision`),
    ...optionalNullable(rec, 'updated_at_utc_ms', field, expectNumber),
    ...optionalNullable(rec, 'assets_made_before', field, expectNonNegativeInt),
  };
}

/** Turns 409, 413 and 422 into plain sentences while preserving field errors and other statuses. */
function plainArtDirectionError(err: unknown, fallback422: string): unknown {
  if (!(err instanceof Spec002ApiError)) return err;
  const firstField = err.fields[0]?.message;
  if (err.status === 409) {
    return new Spec002ApiError(409, firstField ?? ART_DIRECTION_CONFLICT_MESSAGE, err.fields);
  }
  if (err.status === 413) {
    return new Spec002ApiError(413, ART_REFERENCE_TOO_LARGE_MESSAGE, err.fields);
  }
  if (err.status === 422) {
    return new Spec002ApiError(422, firstField ?? fallback422, err.fields);
  }
  return err;
}

export function createArtDirectionApiClient(baseUrl: string): ArtDirectionApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const root = (projectId: ProjectId): string =>
    `${base}/api/projects/${encodeURIComponent(projectId)}/art-direction`;
  const refs = (projectId: ProjectId): string => `${root(projectId)}/references`;
  const request = async (
    url: string,
    init: RequestInit,
    fallback422: string,
  ): Promise<ArtDirectionResponse> => {
    try {
      return await fetchJson(url, init, (raw) => parseArtDirectionResponse(raw));
    } catch (err: unknown) {
      throw plainArtDirectionError(err, fallback422);
    }
  };

  return {
    getArtDirection: (projectId) =>
      fetchJson(root(projectId), { method: 'GET' }, (raw) => parseArtDirectionResponse(raw)),
    saveArtDirection: (projectId, body) =>
      request(
        root(projectId),
        { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) },
        ART_DIRECTION_INVALID_MESSAGE,
      ),
    uploadReference: (projectId, file, name, note) => {
      const query = new URLSearchParams();
      if (name.length > 0) query.set('name', name);
      if (note !== undefined && note.length > 0) query.set('note', note);
      const qs = query.toString();
      return request(
        `${refs(projectId)}${qs.length > 0 ? `?${qs}` : ''}`,
        {
          method: 'POST',
          headers: { 'Content-Type': file.type.trim().length > 0 ? file.type : 'application/octet-stream' },
          body: file,
        },
        ART_REFERENCE_NOT_SUPPORTED_MESSAGE,
      );
    },
    useAssetAsReference: (projectId, body) =>
      request(
        `${refs(projectId)}/from-asset`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) },
        ART_REFERENCE_NOT_SUPPORTED_MESSAGE,
      ),
    deleteReference: (projectId, referenceId) =>
      request(
        `${refs(projectId)}/${encodeURIComponent(referenceId)}`,
        { method: 'DELETE' },
        ART_DIRECTION_INVALID_MESSAGE,
      ),
    referenceContentUrl: (projectId, referenceId) =>
      `${refs(projectId)}/${encodeURIComponent(referenceId)}/content`,
  };
}
