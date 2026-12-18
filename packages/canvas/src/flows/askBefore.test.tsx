import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, FlowGraph, FlowId } from '@prometheon/contracts';
import { createStarterAgents, findBuiltInFlowGraphTemplate, useAppSettingsStore, useFlowGraphStore } from '@prometheon/domain';
import type { VersionsApiClient } from '@prometheon/domain';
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

function renderOverview(flow: FlowGraph, template: FlowGraph): {
  onDuplicateFlow: ReturnType<typeof vi.fn>; onDeleteFlow: ReturnType<typeof vi.fn>; onDuplicateTemplate: ReturnType<typeof vi.fn>;
  onDeleteTemplate: ReturnType<typeof vi.fn>; onRestored: ReturnType<typeof vi.fn>; restore: ReturnType<typeof vi.fn>;
} {
  const fns = {
    onDuplicateFlow: vi.fn(), onDeleteFlow: vi.fn(), onDuplicateTemplate: vi.fn(), onDeleteTemplate: vi.fn(), onRestored: vi.fn(),
    restore: vi.fn(() => Promise.resolve(flow)),
  };
  const versionsClient: VersionsApiClient = {
    listVersions: vi.fn(), getVersion: vi.fn(), diffVersions: vi.fn(), restoreVersion: vi.fn(), listDeletedItems: vi.fn(),
    restoreDeletedItem: fns.restore, purgeDeletedItem: vi.fn(),
  };
  render(
    <>
      <FlowsOverviewPage
        savedFlows={[]} createdFlows={[flow]} deletedFlowIds={new Set<FlowId>()} activeFlowGraph={flow} templates={[template]}
        onOpenActiveGraph={vi.fn()} onCreateNewFlow={vi.fn()} onOpenCreatedFlow={vi.fn()} onOpenSavedFlow={vi.fn()}
        onDuplicateFlow={fns.onDuplicateFlow} onDeleteFlow={fns.onDeleteFlow} onUseTemplate={vi.fn()}
        onDuplicateTemplate={fns.onDuplicateTemplate} onDeleteTemplate={fns.onDeleteTemplate}
        versionsClient={versionsClient} onDeletedItemRestored={fns.onRestored}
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
  });
  afterEach(() => { cleanup(); clearToasts(); vi.restoreAllMocks(); });

  it('deletes a flow at once with an Undo toast that restores it, while Duplicate still asks; templates skip only Duplicate', async () => {
    setSkip({ confirmations: { skip: ['delete_flow'] } });
    const flow = created();
    const template = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
    const fns = renderOverview(flow, template);

    fireEvent.click(screen.getByTestId('created-flow-menu-flow-a'));
    fireEvent.click(screen.getByTestId('delete-created-flow-flow-a'));
    expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
    await waitFor(() => { expect(fns.onDeleteFlow).toHaveBeenCalledWith('flow-a'); });
    const undo = await screen.findByText('Undo');
    fireEvent.click(undo);
    await waitFor(() => { expect(fns.onRestored).toHaveBeenCalledTimes(1); });
    expect(fns.restore).toHaveBeenCalledWith('flow', 'flow-a');
    expect(fns.onRestored.mock.calls[0]?.[1]).toBe(flow);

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
