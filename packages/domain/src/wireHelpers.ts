import type {
  ApiErrorEnvelope,
  FieldValidationError,
  HarnessModelDef,
  ModelPrice,
  OutputKind,
} from '@prometheon/contracts';

export class Spec002ApiError extends Error {
  readonly status: number;
  readonly detail: string;
  readonly fields: readonly FieldValidationError[];

  constructor(
    status: number,
    detail: string,
    fields: readonly FieldValidationError[] = [],
  ) {
    super(detail);
    this.name = 'Spec002ApiError';
    this.status = status;
    this.detail = detail;
    this.fields = fields;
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
  for (let idx = 0; idx < rawErrors.length; idx += 1) {
    const item = rawErrors[idx];
    if (
      isRecord(item) &&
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
    if (isRecord(item)) {
      const entries = Object.entries(item);
      const first = entries[0];
      if (first !== undefined) {
        const [variant, payload] = first;
        const message =
          typeof payload === 'string'
            ? payload
            : isRecord(payload) && typeof payload['message'] === 'string'
              ? payload['message']
              : `${variant}: ${JSON.stringify(payload)}`;
        fields.push({
          field: variant,
          code: fallbackCode,
          message,
        });
        continue;
      }
    }
    if (typeof item === 'string' && item.trim().length > 0) {
      fields.push({
        field: `validation_errors[${String(idx)}]`,
        code: fallbackCode,
        message: item,
      });
    }
  }
  return fields;
}

function tryParseApiErrorEnvelope(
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
      return {
        status: rawStatus,
        detail: rawDetail,
        fields,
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
      const envelope = tryParseApiErrorEnvelope(parsedJson, status);
      if (envelope !== null) {
        throw new Spec002ApiError(status, envelope.detail, envelope.fields);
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

export async function fetchJson<T>(
  url: string,
  init: RequestInit,
  parser: (raw: unknown) => T,
): Promise<T> {
  const response = await fetch(url, init);
  if (!response.ok) {
    return throwForErrorResponse(response);
  }
  const text = await response.text();
  try {
    const parsed: unknown = JSON.parse(text);
    return parser(parsed);
  } catch (err: unknown) {
    const detail =
      err instanceof Error ? err.message : 'Failed to parse JSON response';
    throw new Spec002ApiError(response.status, detail, []);
  }
}

export async function fetchVoid(url: string, init: RequestInit): Promise<void> {
  const response = await fetch(url, init);
  if (!response.ok) {
    return throwForErrorResponse(response);
  }
}
