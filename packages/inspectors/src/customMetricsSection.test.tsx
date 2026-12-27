import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowNode, InvocationRecord, NodeKind } from '@prometheon/contracts';
import { CustomMetricsSection, TrialRunPanel } from './index';
import type { PluginTraceEntry } from './index';
import { NodeInspectorDrawer, formatBreakReason, invocationFacts } from './NodeInspectorDrawer';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function makeInvocation(
  overrides: Partial<InvocationRecord> = {},
): InvocationRecord {
  return {
    id: 'inv_1',
    run_id: 'run_1',
    node_id: 'node_1',
    agent_id: 'agt_custom',
    iteration: 1,
    is_demo: false,
    succeeded: true,
    started_at_utc_ms: 1_000,
    duration_ms: 2_400,
    input_tokens: 0,
    output_tokens: 0,
    incomplete_metrics: false,
    ...overrides,
  };
}

function makeAgentNode(): FlowNode {
  const kind: NodeKind = {
    Agent: {
      agent_id: 'agt_custom',
      output_globs: [],
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id: 'node_1',
    label: 'Custom Agent',
    kind,
    position: { x: 10, y: 20 },
    inputs: ports.inputs,
    outputs: ports.outputs,
  };
}

describe('CustomMetricsSection', () => {
  it('renders nothing when invocation is null/undefined and pluginTraceEntries is empty', () => {
    const { container } = render(
      <CustomMetricsSection invocation={null} pluginTraceEntries={[]} />,
    );
    expect(container.firstChild).toBeNull();
  });

  it('renders KPIs with tabular-nums, reported tool calls, reasoning text, and stderr log callback', () => {
    const onViewStderrLogs = vi.fn();
    const invocation = makeInvocation({
      input_tokens: 450,
      output_tokens: 180,
      custom_kpis: [
        { label: 'Indexed chunks', value: 1280, unit: 'chunks' },
        { label: 'Recall@10', value: 0.94, unit: null },
      ],
      reported_tool_calls: [
        {
          name: 'vector_search',
          summary: 'Queried 3 collections',
          duration_ms: 42,
        },
        {
          name: 'rerank_pass',
          summary: null,
          duration_ms: 1250,
        },
      ],
      reasoning_text: 'Selected top-3 candidate documents by cosine score.',
    });

    render(
      <CustomMetricsSection
        invocation={invocation}
        onViewStderrLogs={onViewStderrLogs}
      />,
    );

    const kpisEl = screen.getByTestId('custom-metrics-kpis');
    expect(kpisEl.textContent).toContain('Indexed chunks');
    expect(kpisEl.textContent).toContain('1,280');
    expect(kpisEl.textContent).toContain('chunks');
    expect(kpisEl.textContent).toContain('Recall@10');
    expect(kpisEl.textContent).toContain('0.94');
    expect(kpisEl.querySelectorAll('.tabular-nums').length).toBeGreaterThanOrEqual(2);

    const toolsEl = screen.getByTestId('custom-metrics-tool-calls');
    expect(toolsEl.textContent).toContain('vector_search');
    expect(toolsEl.textContent).toContain('Queried 3 collections');
    expect(toolsEl.textContent).toContain('42ms');
    expect(toolsEl.textContent).toContain('rerank_pass');
    expect(toolsEl.textContent).toContain('1.3s');
    expect(toolsEl.querySelectorAll('.tabular-nums').length).toBeGreaterThanOrEqual(2);

    const reasoningEl = screen.getByTestId('custom-metrics-reasoning');
    expect(reasoningEl.textContent).toContain(
      'Selected top-3 candidate documents by cosine score.',
    );

    const viewLogsBtn = screen.getByTestId('custom-metrics-view-logs');
    fireEvent.click(viewLogsBtn);
    expect(onViewStderrLogs).toHaveBeenCalledTimes(1);
  });

  it('renders No usage reported, + suffix on partial totals, and incomplete warning banner when incomplete_metrics is true', () => {
    const invocation = makeInvocation({
      incomplete_metrics: true,
      input_tokens: 0,
      output_tokens: 0,
    });

    const { rerender } = render(
      <CustomMetricsSection
        invocation={invocation}
        partialTotals={{ inputTokens: 1200, outputTokens: 0 }}
      />,
    );

    expect(screen.getByTestId('custom-metrics-no-usage').textContent).toBe(
      'No usage reported',
    );
    const partialEl = screen.getByTestId('custom-metrics-partial-totals');
    expect(partialEl.className).toContain('tabular-nums');
    expect(partialEl.textContent).toContain('1,200+');
    expect(screen.getByTestId('custom-metrics-incomplete-banner').textContent).toBe(
      'Totals may be incomplete — custom program did not report token usage.',
    );

    rerender(
      <CustomMetricsSection
        invocation={makeInvocation({
          incomplete_metrics: true,
          input_tokens: 1200,
          output_tokens: 300,
        })}
      />,
    );
    expect(screen.queryByTestId('custom-metrics-no-usage')).toBeNull();
    expect(screen.getByTestId('custom-metrics-partial-totals').textContent).toContain(
      '1,500+',
    );
  });

  it('renders generic pluginTraceEntries in step order and integrates inside TrialRunPanel and NodeInspectorDrawer', async () => {
    const traceEntries: readonly PluginTraceEntry[] = [
      {
        label: 'Hop',
        step: 2,
        target: 'notes/architecture.md',
        detail: 'Matched 2 linked sections',
      },
      {
        label: 'Seed',
        step: 1,
        target: 'notes/index.md',
        detail: 'Entry anchor',
      },
    ];

    render(
      <TrialRunPanel
        runId="run_trial_1"
        initialStatus="Succeeded"
        agentName="Custom Searcher"
        trial={null}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        invocation={makeInvocation({
          incomplete_metrics: true,
          custom_kpis: [{ label: 'Matches', value: 7 }],
        })}
        pluginTraceEntries={traceEntries}
        onClose={(): void => undefined}
      />,
    );

    const traceEl = screen.getByTestId('plugin-inspector-trace');
    const items = traceEl.querySelectorAll('li');
    expect(items).toHaveLength(2);
    expect(items[0]?.textContent).toContain('#1');
    expect(items[0]?.textContent).toContain('notes/index.md');
    expect(items[1]?.textContent).toContain('#2');
    expect(items[1]?.textContent).toContain('notes/architecture.md');
    expect(traceEl.querySelectorAll('.tabular-nums').length).toBeGreaterThanOrEqual(2);

    expect(screen.getByTestId('custom-metrics-kpis').textContent).toContain('Matches');
    fireEvent.click(screen.getByTestId('custom-metrics-view-logs'));
    expect(await screen.findByTestId('trial-xterm-logs')).toBeTruthy();

    cleanup();

    render(
      <NodeInspectorDrawer
        node={makeAgentNode()}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={(): void => undefined}
        invocation={makeInvocation({
          reasoning_text: 'Drawer reasoning trace',
        })}
        pluginTraceEntries={traceEntries}
      />,
    );

    fireEvent.click(screen.getByTestId('inspector-tab-details'));
    expect(screen.getByTestId('custom-metrics-reasoning').textContent).toContain(
      'Drawer reasoning trace',
    );
    expect(screen.getByTestId('plugin-inspector-trace')).toBeTruthy();
    fireEvent.click(screen.getByTestId('custom-metrics-view-logs'));
    expect(
      screen.getByTestId('inspector-tab-logs').getAttribute('aria-selected'),
    ).toBe('true');
  });

  it('states one invocation\'s own time and tokens, never a 0 for counts not reported (USAGE-04)', () => {
    expect([
      invocationFacts(makeInvocation({ input_tokens: 1200, output_tokens: 30 })),
      invocationFacts(makeInvocation({ incomplete_metrics: true })),
      // Its usage record says the output was never reported: the 0 kept for it is not shown.
      invocationFacts(makeInvocation({
        input_tokens: 50, output_tokens: 0,
        reported_tokens: { input_tokens: 50, output_tokens: null, cached_tokens: null },
      })),
    ]).toEqual([
      'This run: 2.4 s · 1,200 in · 30 out',
      'This run: 2.4 s · tokens not reported',
      'This run: 2.4 s · 50 in · out not reported',
    ]);
  });

  it('says the facts and break reasons in Spanish (LANGUAGE-05B)', () => {
    expect([
      invocationFacts(makeInvocation({ input_tokens: 12, output_tokens: 30 }), 'es'),
      invocationFacts(makeInvocation({ incomplete_metrics: true }), 'es'),
      formatBreakReason('MaxIterationsReached', 'es'),
      formatBreakReason({ DataConditionMet: { predicate_index: 2 } }, 'es'),
    ]).toEqual([
      'Esta ejecución: 2,4 s · 12 de entrada · 30 de salida',
      'Esta ejecución: 2,4 s · tokens sin informar',
      'Se alcanzó el máximo de iteraciones',
      'Se cumplió la condición de datos #2',
    ]);
  });
});
