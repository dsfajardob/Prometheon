import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { AgentProfile, FlowConfigFile, FlowTurnDef } from '@prometheon/contracts';
import {
  createStarterAgents,
  parseFlowConfigFile,
  parseFlowGraph,
  turnRoundFlowEngine,
  useFlowGraphStore,
} from '@prometheon/domain';
import { createDefaultPluginRegistry } from '../registry';
import { FlowCanvas } from '../FlowCanvas';
import { StepInspectorDrawer } from './StepInspectorDrawer';

const FORBIDDEN_TOKEN_RE =
  /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/;

const roster = createStarterAgents(1_765_000_000_000);
function rosterAgent(index: number): AgentProfile {
  const agent = roster[index];
  if (agent === undefined) throw new Error('Expected starter agents.');
  return agent;
}
const agentA = rosterAgent(0);
const agentB = rosterAgent(1);

const STEPS: FlowTurnDef[] = [
  { id: 's1', order_index: 1, title: 'Plan', description: '', output_name: null, output_kind: null, conversation_turns: null, conversations_allowed: false },
  { id: 's2', order_index: 2, title: 'Build', description: '', output_name: null, output_kind: null, conversation_turns: null },
];

function makeConfig(): FlowConfigFile {
  return parseFlowConfigFile({
    schema_version: 1,
    flow_id: 'flw_talk_settings',
    name: 'Talk settings',
    description: '',
    is_template: false,
    template_badge: null,
    engine_class: turnRoundFlowEngine.className,
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
    end_node: { node_id: 'end', label: 'End', position: { x: 900, y: 0 } },
    rounds: [],
    turns: STEPS,
    inputs: [],
    agents: [
      { node_id: 'a', label: agentA.name, agent_id: agentA.id, turn_id: 's1', round_id: null, parent_loop_id: null, gate_role: null,
        consult_agent_names: [agentB.name], position: { x: 200, y: 0 }, owned_paths: ['src/', 'docs/'],
        turn_tasks: [{ turn_id: 's1' }, { turn_id: 's2' }] },
      { node_id: 'b', label: agentB.name, agent_id: agentB.id, turn_id: 's2', round_id: null, parent_loop_id: null, gate_role: null,
        consult_agent_names: null, position: { x: 500, y: 0 } },
    ],
    loops: [],
    connections: [],
    talk_lines: [
      { id: 't1', from_node: 'a', to_node: 'b', direction: 'two_way', enabled: false, max_messages: 6, purpose: 'API shape',
        step_overrides: [{ turn_id: 's2', enabled: true, max_messages: 3 }] },
    ],
  });
}

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
});
afterEach(() => {
  cleanup();
});

function expectTokenCompliant(root: HTMLElement): void {
  for (const el of [root, ...Array.from(root.querySelectorAll('[class]'))]) {
    expect(el.getAttribute('class') ?? '').not.toMatch(FORBIDDEN_TOKEN_RE);
  }
}

describe('Talk-line settings (1440x900)', () => {
  it('keeps talk-line settings, conversations_allowed and owned_paths through load and save', () => {
    const config = makeConfig();
    // Load through the daemon parser as the UI does, then save back to a config file.
    const loaded = parseFlowGraph(JSON.parse(JSON.stringify(turnRoundFlowEngine.compileConfigToGraph(config))), 'graph');
    const saved = parseFlowConfigFile(JSON.parse(JSON.stringify(turnRoundFlowEngine.extractConfigFile(loaded))));
    expect(saved.talk_lines).toEqual(config.talk_lines);
    expect(saved.turns.find((t) => t.id === 's1')?.conversations_allowed).toBe(false);
    expect(saved.agents.find((a) => a.node_id === 'a')?.owned_paths).toEqual(['src/', 'docs/']);
  });

  it('edits a talk line and its per-step override from the on-card Can talk popover', () => {
    act(() => {
      useFlowGraphStore.getState().loadFlow(turnRoundFlowEngine.compileConfigToGraph(makeConfig()));
    });
    render(
      <div style={{ width: 1440, height: 900 }}>
        <FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" paletteAgents={roster} />
      </div>,
    );
    const canvas = screen.getByTestId('flow-canvas');
    fireEvent.click(within(canvas).getAllByTestId('node-can-talk-trigger-a')[0] ?? canvas);
    const popover = within(canvas).getAllByTestId('node-can-talk-popover-a')[0] ?? canvas;
    const settingsButton = within(popover).getAllByTestId(/^node-can-talk-settings-a-/)[0] ?? popover;
    fireEvent.click(settingsButton);
    const panel = within(canvas).getByTestId('talk-line-settings-a-b');
    expectTokenCompliant(panel);

    fireEvent.click(within(panel).getByTestId('talk-line-settings-a-b-enabled'));
    fireEvent.click(within(panel).getByTestId('talk-line-settings-a-b-direction-reverse'));
    fireEvent.change(within(panel).getByTestId('talk-line-settings-a-b-max'), { target: { value: '9' } });
    fireEvent.change(within(panel).getByTestId('talk-line-settings-a-b-purpose'), { target: { value: 'Schema review' } });
    fireEvent.change(within(panel).getByTestId('talk-line-settings-a-b-step-s1-enabled'), { target: { value: 'off' } });
    fireEvent.change(within(panel).getByTestId('talk-line-settings-a-b-step-s2-max'), { target: { value: '' } });
    fireEvent.change(within(panel).getByTestId('talk-line-settings-a-b-step-s2-enabled'), { target: { value: '' } });

    const lines = useFlowGraphStore.getState().flowUiMeta?.talk_lines ?? [];
    expect(lines).toHaveLength(1);
    expect(lines[0]).toEqual({
      id: 't1', from_node: 'a', to_node: 'b', direction: 'reverse', enabled: null, max_messages: 9, purpose: 'Schema review',
      step_overrides: [{ turn_id: 's1', enabled: false, max_messages: null }],
    });
    // No talk-line wire is added to the canvas.
    expect(useFlowGraphStore.getState().edges).toHaveLength(0);
  });

  it('toggles Conversations allowed and edits owned paths in the step inspector', () => {
    act(() => {
      useFlowGraphStore.getState().loadFlow(turnRoundFlowEngine.compileConfigToGraph(makeConfig()));
    });
    const state = useFlowGraphStore.getState();
    const step = state.flowUiMeta?.turns.find((t) => t.id === 's1') ?? STEPS[0];
    if (step === undefined) throw new Error('step');
    render(
      <StepInspectorDrawer
        step={step}
        orderedSteps={state.flowUiMeta?.turns ?? []}
        nodes={state.nodes}
        edges={state.edges}
        rosterAgents={roster}
        onClose={(): void => undefined}
        onSelectStep={(): void => undefined}
        onSelectNode={(): void => undefined}
        onAddAgentToStep={(): void => undefined}
        onDeleteStep={(): void => undefined}
      />,
    );
    const drawer = screen.getByTestId('step-inspector-drawer');
    expectTokenCompliant(drawer);
    const toggle = within(drawer).getByTestId('step-inspector-conversations-allowed');
    expect(toggle).toHaveProperty('checked', false);
    fireEvent.click(toggle);
    expect(useFlowGraphStore.getState().flowUiMeta?.turns.find((t) => t.id === 's1')?.conversations_allowed).toBeNull();

    const paths = within(drawer).getByTestId('step-inspector-owned-paths-a');
    fireEvent.change(paths, { target: { value: ' crates/ , packages/ui ,' } });
    fireEvent.blur(paths);
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'a')?.ui_meta?.owned_paths).toEqual(['crates/', 'packages/ui']);
  });
});
