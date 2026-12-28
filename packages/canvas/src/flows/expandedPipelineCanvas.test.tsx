import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowGraph, FlowId, FlowNode, NodeKind } from '@prometheon/contracts';
import { createFlowApiClient, createStarterAgents, createVersionsApiClient, useAgentRosterStore, useFlowGraphStore } from '@prometheon/domain';
import type { FlowApiClient } from '@prometheon/domain';
import { memo } from 'react';
import type { ReactElement } from 'react';
import { SubFlowFrameNode } from '@prometheon/nodes';
import { setLanguagePack, setLocale } from '@prometheon/ui';
import type { SubFlowFrameNodeProps } from '@prometheon/nodes';
import { createDefaultPluginRegistry } from '../registry';
import { DedicatedFlowGraphView } from './DedicatedFlowGraphView';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring)-(zinc|slate|gray|neutral|black|white)(?:-\d+|\b)|\bdark:|transition-all/i;
const FRAME_SOURCE = Object.values(import.meta.glob<string>('../../../nodes/src/SubFlowFrameNode.tsx', { query: '?raw', import: 'default', eager: true }))[0] ?? '';
const roster = createStarterAgents(1_765_000_000_000);
const AGENT: NodeKind = { Agent: { agent_id: roster[0]?.id ?? null, overrides: null, output_globs: [] } };

function node(id: string, kind: NodeKind, turnId?: string): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: id, position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs, ...(turnId === undefined ? {} : { ui_meta: { turn_id: turnId } }) };
}

function flow(id: FlowId, name: string, steps: readonly [string, string][], members: readonly FlowNode[], more: Partial<NonNullable<FlowGraph['ui_meta']>> = {}): FlowGraph {
  const turns = steps.map(([stepId, title], i) => ({ id: stepId, order_index: i + 1, title, description: '' }));
  return { id, name, description: '', edges: [], nodes: [node('start', { Start: {} }), ...members, node('end', { End: {} })], ui_meta: { is_template: false, turns, rounds: [], ...more } };
}

const TOP = flow('flw_top', 'Top', [['s1', 'Build'], ['s2', 'Ship']], [node('studio', { SubFlow: { flow_id: 'flw_dev', output_kind: 'Code' } }, 's1'), node('critic', AGENT, 's2')]);
const DEV = flow('flw_dev', 'Dev', [['d1', 'Code'], ['d2', 'Test']], [node('coder', AGENT, 'd1'), node('tester', AGENT, 'd2')], {
  interface: { takes: [{ name: 'topic', field_type: 'text', required: true }], returns: [{ name: 'summary', source: 'coder.summary', field_type: 'text' }] },
});
const INNER_CODER = 'flw_top/studio>>flw_dev/coder';

function renderEditor(): void {
  const flows = new Map<FlowId, FlowGraph>([[TOP.id, TOP], [DEV.id, DEV]]);
  const flowClient: FlowApiClient = {
    ...createFlowApiClient('http://127.0.0.1:4311'),
    getFlow: vi.fn(async (id: FlowId) => { const found = flows.get(id); if (found === undefined) throw new Error('not found'); return structuredClone(found); }),
  };
  render(
    <DedicatedFlowGraphView
      registry={createDefaultPluginRegistry()} apiBaseUrl="http://127.0.0.1:4311" rosterAgents={roster} savedFlows={[]} edgeMode="Forward" edgeInteraction="OutputHandoff"
      activeTurnFilter={null} hideTalkLines={false} isSaving={false} isStartingRun={false} isCancellingRun={false} selectedNode={null} bannerTitle="" bannerMessages={[]} canDismissBanner={false}
      onBackToFlows={vi.fn()} onChangeEdgeMode={vi.fn()} onChangeEdgeInteraction={vi.fn()} onChangeTurnFilter={vi.fn()} onToggleHideTalkLines={vi.fn()} onRefreshSavedFlows={vi.fn()}
      onSave={vi.fn()} onRun={vi.fn(async () => undefined)} onCancel={vi.fn()} onCloseInspector={vi.fn()} onUpdateNode={vi.fn()} onDeleteNode={vi.fn()} onDismissBanner={vi.fn()}
      onBrowseDirectory={vi.fn(async () => ({ current_path: '/w', parent_path: null, is_writable_on_disk: true, entries: [], shortcuts: [] }))}
      flowClient={flowClient} handoversClient={{ listFlowUsages: vi.fn(async () => []) }} versionsClient={createVersionsApiClient('http://127.0.0.1:4311')}
    />,
  );
}

