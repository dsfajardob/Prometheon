import type {
  EstimateRange,
  HarnessCommandDef,
  HarnessCommandSpec,
  HarnessDefinitionFile,
  HarnessEstimateDefaults,
  HarnessModelDef,
  SizeEstimateDefault,
  SubAgentTokenAccounting,
} from '@prometheon/contracts';
import {
  expectArray,
  expectNullableNumber,
  expectNullableString,
  expectNumber,
  expectRecord,
  expectString,
  expectStringArray,
  parseHarnessModelDef,
} from './wireHelpers';

function parseEstimateRange(value: unknown, field: string): EstimateRange {
  const rec = expectRecord(value, field);
  const count = (key: 'min' | 'max'): number => {
    const n = expectNumber(rec[key], `${field}.${key}`);
    if (!Number.isSafeInteger(n) || n < 0) {
      throw new Error(`Expected a whole number of 0 or more for ${field}.${key}`);
    }
    return n;
  };
  const range = { min: count('min'), max: count('max') };
  if (range.min > range.max) {
    throw new Error(`${field}: min ${String(range.min)} is above max ${String(range.max)}`);
  }
  return range;
}

function parseSizeEstimateDefault(value: unknown, field: string): SizeEstimateDefault {
  const rec = expectRecord(value, field);
  return {
    duration_secs: parseEstimateRange(rec['duration_secs'], `${field}.duration_secs`),
    tokens: parseEstimateRange(rec['tokens'], `${field}.tokens`),
  };
}

/**
 * Reads a harness file's `estimate_defaults` as the daemon does (`HarnessEstimateDefaults`):
 * every `min` at most its `max`, `cache_read_ratio` between 0 and 1, unknown keys ignored.
 * Throws with the field named.
 */
export function parseHarnessEstimateDefaults(value: unknown): HarnessEstimateDefaults {
  const field = 'estimate_defaults';
  const rec = expectRecord(value, field);
  const ratio = expectNumber(rec['cache_read_ratio'], `${field}.cache_read_ratio`);
  if (ratio < 0 || ratio > 1) {
    throw new Error(`${field}.cache_read_ratio: ${String(ratio)} is not between 0 and 1`);
  }
  return {
    s: parseSizeEstimateDefault(rec['s'], `${field}.s`),
    m: parseSizeEstimateDefault(rec['m'], `${field}.m`),
    l: parseSizeEstimateDefault(rec['l'], `${field}.l`),
    integration: parseSizeEstimateDefault(rec['integration'], `${field}.integration`),
    cache_read_ratio: ratio,
  };
}

/** Reads a harness file's `sub_agent_token_accounting`: one of the three values the daemon reads. */
export function parseSubAgentTokenAccounting(value: unknown): SubAgentTokenAccounting {
  switch (value) {
    case 'included_in_parent':
    case 'added_separately':
    case 'not_reported':
      return value;
    default:
      throw new Error('Invalid sub_agent_token_accounting');
  }
}

export function parseHarnessDefinitionObject(
  rec: Readonly<Record<string, unknown>>,
): HarnessDefinitionFile {
  const commands: HarnessCommandDef[] = expectArray(rec['commands'], 'commands').map(
    (item, idx) => {
      const r = expectRecord(item, `commands[${String(idx)}]`);
      const args = r['args'];
      return {
        command: expectString(r['command'], `commands[${String(idx)}].command`),
        label: expectString(r['label'], `commands[${String(idx)}].label`),
        description: expectString(r['description'], `commands[${String(idx)}].description`),
        ...(args !== undefined
          ? { args: args === null ? null : expectStringArray(args, `commands[${String(idx)}].args`) }
          : {}),
        ...(r['output_parser'] !== undefined
          ? { output_parser: expectNullableString(r['output_parser'], `commands[${String(idx)}].output_parser`) }
          : {}),
      };
    },
  );
  const models: HarnessModelDef[] = expectArray(rec['models'], 'models').map(
    (item, idx) => parseHarnessModelDef(item, `models[${String(idx)}]`),
  );
  return {
    schema_version: expectNumber(rec['schema_version'], 'schema_version'),
    harness_id: expectString(rec['harness_id'], 'harness_id'),
    harness_class: expectString(rec['harness_class'], 'harness_class'),
    display_name: expectString(rec['display_name'], 'display_name'),
    binary_name: expectString(rec['binary_name'], 'binary_name'),
    ...(rec['install_hint'] !== undefined
      ? { install_hint: expectNullableString(rec['install_hint'], 'install_hint') }
      : {}),
    ...(rec['checked_versions'] !== undefined
      ? { checked_versions: expectNullableString(rec['checked_versions'], 'checked_versions') }
      : {}),
    commands,
    models,
    ...(rec['default_model'] !== undefined
      ? { default_model: expectNullableString(rec['default_model'], 'default_model') }
      : {}),
    ...(rec['sort_index'] !== undefined
      ? { sort_index: expectNullableNumber(rec['sort_index'], 'sort_index') }
      : {}),
    ...(rec['polling_tools'] !== undefined
      ? { polling_tools: expectStringArray(rec['polling_tools'], 'polling_tools') }
      : {}),
    ...(rec['estimate_defaults'] !== undefined && rec['estimate_defaults'] !== null
      ? { estimate_defaults: parseHarnessEstimateDefaults(rec['estimate_defaults']) }
      : {}),
    ...(rec['sub_agent_token_accounting'] !== undefined && rec['sub_agent_token_accounting'] !== null
      ? { sub_agent_token_accounting: parseSubAgentTokenAccounting(rec['sub_agent_token_accounting']) }
      : {}),
  };
}

export function harnessCommandDefToSpec(
  binaryName: string,
  cmd: HarnessCommandDef,
): HarnessCommandSpec {
  const cmdArgs = cmd.args ?? null;
  return {
    command: cmd.command,
    label: cmd.label,
    description: cmd.description,
    cli_args_preview:
      cmdArgs !== null
        ? cmdArgs.length > 0
          ? `${binaryName} ${cmdArgs.join(' ')}`
          : binaryName
        : cmd.command,
    ...(cmd.args !== undefined ? { args: cmdArgs !== null ? [...cmdArgs] : null } : {}),
    ...(cmd.output_parser !== undefined ? { output_parser: cmd.output_parser } : {}),
  };
}
