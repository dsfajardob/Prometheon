import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowGraph, FlowId, FlowNode, FlowUsageRef, NodeKind } from '@prometheon/contracts';
import { createFlowApiClient, createStarterAgents, useAgentRosterStore, useFlowGraphStore, useRunTelemetryStore } from '@prometheon/domain';
import type { FlowApiClient } from '@prometheon/domain';
import { createDefaultPluginRegistry } from '../registry';
import { DedicatedFlowGraphView } from './DedicatedFlowGraphView';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)(?:-\d+|\b)|\bdark:|transition-all/i;

function node(id: string, kind: NodeKind, turnId: string): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: id, position: { x: 200, y: 120 }, kind, inputs: ports.inputs, outputs: ports.outputs, ui_meta: { turn_id: turnId } };
}

/** The flow edited: one step that runs "Polish" and hands it what `writer` returned. */
const ART_TEAM: FlowGraph = {
  id: 'flw_art_team', name: 'Art team', description: '', edges: [],
  nodes: [node('polish', { SubFlow: { flow_id: 'flw_polish', output_kind: 'Data', input_template: 'Polish {writer.summary}' } }, 't1')],
  ui_meta: {
    is_template: false, turns: [{ id: 't1', order_index: 1, title: 'Draw', description: '' }],
    interface: { takes: [], returns: [{ name: 'summary', source: 'polish.summary', field_type: 'text' }, { name: 'assets', source: 'polish.assets', field_type: 'list' }] },
  },
};
/** A flow whose step `art` runs the Art team and returns what it names `art.assets`. */
const GAME_STUDIO: FlowGraph = {
  id: 'flw_game_studio', name: 'Game studio', description: '', edges: [],
  nodes: [node('art', { SubFlow: { flow_id: 'flw_art_team', output_kind: 'Data' } }, 's1')],
  ui_meta: { is_template: false, turns: [{ id: 's1', order_index: 1, title: 'Art', description: '' }], interface: { returns: [{ name: 'pics', source: 'art.assets', field_type: 'list' }] } },
};
const POLISH: FlowGraph = {
  id: 'flw_polish', name: 'Polish', description: '', edges: [], nodes: [],
  ui_meta: { is_template: false, turns: [], interface: { takes: [{ name: 'style', field_type: 'text', required: true }] } },
};
const USAGES: FlowUsageRef[] = [
  { flow_id: 'flw_game_studio', flow_name: 'Game studio', node_id: 'art', node_label: 'Art' },
  { flow_id: 'flw_old', flow_name: 'Old studio', node_id: 'art', node_label: 'Art v1', pinned_version: 2 },
];

function renderView(onSave: () => void): void {
  const flows = new Map<FlowId, FlowGraph>([[GAME_STUDIO.id, GAME_STUDIO], [POLISH.id, POLISH]]);
  const flowClient: FlowApiClient = {
    ...createFlowApiClient('http://127.0.0.1:4310'),
    getFlow: vi.fn(async (id: FlowId) => { const found = flows.get(id); if (found === undefined) throw new Error('not found'); return structuredClone(found); }),
  };
  render(
    <DedicatedFlowGraphView
      registry={createDefaultPluginRegistry()} apiBaseUrl="http://127.0.0.1:4310" rosterAgents={useAgentRosterStore.getState().agents}
      savedFlows={[]} edgeMode="Forward" edgeInteraction="OutputHandoff" activeTurnFilter={null} hideTalkLines={false}
      isSaving={false} isStartingRun={false} isCancellingRun={false} selectedNode={null} bannerTitle="" bannerMessages={[]} canDismissBanner={false}
      onBackToFlows={vi.fn()} onChangeEdgeMode={vi.fn()} onChangeEdgeInteraction={vi.fn()} onChangeTurnFilter={vi.fn()} onToggleHideTalkLines={vi.fn()}
      onRefreshSavedFlows={vi.fn()} onSave={onSave} onRun={vi.fn(async () => undefined)} onCancel={vi.fn()}
      onBrowseDirectory={vi.fn(async () => ({ current_path: '/w', parent_path: null, is_writable_on_disk: true, entries: [], shortcuts: [] }))}
      onCloseInspector={vi.fn()} onUpdateNode={vi.fn()} onDeleteNode={vi.fn()} onDismissBanner={vi.fn()}
      flowClient={flowClient} handoversClient={{ listFlowUsages: vi.fn(async () => USAGES) }}
    />,
  );
}

async function openDrawer(): Promise<HTMLElement> {
  fireEvent.click(screen.getByTestId('toolbar-more-actions'));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Takes & returns' }));
  return screen.findByTestId('flow-interface-drawer');
}

