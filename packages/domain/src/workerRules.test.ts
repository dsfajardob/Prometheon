import { afterEach, describe, expect, it, vi } from 'vitest';
import type { DataFieldDef } from '@prometheon/contracts';
import {
  validateDataFields,
  validateEnvNames,
} from './agentFormRules';
import { createSpec002ApiClient } from './spec002ApiClient';
import { Spec002ApiError } from './wireHelpers';
import { createWorkerApiClient, versionedAgentAvatarUrl } from './workerApiClient';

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

describe('workerApiClient settings & avatar routes', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('builds avatar URL, gets/puts settings, and maps 422 field errors', async () => {
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            default_orchestrator_harness: 'ClaudeCode',
            workspace_root: '/Users/dev/work',
            default_max_parallel_cards: 3,
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            status: 422,
            detail: 'Settings validation failed',
            fields: [
              {
                field: 'default_max_parallel_cards',
                code: 'invalid_field',
                message: 'Must be at least 1',
              },
            ],
          }),
          { status: 422, headers: { 'Content-Type': 'application/json' } },
        ),
      );
    vi.stubGlobal('fetch', fetchMock);

    const client = createWorkerApiClient('http://127.0.0.1:4321/');
    expect(client.agentAvatarUrl('agt_01')).toBe(
      'http://127.0.0.1:4321/api/agents/agt_01/avatar',
    );
    expect(versionedAgentAvatarUrl(client, 'agt_01', 1700000001234)).toBe(
      'http://127.0.0.1:4321/api/agents/agt_01/avatar?v=1700000001234',
    );

    const loaded = await client.getSettings();
    expect(loaded.workspace_root).toBe('/Users/dev/work');
    expect(loaded.default_max_parallel_cards).toBe(3);

    await expect(
      client.putSettings({ default_max_parallel_cards: 0 }),
    ).rejects.toMatchObject({
      status: 422,
      fields: [
        {
          field: 'default_max_parallel_cards',
          code: 'invalid_field',
          message: 'Must be at least 1',
        },
      ],
    } satisfies Partial<Spec002ApiError>);
  });

  it('listAgents preserves all five v2 fields when present and omits them when absent', async () => {
    const baseWire = {
      project_id: null, role: 'Analyst', avatar_cas_hash: null,
      runtime: {
        runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'claude-sonnet-4-6', effort: 'Medium',
        system_prompt: '', main_prompt: '{{brief}}',
        tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      },
      budgets: { timeout_secs: 300, max_turns: 10, max_consults: 2 },
      created_at_utc_ms: 1700000000000, updated_at_utc_ms: 1700000005000,
    };
    const baseUiMeta = {
      category: 'Research', archived: false, icon_glyph: null, icon_color: 'blue',
      brain_write: false, stop_on_repeat: true, fallback_models: [], fallback_when_judging: false, quota_windows: [],
    };
    vi.stubGlobal('fetch', vi.fn<typeof fetch>().mockResolvedValueOnce(new Response(JSON.stringify([
      {
        ...baseWire, id: 'agt_v2', name: 'V2',
        output_contract: { kind: 'data', json_schema: null, fields: [{ name: 'score', field_type: 'number', required: true, description: 'Score' }] },
        ui_meta: { ...baseUiMeta, context_mode: 'fresh', env_names: ['NODE_ENV', 'RUST_LOG'], sort_index: 3, avatar_file: 'agt_v2.avatar.png' },
      },
      { ...baseWire, id: 'agt_v1', name: 'V1', output_contract: { kind: 'data', json_schema: null }, ui_meta: baseUiMeta },
    ]), { status: 200, headers: { 'Content-Type': 'application/json' } })));

    const [withV2, withoutV2] = await createSpec002ApiClient('http://127.0.0.1:4321').listAgents();
    expect(withV2?.output_contract).toEqual({
      kind: 'data', json_schema: null,
      fields: [{ name: 'score', field_type: 'number', required: true, description: 'Score' }],
    });
    expect(withV2?.ui_meta).toMatchObject({
      context_mode: 'fresh', env_names: ['NODE_ENV', 'RUST_LOG'], sort_index: 3, avatar_file: 'agt_v2.avatar.png',
    });
    expect('fields' in (withoutV2?.output_contract ?? {})).toBe(false);
    for (const key of ['context_mode', 'env_names', 'sort_index', 'avatar_file']) {
      expect(key in (withoutV2?.ui_meta ?? {})).toBe(false);
    }
  });
});
