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
  ReportMeter,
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
import { antigravityHarnessScreenPlugin, defaultHarnessScreenPlugin } from '../registry';
import { DefaultHarnessCommandDisplay, formatResetTime } from './DefaultHarnessScreen';
import { HarnessScreenShell } from './HarnessScreenShell';

// Exact lines from tests/fixtures/command-output/agy-usage.txt
const AGY_USAGE_LINES: readonly string[] = [
  'Gemini Models\tWeekly Limit Remaining\t49%\t2026-12-20T01:32:29Z',
  'Gemini Models\tFive Hour Limit Remaining\t73%\t2026-12-15T12:13:53Z',
  'Claude and GPT models\tWeekly Limit Remaining\t100%\t',
  'Claude and GPT models\tFive Hour Limit Remaining\t100%\t',
];

function buildUsageReport(lines: readonly string[]): HarnessCommandReport {
  const meters: ReportMeter[] = lines.map((line) => {
    const [group = '', rawWindow = '', rawPct = '0%', rawReset = ''] = line.split('\t');
    const remaining = Number.parseInt(rawPct.replace('%', ''), 10);
    const used = 100 - remaining;
    return {
      label: `${group.trim()} · ${rawWindow.replace(/\s+Remaining$/i, '').trim()}`,
      used_percent: used,
      resets_at_utc_ms: rawReset.trim().length > 0 ? Date.parse(rawReset.trim()) : null,
      note: `${String(remaining)}% remaining`,
      tone: used >= 95 ? 'critical' : used >= 85 ? 'warning' : 'good',
    };
  });
  return {
    harness_id: 'Antigravity',
    command: '/usage',
    invoked: 'agy usage',
    exit_code: 0,
    timed_out: false,
    executed_at_utc_ms: 1_797_300_000_000,
    sections: [{ kind: 'meters', title: 'Usage', meters }],
    raw: lines.join('\n'),
  };
}

