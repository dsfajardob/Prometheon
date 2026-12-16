import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  DisabledNodeEffect,
  ProjectAgentOverridesResponse,
  ResolvedAgentSettings,
} from '@prometheon/contracts';
import type { OverridesApiClient } from './overridesClient';
import {
  OverridesConflictError,
  createOverridesApiClient,
} from './overridesClient';
import { createOverridesStore } from './overridesStore';

const BASE_RESOLVED: ResolvedAgentSettings = {
  agent_id: 'agt_1',
  provider: 'claude',
  model: 'claude-sonnet-4-6',
  effort: 'medium',
  temperature: null,
  system_prompt: 'sys',
  main_prompt: 'main',
  tools: { read: true, edit: true, shell: true, web: false, library_item_ids: [] },
  sub_agents: false,
  library_item_ids: [],
  knowledge_enabled: false,
  brain_write: false,
  budgets: { timeout_secs: 300, max_turns: 8, max_consults: 2 },
  fallback_models: [],
  context_mode: 'fresh',
  env_names: [],
  enabled: true,
  runnable: true,
  not_runnable_reason: null,
  provenance: {
    model: { layer: 'project', supported: true },
    effort: {
      layer: 'agent',
      supported: false,
      unsupported_reason: 'Effort not supported on this model',
    },
  },
};

function makeOverridesResponse(revision: number): ProjectAgentOverridesResponse {
  return {
    all_agents: {
      scope_key: '__all__',
      agent_id: null,
      override_patch: { model: 'claude-opus-4-6' },
      revision,
      updated_at_utc_ms: 1_700_000_000_000,
    },
    agent_overrides: [
      {
        scope_key: 'agt_1',
        agent_id: 'agt_1',
        override_patch: { model: 'claude-sonnet-4-6' },
        revision,
        updated_at_utc_ms: 1_700_000_000_000,
      },
    ],
    resolved_agents: [BASE_RESOLVED],
  };
}

describe('overridesClient & useOverridesStore', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('calls all 4 overrides endpoints and throws OverridesConflictError on 409', async () => {
    const mockFetch = vi.fn<typeof fetch>();
    vi.stubGlobal('fetch', mockFetch);
    const client = createOverridesApiClient('http://127.0.0.1:4100/');

    mockFetch.mockResolvedValueOnce(
      new Response(JSON.stringify(makeOverridesResponse(2)), { status: 200 }),
    );
    const loaded = await client.getProjectAgentOverrides('prj_1');
    expect(loaded.agent_overrides[0]?.revision).toBe(2);
    expect(mockFetch.mock.calls[0]?.[0]).toBe(
      'http://127.0.0.1:4100/api/projects/prj_1/agent-overrides',
    );

    mockFetch.mockResolvedValueOnce(
      new Response(JSON.stringify(BASE_RESOLVED), { status: 200 }),
    );
    const resolved = await client.getResolvedAgentSettings('prj_1', 'agt_1', {
      flowId: 'flw_1',
      nodeId: 'nod_1',
    });
    expect(resolved.provenance['effort']?.supported).toBe(false);
    expect(mockFetch.mock.calls[1]?.[0]).toBe(
      'http://127.0.0.1:4100/api/projects/prj_1/agents/agt_1/resolved?flow_id=flw_1&node_id=nod_1',
    );

    const effectsPayload: DisabledNodeEffect[] = [
      {
        node_id: 'nod_1',
        severity: 'changes_flow',
        summary: 'Downstream node loses input',
        affected_downstream: ['nod_2'],
        validation_errors: [],
      },
    ];
    mockFetch.mockResolvedValueOnce(
      new Response(JSON.stringify(effectsPayload), { status: 200 }),
    );
    const effects = await client.predictDisabledEffects('flw_1', {
      disabled_node_ids: ['nod_1'],
    });
    expect(effects[0]?.severity).toBe('changes_flow');
    expect(mockFetch.mock.calls[2]?.[0]).toBe(
      'http://127.0.0.1:4100/api/flows/flw_1/disabled-effects',
    );

    mockFetch.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          status: 409,
          code: 'revision_conflict',
          detail: "Override revision conflict for 'agt_1': expected 2, current is 3",
          scope_key: 'agt_1',
          expected_revision: 2,
          current_revision: 3,
          current_row: makeOverridesResponse(3).agent_overrides[0],
        }),
        { status: 409 },
      ),
    );
    await expect(
      client.upsertProjectAgentOverrides('prj_1', {
        updates: [{ agent_id: 'agt_1', override_patch: { model: 'haiku' }, expected_revision: 2 }],
      }),
    ).rejects.toMatchObject({
      name: 'OverridesConflictError',
      status: 409,
      scopeKey: 'agt_1',
      expectedRevision: 2,
      currentRevision: 3,
    });
  });

  it('caches project overrides, sends expected_revision on save/reset, and surfaces conflictMessage', async () => {
    const store = createOverridesStore();
    const initial = makeOverridesResponse(4);
    const updated = makeOverridesResponse(5);

    const upsertSpy = vi
      .fn<OverridesApiClient['upsertProjectAgentOverrides']>()
      .mockResolvedValueOnce(updated)
      .mockResolvedValueOnce(makeOverridesResponse(6))
      .mockRejectedValueOnce(
        new OverridesConflictError('Stale revision 6', 'agt_1', 6, 7, null),
      );

    const client = {
      getProjectAgentOverrides: vi.fn(async () => initial),
      upsertProjectAgentOverrides: upsertSpy,
      getResolvedAgentSettings: vi.fn(async () => BASE_RESOLVED),
      predictDisabledEffects: vi.fn(async () => [
        {
          node_id: 'nod_9',
          severity: 'breaks_flow' as const,
          summary: 'Disconnected graph',
          affected_downstream: [],
          validation_errors: ['No path to End'],
        },
      ]),
    };

    await store.getState().loadProjectOverrides(client, 'prj_1');
    expect(store.getState().byProjectId['prj_1']?.agent_overrides[0]?.revision).toBe(4);

    await store.getState().saveAgentOverridePatch(client, 'prj_1', 'agt_1', {
      effort: 'high',
    });
    expect(upsertSpy.mock.calls[0]?.[1]).toEqual({
      updates: [
        {
          agent_id: 'agt_1',
          override_patch: { effort: 'high' },
          expected_revision: 4,
          replace: false,
        },
      ],
    });
    expect(store.getState().byProjectId['prj_1']?.agent_overrides[0]?.revision).toBe(5);

    await store.getState().resetAgentOverride(client, 'prj_1', null);
    expect(upsertSpy.mock.calls[1]?.[1]).toEqual({
      updates: [
        {
          agent_id: null,
          override_patch: {},
          expected_revision: 5,
          replace: true,
        },
      ],
    });

    const conflictRes = await store
      .getState()
      .saveAgentOverridePatch(client, 'prj_1', 'agt_1', { model: 'other' });
    expect(conflictRes).toBeNull();
    expect(store.getState().conflictMessage).toBe('Stale revision 6');

    const effects = await store
      .getState()
      .predictFlowDisabledEffects(client, 'flw_1', ['nod_9']);
    expect(effects).toHaveLength(1);
    expect(effects[0]?.severity).toBe('breaks_flow');
  });
});
