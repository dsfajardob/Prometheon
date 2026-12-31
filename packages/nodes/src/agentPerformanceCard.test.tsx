import type {
  AgentPerformanceCardPayload,
  AgentProfile,
  HarnessCapabilities,
  HarnessOverview,
} from '@prometheon/contracts';
import { serializeAgentPerformanceCardSvg } from '@prometheon/ui';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AgentCard, createDefaultAgentUiMetadata } from './index';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const HEX_COLOR_RE = /#[0-9a-fA-F]{3,8}/;

const EMPTY_CAPABILITIES: HarnessCapabilities = {
  structured_stream: false,
  system_prompt: false,
  resume: false,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
  reasoning: false,
  session_resume: false,
  session_fork: false,
  cost_reporting: false,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
};

function makeHarnessesFixture(): readonly HarnessOverview[] {
  return [
    {
      descriptor: {
        harness_id: 'ClaudeCode',
        harness_class: 'ClaudeCodeHarness',
        display_name: 'Claude Code',
        binary_name: 'claude',
        capabilities: EMPTY_CAPABILITIES,
        commands: [],
        models: [
          {
            id: 'claude-sonnet-4-6',
            label: 'Claude Sonnet 4.6',
            efforts: ['Low', 'Medium', 'High'],
          },
        ],
      },
      detection: {
        harness_id: 'ClaudeCode',
        installed: true,
        version: '2.1.0',
        resolved_path: '/usr/local/bin/claude',
        login: 'unknown',
      },
    },
  ];
}

function makeAgentFixture(overrides: Partial<AgentProfile> = {}): AgentProfile {
  return {
    id: 'agt_score_03_backend',
    project_id: null,
    name: 'Backend Dev',
    role: 'Rust & API Engineer',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'High',
      system_prompt: 'Write clean, strictly typed Rust.',
      main_prompt: 'Implement {{brief}} in {{project.root_path}}.',
      tools: {
        read: true,
        edit: true,
        shell: true,
        web: false,
        library_item_ids: [],
      },
    },
    output_contract: {
      kind: 'code',
      check_command: 'cargo test',
    },
    budgets: {
      timeout_secs: 300,
      max_turns: 12,
      max_consults: 2,
    },
    ui_meta: {
      ...createDefaultAgentUiMetadata(),
      category: 'Dev',
      context_mode: 'fresh',
      archived: false,
    },
    created_at_utc_ms: 1735689600000,
    updated_at_utc_ms: 1735689600000,
    ...overrides,
  };
}

const DEFAULT_SCALE_TIERS: AgentPerformanceCardPayload['level_info']['scale_tiers'] = [
  { level: 1, title: 'Rookie', min_runs: 0, max_runs: 4 },
  { level: 2, title: 'Regular', min_runs: 5, max_runs: 19 },
  { level: 3, title: 'Veteran', min_runs: 20, max_runs: 49 },
  { level: 4, title: 'Master', min_runs: 50, max_runs: null },
];

function makeCardPayload(
  overrides: Partial<AgentPerformanceCardPayload> = {},
): AgentPerformanceCardPayload {
  return {
    agent_id: 'agt_score_03_backend',
    name: 'Backend Dev',
    role: 'Rust & API Engineer',
    category: 'Dev',
    provider_label: 'Claude Code',
    model_label: 'claude-sonnet-4-6',
    effort_label: 'High',
    output_kind: 'Code',
    level_info: {
      level: 1,
      title: 'Rookie',
      completed_real_runs: 3,
      next_level_at_runs: 5,
      scale_tiers: DEFAULT_SCALE_TIERS,
    },
    record: {
      total_real_runs: 3,
      excluded_demo_runs: 2,
      threshold_met: false,
      min_runs_threshold: 5,
    },
    plan_health: {
      reported: false,
    },
    moves: [
      { id: 'tool_shell', label: 'Shell', kind: 'tool' },
      { id: 'tool_edit', label: 'Edit', kind: 'tool' },
    ],
    fallback_models: ['claude-haiku-4-5'],
    ...overrides,
  };
}