describe('Flow takes & returns (1440x900)', () => {
  beforeEach(() => {
    useAgentRosterStore.setState({ agents: createStarterAgents(1_765_000_000_000), harnesses: [], errorMessage: null, fieldErrors: {} });
    useFlowGraphStore.getState().loadFlow(structuredClone(ART_TEAM));
  });
  afterEach(() => {
    cleanup();
    useRunTelemetryStore.getState().reset();
    useAgentRosterStore.getState().reset();
  });

  it('edits what the flow takes and returns, refuses a reserved return and lists the flows that run it', async () => {
    renderView(vi.fn());
    const drawer = await openDrawer();
    expect((await within(drawer).findByTestId('flow-interface-used-by')).textContent).toContain('Game studio · Art');
    expect(within(drawer).getByText('keeps v2')).toBeTruthy();

    fireEvent.click(within(drawer).getByTestId('data-field-add-btn'));
    fireEvent.change(within(drawer).getByTestId('data-field-name-0'), { target: { value: 'way' } });
    fireEvent.click(within(drawer).getByTestId('flow-return-add'));
    fireEvent.change(within(drawer).getByTestId('flow-return-name-3'), { target: { value: 'status' } });
    fireEvent.change(within(drawer).getByTestId('flow-return-source-3'), { target: { value: 'given.way' } });
    expect(within(drawer).getByTestId('flow-returns-problems').textContent).toContain("This flow returns 'status': every flow step returns it.");
    expect(within(drawer).getByTestId('flow-interface-save').hasAttribute('disabled')).toBe(true);

    fireEvent.change(within(drawer).getByTestId('flow-return-name-3'), { target: { value: 'way_back' } });
    fireEvent.click(within(drawer).getByTestId('flow-interface-save'));
    expect(screen.queryByTestId('flow-interface-drawer')).toBeNull();
    const saved = useFlowGraphStore.getState().flowUiMeta?.interface;
    expect(saved?.takes?.map((t) => t.name)).toEqual(['way']);
    expect(saved?.returns?.map((r) => `${r.name}=${r.source}`)).toEqual(['summary=polish.summary', 'assets=polish.assets', 'way_back=given.way']);
    expect(FORBIDDEN_CLASSES.test(document.body.innerHTML)).toBe(false);
  });

  it('asks before a save breaks a flow that runs this one, naming it, and saves when confirmed', async () => {
    const onSave = vi.fn();
    renderView(onSave);
    const drawer = await openDrawer();
    await within(drawer).findByTestId('flow-interface-used-by');
    fireEvent.click(within(drawer).getByRole('button', { name: 'Remove return 2' }));
    fireEvent.click(within(drawer).getByTestId('flow-interface-save'));

    fireEvent.click(screen.getByTestId('toolbar-save'));
    const dialog = await screen.findByTestId('flow-interface-breakage-dialog');
    expect(dialog.getAttribute('role')).toBe('alertdialog');
    expect(within(dialog).getByTestId('flow-interface-breakages').textContent).toBe('Game studio names art.assets');
    expect(onSave).not.toHaveBeenCalled();
    expect(FORBIDDEN_CLASSES.test(document.body.innerHTML)).toBe(false);

    // Keyboard: the dialog starts on Cancel and Escape leaves without saving.
    expect(document.activeElement).toBe(within(dialog).getByTestId('flow-interface-breakage-cancel'));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    await waitFor(() => { expect(screen.queryByTestId('flow-interface-breakage-dialog')).toBeNull(); });
    expect(onSave).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('toolbar-save'));
    fireEvent.click(await screen.findByRole('button', { name: 'Save anyway' }));
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('flow-interface-breakage-dialog')).toBeNull();
  });

  it('closes the drawer with Escape only when no field has the focus', async () => {
    renderView(vi.fn());
    const drawer = await openDrawer();
    const name = within(drawer).getByTestId('flow-return-name-1');
    name.focus();
    fireEvent.keyDown(name, { key: 'Escape' });
    expect(screen.queryByTestId('flow-interface-drawer')).not.toBeNull();
    name.blur();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(screen.queryByTestId('flow-interface-drawer')).toBeNull();
  });

  it("previews what a flow step hands its flow from the last run and badges a required value it does not hand", async () => {
    act(() => {
      useRunTelemetryStore.setState({
        nodesById: {
          writer: {
            nodeId: 'writer', status: 'Succeeded', iteration: 1, tokenUsage: { input_tokens: 0, output_tokens: 0 }, quotaStatus: 'Healthy', breakReason: null,
            outputs: { out_result: { Json: { summary: 'a red fox' } } }, logAsset: null, error: null,
          },
        },
      });
    });
    renderView(vi.fn());
    expect((await screen.findByTestId('subflow-node-missing-given-polish')).textContent).toBe('Needs style');
    const preview = screen.getByTestId('subflow-node-input-preview-polish');
    expect(preview.textContent).toContain('Polish');
    expect(preview.textContent).toContain('a red fox');
    expect(FORBIDDEN_CLASSES.test(document.body.innerHTML)).toBe(false);
  });
});
