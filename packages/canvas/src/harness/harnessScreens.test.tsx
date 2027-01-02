import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  FlowGraph,
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  RunHarnessCommandRequest,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  createSpec002ApiClient,
  useAgentRosterStore,
  useNavigationStore,
} from '@prometheon/domain';
import type { HarnessConfigApiClient } from '@prometheon/domain';
import { WorkspacePages } from '../pages/WorkspacePages';
import {
  antigravityHarnessScreenPlugin,
  createDefaultPluginRegistry,
  defaultHarnessScreenPlugin,
} from '../registry';
import { AgentsTab } from '../workspace/AgentsTab';
import { DefaultHarnessCommandDisplay, formatResetTime } from './DefaultHarnessScreen';
import { HarnessScreenShell } from './HarnessScreenShell';

const AGY_USAGE_REPORT: HarnessCommandReport = {
  harness_id: 'Antigravity',
  command: '/usage',
  invoked: 'agy usage',
  exit_code: 0,
  timed_out: false,
  executed_at_utc_ms: 1_797_300_000_000,
  sections: [
    {
      kind: 'meters',
      title: 'Gemini Models',
      meters: [
        { label: 'Weekly Limit', used_percent: 51, resets_at_utc_ms: 1_797_730_349_000, note: null, tone: 'good' },
        { label: 'Five Hour Limit', used_percent: 27, resets_at_utc_ms: 1_797_336_833_000, note: null, tone: 'good' },
      ],
    },
    {
      kind: 'meters',
      title: 'Claude and GPT models',
      meters: [
        { label: 'Weekly Limit', used_percent: 0, resets_at_utc_ms: null, note: null, tone: 'good' },
        { label: 'Five Hour Limit', used_percent: 0, resets_at_utc_ms: null, note: 'resets in 3h 12m', tone: 'good' },
      ],
    },
    {
      kind: 'facts',
      title: 'Plan',
      items: [{ label: 'Tier', value: 'Pro', tone: 'neutral' }],
    },
  ],
  raw: 'Gemini Models\tWeekly Limit Remaining\t49%\t2026-12-20T01:32:29Z\n',
};

const AGY_LOW_USAGE_REPORT: HarnessCommandReport = {
  ...AGY_USAGE_REPORT,
  sections: [
    {
      kind: 'meters',
      title: 'Gemini Models',
      meters: [
        { label: 'Weekly Limit', used_percent: 85, resets_at_utc_ms: 1_797_730_349_000, note: null, tone: 'warning' },
        { label: 'Five Hour Limit', used_percent: 20, resets_at_utc_ms: 1_797_336_833_000, note: null, tone: 'good' },
      ],
    },
  ],
};

const BASE_CAPS: HarnessCapabilities = {
  structured_stream: true, system_prompt: true, resume: false, fork: false,
  reasoning_stream: false, mcp: false, sub_agents: false, plan_windows: true,
  list_models: false, asset_generation: false,
  reasoning: false, session_resume: false, session_fork: false,
  cost_reporting: false, web_tools: false, permission_rules: false,
  local_model_server: false,
};

function makeAntigravityOverview(installed = true): HarnessOverview {
  return {
    descriptor: {
      harness_id: 'Antigravity',
      harness_class: 'AntigravityHarness',
      display_name: 'Antigravity',
      binary_name: 'agy',
      checked_versions: '1.5.31',
      install_hint: 'Install the agy CLI and sign in locally',
      default_model: 'gemini-4-carbon',
      capabilities: BASE_CAPS,
      commands: [
        { command: '/status', label: 'Session & Quota Status', description: 'Inspect active workspace status', cli_args_preview: '/status', args: null, output_parser: null },
        { command: '/usage', label: 'Usage & Rolling Windows', description: 'Show 5h and weekly usage windows', cli_args_preview: 'agy usage', args: ['usage'], output_parser: 'usage' },
      ],
      models: [
        { id: 'gemini-4-carbon', label: 'Gemini 4 Carbon (High)', efforts: ['low', 'medium', 'high', 'max'], default_effort: 'high' },
        { id: 'gemini-3-flash-lite', label: 'Gemini 3 Flash Lite', efforts: [] },
      ],
    },
    detection: {
      harness_id: 'Antigravity',
      installed,
      version: installed ? '1.5.31' : null,
      resolved_path: installed ? '/usr/local/bin/agy' : null,
      login: installed ? 'signed_in' : 'unknown',
    },
  };
}

