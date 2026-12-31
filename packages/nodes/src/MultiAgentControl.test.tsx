import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { AgentOverride, AgentProfile, FlowNode, HarnessOverview, MultiAgentWay } from '@prometheon/contracts';
import { MultiAgentControl, NodeHarnessesProvider, isMultiAgentWorker } from './MultiAgentControl';
import { agentNodePlugin } from './agentNodePlugin';

function cli(id: string, name: string, way?: MultiAgentWay): HarnessOverview {
  return {
    descriptor: {
      harness_id: id, harness_class: `${id}Harness`, display_name: name, binary_name: id.toLowerCase(),
      capabilities: {}, commands: [], models: [],
      ...(way !== undefined ? { multi_agent: way } : {}),
    },
    detection: { harness_id: id, installed: true, login: 'unknown' },
  };
}

const CLAUDE_LINE = 'Split this task between several sub-agents that work in parallel.';
const AGY_LINE = 'Use your sub-agents for the parts of this task.';
// The daemon once MULTI lands: Claude Code and Antigravity serve a way, Pi none.
const SERVED: readonly HarnessOverview[] = [
  cli('ClaudeCode', 'Claude Code', { prompt_line: CLAUDE_LINE }),
  cli('Antigravity', 'Antigravity', { prompt_line: AGY_LINE, quota_heavy: true }),
  cli('Pi', 'Pi'),
];
// The daemon today: no CLI serves a way yet.
const TODAY: readonly HarnessOverview[] = [cli('ClaudeCode', 'Claude Code'), cli('Pi', 'Pi')];

afterEach(cleanup);

