import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, FlowGraph } from '@prometheon/contracts';
import { createSpec003ApiClient } from './spec003ApiClient';
import { findPartialGroupSelections, flowOutputsCode } from './kanbanRules';
import { makeCard, makeSession } from './testing';

function makeCodeGraph(overrides: Partial<FlowGraph> = {}): FlowGraph {
  return {
    id: 'flw_test',
    name: 'Test Flow',
    description: 'Contract test flow',
    nodes: [],
    edges: [],
    ...overrides,
  };
}

describe('kanbanRules & spec003ApiClient folder bindings', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('findPartialGroupSelections warns only when non-Done siblings in the same group_id are omitted', () => {
    const cards = [
      makeCard({ id: 'crd_1', code: 'C-1', column: 'Backlog', group_id: 'grp_auth' }),
      makeCard({ id: 'crd_2', code: 'C-2', column: 'Backlog', group_id: 'grp_auth' }),
      makeCard({ id: 'crd_3', code: 'C-3', column: 'Done', group_id: 'grp_auth' }),
      makeCard({ id: 'crd_4', code: 'C-4', column: 'Backlog', group_id: 'grp_ui' }),
      makeCard({ id: 'crd_5', code: 'C-5', column: 'Done', group_id: 'grp_ui' }),
      makeCard({ id: 'crd_6', code: 'C-6', column: 'Backlog', group_id: null }),
    ];

    expect(findPartialGroupSelections(cards, [])).toEqual([]);
    expect(findPartialGroupSelections(cards, ['crd_1', 'crd_2'])).toEqual([]);
    expect(findPartialGroupSelections(cards, ['crd_4'])).toEqual([]);

    const warnings = findPartialGroupSelections(cards, ['crd_1', 'crd_6']);
    expect(warnings).toHaveLength(1);
    expect(warnings[0]?.groupId).toBe('grp_auth');
    expect(warnings[0]?.selectedCardCodes).toEqual(['C-1']);
    expect(warnings[0]?.missingCardCodes).toEqual(['C-2']);
    expect(warnings[0]?.message).toContain('C-2');
  });

  it('flowOutputsCode derives code output strictly from contracts and respects disabled nodes', () => {
    const codeAgent: AgentProfile = {
      id: 'agt_dev',
      project_id: null,
      name: 'Dev',
      role: 'Dev',
      avatar_cas_hash: null,
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'ClaudeCode',
        model: 'claude-sonnet-4-6',
        effort: null,
        system_prompt: '',
        main_prompt: '',
        tools: { read: true, edit: true, shell: true, web: false, library_item_ids: [] },
      },
      output_contract: { kind: 'code', check_command: null },
      budgets: { timeout_secs: 120, max_turns: null, max_consults: null },
      created_at_utc_ms: 0,
      updated_at_utc_ms: 0,
    };

    const agentCodeGraph = makeCodeGraph({
      nodes: [
        {
          id: 'n1',
          label: 'Dev',
          position: { x: 0, y: 0 },
          inputs: [],
          outputs: [],
          kind: { Agent: { agent_id: 'agt_dev', overrides: null, output_globs: [], required_output: null } },
        },
      ],
    });
    expect(flowOutputsCode(agentCodeGraph, [codeAgent])).toBe(true);
    expect(flowOutputsCode(agentCodeGraph, [codeAgent], ['n1'])).toBe(false);

    const nonCodeGraph = makeCodeGraph({
      nodes: [
        {
          id: 'n2',
          label: 'Audit',
          position: { x: 0, y: 0 },
          inputs: [],
          outputs: [],
          kind: { Agent: { agent_id: null, overrides: null, output_globs: [], required_output: 'Verdict' } },
        },
      ],
    });
    expect(flowOutputsCode(nonCodeGraph, [codeAgent])).toBe(false);
  });

  it('spec003ApiClient parses folder_bindings, folder_id, group_id and calls copy-to-project', async () => {
    const wireSession = makeSession({
      id: 'ses_folder_01',
      folder_bindings: [{ folder_id: 'fld_a', target_branch: 'main', session_branch: null }],
      cards: [makeCard({ id: 'crd_a', code: 'C-1', folder_id: 'fld_a', group_id: 'grp_1' })],
    });
    const fetchMock = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(new Response(JSON.stringify(wireSession), { status: 201 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ folder_id: 'fld_a', written_paths: ['docs/summary.md'] }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);

    const client = createSpec003ApiClient('http://127.0.0.1:4310');
    const created = await client.createSession({
      project_id: 'prj_1',
      title: 'Scoped',
      brief: 'Scoped brief',
      yolo_enabled: false,
      turns: [],
      folder_bindings: [{ folder_id: 'fld_a', target_branch: 'main', session_branch: null }],
    });
    expect(created.folder_bindings).toEqual([{ folder_id: 'fld_a', target_branch: 'main', session_branch: null }]);
    expect(created.cards[0]?.folder_id).toBe('fld_a');
    expect(created.cards[0]?.group_id).toBe('grp_1');

    expect(client.copySessionToProject).toBeDefined();
    const copyResp = await client.copySessionToProject?.('ses_folder_01', { folder_id: 'fld_a', target_subdir: 'docs' });
    expect(copyResp).toEqual({ folder_id: 'fld_a', written_paths: ['docs/summary.md'] });
    expect(fetchMock).toHaveBeenLastCalledWith(
      'http://127.0.0.1:4310/api/sessions/ses_folder_01/copy-to-project',
      expect.objectContaining({ method: 'POST' }),
    );
  });
});