function makeDefaultOverview(): HarnessOverview {
  return {
    descriptor: {
      harness_id: 'ClaudeCode',
      harness_class: 'ClaudeCodeHarness',
      display_name: 'Claude Code',
      binary_name: 'claude',
      checked_versions: '>=2.1 <3',
      default_model: 'claude-opus-4-6',
      capabilities: { ...BASE_CAPS, plan_windows: false, resume: true },
      commands: [
        { command: '/status', label: 'Session & Auth Status', description: 'Inspect active session status', cli_args_preview: '/status', args: null, output_parser: null },
        { command: '/check', label: 'Health Check', description: 'Run a quick diagnostic command', cli_args_preview: 'claude check', args: ['check'], output_parser: null },
      ],
      models: [{ id: 'claude-opus-4-6', label: 'Claude Opus 4.6', efforts: ['low', 'medium', 'high'] }],
    },
    detection: { harness_id: 'ClaudeCode', installed: true, version: '2.1.332', resolved_path: '/usr/local/bin/claude', login: 'unknown' },
  };
}

describe('Harness screens, shell, default display, and Antigravity usage', () => {
  beforeEach(() => {
    useNavigationStore.getState().resetNavigation();
    useAgentRosterStore.setState({ agents: [], harnesses: [], loadingAgents: false, loadingHarnesses: false, errorMessage: null, fieldErrors: {} });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('renders the shell for installed and not-installed harnesses, replacing Run with an install hint when missing', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const runCommand = vi.fn<(command: string) => Promise<HarnessCommandReport>>();
    const { rerender } = render(
      <HarnessScreenShell overview={makeAntigravityOverview(true)} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />,
    );

    expect(screen.getByTestId('harness-screen-title').textContent).toBe('Antigravity');
    expect(screen.getByTestId('harness-install-state').textContent).toContain('Installed');
    expect(screen.getByTestId('harness-detected-version').textContent).toBe('1.5.31');
    expect(screen.queryByTestId('harness-binary-name')).toBeNull();
    expect(screen.getByTestId('harness-resolved-path').textContent).toBe('/usr/local/bin/agy');
    expect(screen.getByTestId('harness-resolved-path').getAttribute('title')).toBe('/usr/local/bin/agy');
    expect(screen.getByTestId('harness-checked-versions').textContent).toContain('1.5.31');
    expect(screen.getByTestId('harness-model-default-gemini-4-carbon').textContent).toBe('Default');
    expect(screen.getByTestId('harness-model-gemini-4-carbon').textContent).toContain('high (default)');

    const caps = within(screen.getByTestId('harness-section-capabilities')).getAllByTestId(/^harness-capability-/);
    expect(caps).toHaveLength(19);
    expect(caps.slice(0, 3).map((el) => el.getAttribute('data-testid'))).toEqual([
      'harness-capability-structured_stream',
      'harness-capability-system_prompt',
      'harness-capability-plan_windows',
    ]);
    expect(screen.getByTestId('harness-capability-fork').textContent).toContain('not available');

    rerender(<HarnessScreenShell overview={makeAntigravityOverview(false)} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />);
    await waitFor(() => {
      expect(screen.getByTestId('harness-install-state').textContent).toContain('Not installed');
    });
    expect(screen.getByTestId('harness-binary-name').textContent).toBe('agy');
    expect(screen.queryByTestId('harness-detected-version')).toBeNull();
    expect(screen.queryByTestId('harness-resolved-path')).toBeNull();
    expect(screen.getByTestId('harness-install-hint').textContent).toContain('Install the agy CLI');
    expect(screen.queryByTestId('harness-command-run-/usage')).toBeNull();
    expect(screen.getByTestId('harness-command-uninstalled-/usage').textContent).toBe('Needs agy installed');

    const uncheckedOverview: HarnessOverview = {
      ...makeDefaultOverview(),
      descriptor: {
        ...makeDefaultOverview().descriptor,
        checked_versions: null,
      },
    };
    rerender(<HarnessScreenShell overview={uncheckedOverview} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />);
    const uncheckedEl = screen.getByTestId('harness-checked-versions');
    expect(uncheckedEl.textContent).toBe('Not checked against the CLI');
    expect(uncheckedEl.className).toContain('text-muted-foreground');
  });

  it('orders runnable commands first, disables Run with aria-busy while pending, surfaces daemon errors, and renders default display outcomes', async () => {
    const overview = makeDefaultOverview();
    const okReport: HarnessCommandReport = {
      harness_id: 'ClaudeCode', command: '/check', invoked: 'claude check', exit_code: 0, timed_out: false, executed_at_utc_ms: 1_797_300_000_000,
      sections: [
        { kind: 'meters', title: 'Quota', meters: [{ label: 'Weekly Limit', used_percent: 51, resets_at_utc_ms: null, note: null, tone: 'good' }] },
        { kind: 'facts', title: 'Environment', items: [{ label: 'Config', value: 'Valid', tone: 'good' }] },
      ],
      raw: 'ok',
    };
    let resolveFirst: ((report: HarnessCommandReport) => void) | null = null;
    const firstCall = new Promise<HarnessCommandReport>((resolve) => { resolveFirst = resolve; });
    const runCommand = vi
      .fn<(command: string) => Promise<HarnessCommandReport>>()
      .mockReturnValueOnce(firstCall)
      .mockRejectedValueOnce(new Spec002ApiError(422, "Claude Code ('claude') is not installed on this host"));

    render(<HarnessScreenShell overview={overview} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />);

    const commandRows = within(screen.getByTestId('harness-section-commands')).getAllByTestId(/^harness-command-\//);
    expect(commandRows.map((el) => el.getAttribute('data-testid'))).toEqual([
      'harness-command-/check',
      'harness-command-/status',
    ]);
    // The heading counts what answers here; the rest is one quiet line, described on request.
    const commandsSection = screen.getByTestId('harness-section-commands');
    expect(within(commandsSection).getByText('Answers here')).toBeTruthy();
    expect(within(commandsSection).getAllByRole('listitem')).toHaveLength(1);
    const inside = screen.getByTestId('harness-inside-cli');
    expect(inside.textContent).toContain('Inside the CLI');
    expect(inside.textContent).toContain('/status');
    const toggle = screen.getByTestId('harness-inside-cli-toggle');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(screen.queryByTestId('harness-inside-cli-details')).toBeNull();
    fireEvent.click(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByTestId('harness-inside-cli-details').textContent).toContain('Inspect active session status');
    const statusRow = screen.getByTestId('harness-command-/status');
    expect(statusRow.textContent).not.toContain('Interactive session only');
    expect(within(statusRow).queryByRole('button')).toBeNull();

    const runBtn = screen.getByTestId('harness-command-run-/check');
    fireEvent.click(runBtn);
    await waitFor(() => {
      expect(runBtn.hasAttribute('disabled')).toBe(true);
    });
    expect(runBtn.textContent).toBe('Run');
    expect(runBtn.getAttribute('aria-busy')).toBe('true');

    resolveFirst!(okReport);
    await waitFor(() => {
      expect(screen.getByTestId('default-harness-command-display').textContent).toContain('Valid');
    });
    expect(runBtn.hasAttribute('disabled')).toBe(false);
    expect(runBtn.getAttribute('aria-busy')).toBe('false');
    expect(runCommand).toHaveBeenCalledWith('/check');
    expect(screen.getByTestId('default-harness-command-display').textContent).toContain('49% remaining');
    expect(screen.getByTestId('default-harness-command-display').textContent).not.toContain('51%');
    expect(screen.getByTestId('harness-command-report-/check').className).toContain('bg-muted/50');
    expect(screen.getByTestId('harness-command-outcome').textContent).toContain('Exit code 0');

    fireEvent.click(runBtn);
    await waitFor(() => {
      expect(screen.getByTestId('harness-command-error-/check').textContent).toBe(
        "Claude Code ('claude') is not installed on this host",
      );
    });

    const spec = overview.descriptor.commands[1]!;
    for (const [patch, expected] of [
      [{ raw: 'stderr text', exit_code: 2, timed_out: false }, 'Exit code 2'],
      [{ raw: 'partial', exit_code: null, timed_out: true }, 'Timed out'],
      [{ raw: 'killed', exit_code: null, timed_out: false }, 'Ended by signal'],
    ] as const) {
      const { container, unmount } = render(
        <DefaultHarnessCommandDisplay
          descriptor={overview.descriptor}
          spec={spec}
          report={{ ...okReport, ...patch, sections: [] }}
        />,
      );
      expect(within(container).getByTestId('harness-command-raw').textContent).toBe(patch.raw);
      expect(within(container).getByTestId('harness-command-outcome').textContent).toContain(expected);
      unmount();
    }
  });

  it('renders Antigravity usage sections with locale reset times, fallback notes, trailing non-meter sections, and unified meter tone', async () => {
    const runCommand = vi
      .fn<(command: string) => Promise<HarnessCommandReport>>()
      .mockResolvedValueOnce(AGY_USAGE_REPORT)
      .mockResolvedValueOnce(AGY_LOW_USAGE_REPORT);

    render(<HarnessScreenShell overview={makeAntigravityOverview(true)} plugin={antigravityHarnessScreenPlugin} runCommand={runCommand} />);

    fireEvent.click(screen.getByTestId('harness-command-run-/usage'));
    await waitFor(() => { expect(screen.getByTestId('antigravity-usage-display')).toBeTruthy(); });

    const groups = screen.getAllByTestId('usage-family-group');
    expect(groups).toHaveLength(2);
    expect(groups[0]?.textContent).toContain('Gemini Models');
    expect(groups[0]?.textContent).toContain('Weekly Limit');
    expect(groups[0]?.textContent).toContain('49% remaining');
    expect(groups[0]?.textContent).toContain('73% remaining');
    expect(groups[0]?.textContent).toContain(formatResetTime(1_797_730_349_000));
    expect(groups[1]?.textContent).toContain('Claude and GPT models');
    expect(groups[1]?.textContent).toContain('100% remaining');
    expect(groups[1]?.textContent).toContain('resets in 3h 12m');
    expect(screen.getByTestId('antigravity-usage-display').textContent).toContain('Plan');
    expect(screen.getByTestId('antigravity-usage-display').textContent).toContain('Pro');

    fireEvent.click(screen.getByTestId('harness-command-run-/usage'));
    await waitFor(() => {
      expect(screen.getByTestId('antigravity-usage-display').textContent).toContain('15% remaining');
    });
    const fills = screen.getAllByTestId('usage-meter-fill');
    expect(fills[0]?.className).toContain('bg-status-warning');
    expect(fills[1]?.className).toContain('bg-status-success');
    expect(screen.getByText('15% remaining').className).toContain('text-status-warning');
  });

  it('opens harness screens from global Agents strip buttons only, leaving project Agents pills non-interactive', async () => {
    const overviews: HarnessOverview[] = [makeAntigravityOverview(true), makeDefaultOverview()];
    const runHarnessCommandMock = vi
      .fn<(harnessId: HarnessId, req: RunHarnessCommandRequest) => Promise<HarnessCommandReport>>()
      .mockResolvedValue(AGY_USAGE_REPORT);
    const harnessClient: HarnessConfigApiClient = {
      listHarnesses: (): Promise<HarnessOverview[]> => Promise.resolve(overviews),
      refreshHarnesses: (): Promise<HarnessOverview[]> => Promise.resolve(overviews),
      seedDefaultAgents: (): Promise<AgentProfile[]> => Promise.resolve([]),
      getAgentConfigFile: (agentId: AgentId): Promise<AgentConfigFileDocument> =>
        Promise.resolve({ agent_id: agentId, backing_kind: 'ConfigFile', harness_class: 'AntigravityHarness', file_path: null, config: null, raw_json: '{}' }),
      runHarnessCommand: runHarnessCommandMock,
      listFlowGraphTemplates: (): Promise<FlowGraph[]> => Promise.resolve([]),
    };

    const { unmount } = render(
      <WorkspacePages
        activePage="agents"
        activeProject={undefined}
        savedFlows={[]}
        spec002Client={createSpec002ApiClient('http://127.0.0.1:1')}
        harnessClient={harnessClient}
        registry={createDefaultPluginRegistry()}
        onOpenFlows={vi.fn()}
        onOpenSessions={vi.fn()}
        onSelectFlow={vi.fn()}
        onSelectWorkspaceProject={vi.fn()}
        onRunSingleAgentFlow={vi.fn()}
      />,
    );

    const agyButton = await screen.findByRole('button', { name: /Open Antigravity harness/i });
    expect(agyButton.getAttribute('title')).toBe('Open Antigravity');
    fireEvent.click(agyButton);
    await waitFor(() => { expect(screen.getByTestId('harness-screen-title').textContent).toBe('Antigravity'); });
    fireEvent.click(screen.getByTestId('harness-command-run-/usage'));
    await waitFor(() => { expect(screen.getByTestId('antigravity-usage-display')).toBeTruthy(); });
    expect(runHarnessCommandMock).toHaveBeenCalledWith('Antigravity', { command: '/usage' });

    fireEvent.click(screen.getByTestId('harness-back-to-agents'));
    fireEvent.click(await screen.findByRole('button', { name: /Open Claude Code harness/i }));
    await waitFor(() => { expect(screen.getByTestId('harness-screen-title').textContent).toBe('Claude Code'); });
    unmount();

    useNavigationStore.getState().resetNavigation();
    render(
      <AgentsTab
        projectId="proj_1"
        projectName="Demo"
        agents={[]}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        harnessClient={harnessClient}
      />,
    );

    const projectPill = await screen.findByTestId('provider-pill-Antigravity');
    expect(projectPill.tagName).toBe('SPAN');
    fireEvent.click(projectPill);
    expect(useNavigationStore.getState().activeHarnessId).toBeNull();
  });

  it('renders bespoke command displays and capability tables for all 5 registered harness screens at 1440x900', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
    const registry = createDefaultPluginRegistry();

    const cases: readonly {
      readonly harnessId: string;
      readonly harnessClass: string;
      readonly displayName: string;
      readonly binaryName: string;
      readonly command: string;
      readonly preview: string;
      readonly expectedTestId: string;
      readonly report: HarnessCommandReport;
    }[] = [
      {
        harnessId: 'ClaudeCode',
        harnessClass: 'ClaudeCodeHarness',
        displayName: 'Claude Code',
        binaryName: 'claude',
        command: '/doctor',
        preview: 'claude doctor',
        expectedTestId: 'claudecode-doctor-display',
        report: {
          harness_id: 'ClaudeCode', command: '/doctor', invoked: 'claude doctor', exit_code: 0, timed_out: false, executed_at_utc_ms: 1_797_300_000_000,
          sections: [{ kind: 'facts', title: 'Diagnostics', items: [{ label: 'Auth session', value: 'Active', tone: 'good' }] }],
          raw: 'Auth session: Active\n',
        },
      },
      {
        harnessId: 'Codex',
        harnessClass: 'CodexHarness',
        displayName: 'Codex',
        binaryName: 'codex',
        command: '/diff',
        preview: 'codex diff',
        expectedTestId: 'codex-diff-display',
        report: {
          harness_id: 'Codex', command: '/diff', invoked: 'codex diff', exit_code: 0, timed_out: false, executed_at_utc_ms: 1_797_300_000_000,
          sections: [{ kind: 'diff', title: 'Worktree patch', patch: '--- a/src/app.ts\n+++ b/src/app.ts\n+const ok = true;\n-const ok = false;\n' }],
          raw: 'diff --git a/src/app.ts b/src/app.ts\n',
        },
      },
      {
        harnessId: 'OpenCode',
        harnessClass: 'OpenCodeHarness',
        displayName: 'OpenCode',
        binaryName: 'opencode',
        command: '/models',
        preview: 'opencode models',
        expectedTestId: 'opencode-models-display',
        report: {
          harness_id: 'OpenCode', command: '/models', invoked: 'opencode models', exit_code: 0, timed_out: false, executed_at_utc_ms: 1_797_300_000_000,
          sections: [{ kind: 'table', title: 'Models', columns: ['ID', 'Context'], rows: [['opencode-default', '128k']] }],
          raw: 'opencode-default 128k\n',
        },
      },
      {
        harnessId: 'Antigravity',
        harnessClass: 'AntigravityHarness',
        displayName: 'Antigravity',
        binaryName: 'agy',
        command: '/nano-banana',
        preview: 'agy nano-banana',
        expectedTestId: 'antigravity-nano-banana-display',
        report: {
          harness_id: 'Antigravity', command: '/nano-banana', invoked: 'agy nano-banana', exit_code: 0, timed_out: false, executed_at_utc_ms: 1_797_300_000_000,
          sections: [{ kind: 'text', title: 'Asset Result', body: 'Generated hero-banner.png' }],
          raw: 'Generated hero-banner.png\n',
        },
      },
      {
        harnessId: 'Hermes',
        harnessClass: 'HermesHarness',
        displayName: 'Hermes',
        binaryName: 'hermes',
        command: '/status',
        preview: 'hermes status',
        expectedTestId: 'hermes-status-display',
        report: {
          harness_id: 'Hermes', command: '/status', invoked: 'hermes status', exit_code: 0, timed_out: false, executed_at_utc_ms: 1_797_300_000_000,
          sections: [{ kind: 'facts', title: 'Runtime', items: [{ label: 'Binary', value: 'Ready', tone: 'good' }] }],
          raw: 'Binary: Ready\n',
        },
      },
    ];

    for (const c of cases) {
      const overview: HarnessOverview = {
        descriptor: {
          harness_id: c.harnessId,
          harness_class: c.harnessClass,
          display_name: c.displayName,
          binary_name: c.binaryName,
          checked_versions: c.harnessId === 'Hermes' ? null : '1.0.0',
          default_model: 'default-model',
          capabilities: { ...BASE_CAPS, asset_generation: c.harnessId === 'Antigravity' },
          commands: [
            {
              command: c.command,
              label: c.command,
              description: `Run ${c.command}`,
              cli_args_preview: c.preview,
              args: [c.command.slice(1)],
              output_parser: null,
            },
          ],
          models: [{ id: 'default-model', label: 'Default Model', efforts: [] }],
        },
        detection: {
          harness_id: c.harnessId,
          installed: true,
          version: c.harnessId === 'Hermes' ? '0.9.0' : '1.0.0',
          resolved_path: `/usr/local/bin/${c.binaryName}`,
          login: 'signed_in',
        },
      };
      const runCommand = vi.fn<(cmd: string) => Promise<HarnessCommandReport>>().mockResolvedValue(c.report);
      const { unmount } = render(
        <HarnessScreenShell
          overview={overview}
          plugin={registry.getHarnessScreen(c.harnessClass)}
          runCommand={runCommand}
        />,
      );

      expect(screen.getByTestId('harness-capabilities-table').tagName).toBe('TABLE');
      expect(screen.queryByTestId('harness-checked-version-mismatch')).toBeNull();

      await waitFor(() => {
        expect(screen.getByTestId(`harness-command-run-${c.command}`)).toBeTruthy();
      });
      fireEvent.click(screen.getByTestId(`harness-command-run-${c.command}`));
      await waitFor(() => {
        expect(screen.getByTestId(c.expectedTestId)).toBeTruthy();
      });
      if (c.harnessId === 'Codex') {
        expect(screen.getByTestId('codex-diff-display-diff-stats').textContent).toContain('+1');
        expect(screen.getByTestId('codex-diff-display-diff-stats').textContent).toContain('-1');
      }
      fireEvent.click(screen.getByTestId(`harness-command-raw-toggle-${c.command}`));
      expect(screen.getByTestId(`harness-command-raw-${c.command}`).textContent).toBe(c.report.raw);
      unmount();
    }
  });

  it('says how each CLI runs several agents at once, what a terminal answers, and what the daemon adds when it says so', () => {
    const runCommand = vi.fn<(command: string) => Promise<HarnessCommandReport>>();
    const { rerender } = render(
      <HarnessScreenShell overview={makeAntigravityOverview(true)} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />,
    );
    expect(screen.getByTestId('harness-several-agents').textContent).toContain(
      'Antigravity is asked to use its sub-agents. Its /swarm needs one recorded run first.',
    );
    // Print-mode answers are text to copy: no Run button for them.
    expect(screen.getByTestId('harness-in-terminal').textContent).toContain('agy -p "/quota"');
    expect(screen.queryByTestId('harness-command-run-/quota')).toBeNull();

    // When the CLI's class has a Multi-agent way, the page quotes the line it adds to a task.
    const base = makeDefaultOverview();
    const withWay: HarnessOverview = {
      ...base,
      descriptor: { ...base.descriptor, multi_agent: { prompt_line: 'Split the work between sub-agents.', quota_heavy: true } },
    };
    rerender(<HarnessScreenShell overview={withWay} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />);
    const several = screen.getByTestId('harness-several-agents').textContent;
    expect(several).toContain('Claude Code starts sub-agents when the task asks in words');
    expect(several).toContain('With Multi-agent on, each task also says: "Split the work between sub-agents."');
    expect(several).toContain('Its own docs say this uses your plan much faster.');
    expect(screen.queryByTestId('harness-in-terminal')).toBeNull();

    // A CLI this page has no sentence for, with no way served (Hermes): it says it has none, and nothing answers here.
    const unknown: HarnessOverview = {
      ...makeDefaultOverview(),
      descriptor: {
        ...makeDefaultOverview().descriptor,
        harness_id: 'Hermes',
        display_name: 'Hermes',
        commands: [{ command: '/status', label: 'Status', description: 'Session status', cli_args_preview: '/status', args: null, output_parser: null }],
      },
    };
    rerender(<HarnessScreenShell overview={unknown} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />);
    expect(screen.getByTestId('harness-several-agents').textContent).toBe('Several agents at once Hermes cannot be asked to use several agents yet.');
    expect(screen.getByTestId('harness-answers-none').textContent).toBe("None of this CLI's commands runs without its own terminal.");
  });

  it('shows the daemon checked-version notice without disabling Run', async () => {
    const mismatchOverview: HarnessOverview = {
      ...makeAntigravityOverview(true),
      detection: {
        ...makeAntigravityOverview(true).detection,
        version: '1.6.0',
        checked_version_notice: 'agy 1.6.0 was not checked (checked with 1.5.31).',
      },
    };
    const runCommand = vi.fn<(cmd: string) => Promise<HarnessCommandReport>>().mockResolvedValue(AGY_USAGE_REPORT);
    const { rerender } = render(
      <HarnessScreenShell
        overview={mismatchOverview}
        plugin={antigravityHarnessScreenPlugin}
        runCommand={runCommand}
      />,
    );

    const notice = screen.getByTestId('harness-checked-version-mismatch');
    expect(notice.textContent).toContain('1.6.0');
    expect(notice.textContent).toContain('1.5.31');

    const runBtn = screen.getByTestId('harness-command-run-/usage');
    expect(runBtn.hasAttribute('disabled')).toBe(false);
    fireEvent.click(runBtn);
    await waitFor(() => {
      expect(screen.getByTestId('antigravity-usage-display')).toBeTruthy();
    });

    const daemonNoticeOverview: HarnessOverview = {
      ...makeDefaultOverview(),
      detection: {
        ...makeDefaultOverview().detection,
        checked_version_notice: 'Daemon checked-version notice: CLI 2.1.332 requires review',
      },
    };
    rerender(
      <HarnessScreenShell
        overview={daemonNoticeOverview}
        plugin={defaultHarnessScreenPlugin}
        runCommand={runCommand}
      />,
    );
    await waitFor(() => {
      expect(screen.getByTestId('harness-checked-version-mismatch').textContent).toContain(
        'Daemon checked-version notice: CLI 2.1.332 requires review',
      );
    });
  });

  it('shows Refresh from CLI action and empty-models guidance when descriptor.models is empty for installed vs uninstalled harnesses', async () => {
    const emptyInstalled: HarnessOverview = {
      ...makeAntigravityOverview(true),
      descriptor: {
        ...makeAntigravityOverview(true).descriptor,
        default_model: null,
        models: [],
      },
    };
    const emptyUninstalled: HarnessOverview = {
      ...makeAntigravityOverview(false),
      descriptor: {
        ...makeAntigravityOverview(false).descriptor,
        default_model: null,
        models: [],
      },
    };
    const onRefresh = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const runCommand = vi.fn<(cmd: string) => Promise<HarnessCommandReport>>();

    const { rerender } = render(
      <HarnessScreenShell
        overview={emptyInstalled}
        plugin={defaultHarnessScreenPlugin}
        runCommand={runCommand}
        onRefresh={onRefresh}
      />,
    );

    expect(screen.getByTestId('harness-models-empty').textContent).toContain(
      'Run refresh to load live models',
    );
    fireEvent.click(screen.getByTestId('harness-refresh-models'));
    await waitFor(() => {
      expect(onRefresh).toHaveBeenCalledTimes(1);
    });

    rerender(
      <HarnessScreenShell
        overview={emptyUninstalled}
        plugin={defaultHarnessScreenPlugin}
        runCommand={runCommand}
        onRefresh={onRefresh}
      />,
    );
    expect(screen.getByTestId('harness-models-empty').textContent).toContain(
      'Install agy and refresh to load live models',
    );
    expect(screen.queryByTestId('harness-refresh-models')).toBeNull();
  });
});
