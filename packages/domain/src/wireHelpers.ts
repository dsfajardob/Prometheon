import type {
  ChosenBranch,
  ApiErrorEnvelope,
  ConcurrencyConflictPayload,
  FieldValidationError,
  HarnessModelDef,
  MissingGitIdentity,
  ModelPrice,
  OutputKind,
  VersionDiffEntry,
} from '@prometheon/contracts';

export class Spec002ApiError extends Error {
  readonly status: number;
  readonly detail: string;
  readonly fields: readonly FieldValidationError[];
  /** A refused launch's writable Git folders without an identity, with the commands to copy. */
  readonly missingGitIdentity: readonly MissingGitIdentity[];

  constructor(
    status: number,
    detail: string,
    fields: readonly FieldValidationError[] = [],
    missingGitIdentity: readonly MissingGitIdentity[] = [],
  ) {
    super(detail);
    this.name = 'Spec002ApiError';
    this.status = status;
    this.detail = detail;
    this.fields = fields;
    this.missingGitIdentity = missingGitIdentity;
  }
}

export class Spec002ConcurrencyConflictError extends Spec002ApiError {
  readonly conflict: ConcurrencyConflictPayload;
  constructor(conflict: ConcurrencyConflictPayload) {
    super(409, conflict.summary, []);
    this.name = 'Spec002ConcurrencyConflictError';
    this.conflict = conflict;
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function expectRecord(
  value: unknown,
  field: string,
): Record<string, unknown> {
  if (!isRecord(value)) {
    throw new Error(`Expected object for ${field}`);
  }
  return value;
}

export function expectArray(value: unknown, field: string): unknown[] {
  if (!Array.isArray(value)) {
    throw new Error(`Expected array for ${field}`);
  }
  return value;
}

export function expectString(value: unknown, field: string): string {
  if (typeof value !== 'string') {
    throw new Error(`Expected string for ${field}`);
  }
  return value;
}

export function expectNumber(value: unknown, field: string): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    throw new Error(`Expected finite number for ${field}`);
  }
  return value;
}

export function expectBoolean(value: unknown, field: string): boolean {
  if (typeof value !== 'boolean') {
    throw new Error(`Expected boolean for ${field}`);
  }
  return value;
}

export function expectNullableString(
  value: unknown,
  field: string,
): string | null {
  if (value === undefined || value === null) {
    return null;
  }
  return expectString(value, field);
}

export function expectNullableNumber(
  value: unknown,
  field: string,
): number | null {
  if (value === undefined || value === null) {
    return null;
  }
  return expectNumber(value, field);
}

export function expectStringArray(value: unknown, field: string): string[] {
  return expectArray(value, field).map((item, idx) =>
    expectString(item, `${field}[${String(idx)}]`),
  );
}

export function parseOutputKind(value: unknown, field: string): OutputKind {
  switch (value) {
    case 'Any':
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Verdict':
    case 'Asset':
    case 'Cards':
      return value;
    default:
      throw new Error(`Invalid OutputKind for ${field}`);
  }
}

export function parseNullableOutputKind(
  value: unknown,
  field: string,
): OutputKind | null {
  if (value === undefined || value === null) {
    return null;
  }
  return parseOutputKind(value, field);
}

export function parseModelPrice(value: unknown, field: string): ModelPrice {
  const rec = expectRecord(value, field);
  return {
    input: expectNumber(rec['input'], `${field}.input`),
    output: expectNumber(rec['output'], `${field}.output`),
    ...(rec['cached_input'] !== undefined
      ? { cached_input: expectNullableNumber(rec['cached_input'], `${field}.cached_input`) }
      : {}),
  };
}

export function parseHarnessModelDef(
  value: unknown,
  field: string,
): HarnessModelDef {
  const rec = expectRecord(value, field);
  const price = rec['price_per_mtok'];
  const vision = rec['supports_vision'];
  return {
    id: expectString(rec['id'], `${field}.id`),
    label: expectString(rec['label'], `${field}.label`),
    efforts: expectStringArray(rec['efforts'], `${field}.efforts`),
    ...(rec['default_effort'] !== undefined
      ? { default_effort: expectNullableString(rec['default_effort'], `${field}.default_effort`) }
      : {}),
    ...(price !== undefined
      ? { price_per_mtok: price === null ? null : parseModelPrice(price, `${field}.price_per_mtok`) }
      : {}),
    ...(vision !== undefined
      ? { supports_vision: vision === null ? null : expectBoolean(vision, `${field}.supports_vision`) }
      : {}),
  };
}

