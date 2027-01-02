import { describe, expect, it } from 'vitest';
import type { FlowConfigFile, InvocationRecord, Session } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { formatAgentRowFigures, formatAgentRowIds } from './AgentRowFacts';
import { agentRowFactsOf, canTalkNamesOf, multiAgentSentenceOf, stepOutputLabelOf, triesOf } from './agentSnapshot';

const FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_t', name: 'T', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
  turns: [
    { id: 'step_a', order_index: 0, title: 'A', description: '', output_name: 'spec', output_kind: 'Text' },
    { id: 'step_quiet', order_index: 1, title: 'Quiet', description: '', conversations_allowed: false },
  ],
  inputs: [], loops: [], connections: [],
  agents: [
    { node_id: 'n_a', label: 'Asker', agent_id: 'agt_a', position: { x: 0, y: 0 } },
    { node_id: 'n_b', label: 'Bee', agent_id: 'agt_b', position: { x: 0, y: 0 } },
    { node_id: 'n_c', label: 'Cee', position: { x: 0, y: 0 } },
    { node_id: 'n_d', label: 'Dee', position: { x: 0, y: 0 } },
  ],
  talk_lines: [
    { id: 'ab', from_node: 'n_a', to_node: 'n_b', direction: 'one_way' },
    { id: 'ca', from_node: 'n_c', to_node: 'n_a', direction: 'reverse' },
    { id: 'ad', from_node: 'n_a', to_node: 'n_d', step_overrides: [{ turn_id: 'step_a', enabled: false }] },
  ],
};
const trNow = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
const sessionOf = (stepId: string): Session => makeSession({
  launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
  turns: [makeTurn({ id: 'trn_1', step_id: stepId, agents: [makeExec({ agent_id: 'agt_a', agent_name: 'Asker' })] })],
});

