import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, FlowGraph, HarnessOverview, Project, SessionPreflightResponse } from '@prometheon/contracts';
import { createSpec002ApiClient, createSpec003ApiClient, useAgentRosterStore } from '@prometheon/domain';
import { NewSessionModal } from '../NewSessionModal';

// The Multi-agent switch on a node's row of the New session dialog (UIFIX-NODES, R27 and finding 4):
// it writes the session layer, `node_overrides[].changes.multi_agent`.

const FLOW: FlowGraph = {
  id: 'flw_ma', name: 'Two agents', description: '', edges: [],
  nodes: [
    { id: 'n_dev', label: 'Dev', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_dev', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } },
    { id: 'n_pi', label: 'Pi helper', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_pi', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } },
  ],
  ui_meta: { is_template: false, turns: [{ id: 's0', order_index: 1, title: 'Build', description: '' }] },
};
const PREFLIGHT: SessionPreflightResponse = {
  report: { can_launch: true, skipped_step_ids: [], checks: [] },
  defaults: { title: '', brief: '', yolo_enabled: false, turns: [] },
  inputs: [{ node_id: 'in_goal', label: 'Goal', media_kind: 'Text', value: { Text: 'goal' }, position: { x: 0, y: 0 } }],
};
const PROJECT: Project = { id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: [], core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };

function agent(id: string, provider: string): AgentProfile {
  return {
    id, project_id: 'prj_a', name: id, role: 'Dev', avatar_cas_hash: null,
    runtime: { runtime_kind: 'cli_harness', provider, model: 'm', system_prompt: '', main_prompt: '', tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] } },
    output_contract: { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 60, max_turns: null, max_consults: null },
    created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}

function cli(id: string, name: string, line?: string): HarnessOverview {
  return {
    descriptor: {
      harness_id: id, harness_class: `${id}Harness`, display_name: name, binary_name: id.toLowerCase(), capabilities: {}, commands: [], models: [],
      ...(line !== undefined ? { multi_agent: { prompt_line: line } } : {}),
    },
    detection: { harness_id: id, installed: true, login: 'unknown' },
  };
}

let created: unknown[] = [];
const roster = useAgentRosterStore.getState();

beforeEach(() => {
  created = [];
  vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
    if (url.endsWith('/api/sessions/preflight')) return Promise.resolve(new Response(JSON.stringify(PREFLIGHT)));
    if (url.endsWith('/api/sessions') && init?.method === 'POST') {
      created.push(typeof init.body === 'string' ? JSON.parse(init.body) : null);
      return Promise.resolve(new Response('{"detail":"stop"}', { status: 422 }));
    }
    return Promise.resolve(new Response('[]'));
  });
  useAgentRosterStore.setState({ harnesses: [cli('ClaudeCode', 'Claude Code', 'Split this task between several sub-agents.'), cli('Pi', 'Pi')] });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useAgentRosterStore.setState({ harnesses: roster.harnesses });
});

describe('Multi-agent in the New session dialog (1440x900)', () => {
  it('turns it on for one node on the session layer, and off again leaves it to the flow', async () => {
    expect(window.innerWidth).toBe(1440);
    render(
      <NewSessionModal isOpen projects={[PROJECT]} defaultProjectId="prj_a" agents={[agent('agt_dev', 'ClaudeCode'), agent('agt_pi', 'Pi')]} flows={[FLOW]}
        spec002Client={createSpec002ApiClient('http://127.0.0.1:4999')} spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')}
        onClose={vi.fn()} onCreated={vi.fn()} />,
    );
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Two' } });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_ma' } });
    await screen.findByTestId('new-session-input-in_goal');
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));

    // One checkbox line per node, its sentence in the title until it is on; a CLI with no way adds nothing.
    const sw = screen.getByTestId('new-session-node-multi-agent-n_dev-switch');
    expect(sw.closest('label')?.getAttribute('title')).toBe('Claude Code is asked to split the work between its own sub-agents.');
    expect(screen.queryByTestId('new-session-node-multi-agent-n_dev-sentence')).toBeNull();
    expect(screen.queryByTestId('new-session-node-multi-agent-n_pi-switch')).toBeNull();
    expect(screen.queryByTestId('new-session-node-multi-agent-n_pi-none')).toBeNull();

    fireEvent.click(sw);
    expect(sw.getAttribute('aria-checked')).toBe('true');
    expect(screen.getByTestId('new-session-node-multi-agent-n_dev-sentence').textContent).toBe('Claude Code is asked to split the work between its own sub-agents.');
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => { expect(created).toHaveLength(1); });
    expect(created[0]).toMatchObject({ node_overrides: [{ node_id: 'n_dev', changes: { multi_agent: true } }] });

    fireEvent.click(sw);
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => { expect(created).toHaveLength(2); });
    expect(JSON.stringify(created[1])).not.toContain('multi_agent');

    // A node left out of the session has no switch.
    fireEvent.click(screen.getByTestId('new-session-node-n_dev'));
    expect(screen.queryByTestId('new-session-node-multi-agent-n_dev-switch')).toBeNull();
  });

  it('offers the switch on a worker and a checker, none on a gate (the run adds no line there)', async () => {
    const gates: FlowGraph = {
      ...FLOW,
      nodes: [
        { id: 'n_work', label: 'Dev', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_dev', output_globs: [], required_output: 'Code' } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } },
        { id: 'n_check', label: 'QA', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_dev', output_globs: [], required_output: 'Verdict' } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } },
        ...(['AutoDecision', 'LoopRouter', 'HumanReview'] as const).map((role) => ({
          id: `n_${role}`, label: role, position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_dev', output_globs: [] } },
          inputs: [], outputs: [], ui_meta: { turn_id: 's0', gate_role: role },
        })),
      ],
    };
    render(
      <NewSessionModal isOpen projects={[PROJECT]} defaultProjectId="prj_a" agents={[agent('agt_dev', 'ClaudeCode')]} flows={[gates]}
        spec002Client={createSpec002ApiClient('http://127.0.0.1:4999')} spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')}
        onClose={vi.fn()} onCreated={vi.fn()} />,
    );
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_ma' } });
    await screen.findByTestId('new-session-input-in_goal');
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    expect(screen.getByTestId('new-session-node-multi-agent-n_work-switch')).toBeTruthy();
    expect(screen.getByTestId('new-session-node-multi-agent-n_check-switch')).toBeTruthy();
    for (const role of ['AutoDecision', 'LoopRouter', 'HumanReview']) {
      expect(screen.queryByTestId(`new-session-node-multi-agent-n_${role}-switch`)).toBeNull();
    }
  });
});