export function parseFieldValidationError(
  value: unknown,
  field: string,
): FieldValidationError {
  const rec = expectRecord(value, field);
  return {
    field: expectString(rec['field'], `${field}.field`),
    code: expectString(rec['code'], `${field}.code`),
    message: expectString(rec['message'], `${field}.message`),
  };
}

function parseDaemonValidationErrors(
  rawErrors: readonly unknown[],
  fallbackCode: string,
): FieldValidationError[] {
  const fields: FieldValidationError[] = [];
  for (const item of rawErrors) {
    if (!isRecord(item)) {
      continue;
    }
    if (
      typeof item['field'] === 'string' &&
      typeof item['code'] === 'string' &&
      typeof item['message'] === 'string'
    ) {
      fields.push({
        field: item['field'],
        code: item['code'],
        message: item['message'],
      });
      continue;
    }
    const first = Object.entries(item)[0];
    if (first !== undefined) {
      const [variant, payload] = first;
      fields.push({
        field: variant,
        code: fallbackCode,
        message: `${variant}: ${JSON.stringify(payload)}`,
      });
    }
  }
  return fields;
}

/** `missing_git_identity` of a preflight or a refused launch; null when the daemon sent none. */
export function parseMissingGitIdentities(value: unknown): MissingGitIdentity[] | null {
  if (value === null || value === undefined) return null;
  return expectArray(value, 'missing_git_identity').map((v, i) => {
    const m = expectRecord(v, `missing_git_identity[${String(i)}]`);
    return { folder_id: expectString(m['folder_id'], 'folder_id'), path: expectString(m['path'], 'path'), commands: expectStringArray(m['commands'], 'commands') };
  });
}

export function tryParseApiErrorEnvelope(
  value: unknown,
  fallbackStatus: number,
): ApiErrorEnvelope | null {
  if (!isRecord(value)) {
    return null;
  }
  const rawStatus = value['status'];
  const rawDetail = value['detail'];
  if (
    typeof rawStatus === 'number' &&
    Number.isFinite(rawStatus) &&
    typeof rawDetail === 'string'
  ) {
    const rawFields = value['fields'];
    if (rawFields === undefined) {
      return {
        status: rawStatus,
        detail: rawDetail,
        fields: [],
      };
    }
    if (!Array.isArray(rawFields)) {
      return null;
    }
    try {
      const fields = rawFields.map((item, idx) =>
        parseFieldValidationError(item, `fields[${String(idx)}]`),
      );
      const missing = parseMissingGitIdentities(value['missing_git_identity']);
      return {
        status: rawStatus,
        detail: rawDetail,
        fields,
        ...(missing === null ? {} : { missing_git_identity: missing }),
      };
    } catch {
      return null;
    }
  }

  const rawMessage = value['message'];
  if (typeof rawMessage !== 'string') {
    return null;
  }
  const rawValidationErrors = value['validation_errors'];
  if (
    rawValidationErrors !== undefined &&
    !Array.isArray(rawValidationErrors)
  ) {
    return null;
  }
  const fallbackCode =
    typeof value['code'] === 'string' && value['code'].trim().length > 0
      ? value['code']
      : 'DAEMON_ERROR';
  const resolvedStatus =
    typeof rawStatus === 'number' && Number.isFinite(rawStatus)
      ? rawStatus
      : fallbackStatus;
  const fields =
    rawValidationErrors !== undefined
      ? parseDaemonValidationErrors(rawValidationErrors, fallbackCode)
      : [];
  return {
    status: resolvedStatus,
    detail: rawMessage,
    fields,
  };
}

export function normalizeBaseUrl(baseUrl: string): string {
  return baseUrl.replace(/\/+$/, '');
}

