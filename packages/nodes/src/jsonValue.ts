import type { Value } from '@prometheon/contracts';

export type JsonParseResult =
  | { readonly ok: true; readonly value: Value }
  | { readonly ok: false; readonly error: string };

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function toContractJsonValue(raw: unknown): Value | undefined {
  if (
    raw === null ||
    typeof raw === 'boolean' ||
    typeof raw === 'number' ||
    typeof raw === 'string'
  ) {
    return raw;
  }

  if (Array.isArray(raw)) {
    const items: Value[] = [];
    for (const entry of raw) {
      const normalized = toContractJsonValue(entry);
      if (normalized === undefined) {
        return undefined;
      }
      items.push(normalized);
    }
    return items;
  }

  if (isPlainRecord(raw)) {
    const record: { [key in string]: Value } = {};
    for (const [key, entry] of Object.entries(raw)) {
      const normalized = toContractJsonValue(entry);
      if (normalized === undefined) {
        return undefined;
      }
      record[key] = normalized;
    }
    return record;
  }

  return undefined;
}

export function parseContractJson(text: string): JsonParseResult {
  try {
    const parsed: unknown = JSON.parse(text);
    const value = toContractJsonValue(parsed);
    if (value === undefined) {
      return { ok: false, error: 'Unsupported JSON value.' };
    }
    return { ok: true, value };
  } catch (err: unknown) {
    const message =
      err instanceof Error ? err.message : 'Invalid JSON syntax.';
    return { ok: false, error: message };
  }
}