describe('SCORE-03 AgentCard performance card view, flip & picture export', () => {
  it('withholds performance metrics below 5 real runs and displays "Not reported" plan health', () => {
    const agent = makeAgentFixture();
    const card = makeCardPayload();

    render(
      <AgentCard
        agent={agent}
        harnesses={makeHarnessesFixture()}
        viewMode="cards"
        performanceCard={card}
      />,
    );

    expect(screen.getByTestId(`agent-card-figure-${agent.id}`).tagName.toLowerCase()).toBe('svg');
    expect(screen.getByTestId(`agent-card-level-${agent.id}`).textContent).toBe(
      'Lv.1 · Rookie',
    );
    expect(screen.getByTestId(`agent-card-level-${agent.id}`).className).toContain(
      'tabular-nums',
    );

    const planHealth = screen.getByTestId(`agent-card-plan-health-${agent.id}`);
    expect(planHealth.textContent).toBe('Not reported');
    expect(planHealth.className).toContain('tabular-nums');

    const metrics = screen.getByTestId(`agent-card-metrics-${agent.id}`);
    expect(metrics.textContent).toBe('3/5 runs to unlock stats');
    expect(metrics.textContent).not.toContain('Success');
    expect(metrics.textContent).not.toContain('%');
  });

  it('displays unlocked metrics with explicit sample counts, plan health, moves, and fallbacks at >= 5 runs', () => {
    const agent = makeAgentFixture();
    const card = makeCardPayload({
      level_info: {
        level: 2,
        title: 'Regular',
        completed_real_runs: 8,
        next_level_at_runs: 20,
        scale_tiers: DEFAULT_SCALE_TIERS,
      },
      record: {
        total_real_runs: 8,
        excluded_demo_runs: 1,
        threshold_met: true,
        min_runs_threshold: 5,
        success_rate_pct: { value: 87.5, sample_count: 8 },
        median_duration_ms: { value: 4200, sample_count: 8 },
        median_total_tokens: { value: 2450, sample_count: 8 },
      },
      plan_health: {
        reported: true,
        window_label: '5h',
        remaining_percent: 72,
      },
      moves: [
        { id: 'tool_shell', label: 'Shell', kind: 'tool' },
        { id: 'skill_rust', label: 'Rust Check', kind: 'skill' },
      ],
      fallback_models: ['claude-haiku-4-5', 'claude-opus-4-6'],
    });

    render(
      <AgentCard
        agent={agent}
        harnesses={makeHarnessesFixture()}
        viewMode="cards"
        performanceCard={card}
      />,
    );

    expect(screen.getByTestId(`agent-card-figure-${agent.id}`)).toBeDefined();
    expect(screen.getByTestId(`agent-card-level-${agent.id}`).textContent).toBe(
      'Lv.2 · Regular',
    );
    expect(screen.getByTestId(`agent-card-plan-health-${agent.id}`).textContent).toBe(
      '5h · 72% left',
    );

    const metrics = screen.getByTestId(`agent-card-metrics-${agent.id}`);
    expect(metrics.textContent).toContain('Success 88% (n=8)');
    expect(metrics.textContent).toContain('4.2s (n=8)');
    expect(metrics.textContent).toContain('2,450 tok (n=8)');
    expect(metrics.innerHTML).toContain('tabular-nums');

    expect(screen.getByTestId(`agent-card-move-${agent.id}-tool_shell`).textContent).toBe(
      'Shell',
    );
    expect(screen.getByTestId(`agent-card-move-${agent.id}-skill_rust`).textContent).toBe(
      'Rust Check',
    );
    // One level inside the card: no box or rule around plan health and the figures, pills without outlines.
    const front = screen.getByTestId(`agent-card-performance-${agent.id}`);
    expect(front.querySelector('[data-part="well"]')).toBeNull();
    expect(front.querySelector('[class*="border-border"]')).toBeNull();
    expect(screen.getByTestId(`agent-card-move-${agent.id}-tool_shell`).className).toContain('border-transparent');
    expect(
      screen.getByTestId(`agent-card-fallback-${agent.id}-claude-haiku-4-5`).textContent,
    ).toBe('claude-haiku-4-5');
    expect(
      screen.getByTestId(`agent-card-fallback-${agent.id}-claude-opus-4-6`).textContent,
    ).toBe('claude-opus-4-6');
  });

  it('flips accessibly to reveal prompts, settings, full Level scale, and exports SVG picture via Blob download', async () => {
    const agent = makeAgentFixture();
    const card = makeCardPayload({
      level_info: {
        level: 2,
        title: 'Regular',
        completed_real_runs: 12,
        next_level_at_runs: 20,
        scale_tiers: DEFAULT_SCALE_TIERS,
      },
      record: {
        total_real_runs: 12,
        excluded_demo_runs: 0,
        threshold_met: true,
        min_runs_threshold: 5,
        success_rate_pct: { value: 92, sample_count: 12 },
        median_duration_ms: { value: 3100, sample_count: 12 },
        median_total_tokens: { value: 1800, sample_count: 12 },
      },
    });

    let capturedBlob: Blob | null = null;
    const createObjectUrlSpy = vi
      .spyOn(URL, 'createObjectURL')
      .mockImplementation((obj: Blob | MediaSource): string => {
        if (obj instanceof Blob) {
          capturedBlob = obj;
        }
        return 'blob:prometheon-test-card';
      });
    const revokeObjectUrlSpy = vi
      .spyOn(URL, 'revokeObjectURL')
      .mockImplementation((): void => undefined);
    const clickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, 'click')
      .mockImplementation((): void => undefined);

    render(
      <AgentCard
        agent={agent}
        harnesses={makeHarnessesFixture()}
        viewMode="cards"
        performanceCard={card}
      />,
    );

    // The whole card turns over on its corner button (UIFIX-FLIPED): both faces wear the card's part.
    const flipBtn = screen.getByTestId(`agent-card-flip-${agent.id}-turn`);
    expect(flipBtn.getAttribute('aria-pressed')).toBe('false');
    expect(flipBtn.getAttribute('aria-label')).toBe('Turn Backend Dev over');
    expect(screen.queryByTestId(`agent-card-back-${agent.id}`)).toBeNull();
    expect(screen.getByTestId(`agent-card-${agent.id}`).getAttribute('data-part')).toBeNull();
    expect(screen.getByTestId(`agent-card-flip-${agent.id}-front`).firstElementChild?.getAttribute('data-part')).toBe('card');

    fireEvent.click(flipBtn);

    expect(flipBtn.getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId(`agent-card-${agent.id}`).getAttribute('data-flipped')).toBe('true');
    expect(screen.getByTestId(`agent-card-flip-${agent.id}-back`).className).toContain('absolute inset-0');
    expect(screen.getByTestId(`agent-card-flip-${agent.id}-front`).firstElementChild?.getAttribute('style')).toContain('min-height: 240px');
    expect(screen.getByTestId(`agent-card-back-${agent.id}`)).toBeDefined();
    // How it runs, which the flat front no longer says.
    expect(screen.getByTestId(`agent-card-back-cli-${agent.id}`).textContent).toBe('Claude Code 2.1.0');
    expect(screen.getByTestId(`agent-card-back-class-${agent.id}`).textContent).toBe('ClaudeCodeHarness');
    expect(screen.getByTestId(`agent-card-back-model-${agent.id}`).textContent).toBe('claude-sonnet-4-6 · High');
    expect(screen.getByTestId(`agent-card-back-recent-${agent.id}`).textContent).toContain('12 real runs · Lv.2 Regular');
    expect(screen.getByTestId(`agent-card-system-prompt-${agent.id}`).textContent).toBe(
      'Write clean, strictly typed Rust.',
    );
    expect(screen.getByTestId(`agent-card-main-prompt-${agent.id}`).textContent).toBe(
      'Implement {{brief}} in {{project.root_path}}.',
    );
    expect(screen.getByTestId(`agent-card-settings-${agent.id}`).textContent).toContain(
      'read, edit, shell',
    );

    const tiersText = screen.getByTestId(`agent-card-scale-tiers-${agent.id}`).textContent ?? '';
    expect(tiersText).toContain('Lv.1 Rookie');
    expect(tiersText).toContain('0–4');
    expect(tiersText).toContain('Lv.2 Regular');
    expect(tiersText).toContain('5–19');
    expect(tiersText).toContain('Lv.4 Master');
    expect(tiersText).toContain('50+');

    const exportBtn = screen.getByTestId(`agent-card-export-picture-${agent.id}`);
    fireEvent.click(exportBtn);

    await waitFor(() => {
      expect(createObjectUrlSpy).toHaveBeenCalledTimes(1);
    });
    expect(clickSpy).toHaveBeenCalledTimes(1);
    expect(revokeObjectUrlSpy).toHaveBeenCalledWith('blob:prometheon-test-card');
    expect(capturedBlob).not.toBeNull();

    const svgText = serializeAgentPerformanceCardSvg(card, {
      systemPromptPreview: 'Write clean, strictly typed Rust.',
      mainPromptPreview: 'Implement {{brief}} in {{project.root_path}}.',
    });
    expect(HEX_COLOR_RE.test(svgText)).toBe(false);
    expect(svgText).toContain('Backend Dev');
    expect(svgText).toContain('Success 92% (n=12)');
    const parsed = new DOMParser().parseFromString(svgText, 'image/svg+xml');
    expect(parsed.querySelector('parsererror')).toBeNull();

    // Esc from inside the back turns it back.
    fireEvent.keyDown(exportBtn, { key: 'Escape' });
    expect(flipBtn.getAttribute('aria-pressed')).toBe('false');
    expect(screen.getByTestId(`agent-card-${agent.id}`).getAttribute('data-flipped')).toBe('false');
  });

  it('turns over without run figures too: the CLI commands, and no picture to save', () => {
    const agent = makeAgentFixture();
    const harnesses = makeHarnessesFixture().map((entry) => ({
      ...entry,
      descriptor: { ...entry.descriptor, commands: [{ command: '/usage', label: 'Usage', description: 'Plan usage', cli_args_preview: '' }] },
    }));
    render(<AgentCard agent={agent} harnesses={harnesses} viewMode="cards" performanceCard={null} />);
    fireEvent.click(screen.getByTestId(`agent-card-flip-${agent.id}-turn`));
    expect(screen.getByTestId(`agent-card-back-commands-${agent.id}`).textContent).toBe('/usage');
    expect(screen.getByTestId(`agent-card-back-recent-${agent.id}`).textContent).toContain('No runs counted yet');
    expect(screen.queryByTestId(`agent-card-export-picture-${agent.id}`)).toBeNull();
  });

  it('keeps list mode compact without flipping or performance card expansion', () => {
    const agent = makeAgentFixture();
    const card = makeCardPayload();

    render(
      <AgentCard
        agent={agent}
        harnesses={makeHarnessesFixture()}
        viewMode="list"
        performanceCard={card}
      />,
    );

    expect(screen.queryByTestId(`agent-card-flip-${agent.id}-turn`)).toBeNull();
    expect(screen.queryByTestId(`agent-card-performance-${agent.id}`)).toBeNull();
  });
});
