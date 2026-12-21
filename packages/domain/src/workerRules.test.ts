import { afterEach, describe, expect, it, vi } from 'vitest';
import { createSpec002ApiClient } from './spec002ApiClient';
import { Spec002ApiError } from './wireHelpers';
import { createWorkerApiClient, versionedAgentAvatarUrl } from './workerApiClient';

describe('workerApiClient settings & avatar routes', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('builds avatar URL, gets/patches settings, and maps 422 field errors', async () => {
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
      client.patchSettings({ default_max_parallel_cards: 0 }),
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
        ui_meta: { ...baseUiMeta, context_mode: 'fresh', env_names: ['NODE_ENV', 'RUST_LOG'], sort_index: 3, avatar_file: 'agt_v2.avatar.png', fallbacks: [{ harness_id: 'claude', model: 'opus' }], plugins: { plg_notes: { enabled: false } } },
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
      // Read from the daemon too, or an export of the agent that was read loses them (WORK-12).
      fallbacks: [{ harness_id: 'claude', model: 'opus' }], plugins: { plg_notes: { enabled: false } },
    });
    expect('fields' in (withoutV2?.output_contract ?? {})).toBe(false);
    for (const key of ['context_mode', 'env_names', 'sort_index', 'avatar_file', 'fallbacks', 'plugins']) {
      expect(key in (withoutV2?.ui_meta ?? {})).toBe(false);
    }
  });
});