describe('what an agent row reads from the session it ran in', () => {
  it('follows the engine\'s talk-line rule: direction, a closed step, and a step\'s own switch', () => {
    const session = sessionOf('step_a');
    const turn = session.turns[0];
    const exec = turn?.agents[0];
    if (turn === undefined || exec === undefined) throw new Error('fixture');
    // One way from the asker; reverse makes the line's far end its asker; a step turned off is none.
    expect(canTalkNamesOf(session, turn, exec, [])).toEqual(['Bee', 'Cee']);
    expect(canTalkNamesOf(session, turn, { ...exec, consult_targets: ['Bee', 'Ops'] }, [])).toEqual(['Bee', 'Cee', 'Ops']);
    const quiet = sessionOf('step_quiet');
    const quietTurn = quiet.turns[0];
    if (quietTurn === undefined) throw new Error('fixture');
    expect(canTalkNamesOf(quiet, quietTurn, exec, [])).toEqual([]);
  });

  it('names the step\'s output, counts tries per card and round, and words the Multi-agent switch for its CLI', () => {
    const session = sessionOf('step_a');
    const turn = session.turns[0];
    if (turn === undefined) throw new Error('fixture');
    expect(stepOutputLabelOf(session, turn)).toBe('spec · Text');
    // A step that declares no output: the turn's own expectation, and nothing when it expects none.
    expect(stepOutputLabelOf(session, { ...turn, step_id: 'step_quiet' })).toBe(turn.output_spec.expected_kind ?? null);
    expect(stepOutputLabelOf(session, { ...turn, step_id: 'step_quiet', output_spec: { ...turn.output_spec, requirement: 'None' } })).toBeNull();

    const run = (id: string, iteration: number, extra: Partial<InvocationRecord> = {}): InvocationRecord => ({
      id, run_id: 'r', node_id: 'n_a', agent_id: 'agt_a', iteration, succeeded: false, is_demo: false, incomplete_metrics: false,
      started_at_utc_ms: 1, duration_ms: 1, input_tokens: 0, output_tokens: 0, turn_id: 'trn_1', kind: 'work', ...extra,
    });
    const refs = new Set(['n_a', 'agt_a']);
    // A loop's next round is not a second try; a consult is not one either.
    expect(triesOf([run('i1', 1), run('i2', 2), run('i3', 3, { kind: 'consult' })], 'trn_1', refs)).toBe(1);
    expect(triesOf([run('i1', 1), run('i2', 1), run('i3', 1, { card_id: 'crd_1' })], 'trn_1', refs)).toBe(2);
    expect(triesOf([], 'trn_1', refs)).toBe(0);

    const descriptor = { harness_id: 'Codex', harness_class: 'CodexHarness', display_name: 'Codex', binary_name: 'codex', capabilities: {}, commands: [], models: [] };
    expect(multiAgentSentenceOf(undefined)).toEqual({ kind: 'unknown' });
    expect(multiAgentSentenceOf(descriptor)).toEqual({ kind: 'none', cli: 'Codex' });
    expect(multiAgentSentenceOf({ ...descriptor, multi_agent: { prompt_line: '/swarm', quota_heavy: true } })).toEqual({ kind: 'asked', cli: 'Codex', quotaHeavy: true });
  });

  it('reads the Multi-agent switch as the daemon does: sub-agents off wins, and never a gate', () => {
    const factsWith = (changes: { multi_agent?: boolean; sub_agents?: boolean }, binding: Partial<FlowConfigFile['agents'][number]> = {}): boolean => {
      const flow: FlowConfigFile = { ...FLOW, agents: FLOW.agents.map((a) => (a.node_id === 'n_a' ? { ...a, ...binding } : a)) };
      const session = makeSession({
        launch_snapshot: {
          flow, skipped_step_ids: [], launched_at_utc_ms: 1,
          node_overrides: [{ node_id: 'n_a', changes }],
        },
        turns: [makeTurn({ id: 'trn_1', step_id: 'step_a', agents: [makeExec({ agent_id: 'agt_a', agent_name: 'Asker' })] })],
      });
      const turn = session.turns[0];
      const exec = turn?.agents[0];
      if (turn === undefined || exec === undefined) throw new Error('fixture');
      return agentRowFactsOf({ session, turn, exec, profile: undefined, harnessNames: new Map(), tries: 1, ran: true }).multiAgent;
    };
    expect(factsWith({ multi_agent: true })).toBe(true);
    expect(factsWith({ multi_agent: true, sub_agents: false })).toBe(false);
    expect(factsWith({})).toBe(false);
    // Decision 4 (checkers too): a checker (it returns a Verdict) is asked; a gate never is, whatever its layers say.
    expect(factsWith({ multi_agent: true }, { output_kind: 'Verdict' })).toBe(true);
    expect(factsWith({ multi_agent: true }, { turn_id: 'step_a', turn_tasks: [{ turn_id: 'step_a', output_kind: 'Verdict' }] })).toBe(true);
    expect(factsWith({ multi_agent: true }, { gate_role: 'AutoDecision' })).toBe(false);
    expect(factsWith({ multi_agent: true }, { output_kind: 'Code' })).toBe(true);
  });

  it('writes the ids and the figures that exist, and "Try N" only from the second', () => {
    const facts = { provider: 'ClaudeCode', cli: 'Claude Code', model: 'opus', effort: null, durationMs: 0, tokens: 0, tries: 1, multiAgent: false };
    expect(formatAgentRowIds(facts)).toBe('Claude Code · opus');
    // On its CLI's own default model it says so; with no CLI there is no model to name.
    expect(formatAgentRowIds({ ...facts, model: null, effort: 'high' }, 'default model')).toBe('Claude Code · default model · high');
    expect(formatAgentRowIds({ ...facts, cli: null, provider: null, model: null }, 'default model')).toBe('');
    expect(formatAgentRowFigures(facts, trNow)).toBe('');
    expect(formatAgentRowFigures({ ...facts, durationMs: 692, tokens: 1_200, tries: 3 }, trNow)).toBe('692 ms · 1.2k tok · Try 3');
  });
});
