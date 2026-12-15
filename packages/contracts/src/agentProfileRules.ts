import type { DataFieldDef, DataFieldType } from './bindings';

export const MAX_ENV_NAME_LEN: number = 128;

export const RESERVED_DATA_FIELD_NAMES: readonly string[] = [
  'type', 'usage', 'tool_calls', 'reasoning', 'kpis', 'brief', 'decisions',
];

export const ALL_DATA_FIELD_TYPES: readonly DataFieldType[] = [
  'number', 'text', 'yes_no', 'list', 'object', 'date_time',
];

const ENV_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;
const DATA_FIELD_NAME_RE = /^[a-z][a-z0-9_]*$/;
const RESERVED_SET: ReadonlySet<string> = new Set(RESERVED_DATA_FIELD_NAMES);

function isValidEnvName(name: string): boolean {
  return name.length > 0 && name.length <= MAX_ENV_NAME_LEN && ENV_NAME_RE.test(name);
}

function isValidDataFieldName(name: string): boolean {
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

export function validateDataFields(fields: readonly DataFieldDef[]): Record<string, string> {
  if (fields.length === 0) {
    return { 'output_contract.fields': 'Data output contract must declare at least one field.' };
  }
  const errors: Record<string, string> = {};
  const seen = new Set<string>();
  fields.forEach((def, idx) => {
    const nameKey = `output_contract.fields[${String(idx)}].name`;
    if (!isValidDataFieldName(def.name)) {
      errors[nameKey] = `Data field name '${def.name}' must use lowercase letters, digits, and underscores.`;
    } else if (RESERVED_SET.has(def.name)) {
      errors[nameKey] = `Data field name '${def.name}' is reserved by the runtime envelope.`;
    } else if (seen.has(def.name)) {
      errors[nameKey] = `Data field name '${def.name}' is already declared.`;
    } else {
      seen.add(def.name);
    }
    if (def.description !== undefined && def.description !== null && /[\r\n]/.test(def.description)) {
      errors[`output_contract.fields[${String(idx)}].description`] = 'Data field description must be a single line.';
    }
  });
  return errors;
}
