import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AgentLevelTier,
  AgentPerformanceCardPayload,
  FlowNode,
  NodeKind,
} from '@prometheon/contracts';
import { AgentPerformanceCardPreview } from '@prometheon/ui';
import { NodeInspectorDrawer } from './NodeInspectorDrawer';

const HEX_COLOR_RE = /#[0-9a-fA-F]{3,8}/;

const SCALE_TIERS: AgentLevelTier[] = [
  { level: 1, title: 'Rookie', min_runs: 0, max_runs: 4 },
  { level: 2, title: 'Regular', min_runs: 5, max_runs: 19 },
  { level: 3, title: 'Seasoned', min_runs: 20, max_runs: 49 },
  { level: 4, title: 'Veteran', min_runs: 50, max_runs: 99 },
  { level: 5, title: 'Anchor', min_runs: 100, max_runs: null },
];

function makeCardPayload(
  overrides: Partial<AgentPerformanceCardPayload> = {},
): AgentPerformanceCardPayload {
  return {
    agent_id: 'agt_coder',
    name: 'Coder',
    role: 'Implements clean modules and tests',
    category: 'Dev',
    provider_label: 'Codex',
    model_label: 'gpt-5.4',
    effort_label: 'high',
    output_kind: 'Code',
    icon_glyph: null,
    icon_color: null,
    avatar_file: null,
    level_info: {
      level: 1,
      title: 'Rookie',
      completed_real_runs: 3,
      next_level_at_runs: 5,
      scale_tiers: SCALE_TIERS,
    },
    record: {
      total_real_runs: 3,
      excluded_demo_runs: 2,
      threshold_met: false,
      min_runs_threshold: 5,
      success_rate_pct: null,
      median_duration_ms: null,
      median_total_tokens: null,
      median_cost_usd: null,
    },
    plan_health: {
      reported: false,
      window_label: null,
      remaining_percent: null,
      resets_at_label: null,
    },
    moves: [
      { id: 'read', label: 'Read files', kind: 'tool' },
      { id: 'edit', label: 'Edit files', kind: 'tool' },
      { id: 'shell', label: 'Run shell', kind: 'tool' },
      { id: 'web', label: 'Web search', kind: 'tool' },
    ],
    fallback_models: ['gpt-5.3-codex', 'o4-mini'],
    ...overrides,
  };
}

function makeAgentNode(): FlowNode {
  const kind: NodeKind = {
    Agent: {
      agent_id: 'agt_coder',
      output_globs: ['src/**/*.ts'],
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id: 'node_coder_1',
    label: 'Implementer',
    kind,
    position: { x: 120, y: 80 },
    inputs: [...ports.inputs],
    outputs: [...ports.outputs],
  };
}

function makeInputNode(): FlowNode {
  const kind: NodeKind = {
    Input: {
      value: { Text: 'Spec prompt' },
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id: 'node_input_1',
    label: 'Entry Input',
    kind,
    position: { x: 40, y: 80 },
    inputs: [...ports.inputs],
    outputs: [...ports.outputs],
  };
}

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', {
    writable: true,
    configurable: true,
    value: 1440,
  });
  Object.defineProperty(window, 'innerHeight', {
    writable: true,
    configurable: true,
    value: 900,
  });
});

afterEach(() => {
  cleanup();
});