describe('MultiAgentControl (1440x900)', () => {
  it('a CLI with a way: one switch and one sentence quoting the line it adds', () => {
    expect(window.innerWidth).toBe(1440);
    const onChange = vi.fn<(next: boolean) => void>();
    render(<MultiAgentControl harnessId="ClaudeCode" harnesses={SERVED} checked={false} onCheckedChange={onChange} idBase="m" testId="ma" />);
    const sw = screen.getByTestId('ma-switch');
    expect(sw.getAttribute('role')).toBe('switch');
    expect(sw.getAttribute('data-part')).toBe('switch');
    expect(screen.getByLabelText('Multi-agent')).toBe(sw);
    const sentence = screen.getByTestId('ma-sentence');
    expect(sentence.textContent).toBe('Claude Code is asked to split the work between its own sub-agents.');
    expect(sentence.getAttribute('title')).toBe(`Added to the task: “${CLAUDE_LINE}”`);
    expect(sw.getAttribute('aria-describedby')).toBe(sentence.id);
    fireEvent.click(sw);
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it('Antigravity: its sub-agents, /swarm named as not on yet, and the quota note', () => {
    render(<MultiAgentControl harnessId="Antigravity" harnesses={SERVED} checked onCheckedChange={vi.fn()} idBase="m" testId="ma" />);
    expect(screen.getByTestId('ma-sentence').textContent).toBe(
      'Antigravity is asked to use its sub-agents. Its /swarm needs one recorded run first. Its own docs say this spends the plan much faster.',
    );
    expect(screen.getByTestId('ma-switch').getAttribute('aria-checked')).toBe('true');
  });

  it('no way served (today, and Pi): the sentence alone, no switch', () => {
    render(<MultiAgentControl harnessId="ClaudeCode" harnesses={TODAY} checked onCheckedChange={vi.fn()} idBase="a" testId="today" />);
    render(<MultiAgentControl harnessId="Pi" harnesses={SERVED} checked={false} onCheckedChange={vi.fn()} idBase="b" testId="pi" />);
    expect(screen.queryByRole('switch')).toBeNull();
    expect(screen.getByTestId('today-none').textContent).toBe('Claude Code cannot be asked to use several agents yet.');
    expect(screen.getByTestId('pi-none').textContent).toBe('Pi has no sub-agents of its own.');
  });

  it('sub-agents off: disabled, off, and saying why', () => {
    render(<MultiAgentControl harnessId="ClaudeCode" harnesses={SERVED} checked subAgentsOff onCheckedChange={vi.fn()} idBase="m" testId="ma" />);
    const sw = screen.getByTestId('ma-switch');
    expect(sw).toHaveProperty('disabled', true);
    expect(sw.getAttribute('aria-checked')).toBe('false');
    expect(screen.getByTestId('ma-sentence').textContent).toBe('Sub-agents are off for this node, so it cannot use several agents.');
  });

  it('no CLI chosen, or the CLIs not read yet: nothing', () => {
    const { container } = render(
      <>
        <MultiAgentControl harnessId={null} harnesses={SERVED} checked={false} onCheckedChange={vi.fn()} idBase="a" />
        <MultiAgentControl harnessId="ClaudeCode" checked={false} onCheckedChange={vi.fn()} idBase="b" />
      </>,
    );
    expect(container.textContent).toBe('');
  });

  it('the flow editor panel writes overrides.multi_agent through the override patch', () => {
    const base = agentNodePlugin.createDefaultNode('n1', { x: 0, y: 0 });
    const node: FlowNode = {
      ...base,
      kind: { Agent: { agent_id: null, overrides: { provider: 'ClaudeCode' }, output_globs: [], required_output: null } },
    };
    const Editor = agentNodePlugin.ConfigEditorComponent;
    if (Editor === undefined) throw new Error('no editor');
    const onChange = vi.fn<(updated: FlowNode) => void>();
    const { rerender } = render(<NodeHarnessesProvider harnesses={SERVED}><Editor node={node} onChange={onChange} /></NodeHarnessesProvider>);
    const overridesOf = (call: number): AgentOverride | null | undefined => {
      const updated = onChange.mock.calls[call]?.[0];
      return updated !== undefined && 'Agent' in updated.kind ? updated.kind.Agent.overrides : undefined;
    };
    fireEvent.click(screen.getByTestId('agent-node-multi-agent-n1-switch'));
    expect(overridesOf(0)).toEqual({ provider: 'ClaudeCode', multi_agent: true });
    const on: FlowNode = { ...node, kind: { Agent: { agent_id: null, overrides: { provider: 'ClaudeCode', multi_agent: true }, output_globs: [], required_output: null } } };
    rerender(<NodeHarnessesProvider harnesses={SERVED}><Editor node={on} onChange={onChange} /></NodeHarnessesProvider>);
    expect(screen.getByTestId('agent-node-multi-agent-n1-switch').getAttribute('aria-checked')).toBe('true');
    fireEvent.click(screen.getByTestId('agent-node-multi-agent-n1-switch'));
    expect(overridesOf(1)).toEqual({ provider: 'ClaudeCode', multi_agent: null });
    // The node's sub-agents off: the switch is disabled with the reason.
    const off: FlowNode = { ...node, kind: { Agent: { agent_id: null, overrides: { provider: 'ClaudeCode', sub_agents: false }, output_globs: [], required_output: null } } };
    rerender(<NodeHarnessesProvider harnesses={SERVED}><Editor node={off} onChange={onChange} /></NodeHarnessesProvider>);
    expect(screen.getByTestId('agent-node-multi-agent-n1-switch')).toHaveProperty('disabled', true);
    // A gate has no work to split, and the run adds no line there: no switch on any gate role.
    for (const role of ['AutoDecision', 'LoopRouter', 'HumanReview'] as const) {
      const gate: FlowNode = { ...node, ui_meta: { ...node.ui_meta, gate_role: role } };
      rerender(<NodeHarnessesProvider harnesses={SERVED}><Editor node={gate} onChange={onChange} /></NodeHarnessesProvider>);
      expect(screen.queryByTestId('agent-node-multi-agent-n1-switch')).toBeNull();
    }
    // Nor on a checker: a node that returns a Verdict draws no switch and no sentence.
    const checker: FlowNode = { ...node, kind: { Agent: { agent_id: null, overrides: { provider: 'ClaudeCode', multi_agent: true }, output_globs: [], required_output: 'Verdict' } } };
    rerender(<NodeHarnessesProvider harnesses={SERVED}><Editor node={checker} onChange={onChange} /></NodeHarnessesProvider>);
    expect(screen.queryByTestId('agent-node-multi-agent-n1-switch')).toBeNull();
    expect(screen.queryByTestId('agent-node-multi-agent-n1-sentence')).toBeNull();
  });

  it('is for workers only (decision U3): not a gate, not a node whose declared output is a Verdict', () => {
    const at = (kind: AgentProfile['output_contract'], over: Partial<FlowNode> = {}, required: 'Verdict' | 'Code' | null = null): boolean => {
      const agent: AgentProfile = {
        id: 'agt_q', project_id: 'prj_a', name: 'Q', role: 'QA', avatar_cas_hash: null,
        runtime: { runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'm', system_prompt: '', main_prompt: '', tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] } },
        output_contract: kind, budgets: { timeout_secs: 60, max_turns: null, max_consults: null }, created_at_utc_ms: 0, updated_at_utc_ms: 0,
      };
      const base = agentNodePlugin.createDefaultNode('n1', { x: 0, y: 0 });
      const node: FlowNode = { ...base, kind: { Agent: { agent_id: 'agt_q', overrides: null, output_globs: [], required_output: required } }, ...over };
      return isMultiAgentWorker(node, [agent]);
    };
    expect(at({ kind: 'code', check_command: null })).toBe(true);
    // The agent's own contract counts when the node declares nothing; the node's own kind wins over it.
    expect(at({ kind: 'verdict' })).toBe(false);
    expect(at({ kind: 'verdict' }, {}, 'Code')).toBe(true);
    expect(at({ kind: 'code', check_command: null }, {}, 'Verdict')).toBe(false);
    // The step's own kind for the node wins over both.
    expect(at({ kind: 'code', check_command: null }, { ui_meta: { turn_id: 's1', turn_tasks: [{ turn_id: 's1', output_kind: 'Verdict' }] } }, 'Code')).toBe(false);
    expect(at({ kind: 'code', check_command: null }, { ui_meta: { turn_id: 's1', gate_role: 'LoopRouter' } })).toBe(false);
  });
});
