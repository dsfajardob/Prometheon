import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { ReactElement } from 'react';
import { ReactFlowProvider } from '@xyflow/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { EntityVersionSummary, FlowGraph, FlowNode, FlowSummary, LinkedFolder, NodeKind, Project } from '@prometheon/contracts';
import { useFlowGraphStore, useProjectStore } from '@prometheon/domain';
import { STARTER_INSPECTOR_PLUGINS, subflowNodeInspectorPlugin } from '@prometheon/inspectors';
import { STARTER_NODE_PLUGINS, subflowNodePlugin } from '@prometheon/nodes';
import { LazyInspectorHost } from '../LazyInspectorHost';
import { createDefaultPluginRegistry } from '../registry';
import { FlowGraphPaletteSidebar } from './FlowGraphPaletteSidebar';
import { createPaletteFlowNode, parseFlowPaletteDropPayload } from './paletteHelpers';
import { StepInspectorDrawer } from './StepInspectorDrawer';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const INSPECTOR_SOURCE = Object.values(import.meta.glob<string>('../../../inspectors/src/SubFlowNodeInspector.tsx', { query: '?raw', import: 'default', eager: true }))[0] ?? '';

function expectCalm(root: HTMLElement): void {
  const classes = Array.from(root.querySelectorAll<HTMLElement>('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
  expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
}

function flowStep(kind: Partial<Extract<NodeKind, { SubFlow: unknown }>['SubFlow']> = {}, label = 'Review loop'): FlowNode {
  const nodeKind: NodeKind = { SubFlow: { flow_id: 'flw_review', output_kind: 'Text', ...kind } };
  const ports = createDefaultPortsForKind(nodeKind);
  return { id: 'flow-step', label, position: { x: 0, y: 0 }, kind: nodeKind, inputs: ports.inputs, outputs: ports.outputs, ui_meta: { turn_id: 'turn_1' } };
}

function graph(node: FlowNode): FlowGraph {
  return {
    id: 'flw_top', name: 'Top', description: '', nodes: [node], edges: [],
    ui_meta: { is_template: false, turns: [{ id: 'turn_1', order_index: 1, title: 'Build', description: '' }], rounds: [] },
  };
}

const summary = (id: string, name: string): FlowSummary => ({ id, name, description: '', node_count: 3, edge_count: 2, updated_at_ms: 1 });
const version = (revision: number, text: string): EntityVersionSummary => ({ revision, saved_at_utc_ms: revision, summary: text });
const folder = (id: string, access: LinkedFolder['access']): LinkedFolder => ({
  id, path: `/work/${id}`, label: id, is_primary_output: false, access, is_writable_on_disk: true, description: '',
});
const project: Project = {
  id: 'prj_1', name: 'P', description: '', root_path: '/work', asset_output_subdir: 'assets', core_instruction: '',
  created_at_utc_ms: 1, updated_at_utc_ms: 1, linked_folders: [folder('fld_app', 'ReadWrite'), folder('fld_docs', 'ReadOnly')],
};
const storeStep = (): Extract<NodeKind, { SubFlow: unknown }>['SubFlow'] => {
  const node = useFlowGraphStore.getState().nodes.find((n) => n.id === 'flow-step');
  if (node === undefined || !('SubFlow' in node.kind)) throw new Error('no flow step in the store');
  return node.kind.SubFlow;
};

describe('Flow editor: a step that runs another flow (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    act(() => { useFlowGraphStore.getState().loadFlow(graph(flowStep())); });
  });
  afterEach(() => { cleanup(); useProjectStore.setState({ projects: [], activeProjectId: null }); });

  const CARD_CASES: readonly { readonly pinned: number | null; readonly badge: string }[] = [{ pinned: null, badge: 'latest' }, { pinned: 3, badge: 'v3' }];
  it.each(CARD_CASES)('the card of a flow step shows the flow, "$badge", its output, its step, a status dot and 14px handles', ({ pinned, badge }) => {
    expect(STARTER_NODE_PLUGINS).toContain(subflowNodePlugin);
    const node = flowStep(pinned === null ? {} : { pinned_version: pinned });
    const Card = createDefaultPluginRegistry().getNodePlugin(node.kind).CardComponent;
    const { container } = render(<ReactFlowProvider><Card node={node} selected={false} runtime={undefined} /></ReactFlowProvider>);
    expect(screen.getByTestId('node-card-flow-step').textContent).toContain('Review loop');
    expect(screen.getByTestId('subflow-node-version-badge-flow-step').textContent).toBe(badge);
    expect(screen.getByTestId('subflow-node-output-pill-flow-step').textContent).toBe('text');
    expect(screen.getByTestId('subflow-node-step-badge-flow-step').textContent).toBe('Step: turn_1');
    const statusDot = screen.getByTestId('node-status-dot-flow-step');
    expect(statusDot.getAttribute('data-part')).toBe('status-glyph');
    expect(statusDot.getAttribute('data-variant')).toBe('dot');
    const handles = container.querySelectorAll('.prometheon-port-handle');
    expect(handles.length).toBe(node.inputs.length + node.outputs.length);
    for (const handle of handles) expect(handle.parentElement?.className).toContain('h-3.5 w-3.5');
    expectCalm(container);
  });

  it('the host hands the inspector the flows, their versions and the project folders, and the inspector edits every setting', async () => {
    expect(STARTER_INSPECTOR_PLUGINS).toContain(subflowNodeInspectorPlugin);
    expect(subflowNodeInspectorPlugin.supports(flowStep())).toBe(true);
    expect(INSPECTOR_SOURCE.length).toBeGreaterThan(0);
    expect(new Set([...INSPECTOR_SOURCE.matchAll(/from '(@prometheon\/[a-z]+)'/g)].map((m) => m[1]))).toEqual(new Set(['@prometheon/contracts', '@prometheon/ui']));
    useProjectStore.setState({ projects: [project], activeProjectId: 'prj_1' });
    const listFlows = vi.fn(async (): Promise<FlowSummary[]> => [summary('flw_top', 'Top'), summary('flw_review', 'Review loop'), summary('flw_build', 'Build flow')]);
    const listVersions = vi.fn(async (): Promise<EntityVersionSummary[]> => [version(3, 'Adds a check'), version(2, '')]);
    function Host(): ReactElement | null {
      const node = useFlowGraphStore((s) => s.nodes.find((n) => n.id === 'flow-step'));
      return node === undefined ? null : (
        <LazyInspectorHost node={node} registry={createDefaultPluginRegistry()} apiBaseUrl="http://127.0.0.1:1" onClose={vi.fn()} onUpdateNode={vi.fn()}
          flowsClient={{ listFlows }} versionsClient={{ listVersions }} />
      );
    }
    const { container } = render(<Host />);
    const flowSelect = await screen.findByTestId<HTMLSelectElement>('subflow-inspector-flow');
    await waitFor(() => { expect(Array.from(flowSelect.options).map((o) => o.value)).toEqual(['', 'flw_review', 'flw_build']); });
    expect(listVersions).toHaveBeenCalledWith('flow', 'flw_review');

    fireEvent.change(flowSelect, { target: { value: 'flw_build' } });
    expect(storeStep().flow_id).toBe('flw_build');
    expect(useFlowGraphStore.getState().nodes.find((n) => n.id === 'flow-step')?.label).toBe('Build flow');
    await waitFor(() => { expect(listVersions).toHaveBeenCalledWith('flow', 'flw_build'); });

    const versionSelect = screen.getByTestId<HTMLSelectElement>('subflow-inspector-version');
    await waitFor(() => { expect(Array.from(versionSelect.options).map((o) => o.value)).toEqual(['', '3', '2']); });
    fireEvent.change(versionSelect, { target: { value: '2' } });
    expect(storeStep().pinned_version).toBe(2);
    expect(screen.getByTestId('subflow-inspector-read-only').textContent).toContain('v3');
    expect(screen.getByTestId<HTMLFieldSetElement>('subflow-inspector-settings').disabled).toBe(true);
    fireEvent.click(screen.getByTestId('subflow-inspector-unpin'));
    expect(storeStep().pinned_version).toBeNull();
    expect(screen.queryByTestId('subflow-inspector-read-only')).toBeNull();

    fireEvent.change(screen.getByTestId('subflow-inspector-output-kind'), { target: { value: 'Cards' } });
    fireEvent.change(screen.getByTestId('subflow-inspector-input-template'), { target: { value: 'Check {input}' } });
    expect(screen.getByTestId('subflow-inspector-input-count').textContent).toBe('13 / 8000');
    fireEvent.click(screen.getByTestId('subflow-given-add'));
    fireEvent.change(screen.getByTestId('subflow-given-name-0'), { target: { value: 'topic' } });
    fireEvent.change(screen.getByTestId('subflow-given-from-0'), { target: { value: 'text' } });
    fireEvent.change(screen.getByTestId('subflow-given-value-0'), { target: { value: 'billing' } });
    const docs = screen.getByTestId<HTMLSelectElement>('subflow-folder-fld_docs');
    expect(within(docs).getByText('Can write').closest('option')?.disabled).toBe(true);
    fireEvent.change(docs, { target: { value: 'none' } });
    expect(screen.queryByTestId('subflow-inspector-yolo-warning')).toBeNull();
    fireEvent.click(screen.getByTestId('subflow-yolo-On'));
    expect(screen.getByTestId('subflow-inspector-yolo-warning')).toBeTruthy();
    fireEvent.click(screen.getByTestId('subflow-inspector-skip-spec'));
    fireEvent.change(screen.getByTestId('subflow-limit-max_rounds'), { target: { value: '4' } });
    fireEvent.change(screen.getByTestId('subflow-limit-max_duration_ms'), { target: { value: '2' } });
    expect(screen.getByTestId('subflow-limit-max_tokens').className).toContain('tabular-nums');

    expect(storeStep()).toMatchObject({
      flow_id: 'flw_build', pinned_version: null, output_kind: 'Cards', input_template: 'Check {input}',
      given_bindings: [{ name: 'topic', value: { from: 'text', text: 'billing' } }],
      folder_access: [{ folder_id: 'fld_app', access: 'ReadWrite' }], yolo: 'On', skip_spec_if_card_is_spec: true,
      limits: { max_rounds: 4, max_duration_ms: 120_000 },
    });
    fireEvent.change(docs, { target: { value: 'ReadOnly' } });
    expect(storeStep().folder_access).toBeNull();
    expectCalm(container);
  });

  it('the palette drags a "Flow" node that lands in its step, and the step drawer switches flows inside off and on', () => {
    let dragged = '';
    function StepDrawer(): ReactElement | null {
      const turns = useFlowGraphStore((s) => s.flowUiMeta?.turns ?? []);
      const nodes = useFlowGraphStore((s) => s.nodes);
      const step = turns[0];
      return step === undefined ? null : (
        <StepInspectorDrawer step={step} orderedSteps={turns} nodes={nodes} edges={[]} rosterAgents={[]}
          onClose={vi.fn()} onSelectStep={vi.fn()} onSelectNode={vi.fn()} onAddAgentToStep={vi.fn()} onDeleteStep={vi.fn()} />
      );
    }
    const { container } = render(<><FlowGraphPaletteSidebar rosterAgents={[]} onAddNodeKind={vi.fn()} onAddAgent={vi.fn()} /><StepDrawer /></>);
    const entry = screen.getByTestId('palette-add-flow');
    expect(entry.textContent).toContain('Flow');
    fireEvent.dragStart(entry, { dataTransfer: { setData: (_t: string, v: string): void => { dragged = v; }, effectAllowed: '' } });
    const payload = parseFlowPaletteDropPayload(dragged);
    expect(payload).toEqual({ type: 'node', kind: 'SubFlow' });
    if (payload?.type !== 'node') throw new Error('not a node payload');
    const created = createPaletteFlowNode({
      registry: createDefaultPluginRegistry(), existingNodes: useFlowGraphStore.getState().nodes, kind: payload.kind, position: { x: 10, y: 10 }, turnId: 'turn_1',
    });
    expect(created.id).toMatch(/^flow-\d+$/);
    expect(created).toMatchObject({ label: 'Flow', kind: { SubFlow: { flow_id: '', output_kind: 'Any' } }, ui_meta: { turn_id: 'turn_1' } });

    const allow = screen.getByTestId<HTMLInputElement>('step-inspector-allow-subflow');
    expect(allow.checked).toBe(true);
    fireEvent.click(allow);
    expect(useFlowGraphStore.getState().flowUiMeta?.turns[0]?.allow_subflow).toBe(false);
    fireEvent.click(allow);
    expect(useFlowGraphStore.getState().flowUiMeta?.turns[0]?.allow_subflow ?? null).toBeNull();
    expectCalm(container);
  });
});
