import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowNode, InvocationPromptPartsResponse, NodeKind, PromptPartSourceCategory, RecordedPromptPart,
} from '@prometheon/contracts';
import { NodeInspectorDrawer } from './NodeInspectorDrawer';
import { PROMPT_SOURCE_LABEL, PromptPartsBreakdown } from './PromptSourcesPanel';

afterEach(() => {
  cleanup();
});

const CATEGORIES: readonly PromptPartSourceCategory[] = [
  'flow', 'agent', 'project', 'pinned_file', 'library_skill', 'plugin_skill', 'plugin_context', 'handoff', 'card',
  'runtime_context',
];

function response(recorded: boolean): InvocationPromptPartsResponse {
  const parts: RecordedPromptPart[] = CATEGORIES.map((category, i) => ({
    section: i < 5 ? 'system' : 'main', origin: 'AgentSystem', category, item: `item-${category}`,
    tokens: 1000 + i, method: i % 2 === 0 ? 'counted' : 'estimated',
  }));
  return {
    invocation_id: 'inv_1', recorded, parts: recorded ? parts : [], total_tokens: recorded ? 10_045 : 0, tokenizer: null,
    shares: recorded ? [{ category: 'plugin_skill', item: 'brain', tokens: 1005, parts: 1, percent: 10, estimated: true }] : [],
  };
}

function agentNode(): FlowNode {
  const kind: NodeKind = { Agent: { agent_id: 'agt_writer', output_globs: [] } };
  const ports = createDefaultPortsForKind(kind);
  return { id: 'node_writer', label: 'Writer', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
}

describe('PromptPartsBreakdown', () => {
  it('shows every source category with its item, tokens and how they were counted', () => {
    render(<PromptPartsBreakdown response={response(true)} />);
    CATEGORIES.forEach((category, i) => {
      const id = `prompt-part-${String(i)}`;
      expect(screen.getByTestId(`${id}-category`).textContent).toBe(PROMPT_SOURCE_LABEL[category]);
      expect(screen.getByTestId(`${id}-item`).textContent).toBe(`item-${category}`);
      const count = screen.getByTestId(`${id}-tokens`);
      expect(count.textContent).toBe(`${(1000 + i).toLocaleString()} tokens`);
      expect(count.className).toContain('tabular-nums');
      expect(screen.getByTestId(`${id}-method`).textContent).toBe(i % 2 === 0 ? 'Counted' : 'Estimated');
    });
    expect(screen.getByTestId('prompt-parts-shares-0').textContent).toContain('Plugin skill');
    expect(screen.getByTestId('prompt-parts-shares-0').textContent).toContain('brain');
    expect(screen.getByTestId('prompt-parts-shares-0-tokens').textContent).toBe('1,005 tokens · 10%');
    expect(screen.getByTestId('prompt-parts-total').textContent).toBe('10,045 tokens, estimated');
    const html = screen.getByTestId('prompt-parts-breakdown').innerHTML;
    expect(html).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(html).not.toMatch(/\b(?:bg|text|border)-(?:zinc|slate|gray|neutral|black|white)-|\bdark:|transition-all/);
  });

  it('reads one line before any parts exist, also in the node inspector', async () => {
    const table: readonly (InvocationPromptPartsResponse | null)[] = [null, response(false)];
    for (const r of table) {
      render(<PromptPartsBreakdown response={r} />);
      expect(screen.getByTestId('prompt-parts-empty').textContent).toBe('No prompt parts are recorded for this run yet.');
      expect(screen.queryByTestId('prompt-parts-list')).toBeNull();
      cleanup();
    }
    const asked: string[] = [];
    render(
      <NodeInspectorDrawer
        node={agentNode()} runtime={undefined} logs={[]} apiBaseUrl="http://127.0.0.1:4310" onClose={(): void => undefined}
        invocationId="inv_1"
        loadPromptParts={(id): Promise<InvocationPromptPartsResponse> => { asked.push(id); return Promise.resolve(response(true)); }}
      />,
    );
    fireEvent.click(screen.getByTestId('inspector-tab-details'));
    await waitFor(() => { expect(screen.getByTestId('prompt-part-5-category').textContent).toBe('Plugin skill'); });
    expect(asked).toEqual(['inv_1']);
  });
});