describe('AgentPerformanceCardPreview & NodeInspectorDrawer integration', () => {
  it('withholds metrics below 5 real runs, shows Not reported plan health, and renders deterministic figure art without hex colors', () => {
    const rookieCard = makeCardPayload();
    render(
      <AgentPerformanceCardPreview
        card={rookieCard}
        testId="rookie-card"
      />,
    );

    expect(screen.getByTestId('rookie-card-level').textContent).toBe(
      'Lv.1 · Rookie',
    );
    expect(screen.getByTestId('rookie-card-plan-health').textContent).toBe(
      'Not reported',
    );
    const metricsEl = screen.getByTestId('rookie-card-metrics');
    expect(metricsEl.textContent).toContain('3/5 runs to unlock stats');
    expect(metricsEl.textContent).not.toContain('Success');
    expect(
      metricsEl.querySelector('.tabular-nums'),
    ).not.toBeNull();

    const figureSvg = screen.getByTestId('rookie-card-figure');
    expect(figureSvg.tagName.toLowerCase()).toBe('svg');
    expect(HEX_COLOR_RE.test(figureSvg.outerHTML)).toBe(false);

    expect(screen.getByTestId('rookie-card-move-read').textContent).toBe(
      'Read files',
    );
    expect(screen.getByTestId('rookie-card-move-shell').textContent).toBe(
      'Run shell',
    );
  });

  it('shows sampled success rate and plan health when >=5 real runs exist, and flips to transparent level scale and prompts', () => {
    const regularCard = makeCardPayload({
      level_info: {
        level: 2,
        title: 'Regular',
        completed_real_runs: 7,
        next_level_at_runs: 20,
        scale_tiers: SCALE_TIERS,
      },
      record: {
        total_real_runs: 7,
        excluded_demo_runs: 1,
        threshold_met: true,
        min_runs_threshold: 5,
        success_rate_pct: { value: 85.7, sample_count: 7 },
        median_duration_ms: { value: 12400, sample_count: 7 },
        median_total_tokens: { value: 3200, sample_count: 7 },
        median_cost_usd: null,
      },
      plan_health: {
        reported: true,
        window_label: '5h',
        remaining_percent: 62,
        resets_at_label: 'in 2h',
      },
    });

    render(
      <AgentPerformanceCardPreview
        card={regularCard}
        systemPromptPreview="Write strict TypeScript only."
        mainPromptPreview="Solve {{task}} with tests."
        testId="regular-card"
      />,
    );

    expect(screen.getByTestId('regular-card-plan-health').textContent).toContain(
      '62% left',
    );
    expect(screen.getByTestId('regular-card-metrics').textContent).toContain(
      'Success 86% (n=7)',
    );
    expect(screen.getByTestId('regular-card-metrics').textContent).toContain(
      '12.4s (n=7)',
    );

    const flipBtn = screen.getByTestId('regular-card-flip');
    expect(flipBtn.getAttribute('aria-pressed')).toBe('false');
    expect(screen.queryByTestId('regular-card-back')).toBeNull();

    fireEvent.click(flipBtn);

    expect(flipBtn.getAttribute('aria-pressed')).toBe('true');
    const tiersText = screen.getByTestId('regular-card-scale-tiers').textContent ?? '';
    expect(tiersText).toContain('Lv.1 Rookie');
    expect(tiersText).toContain('0-4');
    expect(tiersText).toContain('Lv.2 Regular');
    expect(tiersText).toContain('5-19');
    expect(tiersText).toContain('Lv.5 Anchor');
    expect(tiersText).toContain('100+');
    expect(screen.getByTestId('regular-card-fallbacks').textContent).toContain(
      'gpt-5.3-codex, o4-mini',
    );
    expect(
      screen.getByTestId('regular-card-system-prompt').textContent,
    ).toContain('Write strict TypeScript only.');
    expect(
      screen.getByTestId('regular-card-main-prompt').textContent,
    ).toContain('Solve {{task}} with tests.');
  });

  it('renders compact AgentPerformanceCardPreview inside NodeInspectorDrawer for Agent nodes and supports flip', () => {
    const card = makeCardPayload({
      level_info: {
        level: 2,
        title: 'Regular',
        completed_real_runs: 6,
        next_level_at_runs: 20,
        scale_tiers: SCALE_TIERS,
      },
      record: {
        total_real_runs: 6,
        excluded_demo_runs: 0,
        threshold_met: true,
        min_runs_threshold: 5,
        success_rate_pct: { value: 100, sample_count: 6 },
        median_duration_ms: { value: 8000, sample_count: 6 },
        median_total_tokens: null,
        median_cost_usd: null,
      },
    });

    const { rerender } = render(
      <NodeInspectorDrawer
        node={makeAgentNode()}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={(): void => undefined}
        agentCardPayload={card}
      />,
    );

    const preview = screen.getByTestId('inspector-agent-card-preview');
    expect(preview.textContent).toContain('Success 100% (n=6)');
    expect(screen.getByTestId('inspector-agent-card-preview-move-read')).toBeTruthy();

    fireEvent.click(screen.getByTestId('inspector-agent-card-preview-flip'));
    expect(
      screen.getByTestId('inspector-agent-card-preview-back'),
    ).toBeTruthy();

    rerender(
      <NodeInspectorDrawer
        node={makeInputNode()}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={(): void => undefined}
        agentCardPayload={card}
      />,
    );

    expect(screen.queryByTestId('inspector-agent-card-preview')).toBeNull();
  });
});
