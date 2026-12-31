import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, InvocationRecord, Session } from '@prometheon/contracts';
import { createStarterAgents, turnRoundFlowEngine } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { cliThatRan, stepAgentNodeId } from './cliThatRan';
import { inspectedInvocationFacts } from './inspectorFacts';
import { TurnView } from './TurnView';

const AGENTS = createStarterAgents();

function flow(): FlowConfigFile {
  return {
    schema_version: 1, flow_id: 'flw_one', name: 'One', description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 600, y: 0 } },
    turns: [{ id: 'turn_1', order_index: 1, title: 'Execute', description: '' }],
    inputs: [], loops: [], connections: [],
    agents: [
      { node_id: 'worker', label: 'Worker', agent_id: 'agt_cli_claude', turn_id: 'turn_1', position: { x: 200, y: 0 } },
      { node_id: 'planner', label: 'Planner', agent_id: 'agt_starter_architect', turn_id: 'turn_1', position: { x: 200, y: 200 } },
    ],
  };
}

/** The night run's session: "Claude Code" and the Architect, both sent to Codex at the start. */
function session(provider: string | null): Session {
  return makeSession({
    id: 'ses_override',
    launch_snapshot: {
      flow: flow(), skipped_step_ids: [], launched_at_utc_ms: 1,
      node_overrides: provider === null ? [] : [{ node_id: 'worker', changes: { provider } }, { node_id: 'planner', changes: { provider, model: 'gpt-5.4' } }],
    },
    turns: [makeTurn({
      id: 'trn_1', session_id: 'ses_override', step_id: 'turn_1', title: 'Execute', status: 'Done',
      agents: [
        makeExec({ agent_id: 'agt_cli_claude', agent_name: 'Claude Code', agent_role: 'CLI Harness', model_label: '', status: 'Done' }),
        // The step keeps the agent's own model, which is not Codex's.
        makeExec({ agent_id: 'agt_starter_architect', agent_name: 'Architect', agent_role: 'Architect', model_label: 'claude-sonnet-4-6', status: 'Done' }),
      ],
    })],
  });
}

function record(over: Partial<InvocationRecord> = {}): InvocationRecord {
  return {
    id: 'inv_1', run_id: 'run_1', node_id: 'worker', agent_id: 'agt_cli_claude', iteration: 1, is_demo: false, succeeded: true,
    started_at_utc_ms: 1_000, duration_ms: 1_000, input_tokens: 100, output_tokens: 10, incomplete_metrics: false,
    kind: 'work', session_id: 'ses_override', turn_id: 'trn_1', ...over,
  };
}

describe('a run the launch sent to another CLI names the CLI that ran (#37)', () => {
  afterEach(cleanup);

  it('finds the CLI from the session\'s change on the node, and nothing when the agent kept its own', () => {
    const sent = session('Codex');
    expect(cliThatRan(sent, 'worker', 'agt_cli_claude', AGENTS, [])).toEqual({ name: 'Codex', agentIsTheCli: true, model: '' });
    expect(cliThatRan(sent, 'planner', 'agt_starter_architect', AGENTS, [])).toEqual({ name: 'Codex', agentIsTheCli: false, model: 'gpt-5.4' });
    expect(cliThatRan(session('ClaudeCode'), 'worker', 'agt_cli_claude', AGENTS, [])).toBeNull();
    expect(cliThatRan(session(null), 'worker', 'agt_cli_claude', AGENTS, [])).toBeNull();
    // The node: the run's record, else the one binding of the agent in the step.
    const turn = sent.turns[0] ?? makeTurn({});
    expect(stepAgentNodeId(sent, turn, 'agt_starter_architect', null)).toBe('planner');
    expect(stepAgentNodeId(sent, turn, 'agt_starter_architect', record({ node_id: 'other' }))).toBe('other');
  });

  it('the Turn view calls "Claude Code" sent to Codex "Codex", and shows Codex beside an agent of its own', () => {
    render(<TurnView session={session('Codex')} selectedTurnId="trn_1" agents={AGENTS} flows={[]} visibleViewIds={['turn']} onOpenView={vi.fn()} onSelectTurn={vi.fn()} onAddTurn={vi.fn()} />);
    const cli = screen.getByTestId('turn-agent-name-Claude Code');
    expect(cli.textContent).toBe('Codex');
    expect(cli.title).toBe('Claude Code, run on Codex in this session');
    const architect = screen.getByTestId('turn-agent-name-Architect');
    expect(architect.textContent).toBe('Architect');
    expect(architect.nextElementSibling?.textContent).toBe('Codex · gpt-5.4');
  });

  it('the drawer\'s title names the CLI that ran for a CLI agent, and keeps an agent\'s own name', () => {
    expect(inspectedInvocationFacts(session('Codex'), 'inv_1', [record()], [], AGENTS, []).context.cliName).toBe('Codex');
    const architect = record({ node_id: 'planner', agent_id: 'agt_starter_architect' });
    expect(inspectedInvocationFacts(session('Codex'), 'inv_1', [architect], [], AGENTS, []).context.cliName).toBeUndefined();
    expect(inspectedInvocationFacts(session(null), 'inv_1', [record()], [], AGENTS, []).context.cliName).toBeUndefined();
  });
});
