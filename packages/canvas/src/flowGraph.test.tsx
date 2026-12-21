import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowAgentBindingDef, FlowGraph } from '@prometheon/contracts';
import { createBlankTurnAwareFlow, turnRoundFlowEngine, useFlowGraphStore } from '@prometheon/domain';
import { DedicatedFlowGraphView } from './flows/DedicatedFlowGraphView';
import { createDefaultPluginRegistry } from './registry';

/** A flow with two agents (one in two steps), a gate and a switched-off agent. */
function chatFlow(responder?: string): FlowGraph {
  const base = turnRoundFlowEngine.extractConfigFile(createBlankTurnAwareFlow('Chat flow'));
  const agent = (node_id: string, label: string, agent_id: string, extra: Partial<FlowAgentBindingDef> = {}): FlowAgentBindingDef => ({
    node_id, label, agent_id, turn_id: base.turns[0]?.id ?? null, position: { x: 320, y: 120 }, ...extra,
  });
  return turnRoundFlowEngine.compileConfigToGraph({
    ...base,
    agents: [
      agent('n_writer', 'Writer', 'agt_writer'),
      agent('n_writer_again', 'Writer again', 'agt_writer'),
      agent('n_reviewer', 'Reviewer', 'agt_reviewer'),
      agent('n_gate', 'Approval', 'agt_gate', { gate_role: 'HumanReview' }),
      agent('n_off', 'Switched off', 'agt_off', { enabled: false }),
    ],
    ...(responder !== undefined ? { default_responder_agent_id: responder } : {}),
  });
}

function renderGraphView(graph: FlowGraph): void {
  useFlowGraphStore.getState().loadFlow(graph);
  render(
    <DedicatedFlowGraphView
      registry={createDefaultPluginRegistry()}
      apiBaseUrl="http://127.0.0.1:4100"
      rosterAgents={[]} savedFlows={[]}
      edgeMode="Forward" edgeInteraction="OutputHandoff"
      activeTurnFilter={null} hideTalkLines={false}
      isSaving={false} isStartingRun={false} isCancellingRun={false}
      selectedNode={null} bannerTitle="" bannerMessages={[]} canDismissBanner={false}
      onBackToFlows={vi.fn()} onChangeEdgeMode={vi.fn()} onChangeEdgeInteraction={vi.fn()}
      onChangeTurnFilter={vi.fn()} onToggleHideTalkLines={vi.fn()} onRefreshSavedFlows={vi.fn()}
      onSave={vi.fn()} onRun={vi.fn(() => Promise.resolve())} onCancel={vi.fn()}
      onBrowseDirectory={vi.fn(() => Promise.reject(new Error('unused')))}
      onCloseInspector={vi.fn()} onUpdateNode={vi.fn()} onDeleteNode={vi.fn()} onDismissBanner={vi.fn()}
    />,
  );
}

/** Opens the flow's session defaults from the toolbar's menu and answers the chat select. */
async function openResponderSelect(): Promise<HTMLSelectElement> {
  fireEvent.click(screen.getByTestId('toolbar-more-actions'));
  fireEvent.click(await screen.findByTestId('toolbar-default-pins'));
  const select = screen.getByLabelText('Answers the chat');
  if (!(select instanceof HTMLSelectElement)) throw new Error('the responder control is not a select');
  expect(screen.getByTestId('flow-default-pins-dialog').textContent).not.toContain('agt_');
  return select;
}

function chooseAndSave(select: HTMLSelectElement, value: string): void {
  fireEvent.change(select, { target: { value } });
  fireEvent.click(screen.getByTestId('default-pins-save-btn'));
}

const savedFile = (): ReturnType<typeof turnRoundFlowEngine.extractConfigFile> =>
  turnRoundFlowEngine.extractConfigFile(useFlowGraphStore.getState().toFlowGraph());

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
});

afterEach(() => {
  cleanup();
});

describe('who answers the session chat of a flow (1440x900)', () => {
  it('offers the flow\'s own agents, keeps the choice through save, duplicate and export, and clears the key', async () => {
    renderGraphView(chatFlow());
    let select = await openResponderSelect();
    expect(Array.from(select.options, (o) => o.textContent)).toEqual(['Orchestrator', 'Writer', 'Reviewer']);
    expect(select.value).toBe('');

    chooseAndSave(select, 'agt_reviewer');
    const graph = useFlowGraphStore.getState().toFlowGraph();
    expect(useFlowGraphStore.getState().isDirty).toBe(true);
    expect(savedFile().default_responder_agent_id).toBe('agt_reviewer');
    expect(turnRoundFlowEngine.duplicateFlowGraph(graph).ui_meta?.default_responder_agent_id).toBe('agt_reviewer');
    const exported: unknown = JSON.parse(turnRoundFlowEngine.buildConfigFileDocument(graph).raw_json);
    expect(exported).toHaveProperty('default_responder_agent_id', 'agt_reviewer');

    select = await openResponderSelect();
    expect(select.value).toBe('agt_reviewer');
    chooseAndSave(select, '');
    expect(Object.hasOwn(savedFile(), 'default_responder_agent_id')).toBe(false);

    useFlowGraphStore.getState().undoGraphMutation();
    expect(savedFile().default_responder_agent_id).toBe('agt_reviewer');
  });

  it('shows an id that matches none of its agents as no longer in this flow, keeps it on open, and lets the user clear it', async () => {
    renderGraphView(chatFlow('agt_removed'));
    let select = await openResponderSelect();
    expect(select.value).toBe('agt_removed');
    expect(select.selectedOptions[0]?.textContent).toBe('No longer in this flow');

    fireEvent.click(screen.getByTestId('default-pins-save-btn'));
    expect(savedFile().default_responder_agent_id).toBe('agt_removed');

    select = await openResponderSelect();
    chooseAndSave(select, '');
    expect(Object.hasOwn(savedFile(), 'default_responder_agent_id')).toBe(false);

    select = await openResponderSelect();
    expect(Array.from(select.options, (o) => o.textContent)).toEqual(['Orchestrator', 'Writer', 'Reviewer']);
  });
});
