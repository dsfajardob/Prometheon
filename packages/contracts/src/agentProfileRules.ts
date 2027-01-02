import type { DataFieldDef, DataFieldType } from './bindings';

export const MAX_ENV_NAME_LEN: number = 128;

/** The most fields one data output declares (`DATA_FIELDS_MAX`). */
export const DATA_FIELDS_MAX: number = 40;
/** The most characters of a field's name (`DATA_FIELD_NAME_MAX_CHARS`). */
export const DATA_FIELD_NAME_MAX_CHARS: number = 40;
/** The most characters of a field's one-line description (`DATA_FIELD_DESCRIPTION_MAX_CHARS`). */
export const DATA_FIELD_DESCRIPTION_MAX_CHARS: number = 200;

export const RESERVED_DATA_FIELD_NAMES: readonly string[] = [
  'type', 'usage', 'tool_calls', 'reasoning', 'kpis', 'brief', 'decisions',
];

export const ALL_DATA_FIELD_TYPES: readonly DataFieldType[] = [
  'number', 'text', 'yes_no', 'list', 'object', 'date_time', 'assets',
];

const ENV_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;
const DATA_FIELD_NAME_RE = /^[a-z][a-z0-9_]*$/;
const RESERVED_SET: ReadonlySet<string> = new Set(RESERVED_DATA_FIELD_NAMES);

function isValidEnvName(name: string): boolean {
  return name.length > 0 && name.length <= MAX_ENV_NAME_LEN && ENV_NAME_RE.test(name);
}

/** Whether `name` has the shape of a data field's name (`is_valid_data_field_name`). A part of a name of the flow context has the same shape. */
export function isValidDataFieldName(name: string): boolean {
  return DATA_FIELD_NAME_RE.test(name);
}

export function validateEnvNames(names: readonly string[]): Record<string, string> {
  const errors: Record<string, string> = {};
  const seen = new Set<string>();
  names.forEach((name, idx) => {
    const key = `env_names[${String(idx)}]`;
    if (name.includes('=')) {
      errors[key] = "Enter the variable name only (no '=' or value).";
    } else if (!isValidEnvName(name)) {
      errors[key] = `Invalid environment variable name '${name}'.`;
    } else if (seen.has(name.toUpperCase())) {
      errors[key] = `Environment variable name '${name}' is already listed.`;
    } else {
      seen.add(name.toUpperCase());
    }
  });
  return errors;
}

/** What is wrong with one data field (or the list, `key` `output_contract.fields`), as data. */
export type DataFieldFinding = { readonly key: string } & (
  | { readonly code: 'none' | 'description_lines' }
  | { readonly code: 'too_many'; readonly max: number }
  | { readonly code: 'name_invalid' | 'name_reserved' | 'name_taken'; readonly name: string }
  | { readonly code: 'name_too_long' | 'description_too_long'; readonly name: string; readonly max: number }
);

/** The findings of `validateDataFields`, at most one per key, in its order. */
export function dataFieldFindings(fields: readonly DataFieldDef[]): DataFieldFinding[] {
  const list = 'output_contract.fields';
  if (fields.length === 0) return [{ key: list, code: 'none' }];
  if (fields.length > DATA_FIELDS_MAX) return [{ key: list, code: 'too_many', max: DATA_FIELDS_MAX }];
  const found: DataFieldFinding[] = [];
  const seen = new Set<string>();
  fields.forEach((def, idx) => {
    const key = `output_contract.fields[${String(idx)}].name`;
    const name = def.name;
    if (!isValidDataFieldName(name)) found.push({ key, code: 'name_invalid', name });
    else if (name.length > DATA_FIELD_NAME_MAX_CHARS) found.push({ key, code: 'name_too_long', name, max: DATA_FIELD_NAME_MAX_CHARS });
    else if (RESERVED_SET.has(name)) found.push({ key, code: 'name_reserved', name });
    else if (seen.has(name)) found.push({ key, code: 'name_taken', name });
    else seen.add(name);
    const description = def.description ?? '';
    const descriptionKey = `output_contract.fields[${String(idx)}].description`;
    if (/[\r\n]/.test(description)) found.push({ key: descriptionKey, code: 'description_lines' });
    else if (Array.from(description).length > DATA_FIELD_DESCRIPTION_MAX_CHARS) found.push({ key: descriptionKey, code: 'description_too_long', name, max: DATA_FIELD_DESCRIPTION_MAX_CHARS });
  });
  return found;
}

/** The English sentence of a data field finding (the engine's). */
export function dataFieldFindingText(f: DataFieldFinding): string {
  switch (f.code) {
    case 'none': return 'Data output contract must declare at least one field.';
    case 'too_many': return `A data output has at most ${String(f.max)} fields.`;
    case 'name_invalid': return `Data field name '${f.name}' must start with a lowercase letter and contain only lowercase letters, digits, and underscores.`;
    case 'name_too_long': return `Field name '${f.name}' is longer than ${String(f.max)} characters.`;
    case 'name_reserved': return `Data field name '${f.name}' is reserved by the runtime envelope.`;
    case 'name_taken': return `Data field name '${f.name}' is already declared.`;
    case 'description_lines': return 'Data field description must be a single line.';
    case 'description_too_long': return `The description of field '${f.name}' is longer than ${String(f.max)} characters.`;
    default: return f satisfies never;
  }
}

/**
 * What is wrong with a list of data fields, by field: the twin of Rust `validate_data_fields`,
 * with the same sentences. Both run `tests/fixtures/data-field-cases.json`.
 */
export function validateDataFields(fields: readonly DataFieldDef[]): Record<string, string> {
  return Object.fromEntries(dataFieldFindings(fields).map((f) => [f.key, dataFieldFindingText(f)]));
}
