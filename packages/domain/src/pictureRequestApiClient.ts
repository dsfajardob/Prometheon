import type {
  AssetHandle, AssetKind, PictureHandedInBy, PictureRequest, PictureRequestDetail, PictureRequestId,
  PictureRequestState, PictureSize, SessionId, WatchedFile,
} from '@prometheon/contracts';
import {
  Spec002ApiError, expectArray, expectNullableString, expectNumber, expectRecord, expectString, fetchJson,
  normalizeBaseUrl,
} from './wireHelpers';

/** The sentence shown when the daemon answers 413 to a picture that is handed in. */
export const PICTURE_TOO_LARGE_MESSAGE = 'The picture is larger than 20 MB.';
/** The sentence shown when the daemon answers 422: the file is not a picture it takes. */
export const PICTURE_NOT_SUPPORTED_MESSAGE = 'Hand in a PNG, JPEG, WebP or GIF picture.';

/** The picture requests of a session, under `/api/sessions/{id}/picture-requests`. */
export interface PictureRequestApiClient {
  readonly listPictureRequests: (sessionId: SessionId) => Promise<PictureRequest[]>;
  readonly getPictureRequest: (sessionId: SessionId, requestId: PictureRequestId) => Promise<PictureRequestDetail>;
  /** The address of a watched picture's bytes, for an `<img>`. */
  readonly watchedFileUrl: (sessionId: SessionId, requestId: PictureRequestId, name: string) => string;
  /** Sends the file as the raw body; `name` is only a label. Answers the fulfilled request. */
  readonly uploadPicture: (sessionId: SessionId, requestId: PictureRequestId, file: Blob, name: string) => Promise<PictureRequest>;
  /** Takes one picture of the watched folder. Answers the fulfilled request. */
  readonly pickWatchedFile: (sessionId: SessionId, requestId: PictureRequestId, name: string) => Promise<PictureRequest>;
}

const ASSET_KINDS: readonly AssetKind[] = ['Text', 'Code', 'Image', 'Video', 'Model3d', 'Log', 'Binary'];
const HANDED_IN_BY: readonly PictureHandedInBy[] = ['upload', 'watched_folder'];

function oneOf<T extends string>(values: readonly T[], value: unknown, field: string): T {
  const found = values.find((v) => v === value);
  if (found === undefined) throw new Error(`Invalid value for ${field}`);
  return found;
}

function parseAssetHandle(value: unknown, field: string): AssetHandle {
  const r = expectRecord(value, field);
  return {
    hash: expectString(r['hash'], `${field}.hash`),
    kind: oneOf(ASSET_KINDS, r['kind'], `${field}.kind`),
    mime: expectString(r['mime'], `${field}.mime`),
    size_bytes: expectNumber(r['size_bytes'], `${field}.size_bytes`),
    filename: expectString(r['filename'], `${field}.filename`),
    producer_node: expectString(r['producer_node'], `${field}.producer_node`),
  };
}

function parsePictureSize(value: unknown, field: string): PictureSize | null {
  if (value === undefined || value === null) return null;
  const r = expectRecord(value, field);
  return { width: expectNumber(r['width'], `${field}.width`), height: expectNumber(r['height'], `${field}.height`) };
}

/** A request's state; any state but `pending` and `fulfilled` is refused. */
export function parsePictureRequestState(value: unknown, field: string): PictureRequestState {
  const r = expectRecord(value, field);
  switch (r['state']) {
    case 'pending':
      return { state: 'pending' };
    case 'fulfilled':
      return {
        state: 'fulfilled',
        file: parseAssetHandle(r['file'], `${field}.file`),
        by: oneOf(HANDED_IN_BY, r['by'], `${field}.by`),
        original_name: expectString(r['original_name'], `${field}.original_name`),
        at_utc_ms: expectNumber(r['at_utc_ms'], `${field}.at_utc_ms`),
      };
    default:
      throw new Error(`Invalid PictureRequestState for ${field}.state`);
  }
}

