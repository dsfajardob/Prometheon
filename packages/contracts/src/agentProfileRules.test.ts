import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { DataFieldDef } from './bindings';
import {
  ALL_DATA_FIELD_TYPES,
  DATA_FIELD_DESCRIPTION_MAX_CHARS,
  DATA_FIELD_NAME_MAX_CHARS,
  DATA_FIELDS_MAX,
  validateDataFields,
  validateEnvNames,
} from './agentProfileRules';

// `tests/fixtures/data-field-cases.json` is one file that the Rust test of `validate_data_fields`
// reads too: it pins both sides, their limits and their sentences.

interface DataFieldCase {
  readonly label: string;
  readonly fields: readonly DataFieldDef[];
  /** Field and sentence of each finding, in order. */
  readonly errors: readonly (readonly [string, string])[];
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null;
}

function text(value: unknown): string {
  if (typeof value !== 'string') throw new Error(`not text: ${JSON.stringify(value)}`);
  return value;
}

function list(value: unknown): readonly unknown[] {
  if (!Array.isArray(value)) throw new Error(`not a list: ${JSON.stringify(value)}`);
  return value;
}

function fieldDef(item: unknown): DataFieldDef {
  if (!isRecord(item)) throw new Error(`not a field: ${JSON.stringify(item)}`);
  const fieldType = ALL_DATA_FIELD_TYPES.find((known) => known === item['field_type']);
  const { required, description } = item;
  if (fieldType === undefined) throw new Error(`unknown type in ${JSON.stringify(item)}`);
  return {
    name: text(item['name']),
    field_type: fieldType,
    ...(typeof required === 'boolean' ? { required } : {}),
    ...(typeof description === 'string' || description === null ? { description } : {}),
  };
}

function dataFieldCase(item: unknown): DataFieldCase {
  if (!isRecord(item)) throw new Error(`not a case: ${JSON.stringify(item)}`);
  return {
    label: text(item['label']),
    fields: list(item['fields']).map(fieldDef),
    errors: list(item['errors']).map((error) => {
      if (!isRecord(error)) throw new Error(`not a finding: ${JSON.stringify(error)}`);
      return [text(error['field']), text(error['message'])];
    }),
  };
}

const parsedShared: unknown = JSON.parse(
  readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'data-field-cases.json'), 'utf8'),
);
const SHARED: { readonly limits: unknown; readonly cases: readonly DataFieldCase[] } = isRecord(parsedShared)
  ? { limits: parsedShared['limits'], cases: list(parsedShared['cases']).map(dataFieldCase) }
  : { limits: null, cases: [] };

describe('worker v2 pure rules (table-driven)', () => {
  it.each<{
    readonly label: string;
    readonly names: readonly string[];
    readonly expectedErrorKeys: readonly string[];
  }>([
    { label: 'valid names', names: ['NODE_ENV', '_DEBUG_1'], expectedErrorKeys: [] },
    { label: 'leading digit invalid', names: ['1BAD'], expectedErrorKeys: ['env_names[0]'] },
    { label: 'key=value rejected', names: ['API_KEY=secret'], expectedErrorKeys: ['env_names[0]'] },
    { label: 'over 128 chars rejected', names: ['A'.repeat(129)], expectedErrorKeys: ['env_names[0]'] },
    {
      label: 'case-insensitive duplicate rejected',
      names: ['NODE_ENV', 'node_env'],
      expectedErrorKeys: ['env_names[1]'],
    },
  ])('validateEnvNames: $label', ({ names, expectedErrorKeys }) => {
    const errors = validateEnvNames(names);
    expect(Object.keys(errors)).toEqual(expectedErrorKeys);
  });
});

describe('data field rules (twin of validate_data_fields)', () => {
  it('keeps the limits of the shared cases', () => {
    expect(SHARED.limits).toEqual({
      fields: DATA_FIELDS_MAX,
      name_chars: DATA_FIELD_NAME_MAX_CHARS,
      description_chars: DATA_FIELD_DESCRIPTION_MAX_CHARS,
    });
    expect(SHARED.cases.length).toBeGreaterThan(10);
  });

  it.each(SHARED.cases)('$label', ({ fields, errors }) => {
    expect(Object.entries(validateDataFields(fields))).toEqual(errors);
  });
});
