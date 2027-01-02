import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, FlowGraph, FlowId, FlowSummary } from '@prometheon/contracts';
import { createStarterAgents, findBuiltInFlowGraphTemplate, useAppSettingsStore, useFlowGraphStore } from '@prometheon/domain';
import { Toaster, clearToasts } from '@prometheon/ui';
import { createDefaultPluginRegistry } from '../registry';
import { FlowCanvas } from '../FlowCanvas';
import { FlowsOverviewPage } from './FlowsOverviewPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

function created(): FlowGraph {
  const tpl = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
  return { ...tpl, id: 'flow-a', name: 'Flow A', ui_meta: { turns: tpl.ui_meta?.turns ?? [], is_template: false, template_badge: null } };
}

function setSkip(settings: AppSettings): void {
  useAppSettingsStore.setState({ settings });
}

function summaryOf(flow: FlowGraph): FlowSummary {
  return { id: flow.id, name: flow.name, description: flow.description, node_count: flow.nodes.length, edge_count: flow.edges.length, updated_at_ms: 1_760_000_000_000 };
}

function renderOverview(flow: FlowGraph, template: FlowGraph, savedFlows: readonly FlowSummary[] = [summaryOf(flow)]): {
  onDuplicateFlow: ReturnType<typeof vi.fn>; onDeleteFlow: ReturnType<typeof vi.fn>; onDuplicateTemplate: ReturnType<typeof vi.fn>; onDeleteTemplate: ReturnType<typeof vi.fn>;
} {
  const fns = { onDuplicateFlow: vi.fn(), onDeleteFlow: vi.fn(), onDuplicateTemplate: vi.fn(), onDeleteTemplate: vi.fn() };
  render(
    <>
      <FlowsOverviewPage
        savedFlows={savedFlows} createdFlows={[flow]} deletedFlowIds={new Set<FlowId>()} activeFlowGraph={flow} templates={[template]}
        onOpenActiveGraph={vi.fn()} onCreateNewFlow={vi.fn()} onOpenCreatedFlow={vi.fn()} onOpenSavedFlow={vi.fn()}
        onDuplicateFlow={fns.onDuplicateFlow} onDeleteFlow={fns.onDeleteFlow} onUseTemplate={vi.fn()}
        onDuplicateTemplate={fns.onDuplicateTemplate} onDeleteTemplate={fns.onDeleteTemplate}
      />
      <Toaster />
    </>,
  );
  return fns;
}

