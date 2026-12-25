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

/**
 * What is wrong with a list of data fields, by field: the twin of Rust `validate_data_fields`,
 * with the same sentences. Both run `tests/fixtures/data-field-cases.json`.
 */
export function validateDataFields(fields: readonly DataFieldDef[]): Record<string, string> {
  if (fields.length === 0) {
    return { 'output_contract.fields': 'Data output contract must declare at least one field.' };
  }
  if (fields.length > DATA_FIELDS_MAX) {
    return { 'output_contract.fields': `A data output has at most ${String(DATA_FIELDS_MAX)} fields.` };
  }
  const errors: Record<string, string> = {};
  const seen = new Set<string>();
  fields.forEach((def, idx) => {
    const nameKey = `output_contract.fields[${String(idx)}].name`;
    if (!isValidDataFieldName(def.name)) {
      errors[nameKey] = `Data field name '${def.name}' must start with a lowercase letter and contain only lowercase letters, digits, and underscores.`;
    } else if (def.name.length > DATA_FIELD_NAME_MAX_CHARS) {
      errors[nameKey] = `Field name '${def.name}' is longer than ${String(DATA_FIELD_NAME_MAX_CHARS)} characters.`;
    } else if (RESERVED_SET.has(def.name)) {
      errors[nameKey] = `Data field name '${def.name}' is reserved by the runtime envelope.`;
    } else if (seen.has(def.name)) {
      errors[nameKey] = `Data field name '${def.name}' is already declared.`;
    } else {
      seen.add(def.name);
    }
    const description = def.description ?? '';
    const descriptionKey = `output_contract.fields[${String(idx)}].description`;
    if (/[\r\n]/.test(description)) {
      errors[descriptionKey] = 'Data field description must be a single line.';
    } else if (Array.from(description).length > DATA_FIELD_DESCRIPTION_MAX_CHARS) {
      errors[descriptionKey] = `The description of field '${def.name}' is longer than ${String(DATA_FIELD_DESCRIPTION_MAX_CHARS)} characters.`;
    }
  });
  return errors;
}