export function parseEtagRevision(raw: string | null): number | null {
  if (raw === null) return null;
  let s = raw.trim().replace(/^[Ww]\//, '').trim();
  if (s.startsWith('"') && s.endsWith('"') && s.length >= 2) s = s.slice(1, -1);
  if (!/^\d+$/.test(s)) return null;
  const n = Number(s);
  return Number.isSafeInteger(n) && n >= 0 ? n : null;
}
export function parseVersionDiffEntry(value: unknown, field: string): VersionDiffEntry {
  const r = expectRecord(value, field);
  const before = expectNullableString(r['before'], `${field}.before`), after = expectNullableString(r['after'], `${field}.after`);
  return { field: expectString(r['field'], `${field}.field`), ...(before !== null ? { before } : {}), ...(after !== null ? { after } : {}) };
}
export function parseConcurrencyConflictPayload(value: unknown, field = 'ConcurrencyConflictPayload'): ConcurrencyConflictPayload {
  const r = expectRecord(value, field);
  return {
    current_revision: expectNumber(r['current_revision'], `${field}.current_revision`),
    summary: expectString(r['summary'], `${field}.summary`),
    changes: expectArray(r['changes'], `${field}.changes`).map((e, i) => parseVersionDiffEntry(e, `${field}.changes[${String(i)}]`)),
  };
}
export function tryParseConcurrencyConflictPayload(value: unknown): ConcurrencyConflictPayload | null {
  if (!isRecord(value) || typeof value['current_revision'] !== 'number' || typeof value['summary'] !== 'string' || !Array.isArray(value['changes'])) return null;
  try { return parseConcurrencyConflictPayload(value); } catch { return null; }
}
export function extractConcurrencyConflict(err: unknown): ConcurrencyConflictPayload | null {
  return isRecord(err) && 'conflict' in err ? tryParseConcurrencyConflictPayload(err['conflict']) : null;
}

async function throwForErrorResponse(response: Response): Promise<never> {
  const status = response.status;
  const fallbackMessage = response.statusText || `HTTP ${String(status)}`;
  let rawText = '';
  try {
    rawText = await response.text();
  } catch {
    throw new Spec002ApiError(status, fallbackMessage, []);
  }

  if (rawText.trim().length > 0) {
    try {
      const parsedJson: unknown = JSON.parse(rawText);
      if (status === 409) {
        const conflict = tryParseConcurrencyConflictPayload(parsedJson);
        if (conflict !== null) {
          throw new Spec002ConcurrencyConflictError(conflict);
        }
      }
      const envelope = tryParseApiErrorEnvelope(parsedJson, status);
      if (envelope !== null) {
        throw new Spec002ApiError(status, envelope.detail, envelope.fields, envelope.missing_git_identity ?? []);
      }
    } catch (err: unknown) {
      if (err instanceof Spec002ApiError) {
        throw err;
      }
    }
    throw new Spec002ApiError(status, rawText, []);
  }

  throw new Spec002ApiError(status, fallbackMessage, []);
}

export function fetchJsonWithEtag<T>(url: string, init: RequestInit, parser: (raw: unknown) => T): Promise<{ readonly data: T; readonly revision: number | null }> {
  return fetch(url, init).then(async (response) => {
    if (!response.ok) return throwForErrorResponse(response);
    const revision = parseEtagRevision(response.headers?.get?.('etag') ?? null);
    try { return { data: parser(JSON.parse(await response.text())), revision }; } catch (err: unknown) {
      throw new Spec002ApiError(response.status, err instanceof Error ? err.message : 'Failed to parse JSON response', []);
    }
  });
}

export async function fetchJson<T>(url: string, init: RequestInit, parser: (raw: unknown) => T): Promise<T> {
  return (await fetchJsonWithEtag(url, init, parser)).data;
}

export async function fetchVoid(url: string, init: RequestInit): Promise<void> {
  const response = await fetch(url, init);
  if (!response.ok) {
    return throwForErrorResponse(response);
  }
}

/** A list read the daemon trims of archived items unless asked (FTR-RETENTION). */
export interface ListArchivedOptions {
  /** The shared stores read the whole list and hide archived items where they are listed. */
  readonly includeArchived?: boolean | undefined;
}

/** `?include_archived=true` (or `&…` after `lead`) when asked, else nothing. */
export function archivedQuery(opts: ListArchivedOptions | undefined, lead: '?' | '&' = '?'): string {
  return opts?.includeArchived === true ? `${lead}include_archived=true` : '';
}

/** A DELETE that also takes away the undelivered branches the person ticked, each in its own folder only; none, a plain DELETE. */
export function deleteWithBranches(deleteBranches?: readonly ChosenBranch[]): RequestInit {
  return deleteBranches !== undefined && deleteBranches.length > 0
    ? { method: 'DELETE', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ delete_branches: deleteBranches }) }
    : { method: 'DELETE' };
}
