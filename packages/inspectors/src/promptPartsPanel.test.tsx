import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowNode, InvocationPromptPartsResponse, NodeKind, PromptPartSourceCategory, RecordedPromptPart,
} from '@prometheon/contracts';
import { NodeInspectorDrawer } from './NodeInspectorDrawer';
import { setLocale, translate } from '@prometheon/ui';
import { PROMPT_SOURCE_LABEL, PromptPartsBreakdown } from './PromptSourcesPanel';

afterEach(() => {
  cleanup();
});

const CATEGORIES: readonly PromptPartSourceCategory[] = [
  'flow', 'agent', 'project', 'pinned_file', 'library_skill', 'plugin_skill', 'plugin_context', 'handoff', 'card',
  'runtime_context',
];

function response(recorded: boolean, allEstimated = false): InvocationPromptPartsResponse {
  const parts: RecordedPromptPart[] = CATEGORIES.map((category, i) => ({
    section: i < 5 ? 'system' : 'main', origin: 'AgentSystem', category, item: `item-${category}`,
    tokens: 1000 + i, method: allEstimated || i % 2 === 1 ? 'estimated' : 'counted',
  }));
  return {
    invocation_id: 'inv_1', recorded, parts: recorded ? parts : [], total_tokens: recorded ? 10_045 : 0, tokenizer: null,
    shares: recorded ? [{ category: 'plugin_skill', item: 'brain', tokens: 1005, parts: 1, percent: 10, estimated: true }] : [],
  };
}

function agentNode(kind: NodeKind = { Agent: { agent_id: 'agt_writer', output_globs: [] } }): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id: 'node_writer', label: 'Writer', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
}

describe('PromptPartsBreakdown', () => {
  it('reads in Spanish', () => {
    setLocale('es');
    try {
      render(<PromptPartsBreakdown response={response(true)} />);
      const cases: readonly (readonly [string, string])[] = [
        ['prompt-part-0-category', 'Paso del flujo'],
        ['prompt-part-7-category', 'Relevo'],
        ['prompt-part-1-method', 'estimado'],
        ['prompt-parts-total', `${(10_045).toLocaleString('es')} tokens · algunos estimados`],
        ['prompt-parts-shares-0-tokens', `${(1005).toLocaleString('es')} tokens · 10 %`],
      ];
      for (const [testId, expected] of cases) expect(screen.getByTestId(testId).textContent).toBe(expected);
      expect(screen.getByTestId('prompt-parts-scope').textContent).toContain('no lo que la CLI añade');
    } finally {
      setLocale(null);
    }
  });

  it('shows every source category with its item and tokens, marking estimated rows only among counted ones', () => {
    render(<PromptPartsBreakdown response={response(true)} />);
    CATEGORIES.forEach((category, i) => {
      const id = `prompt-part-${String(i)}`;
      expect(screen.getByTestId(`${id}-category`).textContent).toBe(translate('en', PROMPT_SOURCE_LABEL[category]));
      expect(screen.getByTestId(`${id}-item`).textContent).toBe(`item-${category}`);
      const count = screen.getByTestId(`${id}-tokens`);
      expect(count.textContent).toBe(`${(1000 + i).toLocaleString()} tokens`);
      expect(count.className).toContain('tabular-nums');
      if (i % 2 === 1) expect(screen.getByTestId(`${id}-method`).textContent).toBe('estimated');
      else expect(screen.queryByTestId(`${id}-method`)).toBeNull();
    });
    expect(screen.queryByTestId('prompt-parts-shares-0-method')).toBeNull();
    expect(screen.getByTestId('prompt-parts-shares-0').textContent).toContain('Plugin skill');
    expect(screen.getByTestId('prompt-parts-shares-0').textContent).toContain('brain');
    expect(screen.getByTestId('prompt-parts-shares-0-tokens').textContent).toBe('1,005 tokens · 10%');
    expect(screen.getByTestId('prompt-parts-total').textContent).toBe('10,045 tokens · some estimated');
    expect(screen.getByTestId('prompt-parts-scope').textContent).toBe(
      'Counts what Prometheon wrote into the prompt, not what the CLI adds on its own.',
    );
    const html = screen.getByTestId('prompt-parts-breakdown').innerHTML;
    expect(html).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(html).not.toMatch(/\b(?:bg|text|border)-(?:zinc|slate|gray|neutral|black|white)-|\bdark:|transition-all/);
  });

  it('says "Estimated" once, quietly, when every part was estimated', () => {
    render(<PromptPartsBreakdown response={response(true, true)} />);
    expect(screen.getByTestId('prompt-parts-total').textContent).toBe('10,045 tokens · Estimated');
    expect(screen.getByTestId('prompt-parts-total').className).toContain('text-muted-foreground');
    const panel = screen.getByTestId('prompt-parts-breakdown');
    expect(panel.querySelectorAll('[data-testid$="-method"]')).toHaveLength(0);
    expect(panel.innerHTML).not.toMatch(/warning/);
  });

  it('is left out of the node inspector for a node that never ran', () => {
    const load = (): Promise<InvocationPromptPartsResponse> => Promise.resolve(response(true));
    const start: NodeKind = { Start: {} };
    for (const node of [agentNode(start), agentNode()]) {
      render(
        <NodeInspectorDrawer
          node={node} runtime={undefined} logs={[]} apiBaseUrl="http://127.0.0.1:4310" onClose={(): void => undefined}
          loadPromptParts={load}
        />,
      );
      fireEvent.click(screen.getByTestId('inspector-tab-details'));
      expect(screen.queryByTestId('prompt-parts-breakdown')).toBeNull();
      cleanup();
    }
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
