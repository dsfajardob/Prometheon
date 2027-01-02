import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  DashboardQueryParams,
  DashboardResponse,
  Project,
  ProjectFlowView,
  UsageTotals,
} from '@prometheon/contracts';
import {
  createSpec002ApiClient,
  useAgentRosterStore,
  useNavigationStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type { DashboardApiClient, Spec002ApiClient, UsageApiClient } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { DashboardClientContext } from '../dashboard/dashboardLinks';
import { FlowsTab } from '../workspace/FlowsTab';
import { ProjectOverviewTab } from './ProjectOverviewTab';
import { ProjectsPage } from './ProjectsPage';

const PROJECT_ALPHA: Project = {
  id: 'prj_alpha',
  name: 'Alpha Platform',
  description: 'Primary customer web app',
  root_path: '/workspace/alpha-platform',
  asset_output_subdir: 'outputs',
  linked_folders: [
    {
      id: 'fld_alpha_root',
      path: '/workspace/alpha-platform',
      label: 'Alpha Root',
      is_primary_output: true,
      access: 'ReadWrite',
      is_writable_on_disk: true,
      git_branch: 'main',
      description: 'Primary code folder',
    },
    {
      id: 'fld_alpha_docs',
      path: '/workspace/shared-docs',
      label: 'Architecture Docs',
      is_primary_output: false,
      access: 'ReadOnly',
      is_writable_on_disk: true,
      git_branch: null,
      description: 'Reference docs',
    },
  ],
  core_instruction: '',
  created_at_utc_ms: 1_700_000_000_000,
  updated_at_utc_ms: 1_700_000_300_000,
};

const PROJECT_BETA: Project = {
  id: 'prj_beta',
  name: 'Beta Analytics',
  description: 'Data warehouse scripts',
  root_path: '/workspace/beta-analytics',
  asset_output_subdir: 'outputs',
  linked_folders: [
    {
      id: 'fld_beta_root',
      path: '/workspace/beta-analytics',
      label: 'Beta Root',
      is_primary_output: true,
      access: 'ReadWrite',
      is_writable_on_disk: true,
      git_branch: 'feat/metrics',
      description: '',
    },
  ],
  core_instruction: '',
  created_at_utc_ms: 1_700_000_000_000,
  updated_at_utc_ms: 1_700_000_200_000,
};

const PROJECT_ARCHIVED: Project = {
  id: 'prj_archived',
  name: 'Legacy Archive',
  description: 'Retired prototype',
  root_path: '/workspace/legacy-archive',
  asset_output_subdir: 'outputs',
  linked_folders: [],
  core_instruction: '',
  created_at_utc_ms: 1_690_000_000_000,
  updated_at_utc_ms: 1_690_000_100_000,
  archived_at_utc_ms: 1_695_000_000_000,
};

const AGENT_CODER: AgentProfile = {
  id: 'agt_coder',
  name: 'Rust Systems Dev',
  role: 'Systems Engineer',
  project_id: PROJECT_ALPHA.id,
  runtime: {
    runtime_kind: 'cli_harness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'High',
    system_prompt: 'Write clean Rust.',
    main_prompt: 'Implement the task.',
    tools: { read: true, edit: true, shell: true, web: false, library_item_ids: [] },
  },
  output_contract: { kind: 'code', check_command: 'cargo test' },
  budgets: { timeout_secs: 120 },
  created_at_utc_ms: 1_700_000_000_000,
  updated_at_utc_ms: 1_700_000_000_000,
};

const AGENT_REVIEWER: AgentProfile = {
  id: 'agt_reviewer',
  name: 'Security Reviewer',
  role: 'Security Lead',
  project_id: null,
  runtime: {
    runtime_kind: 'cli_harness',
    provider: 'Codex',
    model: 'gpt-5-codex',
    effort: 'Medium',
    system_prompt: 'Review diffs carefully.',
    main_prompt: 'Audit changes for security regressions.',
    tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
  },
  output_contract: { kind: 'verdict' },
  budgets: { timeout_secs: 120 },
  created_at_utc_ms: 1_700_000_000_000,
  updated_at_utc_ms: 1_700_000_000_000,
};

const FLOW_VIEW: ProjectFlowView = {
  template: {
    id: 'flw_single_agent',
    name: 'Single Agent Flow',
    summary: 'One focused worker executes a brief',
    role_slots: [
      {
        slot_key: 'worker',
        label: 'Worker',
        required_output: 'Any',
        required: true,
        description: 'Primary worker',
      },
    ],
  },
  binding: {
    project_id: PROJECT_ALPHA.id,
    flow_template_id: 'flw_single_agent',
    slot_assignments: { worker: AGENT_REVIEWER.id },
    updated_at_utc_ms: 1_700_000_000_000,
  },
  slot_readiness: [
    {
      slot_key: 'worker',
      agent_id: AGENT_REVIEWER.id,
      valid: true,
      issues: [],
    },
  ],
  ready_to_run: true,
};

const UNUSED_FLOW_VIEW: ProjectFlowView = {
  template: {
    id: 'tpl_unused_factory',
    name: 'Unused Shipped Factory',
    summary: 'Never run in this project',
    role_slots: [
      {
        slot_key: 'builder',
        label: 'Builder',
        required_output: 'Code',
        required: true,
        description: 'Builder slot',
      },
    ],
  },
  binding: {
    project_id: PROJECT_ALPHA.id,
    flow_template_id: 'tpl_unused_factory',
    slot_assignments: {},
    updated_at_utc_ms: 1_700_000_000_000,
  },
  slot_readiness: [
    {
      slot_key: 'builder',
      agent_id: null,
      valid: false,
      issues: [],
    },
  ],
  ready_to_run: false,
};

function makeSpec002Client(): Spec002ApiClient & {
  readonly deleteProjectMock: ReturnType<typeof vi.fn>;
} {
  const deleteProjectMock = vi.fn(async () => undefined);
  return {
    ...createSpec002ApiClient('http://127.0.0.1:4310'),
    listProjects: vi.fn(async () => [PROJECT_ALPHA, PROJECT_BETA, PROJECT_ARCHIVED]),
    getProject: vi.fn(async (id: string) =>
      id === PROJECT_BETA.id ? PROJECT_BETA : PROJECT_ALPHA,
    ),
    listProjectSpecs: vi.fn(async () => []),
    listProjectFlows: vi.fn(async () => [FLOW_VIEW]),
    listProjectRagStrategies: vi.fn(async () => []),
    deleteProject: deleteProjectMock,
    deleteProjectMock,
  };
}

function makeDashboardClient(): DashboardApiClient & {
  readonly queries: DashboardQueryParams[];
} {
  const queries: DashboardQueryParams[] = [];
  const money = { billed_usd: 1.4, plan_api_equivalent_usd: 6.25, unpriced_runs: 0 };
  const projectDashboard: DashboardResponse = {
    level: 'project',
    from_day: '2026-11-30',
    to_day: '2026-12-30',
    bucket: 'day',
    tokens: { current: 24_500, previous: 12_250, change_percent: 100 },
    billed_usd: { current: 1.4, previous: 0.7, change_percent: 100 },
    api_equivalent_usd: { current: 6.25, previous: 6.25, change_percent: 0 },
    sessions: { current: 3, previous: 1, change_percent: 200 },
    kpis: [],
    chart: [],
    rows: [
      {
        key: 'fld_alpha_root',
        label: 'Alpha Root',
        kind: 'folder',
        opens: 'folder',
        runs: 5,
        sessions: 2,
        input_tokens: 18_000,
        output_tokens: 6_500,
        cached_tokens: 0,
        money,
        last_run_at_utc_ms: 1_700_000_250_000,
        removed: false,
      },
    ],
    omitted: [],
    active_run_count: 1,
  };
  const agentCutDashboard: DashboardResponse = {
    ...projectDashboard,
    rows: [
      {
        key: AGENT_CODER.id,
        label: 'Rust Systems Dev',
        kind: 'cut',
        opens: null,
        runs: 4,
        sessions: 2,
        input_tokens: 15_000,
        output_tokens: 5_000,
        cached_tokens: 0,
        money,
        last_run_at_utc_ms: 1_700_000_250_000,
        removed: false,
      },
      {
        key: 'agt_historical_planner',
        label: 'Historical Planner',
        kind: 'cut',
        opens: null,
        runs: 2,
        sessions: 1,
        input_tokens: 3_000,
        output_tokens: 1_500,
        cached_tokens: 0,
        money: { billed_usd: 0, plan_api_equivalent_usd: 1.2, unpriced_runs: 0 },
        last_run_at_utc_ms: 1_700_000_180_000,
        removed: true,
      },
    ],
  };

  const flowCutDashboard: DashboardResponse = {
    ...projectDashboard,
    rows: [
      {
        key: 'flw_single_agent',
        label: 'Single Agent Flow',
        kind: 'cut',
        opens: null,
        runs: 3,
        sessions: 1,
        input_tokens: 12_000,
        output_tokens: 4_000,
        cached_tokens: 0,
        money,
        last_run_at_utc_ms: 1_700_000_260_000,
        removed: false,
      },
      {
        key: 'flw_custom_audit',
        label: 'Security Audit Flow',
        kind: 'cut',
        opens: null,
        runs: 2,
        sessions: 1,
        input_tokens: 6_000,
        output_tokens: 2_500,
        cached_tokens: 0,
        money,
        last_run_at_utc_ms: 1_700_000_200_000,
        removed: false,
      },
    ],
  };

  return {
    queries,
    dashboard: vi.fn(async (params: DashboardQueryParams) => {
      queries.push(params);
      if (params.cut === 'agent') return agentCutDashboard;
      if (params.cut === 'flow') return flowCutDashboard;
      return projectDashboard;
    }),
    dashboardCsv: vi.fn(async () => new Blob([])),
    recent: vi.fn(async () => ({
      days: 30,
      tokens: 24_500,
      sessions: 3,
      runs: 6,
      money,
    })),
    forgetProject: vi.fn(async () => undefined),
  };
}

beforeEach(() => {
  window.localStorage.clear();
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
  useAgentRosterStore.getState().reset();
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('ProjectsPage directory mode', () => {
  it('renders empty state with + New project CTA that opens the folder explorer flow', () => {
    const onAddProject = vi.fn();
    const spec002 = makeSpec002Client();

    render(
      <ProjectsPage
        spec002Client={spec002}
        onOpenSessions={vi.fn()}
        onSelectProject={vi.fn()}
        onBackToDirectory={vi.fn()}
        onAddProject={onAddProject}
        onRunSingleAgentFlow={vi.fn()}
      />,
    );

    expect(screen.getByTestId('page-projects')).toBeTruthy();
    expect(screen.getByTestId('projects-directory-empty')).toBeTruthy();

    fireEvent.click(screen.getByTestId('projects-page-new-project-button'));
    fireEvent.click(screen.getByTestId('projects-directory-empty-new-project'));
    expect(onAddProject).toHaveBeenCalledTimes(2);
  });

  it('lists projects with session/folder/Git metadata, filters via search, toggles archived, and opens a project', () => {
    const onSelectProject = vi.fn();
    const spec002 = makeSpec002Client();
    const runningSession = makeSession({
      id: 'ses_running',
      title: 'Refactor Checkout',
      project_id: PROJECT_ALPHA.id,
      status: 'Running',
      updated_at_utc_ms: 1_700_000_400_000,
    });
    const completedSession = makeSession({
      id: 'ses_done',
      title: 'Audit Permissions',
      project_id: PROJECT_ALPHA.id,
      status: 'Completed',
      updated_at_utc_ms: 1_700_000_350_000,
    });

    useProjectStore.setState({
      projects: [PROJECT_ALPHA, PROJECT_BETA, PROJECT_ARCHIVED],
      activeProjectId: null,
    });
    useSessionStore.getState().setSessions([runningSession, completedSession]);

    render(
      <ProjectsPage
        spec002Client={spec002}
        onOpenSessions={vi.fn()}
        onSelectProject={onSelectProject}
        onBackToDirectory={vi.fn()}
        onAddProject={vi.fn()}
        onRunSingleAgentFlow={vi.fn()}
      />,
    );

    expect(screen.getByTestId('projects-directory')).toBeTruthy();
    expect(screen.getByTestId('projects-directory-count').textContent).toContain('2');

    // Archived project hidden until toggled
    expect(screen.queryByTestId(`projects-directory-card-${PROJECT_ARCHIVED.id}`)).toBeNull();
    const alphaCard = screen.getByTestId(`projects-directory-card-${PROJECT_ALPHA.id}`);
    expect(alphaCard.textContent).toContain('2 sessions');
    expect(alphaCard.textContent).toContain('1 active');
    expect(alphaCard.textContent).toContain('2 folders');
    expect(alphaCard.textContent).toContain('main');
    expect(alphaCard.textContent).toContain('Refactor Checkout');

    // Show archived toggle reveals archived project
    fireEvent.click(screen.getByTestId('projects-directory-show-archived'));
    expect(screen.getByTestId(`projects-directory-card-${PROJECT_ARCHIVED.id}`)).toBeTruthy();

    // Search filters by name/path
    fireEvent.change(screen.getByTestId('projects-directory-search'), {
      target: { value: 'analytics' },
    });
    expect(screen.queryByTestId(`projects-directory-card-${PROJECT_ALPHA.id}`)).toBeNull();
    expect(screen.getByTestId(`projects-directory-card-${PROJECT_BETA.id}`)).toBeTruthy();

    // Clicking project opens it
    fireEvent.click(screen.getByTestId(`projects-directory-open-${PROJECT_BETA.id}`));
    expect(onSelectProject).toHaveBeenCalledWith(PROJECT_BETA.id);
  });
});

describe('ProjectsPage active project center panel & ProjectOverviewTab', () => {
  it('renders unified Overview tab with project metrics, usage totals, sessions, merged agents used & configured, folders, and flows', async () => {
    const dashboardClient = makeDashboardClient();
    const usageTotals: UsageTotals = {
      invocations: 6,
      tokens: {
        input_tokens: 18_000,
        output_tokens: 6_500,
        cached_tokens: 0,
      },
      input_not_reported: 0,
      output_not_reported: 0,
      cached_not_reported: 0,
      duration_ms: 125_000,
      tool_calls: 42,
      checked_outputs: 5,
      valid_outputs: 4,
      limit_hits: 0,
    };
    const usageTotalsMock = vi.fn(async () => usageTotals);
    const usageClient: UsageApiClient = {
      usageTotals: usageTotalsMock,
      sessionUsage: vi.fn(),
    };
    const onSelectTab = vi.fn();
    const onOpenSession = vi.fn();
    const onStartSession = vi.fn();

    const runningSession = makeSession({
      id: 'ses_active_1',
      title: 'Build Payments API',
      project_id: PROJECT_ALPHA.id,
      flow_id: 'flw_single_agent',
      status: 'Running',
      turns: [
        makeTurn({
          id: 'trn_1',
          agents: [
            makeExec({
              agent_id: AGENT_CODER.id,
              agent_name: AGENT_CODER.name,
              agent_role: AGENT_CODER.role,
              model_label: 'claude-sonnet-4-6',
            }),
          ],
        }),
      ],
    });
    const needsYouSession = makeSession({
      id: 'ses_needs_you',
      title: 'Approve Schema Migration',
      project_id: PROJECT_ALPHA.id,
      status: 'NeedsYou',
    });
    const completedSession = makeSession({
      id: 'ses_done_1',
      title: 'Ship Login Fix',
      project_id: PROJECT_ALPHA.id,
      status: 'Completed',
    });

    render(
      <DashboardClientContext value={dashboardClient}>
        <ProjectOverviewTab
          project={PROJECT_ALPHA}
          sessions={[completedSession, runningSession, needsYouSession]}
          agents={[AGENT_CODER, AGENT_REVIEWER]}
          harnesses={[]}
          projectFlows={[FLOW_VIEW, UNUSED_FLOW_VIEW]}
          onSelectTab={onSelectTab}
          onOpenSession={onOpenSession}
          onStartSession={onStartSession}
          usageClient={usageClient}
        />
      </DashboardClientContext>,
    );

    // 1. Live session stat tiles
    expect(screen.getByTestId('project-stat-running').textContent).toBe('1');
    expect(screen.getByTestId('project-stat-needs-you').textContent).toBe('1');
    expect(screen.getByTestId('project-stat-completed').textContent).toBe('1');
    expect(screen.getByTestId('project-stat-failed').textContent).toBe('0');

    // 2. 30-day Dashboard BigNumbers + project-scoped /api/usage?project_id= totals
    expect((await screen.findByTestId('project-usage-tokens')).textContent).toContain('24,500');
    expect(await screen.findByTestId('project-usage-duration')).toBeTruthy();
    expect(screen.getByTestId('project-usage-duration').textContent).toBe('2m');
    expect(screen.getByTestId('project-usage-tool-calls').textContent).toBe('42');
    expect(screen.getByTestId('project-usage-valid-outputs').textContent).toBe('4 / 5');
    expect(usageTotalsMock).toHaveBeenCalledWith(expect.any(Number), PROJECT_ALPHA.id);

    // 3. Sessions list sorted with live sessions and wired to open/start
    fireEvent.click(screen.getByTestId('project-overview-session-open-ses_active_1'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_active_1');
    fireEvent.click(screen.getByTestId('project-overview-new-session'));
    expect(onStartSession).toHaveBeenCalledTimes(1);

    // 4. Merged agents list includes runtime-used coder, historical cut=agent label, AND configured flow reviewer
    await waitFor(() => {
      expect(screen.getByTestId('project-overview-agent-name-agt_coder').textContent).toBe('Rust Systems Dev');
      expect(screen.getByTestId('project-overview-agent-name-agt_historical_planner').textContent).toBe('Historical Planner');
      expect(screen.getByTestId('project-overview-agent-name-agt_reviewer').textContent).toBe('Security Reviewer');
    });
    expect(screen.getByTestId('project-overview-agent-row-agt_coder').textContent).toContain('Used in runs');
    expect(screen.getByTestId('project-overview-agent-row-agt_reviewer').textContent).toContain('Configured');

    // 5. Folders & used-only Project Flows snapshots (unused shipped flow is hidden!) + tab jump actions
    expect(screen.getByTestId('project-overview-folder-fld_alpha_root').textContent).toContain('Alpha Root');
    expect(screen.getByTestId('project-overview-folder-fld_alpha_docs').textContent).toContain('ReadOnly');
    await waitFor(() => {
      expect(screen.getByTestId('project-overview-flow-flw_single_agent').textContent).toContain('Single Agent Flow');
      expect(screen.getByTestId('project-overview-flow-flw_single_agent').textContent).toContain('3 runs');
      expect(screen.getByTestId('project-overview-flow-flw_custom_audit').textContent).toContain('Security Audit Flow');
    });
    expect(screen.queryByTestId('project-overview-flow-tpl_unused_factory')).toBeNull();

    fireEvent.click(screen.getByTestId('project-overview-open-dashboard'));
    expect(onSelectTab).toHaveBeenCalledWith('dashboard');
    fireEvent.click(screen.getByTestId('project-overview-manage-agents'));
    expect(onSelectTab).toHaveBeenCalledWith('agents');
    fireEvent.click(screen.getByTestId('project-overview-manage-folders'));
    expect(onSelectTab).toHaveBeenCalledWith('folders');
    fireEvent.click(screen.getByTestId('project-overview-manage-flows'));
    expect(onSelectTab).toHaveBeenCalledWith('flows');
  });

  it('Active Project Center Panel defaults to Overview, switches projects via header switcher, creates new projects, and returns to All projects', async () => {
    const spec002 = makeSpec002Client();
    const onSelectProject = vi.fn();
    const onBackToDirectory = vi.fn();
    const onAddProject = vi.fn();
    const onOpenNewSessionModal = vi.fn();

    useProjectStore.setState({
      projects: [PROJECT_ALPHA, PROJECT_BETA],
      activeProjectId: PROJECT_ALPHA.id,
      activeTab: 'overview',
      projectFlows: [FLOW_VIEW],
    });
    useAgentRosterStore.setState({ agents: [AGENT_CODER, AGENT_REVIEWER] });

    render(
      <ProjectsPage
        spec002Client={spec002}
        onOpenSessions={vi.fn()}
        onSelectProject={onSelectProject}
        onBackToDirectory={onBackToDirectory}
        onAddProject={onAddProject}
        onRunSingleAgentFlow={vi.fn()}
        onOpenNewSessionModal={onOpenNewSessionModal}
      />,
    );

    expect(screen.getByTestId('project-workspace-view')).toBeTruthy();
    expect(await screen.findByTestId('project-overview-tab')).toBeTruthy();
    expect(screen.getByTestId('workspace-tab-overview').getAttribute('aria-selected')).toBe('true');

    // Header project switcher switches cleanly to Beta Analytics
    fireEvent.click(screen.getByTestId('project-header-switcher-trigger'));
    const switcherPanel = screen.getByTestId('project-header-switcher-panel');
    expect(switcherPanel.parentElement).toBe(document.body);
    fireEvent.click(within(switcherPanel).getByTestId(`project-header-switch-${PROJECT_BETA.id}`));
    expect(onSelectProject).toHaveBeenCalledWith(PROJECT_BETA.id);

    // Header + New project and + New session buttons work
    fireEvent.click(screen.getByTestId('project-header-new-project'));
    expect(onAddProject).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('project-header-new-session'));
    expect(onOpenNewSessionModal).toHaveBeenCalledTimes(1);

    // Back button shows "All projects" and returns to directory
    const backBtn = screen.getByTestId('back-to-projects-button');
    expect(backBtn.textContent).toContain('All projects');
    fireEvent.click(backBtn);
    expect(onBackToDirectory).toHaveBeenCalledTimes(1);
  });

  it('ProjectOverviewTab shows empty state with Open Flows button when no flows have been used yet even if shipped flows exist', () => {
    render(
      <ProjectOverviewTab
        project={PROJECT_ALPHA}
        sessions={[]}
        agents={[]}
        harnesses={[]}
        projectFlows={[FLOW_VIEW, UNUSED_FLOW_VIEW]}
        onSelectTab={vi.fn()}
      />,
    );

    expect(screen.getByTestId('project-overview-flows-empty').textContent).toContain(
      'No flows used in this project yet.',
    );
    expect(screen.queryByTestId('project-overview-flow-flw_single_agent')).toBeNull();
    expect(screen.queryByTestId('project-overview-flow-tpl_unused_factory')).toBeNull();

    fireEvent.click(screen.getByTestId('project-overview-open-flows'));
    expect(useNavigationStore.getState().activePage).toBe('flows');
  });

  it('FlowsTab prioritizes flows used in the project and collapses unused shipped flows behind a toggle', () => {
    const usedSession = makeSession({
      id: 'ses_used_flow',
      title: 'Used Flow Run',
      project_id: PROJECT_ALPHA.id,
      flow_id: 'flw_single_agent',
      status: 'Completed',
    });

    render(
      <FlowsTab
        project={PROJECT_ALPHA}
        projectFlows={[FLOW_VIEW, UNUSED_FLOW_VIEW]}
        sessions={[usedSession]}
        agents={[AGENT_REVIEWER]}
        harnesses={[]}
        specs={[]}
        onAssignSlot={vi.fn()}
        onRunSingleAgentFlow={vi.fn()}
      />,
    );

    expect(screen.getByTestId('flows-tab-used-section')).toBeTruthy();
    expect(screen.getByTestId('flows-count-badge').textContent).toBe('1');
    expect(screen.getByTestId('flow-selector-card-flw_single_agent').textContent).toContain('1 session');
    expect(screen.queryByTestId('flow-selector-card-tpl_unused_factory')).toBeNull();

    fireEvent.click(screen.getByTestId('flows-tab-show-all-toggle'));
    expect(screen.getByTestId('flows-tab-other-grid')).toBeTruthy();
    expect(screen.getByTestId('flow-selector-card-tpl_unused_factory')).toBeTruthy();
  });
});