const frame = (): HTMLElement => screen.getByTestId('subflow-frame-studio');
const rfNode = (id: string): Element | null => document.querySelector(`.react-flow__node[data-id="${id}"]`);

function frameProps(open: boolean, pinnedVersion: number | null): SubFlowFrameNodeProps {
  return {
    frameId: 'studio', nodeId: 'studio', title: 'Studio', flowName: 'Dev', pinnedVersion, outputKind: 'Code', takes: ['topic'], returns: ['summary'], needs: ['topic'],
    open, zoomTier: 'near', alsoIn: open ? null : 'also in Ship', focused: false, width: 640, height: 320, inputs: TOP.nodes[1]?.inputs ?? [], outputs: TOP.nodes[1]?.outputs ?? [],
    boxes: [{ id: 'd1', title: 'Code', loop: false, x: 32, y: 92, width: 260, height: 160 }], preview: <span>little picture</span>,
    onToggleOpen: vi.fn(), onFocus: vi.fn(), onOpenFlow: vi.fn(),
  };
}

describe('Flows drawn open inside their flow steps (1440x900)', () => {
  beforeEach(() => {
    useAgentRosterStore.setState({ agents: roster, harnesses: [], errorMessage: null, fieldErrors: {} });
    useFlowGraphStore.setState({ frameFoldsByFlowId: {} });
    useFlowGraphStore.getState().loadFlow(structuredClone(TOP));
  });
  afterEach(() => { cleanup(); useAgentRosterStore.getState().reset(); });

  it.each([
    { open: true, pinned: null, badge: 'latest' },
    { open: false, pinned: 3, badge: 'v3' },
  ])('the stateless frame (open: $open) shows the flow, "$badge", what it takes and returns, a chevron and 14px handles', ({ open, pinned, badge }) => {
    expect(new Set([...FRAME_SOURCE.matchAll(/from '(@prometheon\/[a-z]+)'/g)].map((m) => m[1]))).toEqual(new Set(['@prometheon/contracts', '@prometheon/ui']));
    const props = frameProps(open, pinned);
    const { container } = render(<ReactFlowProvider><SubFlowFrameNode {...props} /></ReactFlowProvider>);
    expect(frame().getAttribute('data-frame-open')).toBe(String(open));
    expect(screen.getByTestId('subflow-frame-version-studio').textContent).toBe(badge);
    expect(screen.getByTestId('subflow-frame-interface-studio').textContent).toBe('Dev · takes topic · returns summary');
    expect(screen.getByTestId('subflow-frame-needs-studio').textContent).toBe('Needs topic');
    expect(frame().className).toContain(open ? 'bg-primary/5' : 'bg-card');
    expect(screen.queryByText('little picture') !== null).toBe(!open);
    expect(screen.queryByTestId('subflow-frame-box-studio-d1') !== null).toBe(open);
    const chevron = screen.getByTestId('subflow-frame-chevron-studio');
    expect(chevron.getAttribute('aria-expanded')).toBe(String(open));
    fireEvent.click(chevron);
    expect(props.onToggleOpen).toHaveBeenCalledTimes(1);
    for (const handle of container.querySelectorAll('.prometheon-port-handle')) expect(handle.parentElement?.className).toContain('h-3.5 w-3.5');
    expect(FORBIDDEN_CLASSES.test(container.innerHTML)).toBe(false);
  });

  it('a frame under a memoized parent follows a language switch (LANGUAGE-FIX)', () => {
    const props = frameProps(false, null);
    // React Flow draws the frame through a memoized view whose props do not change on a switch.
    const Still = memo(function Still(): ReactElement { return <SubFlowFrameNode {...props} />; });
    render(<ReactFlowProvider><Still /></ReactFlowProvider>);
    const chevron = screen.getByTestId('subflow-frame-chevron-studio');
    expect(chevron.getAttribute('aria-label')).toBe('Open Studio');
    try {
      // A made-up pack (`qps` is a private-use code): the core's tests read no real language.
      act(() => {
        setLanguagePack({ language: 'qps', name: 'Pseudo', messages_hash: 'h', messages: { 'nodes.subflow.open': '[open {title}]', 'nodes.subflow.takes': '[takes {list}]' } });
        setLocale('qps');
      });
      expect(chevron.getAttribute('aria-label')).toBe('[open Studio]');
      expect(screen.getByTestId('subflow-frame-interface-studio').textContent).toBe('Dev · [takes topic] · returns summary');
    } finally {
      act(() => { setLanguagePack(null); setLocale(null); });
    }
  });

  it('Open all and Fold all in the toolbar open and fold every frame, and the folded frame shows a small picture of its flow', async () => {
    renderEditor();
    await waitFor(() => { expect(frame().getAttribute('data-frame-open')).toBe('true'); });
    expect(rfNode(INNER_CODER)).not.toBeNull();
    fireEvent.click(screen.getByTestId('toolbar-fold-all-frames'));
    expect(frame().getAttribute('data-frame-open')).toBe('false');
    expect(within(frame()).getByTestId('mini-graph-preview-flw_dev')).toBeTruthy();
    expect(rfNode(INNER_CODER)).toBeNull();
    expect(useFlowGraphStore.getState().frameFoldsByFlowId['flw_top']).toEqual({ studio: false });
    fireEvent.click(screen.getByTestId('toolbar-open-all-frames'));
    expect(frame().getAttribute('data-frame-open')).toBe('true');
    expect(FORBIDDEN_CLASSES.test(document.body.innerHTML)).toBe(false);
  });

  it.each([
    { zoomOuts: 0, tier: 'near', bars: false, inner: true },
    { zoomOuts: 4, tier: 'far', bars: true, inner: false },
  ])('at $tier zoom the frame draws its steps as bars: $bars, and the nodes inside: $inner', async ({ zoomOuts, tier, bars, inner }) => {
    renderEditor();
    await waitFor(() => { expect(frame().getAttribute('data-frame-open')).toBe('true'); });
    const zoomOut = document.querySelector('.react-flow__controls-zoomout');
    if (zoomOut === null) throw new Error('no zoom control');
    for (let i = 0; i < zoomOuts; i += 1) act(() => { fireEvent.click(zoomOut); });
    await waitFor(() => { expect(frame().getAttribute('data-zoom-tier')).toBe(tier); });
    expect(screen.queryByTestId('subflow-frame-bar-studio-d1') !== null).toBe(bars);
    expect(screen.queryByTestId('subflow-frame-box-studio-d1') !== null).toBe(!bars);
    expect(rfNode(INNER_CODER) !== null).toBe(inner);
  });

  it('a click on the header focuses the frame with its path and fades the rest; a double click opens its flow with the path back', async () => {
    renderEditor();
    await waitFor(() => { expect(frame().getAttribute('data-frame-open')).toBe('true'); });
    fireEvent.click(screen.getByTestId('subflow-frame-header-studio'));
    expect(screen.getByTestId('flow-tree-breadcrumb').textContent).toBe('Top▸studio');
    expect(rfNode('critic')?.className).toContain('opacity-25');
    expect(rfNode(INNER_CODER)?.className).not.toContain('opacity-25');
    fireEvent.click(screen.getByTestId('flow-tree-crumb-0'));
    expect(screen.queryByTestId('flow-tree-breadcrumb')).toBeNull();
    expect(rfNode('critic')?.className).not.toContain('opacity-25');

    fireEvent.doubleClick(screen.getByTestId('subflow-frame-header-studio'));
    await waitFor(() => { expect(useFlowGraphStore.getState().flowId).toBe('flw_dev'); });
    expect(screen.getByTestId('flow-tree-breadcrumb').textContent).toBe('Top▸Dev');
    fireEvent.click(screen.getByTestId('flow-tree-crumb-0'));
    await waitFor(() => { expect(useFlowGraphStore.getState().flowId).toBe('flw_top'); });
    expect(screen.queryByTestId('flow-tree-breadcrumb')).toBeNull();
  });
});