export function parsePictureRequest(value: unknown, field: string = 'PictureRequest'): PictureRequest {
  const r = expectRecord(value, field);
  const str = (key: string): string => expectString(r[key], `${field}.${key}`);
  const cardId = expectNullableString(r['card_id'], `${field}.card_id`);
  const size = parsePictureSize(r['size'], `${field}.size`);
  const watchFolder = expectNullableString(r['watch_folder'], `${field}.watch_folder`);
  return {
    id: str('id'),
    session_id: str('session_id'),
    turn_id: str('turn_id'),
    ...(cardId !== null ? { card_id: cardId } : {}),
    run_id: str('run_id'),
    node_id: str('node_id'),
    invocation_id: str('invocation_id'),
    agent_id: str('agent_id'),
    try_id: str('try_id'),
    name: str('name'),
    prompt: str('prompt'),
    ...(size !== null ? { size } : {}),
    references: expectArray(r['references'], `${field}.references`).map((h, i) => parseAssetHandle(h, `${field}.references[${String(i)}]`)),
    ...(watchFolder !== null ? { watch_folder: watchFolder } : {}),
    target_stem: str('target_stem'),
    asked_at_utc_ms: expectNumber(r['asked_at_utc_ms'], `${field}.asked_at_utc_ms`),
    state: parsePictureRequestState(r['state'], `${field}.state`),
  };
}

function parseWatchedFile(value: unknown, field: string): WatchedFile {
  const r = expectRecord(value, field);
  return {
    name: expectString(r['name'], `${field}.name`),
    mime: expectString(r['mime'], `${field}.mime`),
    size_bytes: expectNumber(r['size_bytes'], `${field}.size_bytes`),
    modified_at_utc_ms: expectNumber(r['modified_at_utc_ms'], `${field}.modified_at_utc_ms`),
  };
}

export function parsePictureRequestDetail(value: unknown, field: string = 'PictureRequestDetail'): PictureRequestDetail {
  const r = expectRecord(value, field);
  return {
    request: parsePictureRequest(r['request'], `${field}.request`),
    watched_files: expectArray(r['watched_files'], `${field}.watched_files`).map((f, i) => parseWatchedFile(f, `${field}.watched_files[${String(i)}]`)),
  };
}

export function parseSessionPictureRequests(value: unknown, field: string = 'SessionPictureRequestsResponse'): PictureRequest[] {
  const r = expectRecord(value, field);
  return expectArray(r['requests'], `${field}.requests`).map((q, i) => parsePictureRequest(q, `${field}.requests[${String(i)}]`));
}

/** A 413 or a 422 of a hand-in becomes the sentence a person reads; any other error is kept. */
function plainHandInError(err: unknown): unknown {
  if (!(err instanceof Spec002ApiError)) return err;
  if (err.status === 413) return new Spec002ApiError(413, PICTURE_TOO_LARGE_MESSAGE, err.fields);
  if (err.status === 422) return new Spec002ApiError(422, PICTURE_NOT_SUPPORTED_MESSAGE, err.fields);
  return err;
}

export function createPictureRequestApiClient(baseUrl: string): PictureRequestApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const root = (sessionId: SessionId): string => `${base}/api/sessions/${encodeURIComponent(sessionId)}/picture-requests`;
  const one = (sessionId: SessionId, requestId: PictureRequestId): string => `${root(sessionId)}/${encodeURIComponent(requestId)}`;
  const handIn = async (url: string, init: RequestInit): Promise<PictureRequest> => {
    try {
      return await fetchJson(url, init, (raw) => parsePictureRequest(raw));
    } catch (err: unknown) {
      throw plainHandInError(err);
    }
  };

  return {
    listPictureRequests: (sessionId) => fetchJson(root(sessionId), { method: 'GET' }, (raw) => parseSessionPictureRequests(raw)),
    getPictureRequest: (sessionId, requestId) =>
      fetchJson(one(sessionId, requestId), { method: 'GET' }, (raw) => parsePictureRequestDetail(raw)),
    watchedFileUrl: (sessionId, requestId, name) => `${one(sessionId, requestId)}/watched/${encodeURIComponent(name)}`,
    uploadPicture: (sessionId, requestId, file, name) =>
      handIn(`${one(sessionId, requestId)}/file?${new URLSearchParams({ name }).toString()}`, {
        method: 'POST',
        headers: { 'Content-Type': file.type.trim().length > 0 ? file.type : 'application/octet-stream' },
        body: file,
      }),
    pickWatchedFile: (sessionId, requestId, name) =>
      handIn(`${one(sessionId, requestId)}/pick`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name }),
      }),
  };
}