describe('Ask before: undoable actions may skip their confirmation (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    setSkip({});
    useFlowGraphStore.setState({ isDirty: false });
  });
  afterEach(() => { cleanup(); clearToasts(); vi.restoreAllMocks(); });

  it('deletes a flow at once without a toast of its own (the workbench banner is its undo), while Duplicate still asks; templates skip only Duplicate', async () => {
    setSkip({ confirmations: { skip: ['delete_flow'] } });
    const flow = created();
    const template = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
    const fns = renderOverview(flow, template);

    fireEvent.click(screen.getByTestId('created-flow-menu-flow-a'));
    fireEvent.click(screen.getByTestId('delete-created-flow-flow-a'));
    expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
    await waitFor(() => { expect(fns.onDeleteFlow).toHaveBeenCalledWith('flow-a'); });
    expect(screen.queryByText('Undo')).toBeNull();

    fireEvent.click(screen.getByTestId('created-flow-menu-flow-a'));
    fireEvent.click(screen.getByTestId('duplicate-created-flow-flow-a'));
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain('Duplicate flow?');
    expect(fns.onDuplicateFlow).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));

    act(() => { setSkip({ confirmations: { skip: ['duplicate_flow', 'delete_flow', 'delete_nodes'] } }); });
    fireEvent.click(screen.getByTestId(`flow-template-menu-${template.id}`));
    fireEvent.click(screen.getByTestId(`duplicate-flow-template-${template.id}`));
    expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
    expect(fns.onDuplicateTemplate).toHaveBeenCalledWith(template);
    fireEvent.click(screen.getByTestId(`flow-template-menu-${template.id}`));
    fireEvent.click(screen.getByTestId(`delete-flow-template-${template.id}`));
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain('Delete');
    expect(fns.onDeleteTemplate).not.toHaveBeenCalled();

    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it.each([
    ['an unsaved flow (the daemon has no copy to restore)', false, false],
    ['the open flow with unsaved edits (Undo would lose them)', true, true],
  ] as const)('still asks before deleting %s with that confirmation off', (_name, saved, dirty) => {
    setSkip({ confirmations: { skip: ['delete_flow'] } });
    const flow = created();
    act(() => { useFlowGraphStore.setState({ isDirty: dirty }); });
    const fns = renderOverview(flow, findBuiltInFlowGraphTemplate('tpl_parallel_fanout'), saved ? [summaryOf(flow)] : []);
    fireEvent.click(screen.getByTestId('created-flow-menu-flow-a'));
    fireEvent.click(screen.getByTestId('delete-created-flow-flow-a'));
    expect(screen.getByTestId('delete-impact-dialog').textContent).toContain('Delete');
    expect(fns.onDeleteFlow).not.toHaveBeenCalled();
  });

  it('closes the several-nodes Undo toast once another edit follows, so its Undo never reverts that edit', () => {
    act(() => { useFlowGraphStore.getState().loadFlow(created()); });
    setSkip({ confirmations: { skip: ['delete_nodes'] } });
    render(<><div style={{ width: 1200, height: 800 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" paletteAgents={createStarterAgents(1_765_000_000_000)} /></div><Toaster /></>);
    const working = (): string[] => useFlowGraphStore.getState().nodes.filter((n) => 'Agent' in n.kind || 'Harness' in n.kind).map((n) => n.id);
    const deleteTwo = (): void => {
      const [first, second] = working();
      fireEvent.click(screen.getByTestId(`node-card-${first ?? ''}`));
      fireEvent.click(screen.getByTestId(`node-card-${second ?? ''}`), { shiftKey: true });
      fireEvent.keyDown(window, { key: 'Delete' });
    };
    const before = useFlowGraphStore.getState().nodes.length;

    deleteTwo();
    expect(useFlowGraphStore.getState().nodes).toHaveLength(before - 2);
    fireEvent.click(screen.getByText('Undo'));
    expect(useFlowGraphStore.getState().nodes).toHaveLength(before);

    deleteTwo();
    expect(screen.getByText('Undo')).toBeTruthy();
    act(() => { useFlowGraphStore.getState().addFlowTurn('Added after the delete'); });
    expect(screen.queryByText('Undo')).toBeNull();
    const turns = (): string[] => (useFlowGraphStore.getState().flowUiMeta?.turns ?? []).map((t) => t.title);
    expect(turns()).toContain('Added after the delete');
    expect(useFlowGraphStore.getState().nodes).toHaveLength(before - 2);
  });

  it('deletes several canvas nodes at once with undo when that confirmation is off, and asks when it is on', () => {
    act(() => { useFlowGraphStore.getState().loadFlow(created()); });
    render(<div style={{ width: 1200, height: 800 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" paletteAgents={createStarterAgents(1_765_000_000_000)} /></div>);
    const working = (): string[] => useFlowGraphStore.getState().nodes.filter((n) => 'Agent' in n.kind || 'Harness' in n.kind).map((n) => n.id);
    const selectTwoAndDelete = (): void => {
      const [first, second] = working();
      fireEvent.click(screen.getByTestId(`node-card-${first ?? ''}`));
      fireEvent.click(screen.getByTestId(`node-card-${second ?? ''}`), { shiftKey: true });
      fireEvent.keyDown(window, { key: 'Delete' });
    };
    const before = useFlowGraphStore.getState().nodes.length;

    selectTwoAndDelete();
    expect(screen.getByTestId('flow-multi-delete-confirm')).toBeTruthy();
    fireEvent.click(screen.getByTestId('flow-multi-delete-cancel'));
    expect(useFlowGraphStore.getState().nodes).toHaveLength(before);

    setSkip({ confirmations: { skip: ['delete_nodes'] } });
    selectTwoAndDelete();
    expect(screen.queryByTestId('flow-multi-delete-confirm')).toBeNull();
    expect(useFlowGraphStore.getState().nodes).toHaveLength(before - 2);
    act(() => { useFlowGraphStore.getState().undoGraphMutation(); });
    expect(useFlowGraphStore.getState().nodes).toHaveLength(before);

    // Removing the last instance of an agent cannot be turned off: it always asks.
    fireEvent.click(screen.getByTestId(`node-card-${working()[0] ?? ''}`));
    fireEvent.keyDown(window, { key: 'Delete' });
    expect(screen.getByTestId('flow-last-instance-delete-confirm')).toBeTruthy();
  });
});
