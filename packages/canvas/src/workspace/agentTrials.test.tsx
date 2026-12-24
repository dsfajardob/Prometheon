import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  HarnessOverview,
  Project,
  RunEvent,
  StartRunResponse,
  StartTrialRunRequest,
  TrialRunView,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  createSpec003ApiClient,
  createTrialsApiClient,
  useAgentRosterStore,
  useProjectStore,
} from '@prometheon/domain';
import type {
  RunEventHandlers,
  Spec003ApiClient,
  TrialsApiClient,
} from '@prometheon/domain';
import { AgentsTab } from './AgentsTab';

const EMPTY_CAPS: HarnessOverview['descriptor']['capabilities'] = {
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

function makeHarnesses(): readonly HarnessOverview[] {
  return [
    {
      descriptor: {
        harness_id: 'ClaudeCode',
        harness_class: 'ClaudeCodeHarness',
        display_name: 'Claude Code',
        binary_name: 'claude',
        capabilities: EMPTY_CAPS,
        commands: [],
        models: [
          {
            id: 'claude-sonnet-4-6',
            label: 'Claude Sonnet 4.6',
            efforts: ['low', 'medium', 'high'],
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

function makeAgent(id = 'agt_reviewer', name = 'Code Reviewer'): AgentProfile {
  return {
    id,
    project_id: null,
    name,
    role: 'Reviews pull requests and produces a verdict',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'medium',
      system_prompt: 'You are a strict reviewer.',
      main_prompt: '{{brief}}',
      tools: {
        read: true,
        edit: false,
        shell: false,
        web: false,
        library_item_ids: [],
      },
    },
    output_contract: { kind: 'text', expected_files: ['review.md'] },
    budgets: { timeout_secs: 300, max_turns: 5, max_consults: 0 },
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_000_000,
  };
}

function makeProject(id: string, name: string, rootPath: string): Project {
  return {
    id,
    name,
    description: '',
    root_path: rootPath,
    asset_output_subdir: 'assets',
    linked_folders: [],
    core_instruction: '',
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_000_000,
  };
}

function makeTrialView(overrides: {
  readonly runId?: string;
  readonly status: 'Queued' | 'Running' | 'Succeeded' | 'Failed' | 'Cancelled';
  readonly outputText?: string;
  readonly inputTokens?: number;
  readonly outputTokens?: number;
  readonly startedAtMs?: number;
  readonly finishedAtMs?: number | null;
  readonly outputCheck?: TrialRunView['output_check'];
}): TrialRunView {
  const runId = overrides.runId ?? 'run_trial_01';
  const inputTokens = overrides.inputTokens ?? 120;
  const outputTokens = overrides.outputTokens ?? 80;
  const outputs: TrialRunView['run']['nodes'][number]['outputs'] =
    overrides.outputText !== undefined
      ? { text: { Text: overrides.outputText } }
      : {};

  return {
    agent_id: 'agt_reviewer',
    brief: 'Audit error handling',
    run: {
      summary: {
        run_id: runId,
        flow_id: 'trial_agt_reviewer',
        status: overrides.status,
        started_at_ms: overrides.startedAtMs ?? 1_000,
        finished_at_ms: overrides.finishedAtMs ?? null,
        total_tokens: {
          input_tokens: inputTokens,
          output_tokens: outputTokens,
        },
      },
      nodes: [
        {
          node_id: 'trial_agent',
          status:
            overrides.status === 'Succeeded'
              ? 'Succeeded'
              : overrides.status === 'Failed'
                ? 'Failed'
                : 'Running',
          iteration: 1,
          token_usage: {
            input_tokens: inputTokens,
            output_tokens: outputTokens,
          },
          quota_status: 'Healthy',
          break_reason: null,
          outputs,
          log_asset: null,
          error: null,
        },
      ],
    },
    output_check: overrides.outputCheck ?? null,
  };
}

describe('Agent Trials — TestAgentDialog, TrialRunPanel & trialsApiClient (1440x900)', () => {
  beforeEach(() => {
    useProjectStore.getState().reset();
    useAgentRosterStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    useProjectStore.getState().reset();
    useAgentRosterStore.getState().reset();
  });

  it('runs against the 1440x900 desktop viewport baseline', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
  });

  it('createTrialsApiClient parses 202/200 responses and maps 404/422 into Spec002ApiError', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch');

    // 1. 202 POST /api/agents/{id}/test
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          run_id: 'run_abc',
          flow_id: 'trial_agt_reviewer',
          status: 'Queued',
        }),
        { status: 202 },
      ),
    );
    const client = createTrialsApiClient('http://127.0.0.1:4310/');
    const started = await client.startAgentTrial('agt_reviewer', {
      workspace_root: '/workspace/demo',
      brief: 'Say hello',
    });
    expect(started).toEqual({
      run_id: 'run_abc',
      flow_id: 'trial_agt_reviewer',
      status: 'Queued',
    });

    // 2. 200 GET /api/agents/{id}/trials?workspace_root=...
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify([
          {
            run_id: 'run_abc',
            agent_id: 'agt_reviewer',
            status: 'Succeeded',
            started_at_ms: 1000,
            finished_at_ms: 3500,
            passed: true,
          },
          { run_id: 'run_rv', agent_id: 'agt_reviewer', status: 'Running', started_at_ms: 4000, review: 'rv1' },
          {
            run_id: 'run_lab', agent_id: 'agt_reviewer', status: 'Queued', started_at_ms: 5000,
            lab: { experiment_id: 'exp1', case_id: 'c1', arm: { kind: 'variant', variant_id: 'v1' } },
          },
        ]),
        { status: 200 },
      ),
    );
    const history = await client.listAgentTrials('agt_reviewer', '/workspace/demo');
    expect(history).toHaveLength(3);
    expect(history[0]?.passed).toBe(true);
    // A run a Coach review or the lab started is marked, not shown as one started by hand.
    expect(history.map((t) => [t.review ?? null, t.lab?.arm ?? null])).toEqual([
      [null, null], ['rv1', null], [null, { kind: 'variant', variant_id: 'v1' }],
    ]);

    // 3. 404 Not Found -> Spec002ApiError(404)
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          status: 404,
          detail: "Agent 'agt_missing' not found",
          fields: [],
        }),
        { status: 404 },
      ),
    );
    await expect(
      client.startAgentTrial('agt_missing', {
        workspace_root: '/workspace/demo',
        brief: 'Test',
      }),
    ).rejects.toMatchObject({
      name: 'Spec002ApiError',
      status: 404,
      detail: "Agent 'agt_missing' not found",
    });

    // 4. 422 Unprocessable -> Spec002ApiError(422) with fields
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          status: 422,
          detail: "CLI provider 'ClaudeCode' is not installed",
          fields: [
            {
              field: 'runtime.provider',
              code: 'provider_not_installed',
              message: "CLI provider 'ClaudeCode' is not installed",
            },
          ],
        }),
        { status: 422 },
      ),
    );
    await expect(
      client.startAgentTrial('agt_reviewer', {
        workspace_root: '/workspace/demo',
        brief: 'Test',
      }),
    ).rejects.toMatchObject({
      name: 'Spec002ApiError',
      status: 422,
      fields: [
        {
          field: 'runtime.provider',
          code: 'provider_not_installed',
        },
      ],
    });
  });

  it('enforces HC8 workspace folder selection (global vs open project + FolderPickerModal) and maps 404 & 422 errors in TestAgentDialog', async () => {
    const agent = makeAgent();
    useProjectStore.setState({
      projects: [makeProject('prj_alpha', 'Alpha Repo', '/workspace/alpha')],
    });

    const startAgentTrial = vi.fn<
      (id: string, req: StartTrialRunRequest) => Promise<StartRunResponse>
    >();
    const trialsClient: TrialsApiClient = {
      startAgentTrial,
      getTrialRun: vi.fn(),
      listAgentTrials: vi.fn(),
    };

    const browseResp: BrowseDirectoryResponse = {
      current_path: '/workspace/browsed',
      parent_path: '/workspace',
      is_writable_on_disk: true,
      git_branch: 'main',
      shortcuts: [],
      entries: [],
    };
    const browseDirectory = vi
      .fn<(path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>>()
      .mockResolvedValue(browseResp);
    const checkResp: CheckDirectoryResponse = {
      canonical_path: '/workspace/browsed',
      is_writable_on_disk: true,
      git_branch: 'main',
    };
    const spec003Client: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      browseDirectory,
      checkDirectory: vi
        .fn<(path: string) => Promise<CheckDirectoryResponse>>()
        .mockResolvedValue(checkResp),
      createDirectory: vi.fn().mockResolvedValue(browseResp),
    };

    // Global library (projectId === null): starts with empty workspace, Run trial button disabled (HC8)
    const { unmount } = render(
      <AgentsTab
        projectId={null}
        agents={[agent]}
        harnesses={makeHarnesses()}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        trialsClient={trialsClient}
        spec003Client={spec003Client}
      />,
    );

    fireEvent.click(screen.getByTestId(`agent-actions-menu-${agent.id}`));
    fireEvent.click(screen.getByTestId(`agent-test-${agent.id}`));

    expect(screen.getByTestId('test-agent-dialog')).toBeDefined();
    const submitBtn = screen.getByTestId('test-agent-submit');
    expect(submitBtn.hasAttribute('disabled')).toBe(true);

    // Browse via FolderPickerModal -> populates workspace_root and enables Run trial
    fireEvent.click(screen.getByTestId('test-agent-browse-folder'));
    const confirmBtn = await screen.findByTestId('folder-picker-confirm');
    await waitFor(() => {
      expect(confirmBtn.hasAttribute('disabled')).toBe(false);
    });
    fireEvent.click(confirmBtn);

    await waitFor(() => {
      expect(screen.getByTestId('test-agent-workspace-path').textContent).toBe(
        '/workspace/browsed',
      );
    });
    expect(submitBtn.hasAttribute('disabled')).toBe(false);

    // Empty brief triggers inline required brief error without calling API
    fireEvent.click(submitBtn);
    expect(screen.getByTestId('test-agent-brief-error').textContent).toContain(
      'Provide a non-empty trial brief',
    );
    expect(startAgentTrial).not.toHaveBeenCalled();

    // Enter brief -> 404 Spec002ApiError displays banner error
    startAgentTrial.mockRejectedValueOnce(
      new Spec002ApiError(404, "Agent 'agt_reviewer' not found", []),
    );
    fireEvent.change(screen.getByTestId('test-agent-brief-input'), {
      target: { value: 'Check error paths' },
    });
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(screen.getByTestId('test-agent-error-banner').textContent).toContain(
        "Agent 'agt_reviewer' not found",
      );
    });

    // 422 Spec002ApiError with workspace_root field error + runtime.provider banner error
    startAgentTrial.mockRejectedValueOnce(
      new Spec002ApiError(422, 'Validation failed', [
        {
          field: 'workspace_root',
          code: 'invalid_directory',
          message: 'Workspace folder is not writable',
        },
        {
          field: 'runtime.provider',
          code: 'provider_not_installed',
          message: "CLI provider 'ClaudeCode' is not installed",
        },
      ]),
    );
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(
        screen.getByTestId('test-agent-workspace-error').textContent,
      ).toContain('Workspace folder is not writable');
      expect(
        screen.getByTestId('test-agent-error-banner').textContent,
      ).toContain("CLI provider 'ClaudeCode' is not installed");
    });

    unmount();

    // Open project mode (projectId === 'prj_alpha'): preselects project root_path & works from InsideAgentEditor Test button
    render(
      <AgentsTab
        projectId="prj_alpha"
        agents={[agent]}
        harnesses={makeHarnesses()}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        trialsClient={trialsClient}
      />,
    );

    fireEvent.click(screen.getByTestId(`agent-edit-${agent.id}`));
    fireEvent.click(screen.getByTestId('agent-editor-test-btn'));

    expect(screen.getByTestId('test-agent-workspace-path').textContent).toBe(
      '/workspace/alpha',
    );
  });

  it('refetches TrialRunView on WebSocket events (Running -> Succeeded), displays Contract met / Contract not met findings, and switches to lazy XtermLogViewer tab', async () => {
    const agent = makeAgent();
    useProjectStore.setState({
      projects: [makeProject('prj_alpha', 'Alpha Repo', '/workspace/alpha')],
    });

    let wsHandlers: RunEventHandlers | null = null;
    let currentView: TrialRunView = makeTrialView({
      runId: 'run_live_1',
      status: 'Running',
      inputTokens: 40,
      outputTokens: 10,
      startedAtMs: 10_000,
      finishedAtMs: null,
      outputCheck: null,
    });

    const getTrialRun = vi.fn(async () => currentView);
    const trialsClient: TrialsApiClient = {
      startAgentTrial: vi.fn().mockResolvedValue({
        run_id: 'run_live_1',
        flow_id: 'trial_agt_reviewer',
        status: 'Queued',
      }),
      getTrialRun,
      listAgentTrials: vi.fn().mockResolvedValue([]),
      subscribeTrialEvents: vi.fn((_runId: string, handlers: RunEventHandlers) => {
        wsHandlers = handlers;
        return (): void => {
          wsHandlers = null;
        };
      }),
    };

    render(
      <AgentsTab
        projectId="prj_alpha"
        agents={[agent]}
        harnesses={makeHarnesses()}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        trialsClient={trialsClient}
      />,
    );

    // Start trial from AgentCard action menu
    fireEvent.click(screen.getByTestId(`agent-actions-menu-${agent.id}`));
    fireEvent.click(screen.getByTestId(`agent-test-${agent.id}`));
    fireEvent.change(screen.getByTestId('test-agent-brief-input'), {
      target: { value: 'Audit error handling' },
    });
    fireEvent.click(screen.getByTestId('test-agent-submit'));

    // Drawer opens and loads initial Running TrialRunView
    await waitFor(() => {
      expect(screen.getByTestId('trial-run-drawer')).toBeDefined();
      expect(screen.getByTestId('trial-run-status-badge').textContent).toContain(
        'Running',
      );
    });
    expect(getTrialRun).toHaveBeenCalledTimes(1);

    // Stream log chunk + terminal RunStateChanged via WebSocket -> triggers GET /api/trials/{run_id} refetch
    currentView = makeTrialView({
      runId: 'run_live_1',
      status: 'Succeeded',
      outputText: 'All error paths verified cleanly.',
      inputTokens: 320,
      outputTokens: 180,
      startedAtMs: 10_000,
      finishedAtMs: 12_400,
      outputCheck: { findings: [] },
    });

    const emitEvent = (event: RunEvent): void => {
      wsHandlers?.onEvent(event, 1);
    };

    act(() => {
      emitEvent({
        NodeLogChunk: {
          run_id: 'run_live_1',
          node_id: 'trial_agent',
          stream: 'Stdout',
          text: 'claude: inspecting crates/flow-daemon...',
          timestamp_unix_ms: 11_000,
        },
      });
      emitEvent({
        RunStateChanged: {
          run_id: 'run_live_1',
          status: 'Succeeded',
          timestamp_unix_ms: 12_400,
          error: null,
        },
      });
    });

    await waitFor(() => {
      expect(getTrialRun).toHaveBeenCalledTimes(2);
      expect(screen.getByTestId('trial-run-status-badge').textContent).toContain(
        'Succeeded',
      );
      expect(screen.getByTestId('output-renderer-text').textContent).toContain(
        'All error paths verified cleanly.',
      );
    });

    // Contract met + tokens (320 + 180 = 500) + duration (2.4s)
    expect(screen.getByTestId('trial-contract-status').textContent).toBe(
      'Contract met',
    );
    expect(screen.getByTestId('trial-token-chip').textContent).toContain(
      '500 tok',
    );
    expect(screen.getByTestId('trial-duration').textContent).toBe('2.4s');

    // Switch to Raw log tab -> mounts lazy XtermLogViewer with streamed log line
    fireEvent.click(screen.getByTestId('trial-tab-logs'));
    await waitFor(() => {
      expect(screen.getByTestId('trial-xterm-logs').textContent).toContain(
        'claude: inspecting crates/flow-daemon...',
      );
    });

    // Switch back to Output tab and verify Contract not met findings when another event updates output_check
    fireEvent.click(screen.getByTestId('trial-tab-output'));
    currentView = makeTrialView({
      runId: 'run_live_1',
      status: 'Failed',
      outputText: 'Incomplete draft',
      inputTokens: 320,
      outputTokens: 180,
      startedAtMs: 10_000,
      finishedAtMs: 13_000,
      outputCheck: {
        findings: [
          {
            severity: 'error',
            message: 'Expected file was not created',
            path: 'review.md',
          },
        ],
      },
    });

    act(() => {
      emitEvent({
        RunStateChanged: {
          run_id: 'run_live_1',
          status: 'Failed',
          timestamp_unix_ms: 13_000,
          error: 'Output contract check failed',
        },
      });
    });

    await waitFor(() => {
      expect(screen.getByTestId('trial-run-status-badge').textContent).toContain(
        'Failed',
      );
      expect(screen.getByTestId('trial-contract-status').textContent).toContain(
        'Contract not met: Expected file was not created (review.md)',
      );
    });
  });
});
