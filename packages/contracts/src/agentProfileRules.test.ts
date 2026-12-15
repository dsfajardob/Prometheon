import { describe, expect, it } from 'vitest';
import type { DataFieldDef } from './bindings';
import { validateDataFields, validateEnvNames } from './agentProfileRules';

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

  it.each<{
    readonly label: string;
    readonly fields: readonly DataFieldDef[];
    readonly expectedErrorKeys: readonly string[];
  }>([
    {
      label: 'empty list rejected',
      fields: [],
      expectedErrorKeys: ['output_contract.fields'],
    },
    {
      label: 'valid fields',
      fields: [
        { name: 'score', field_type: 'number', required: true, description: 'Overall score' },
        { name: 'is_ready', field_type: 'yes_no', required: false, description: null },
      ],
      expectedErrorKeys: [],
    },
    {
      label: 'uppercase name invalid',
      fields: [{ name: 'Score', field_type: 'number', required: true }],
      expectedErrorKeys: ['output_contract.fields[0].name'],
    },
    {
      label: 'reserved envelope name rejected',
      fields: [{ name: 'decisions', field_type: 'list', required: true }],
      expectedErrorKeys: ['output_contract.fields[0].name'],
    },
    {
      label: 'duplicate field name rejected',
      fields: [
        { name: 'summary', field_type: 'text', required: true },
        { name: 'summary', field_type: 'text', required: false },
      ],
      expectedErrorKeys: ['output_contract.fields[1].name'],
    },
    {
      label: 'multiline description rejected',
      fields: [
        { name: 'summary', field_type: 'text', required: true, description: 'line 1\nline 2' },
      ],
      expectedErrorKeys: ['output_contract.fields[0].description'],
    },
  ])('validateDataFields: $label', ({ fields, expectedErrorKeys }) => {
    const errors = validateDataFields(fields);
    expect(Object.keys(errors)).toEqual(expectedErrorKeys);
  });
});