const BASE_CAPS: HarnessCapabilities = {
  structured_stream: true, system_prompt: true, resume: false, fork: false,
  reasoning_stream: false, mcp: false, sub_agents: false, plan_windows: true,
  list_models: false, asset_generation: false,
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
    useAgentRosterStore.setState({ agents: [], providers: [], loadingAgents: false, loadingProviders: false, errorMessage: null, fieldErrors: {} });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('renders the shell for installed and not-installed harnesses with models and all capabilities at 1440x900', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const runCommand = vi.fn<(command: string) => Promise<HarnessCommandReport>>();
    const { rerender } = render(
      <HarnessScreenShell overview={makeAntigravityOverview(true)} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />,
    );

    expect(screen.getByTestId('harness-screen-title').textContent).toBe('Antigravity');
    expect(screen.getByTestId('harness-install-state').textContent).toContain('Installed');
    expect(screen.getByTestId('harness-binary-name').textContent).toBe('agy');
    expect(screen.getByTestId('harness-detected-version').textContent).toBe('1.5.31');
    expect(screen.getByTestId('harness-checked-versions').textContent).toContain('1.5.31');
    expect(screen.getByTestId('harness-model-default-gemini-4-carbon').textContent).toBe('Default');
    expect(screen.getByTestId('harness-model-gemini-4-carbon').textContent).toContain('high (default)');
    expect(screen.getByTestId('harness-capability-structured_stream').textContent).toContain('available');
    expect(screen.getByTestId('harness-capability-fork').textContent).toContain('not available');
    expect(screen.getByTestId('harness-capability-asset_generation').textContent).toContain('not available');

    rerender(<HarnessScreenShell overview={makeAntigravityOverview(false)} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />);
    await waitFor(() => {
      expect(screen.getByTestId('harness-install-state').textContent).toContain('Not installed');
    });
    expect(screen.queryByTestId('harness-detected-version')).toBeNull();
    expect(screen.getByTestId('harness-install-hint').textContent).toContain('Install the agy CLI');
  });

  it('renders non-runnable commands without a Run button, executes runnable commands, surfaces daemon errors, and renders default display outcomes', async () => {
    const overview = makeDefaultOverview();
    const okReport: HarnessCommandReport = {
      harness_id: 'ClaudeCode', command: '/check', invoked: 'claude check', exit_code: 0, timed_out: false, executed_at_utc_ms: 1_797_300_000_000,
      sections: [{ kind: 'facts', title: 'Environment', items: [{ label: 'Config', value: 'Valid', tone: 'good' }] }],
      raw: 'ok',
    };
    const runCommand = vi
      .fn<(command: string) => Promise<HarnessCommandReport>>()
      .mockResolvedValueOnce(okReport)
      .mockRejectedValueOnce(new Spec002ApiError(422, "Claude Code ('claude') is not installed on this host"));

    render(<HarnessScreenShell overview={overview} plugin={defaultHarnessScreenPlugin} runCommand={runCommand} />);

    const statusRow = screen.getByTestId('harness-command-/status');
    expect(statusRow.textContent).toContain('Inspect active session status');
    expect(statusRow.textContent).toContain('Interactive session only');
    expect(within(statusRow).queryByRole('button')).toBeNull();

    fireEvent.click(screen.getByTestId('harness-command-run-/check'));
    await waitFor(() => {
      expect(screen.getByTestId('default-harness-command-display').textContent).toContain('Valid');
    });
    expect(runCommand).toHaveBeenCalledWith('/check');
    expect(screen.getByTestId('harness-command-outcome').textContent).toContain('Exit code 0');

    fireEvent.click(screen.getByTestId('harness-command-run-/check'));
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

  it('renders Antigravity usage meters from agy-usage.txt grouped by family with locale reset times and low-remaining warning fill', async () => {
    const runCommand = vi
      .fn<(command: string) => Promise<HarnessCommandReport>>()
      .mockResolvedValueOnce(buildUsageReport(AGY_USAGE_LINES))
      .mockResolvedValueOnce(
        buildUsageReport([
          'Gemini Models\tWeekly Limit Remaining\t15%\t2026-12-20T01:32:29Z',
          'Gemini Models\tFive Hour Limit Remaining\t80%\t2026-12-15T12:13:53Z',
        ]),
      );

    render(<HarnessScreenShell overview={makeAntigravityOverview(true)} plugin={antigravityHarnessScreenPlugin} runCommand={runCommand} />);
    await waitFor(() => { expect(screen.getByTestId('antigravity-harness-screen')).toBeTruthy(); });

    fireEvent.click(screen.getByTestId('harness-command-run-/usage'));
    await waitFor(() => { expect(screen.getByTestId('antigravity-usage-display')).toBeTruthy(); });

    const groups = screen.getAllByTestId('usage-family-group');
    expect(groups).toHaveLength(2);
    expect(groups[0]?.textContent).toContain('Gemini Models');
    expect(groups[0]?.textContent).toContain('49% remaining');
    expect(groups[0]?.textContent).toContain('73% remaining');
    expect(groups[0]?.textContent).toContain(formatResetTime(Date.parse('2026-12-20T01:32:29Z')));
    expect(groups[1]?.textContent).toContain('Claude and GPT models');
    expect(groups[1]?.textContent).toContain('100% remaining');

    fireEvent.click(screen.getByTestId('harness-command-run-/usage'));
    await waitFor(() => {
      expect(screen.getByTestId('antigravity-usage-display').textContent).toContain('15% remaining');
    });
    const fills = screen.getAllByTestId('usage-meter-fill');
    expect(fills[0]?.className).toContain('bg-status-warning');
    expect(fills[1]?.className).toContain('bg-status-success');
  });

  it('opens Antigravity and default harness screens from the Agents strip buttons and returns to Agents', async () => {
    const overviews: HarnessOverview[] = [makeAntigravityOverview(true), makeDefaultOverview()];
    const runHarnessCommandMock = vi
      .fn<(harnessId: HarnessId, req: RunHarnessCommandRequest) => Promise<HarnessCommandReport>>()
      .mockResolvedValue(buildUsageReport(AGY_USAGE_LINES));
    const harnessClient: HarnessConfigApiClient = {
      listHarnesses: (): Promise<HarnessOverview[]> => Promise.resolve(overviews),
      seedDefaultAgents: (): Promise<AgentProfile[]> => Promise.resolve([]),
      getAgentConfigFile: (agentId: AgentId): Promise<AgentConfigFileDocument> =>
        Promise.resolve({ agent_id: agentId, backing_kind: 'ConfigFile', harness_class: 'AntigravityHarness', file_path: null, config: null, raw_json: '{}' }),
      runHarnessCommand: runHarnessCommandMock,
      listFlowGraphTemplates: (): Promise<FlowGraph[]> => Promise.resolve([]),
    };

    render(
      <WorkspacePages
        activePage="agents"
        activeProject={undefined}
        savedFlows={[]}
        spec002Client={createSpec002ApiClient('http://127.0.0.1:1')}
        harnessClient={harnessClient}
        onOpenFlows={vi.fn()}
        onOpenWatch={vi.fn()}
        onSelectFlow={vi.fn()}
        onSelectWorkspaceProject={vi.fn()}
        onRunSingleAgentFlow={vi.fn()}
      />,
    );

    fireEvent.click(await screen.findByRole('button', { name: /Open Antigravity harness/i }));
    await waitFor(() => { expect(screen.getByTestId('antigravity-harness-screen')).toBeTruthy(); });
    fireEvent.click(screen.getByTestId('harness-command-run-/usage'));
    await waitFor(() => { expect(screen.getByTestId('antigravity-usage-display')).toBeTruthy(); });
    expect(runHarnessCommandMock).toHaveBeenCalledWith('Antigravity', { command: '/usage' });

    fireEvent.click(screen.getByTestId('harness-back-to-agents'));
    fireEvent.click(await screen.findByRole('button', { name: /Open Claude Code harness/i }));
    await waitFor(() => { expect(screen.getByTestId('harness-screen-title').textContent).toBe('Claude Code'); });
    expect(screen.queryByTestId('antigravity-harness-screen')).toBeNull();
  });
});
