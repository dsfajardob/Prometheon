import { describe, expect, it } from 'vitest';
import type { FlowConfigFile, FlowNode } from '@prometheon/contracts';
import {
  checkLinkAdd,
  checkTalkAdd,
  inputTakeOf,
  sessionStepLock,
  stepRelations,
  withInputTake,
  worldFromConfig,
  worldFromGraph,
} from './stepRelations';

const at = { x: 0, y: 0 };
/** Spec (PM) feeds both agents of Plan (Architect, Dev); the Architect feeds Build (Coder). */
const FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_rel', name: 'Rel', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: at }, end_node: { node_id: 'end', label: 'End', position: at },
  turns: [
    { id: 's1', order_index: 1, title: 'Spec', description: '', output_name: 'spec', output_kind: 'Text' },
    { id: 's2', order_index: 2, title: 'Plan', description: '', output_name: 'plan', output_kind: 'Data' },
    { id: 's3', order_index: 3, title: 'Build', description: '', output_name: 'code', output_kind: 'Code' },
  ],
  inputs: [], loops: [],
  agents: [
    { node_id: 'n_pm', label: 'PM', agent_id: 'agt_pm', turn_id: 's1', position: at },
    { node_id: 'n_arch', label: 'Architect', agent_id: 'agt_arch', turn_id: 's2', position: at, consult_agent_names: ['Dev'] },
    { node_id: 'n_dev', label: 'Dev', agent_id: 'agt_dev', turn_id: 's2', position: at },
    { node_id: 'n_code', label: 'Coder', agent_id: 'agt_code', turn_id: 's3', position: at },
  ],
  connections: [
    { id: 'e0', from_node: 'start', from_port: 'out', to_node: 'n_pm', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
    { id: 'e1', from_node: 'n_pm', from_port: 'text', to_node: 'n_arch', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff', handoff_mode: 'pass_through' },
    { id: 'e2', from_node: 'n_pm', from_port: 'text', to_node: 'n_dev', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
    { id: 'e3', from_node: 'n_arch', from_port: 'text', to_node: 'n_code', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
  ],
  talk_lines: [
    // Off, and off in Plan: neither lets anyone talk there.
    { id: 'tl_off', from_node: 'n_dev', to_node: 'n_arch', enabled: false },
    { id: 'tl_plan_off', from_node: 'n_arch', to_node: 'n_dev', step_overrides: [{ turn_id: 's2', enabled: false }] },
  ],
};

describe('a step\'s relationships, read the same in a session and in the flow editor', () => {
  const world = worldFromConfig(FLOW);

  it('names what feeds the step, what it feeds, and who inside it may talk', () => {
    const plan = stepRelations(world, 's2');
    if (plan === null) throw new Error('no Plan');
    expect(plan.feedsFrom.map((s) => s.title)).toEqual(['Spec']);
    expect(plan.feedsTo.map((s) => s.title)).toEqual(['Build']);
    expect(plan.incoming.map((r) => [r.id, r.whole])).toEqual([['e1', true], ['e2', false]]);
    // The lines switched off do not count; the Architect's "Can talk" name does, one way.
    expect(plan.talks.map((t) => [t.a.label, t.b.label, t.direction, t.named])).toEqual([['Architect', 'Dev', 'one_way', true]]);
    // New handoffs come from what the session was given or an earlier step, and go to a later one.
    expect(plan.candidatesIn.map((n) => n.id)).toEqual(['start', 'n_pm']);
    expect(plan.candidatesOut.map((n) => n.id)).toEqual(['n_code']);
    expect(stepRelations(world, 'nope')).toBeNull();
  });

  it('refuses a handoff from a later step, twice the same, inside one step, or into a step that started', () => {
    const build = stepRelations(world, 's3');
    const plan = stepRelations(world, 's2');
    if (build === null || plan === null) throw new Error('fixture');
    expect(checkLinkAdd(build, world, 'n_pm', 'n_code')).toBeNull();
    expect(checkLinkAdd(plan, world, 'n_code', 'n_arch')).toBe('not_earlier');
    expect(checkLinkAdd(plan, world, 'n_arch', 'n_pm')).toBe('not_later');
    expect(checkLinkAdd(build, world, 'n_arch', 'n_code')).toBe('duplicate');
    expect(checkLinkAdd(plan, world, 'n_arch', 'n_dev')).toBe('not_across');
    expect(checkLinkAdd(plan, world, 'n_dev', 'n_code', new Set(['s3']))).toBe('target_started');
    expect(checkTalkAdd(plan, 'n_arch', 'n_dev')).toBe('duplicate');
    expect(checkTalkAdd(plan, 'n_arch', 'n_arch')).toBe('not_two_agents');
    expect(checkTalkAdd(plan, 'n_arch', 'n_code')).toBe('not_two_agents');
  });

  it('reads the flow editor\'s graph the same way', () => {
    const nodes: FlowNode[] = FLOW.agents.map((a) => ({
      id: a.node_id, label: a.label, position: at, inputs: [], outputs: [],
      kind: { Agent: { agent_id: a.agent_id ?? null, output_globs: [] } },
      ui_meta: { turn_id: a.turn_id ?? null, consult_agent_names: a.consult_agent_names ?? null },
    }));
    const graph = worldFromGraph({
      steps: FLOW.turns,
      nodes,
      edges: FLOW.connections.map((c) => ({ id: c.id, source_node: c.from_node, source_port: c.from_port, target_node: c.to_node, target_port: c.to_port, kind: c.kind, interaction: c.interaction, handoff_mode: c.handoff_mode ?? null })),
      talkLines: FLOW.talk_lines ?? [],
    });
    const plan = stepRelations(graph, 's2');
    expect(plan?.feedsFrom.map((s) => s.title)).toEqual(['Spec']);
    expect(plan?.incoming.map((r) => r.id)).toEqual(['e1', 'e2']);
    expect(plan?.talks).toHaveLength(1);
  });
});

describe('which steps of a session may still change', () => {
  it('only a step that has not started, in a session that has not ended', () => {
    const running = { status: 'Running' } as const;
    expect(sessionStepLock(running, { status: 'Pending', started_at_utc_ms: null })).toBeNull();
    expect(sessionStepLock(running, { status: 'Pending', started_at_utc_ms: 5 })).toBe('started');
    expect(sessionStepLock(running, { status: 'Running', started_at_utc_ms: 5 })).toBe('running');
    expect(sessionStepLock(running, { status: 'WaitingForYou', started_at_utc_ms: 5 })).toBe('waits_for_you');
    expect(sessionStepLock(running, { status: 'Done', started_at_utc_ms: 5 })).toBe('finished');
    expect(sessionStepLock(running, { status: 'Failed', started_at_utc_ms: 5 })).toBe('finished');
    expect(sessionStepLock(running, { status: 'Skipped', started_at_utc_ms: null })).toBe('skipped');
    // A failed session may still be retried; an ended one changes nothing.
    expect(sessionStepLock({ status: 'Failed' }, { status: 'Pending', started_at_utc_ms: null })).toBeNull();
    expect(sessionStepLock({ status: 'Completed' }, { status: 'Pending', started_at_utc_ms: null })).toBe('session_ended');
    expect(sessionStepLock({ status: 'Stopped' }, { status: 'Pending', started_at_utc_ms: null })).toBe('session_ended');
  });

  it('keeps one entry per source of what a step takes, and none for a whole one', () => {
    const some = withInputTake([], 'n_pm', 'selected_fields', [' summary', '', 'risks ']);
    expect(some).toEqual([{ mode: 'selected_fields', source: 'n_pm', fields: ['summary', 'risks'] }]);
    expect(inputTakeOf(some, 'n_pm')).toEqual({ take: 'selected_fields', fields: ['summary', 'risks'] });
    expect(inputTakeOf(some, 'input')).toEqual({ take: 'whole', fields: [] });
    const none = withInputTake(some, 'n_pm', 'none');
    expect(none).toEqual([{ mode: 'none', source: 'n_pm' }]);
    expect(withInputTake(none, 'n_pm', 'whole')).toEqual([]);
  });
});
