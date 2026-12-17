import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowNode, InvocationRecord, NodeKind, ToolCallRecord } from '@prometheon/contracts';
import { NodeInspectorDrawer } from './NodeInspectorDrawer';
import { ToolCallsPanel } from './ToolCallsPanel';

afterEach(() => {
  cleanup();
});

const HASH = 'a'.repeat(64);

function call(seq: number, over: Partial<ToolCallRecord>): ToolCallRecord {
  return {
    id: `tc_${String(seq)}`, invocation_id: 'inv_1', seq, tool: 'save_artifact',
    args_json: '{"path":"docs/plan.md"}', result_preview: 'saved', is_error: false,
    started_at_utc_ms: 1_000, duration_ms: 12, ...over,
  };
}

const CALLS: readonly ToolCallRecord[] = [
  call(1, {}),
  call(2, { tool: 'get_artifact', is_error: true, result_preview: 'path leaves the workspace', duration_ms: 3 }),
  call(3, { tool: 'state_get', result_preview: 'x'.repeat(40), result_blob_hash: HASH, duration_ms: 1450 }),
];

const INVOCATION: InvocationRecord = {
  id: 'inv_1', run_id: 'run_1', node_id: 'node_writer', agent_id: 'agt_writer', iteration: 1,
  is_demo: false, succeeded: true, started_at_utc_ms: 1_000, duration_ms: 2_000,
  input_tokens: 0, output_tokens: 0, incomplete_metrics: false,
};

function makeAgentNode(): FlowNode {
  const kind: NodeKind = { Agent: { agent_id: 'agt_writer', output_globs: [] } };
  const ports = createDefaultPortsForKind(kind);
  return { id: 'node_writer', label: 'Writer', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
}

describe('ToolCallsPanel', () => {
  it('renders logged calls in the drawer with seq, args, errors, durations and blob links', async () => {
    const loadToolCalls = vi.fn((): Promise<readonly ToolCallRecord[]> => Promise.resolve(CALLS));
    render(
      <NodeInspectorDrawer
        node={makeAgentNode()}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310/"
        onClose={(): void => undefined}
        invocation={INVOCATION}
        loadToolCalls={loadToolCalls}
      />,
    );
    fireEvent.click(screen.getByTestId('inspector-tab-details'));
    const rows = await screen.findAllByTestId('tool-call-row');
    expect(loadToolCalls).toHaveBeenCalledWith('inv_1');

    const cases = [
      { seq: '#1', tool: 'save_artifact', error: false, duration: '12 ms', blob: false },
      { seq: '#2', tool: 'get_artifact', error: true, duration: '3 ms', blob: false },
      { seq: '#3', tool: 'state_get', error: false, duration: '1450 ms', blob: true },
    ] as const;
    expect(rows).toHaveLength(cases.length);
    cases.forEach((c, i) => {
      const row = rows[i];
      if (row === undefined) throw new Error(`missing row ${String(i)}`);
      expect(row.textContent).toContain(c.seq);
      expect(row.textContent).toContain(c.tool);
      expect(row.textContent).toContain(c.duration);
      expect(row.querySelector('pre')?.textContent).toContain('"path": "docs/plan.md"');
      expect(row.getAttribute('data-error')).toBe(c.error ? 'true' : null);
      expect(row.className.includes('border-status-error')).toBe(c.error);
      expect(row.querySelector('[data-testid="tool-call-error"]') !== null).toBe(c.error);
      const link = row.querySelector('[data-testid="tool-call-blob-link"]');
      expect(link?.getAttribute('href') ?? null).toBe(c.blob ? `http://127.0.0.1:4310/api/assets/${HASH}` : null);
    });
    const durations = [...rows].map((row) => row.querySelector('.tabular-nums.ml-auto')?.textContent);
    expect(durations).toEqual(cases.map((c) => c.duration));

    const panel = screen.getByTestId('inspector-tool-calls-panel');
    const classes = [...panel.querySelectorAll('[class]')].map((el) => el.getAttribute('class') ?? '').join(' ');
    expect(classes).not.toMatch(/\b(?:bg|text|border|ring)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/);
  });

  it('fetches nothing and renders nothing without an injected client or an invocation', () => {
    const loadToolCalls = vi.fn((): Promise<readonly ToolCallRecord[]> => Promise.resolve(CALLS));
    const blobUrl = (hash: string): string => hash;
    const { container, rerender } = render(<ToolCallsPanel invocationId="inv_1" loadToolCalls={null} blobUrl={blobUrl} />);
    expect(container.innerHTML).toBe('');
    rerender(<ToolCallsPanel invocationId={null} loadToolCalls={loadToolCalls} blobUrl={blobUrl} />);
    expect(container.innerHTML).toBe('');
    expect(loadToolCalls).not.toHaveBeenCalled();
  });
});
