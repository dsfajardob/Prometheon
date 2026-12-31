import { cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FlowGraph, FlowId, FlowSummary } from '@prometheon/contracts';
import { NewSessionModal } from '../NewSessionModal';
import { useCreatedFlowGraphs } from './useCreatedFlowGraphs';

// The New session dialog offers the person's own flows (GET /api/flows) first, then the templates.

function graph(id: string, name: string, isTemplate: boolean): FlowGraph {
  return {
    id, name, description: '', edges: [],
    nodes: [{ id: `${id}_n`, label: 'Dev', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_dev', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } }],
    ui_meta: { is_template: isTemplate, turns: [{ id: 's0', order_index: 1, title: 'Build', description: '' }] },
  };
}

function summary(id: string, name: string, extra: Partial<FlowSummary> = {}): FlowSummary {
  return { id, name, description: '', node_count: 1, edge_count: 0, updated_at_ms: 1, ...extra };
}

afterEach(() => {
  cleanup();
});

describe('Created flows in the New session dialog (1440x900)', () => {
  it('lists Created flows first, then Templates, in one select', () => {
    expect(window.innerWidth).toBe(1440);
    render(
      <NewSessionModal isOpen projects={[]} agents={[]}
        flows={[graph('tpl_a', 'Small fix', true), graph('flw_mine', 'Deploy check', false), graph('flw_two', 'Trading desk', false)]}
        onClose={vi.fn()} onCreated={vi.fn()} />,
    );
    const groups = [...screen.getByTestId('new-session-flow-select').querySelectorAll('optgroup')];
    expect(groups.map((g) => [g.label, [...g.querySelectorAll('option')].map((o) => o.textContent)])).toEqual([
      ['Created flows', ['Deploy check', 'Trading desk']],
      ['Templates', ['Small fix']],
    ]);
  });

  it('says on the off Start button why it is off', () => {
    render(<NewSessionModal isOpen projects={[]} agents={[]} flows={[]} onClose={vi.fn()} onCreated={vi.fn()} />);
    const start = screen.getByTestId('new-session-submit');
    expect(start.hasAttribute('disabled')).toBe(true);
    expect(start.getAttribute('title')).toBe('Select a project to start');
  });

  it('reads each listed flow, shows its name at once and leaves out archived and deleted ones', async () => {
    const getFlow = vi.fn(async (id: FlowId): Promise<FlowGraph> => graph(id, `Read ${id}`, false));
    const client = { getFlow };
    const listed = [
      summary('flw_one', 'One'),
      summary('flw_old', 'Old', { archived_at_utc_ms: 5 }),
      summary('flw_gone', 'Gone', { deleted_at_utc_ms: 5 }),
      summary('flw_two', 'Two'),
    ];
    const { result } = renderHook(() => useCreatedFlowGraphs(listed, client));
    expect(result.current.map((f) => [f.name, f.nodes.length])).toEqual([['One', 0], ['Two', 0]]);
    await waitFor(() => { expect(result.current.map((f) => f.name)).toEqual(['Read flw_one', 'Read flw_two']); });
    expect(result.current[0]?.nodes).toHaveLength(1);
    expect(getFlow.mock.calls.map(([id]) => id)).toEqual(['flw_one', 'flw_two']);

    // A second form with the same client shows the read graphs at once and reads nothing again.
    const again = renderHook(() => useCreatedFlowGraphs(listed, client));
    expect(again.result.current.map((f) => f.name)).toEqual(['Read flw_one', 'Read flw_two']);
    expect(getFlow).toHaveBeenCalledTimes(2);
  });
});

describe('Escape in the New session dialog (1440x900)', () => {
  it('closes only the YOLO menu after a switch in it was turned, not the whole form', async () => {
    const onClose = vi.fn();
    render(<NewSessionModal isOpen projects={[]} agents={[]} flows={[]} onClose={onClose} onCreated={vi.fn()} />);
    fireEvent.click(screen.getByTestId('new-session-yolo'));
    const sw = await screen.findByTestId('new-session-yolo-switch-approve_output');
    // Escape goes to the newest overlay only while the dialog's listener stays before the menu's:
    // turning a switch re-renders the form, and that must not hang the dialog's listener anew.
    const added = vi.spyOn(window, 'addEventListener');
    fireEvent.click(sw);
    expect(sw.getAttribute('aria-checked')).toBe('true');
    expect(added.mock.calls.filter(([type]) => type === 'keydown')).toHaveLength(0);
    added.mockRestore();
    fireEvent.keyDown(sw, { key: 'Escape' });
    await waitFor(() => { expect(screen.queryByTestId('new-session-yolo-switch-approve_output')).toBeNull(); });
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
