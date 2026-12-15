import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  BrowseDirectoryResponse,
  CreateProjectRequest,
  LinkedFolder,
  Project,
  Session,
  UpdateProjectRequest,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  useNavigationStore,
  useSessionStore,
} from '@prometheon/domain';
import { FlowWorkbench } from '../FlowWorkbench';
import { FoldersTab, ProjectHomePage } from '../workspace';
import { HomeOverviewPage } from './HomeOverviewPage';

function makeProject(overrides: Partial<Project> = {}): Project {
  const rootPath = overrides.root_path ?? '/Users/dev/calculadora';
  const primaryFolder: LinkedFolder = {
    id: 'fld_primary_01',
    path: rootPath,
    label: 'Primary',
    is_primary_output: true,
    access: 'ReadWrite',
    is_writable_on_disk: true,
    git_branch: 'main',
    description: '',
  };
  return {
    id: 'prj_01JCALCULADORA',
    name: 'calculadora',
    description: 'Scientific web calculator',
    root_path: rootPath,
    asset_output_subdir: 'outputs',
    linked_folders: [primaryFolder],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_100_000,
    ...overrides,
  };
}

function makeBrowseMock(): (
  path?: string,
  includeHidden?: boolean,
) => Promise<BrowseDirectoryResponse> {
  return vi.fn<
    (path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>
  >(async (targetPath?: string) => {
    if (targetPath === '/Users/dev/neon-studio') {
      return {
        current_path: '/Users/dev/neon-studio',
        parent_path: '/Users/dev',
        is_writable_on_disk: true,
        git_branch: 'feat/neon',
        shortcuts: [{ label: 'Home', path: '/Users/dev' }],
        entries: [],
      };
    }
    return {
      current_path: '/Users/dev',
      parent_path: '/Users',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [{ label: 'Dev', path: '/Users/dev' }],
      entries: [
        {
          name: 'neon-studio',
          path: '/Users/dev/neon-studio',
          is_writable_on_disk: true,
          git_branch: 'feat/neon',
          is_hidden: false,
        },
      ],
    };
  });
}

function makeHomeSessionsFixture(nowUtcMs: number = Date.now()): readonly Session[] {
  const t0 = nowUtcMs - 20 * 60_000;
  const min = 60_000;
  return [
    {
      id: 'ses_fixture_active',
      project_id: 'prj_01JCALCULADORA',
      flow_id: null,
      project_name: 'calculadora',
      title: 'create a simple web calculator with graphics plot feature',
      brief: 'Build a scientific calculator.',
      status: 'NeedsYou',
      yolo_enabled: false,
      delivered_round: 1,
      current_round: 2,
      delivery_policy: 'AfterEachRoundIntegration',
      commit_author_mode: 'KeepAgentName',
      active_turn_id: 'trn_review',
      linked_run_id: null,
      turns: [
        {
          id: 'trn_build',
          session_id: 'ses_fixture_active',
          order_index: 0,
          round: 1,
          title: '1 Build',
          requires: 'Brief',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Code',
            description: 'Build code',
          },
          human_gate: false,
          loop_label: null,
          status: 'Done',
          started_at_utc_ms: t0,
          ended_at_utc_ms: t0 + 10 * min,
          duration_ms: 10 * min,
          tokens: { input_tokens: 12_000, output_tokens: 3_500 },
          agents: [
            {
              agent_id: 'agt_starter_backend',
              agent_name: 'Backend Dev',
              agent_role: 'Dev',
              model_label: 'gpt-5.4',
              status: 'Done',
              duration_ms: 10 * min,
              tokens: { input_tokens: 12_000, output_tokens: 3_500 },
              cached_tokens: 1_000,
              note: null,
              consult_targets: [],
              incomplete_metrics: false,
            },
          ],
          outputs: [],
          conversation: [],
          activity: [
            {
              id: 'act_1',
              text: 'Completed build step',
              timestamp_utc_ms: t0 + 10 * min,
            },
          ],
        },
        {
          id: 'trn_review',
          session_id: 'ses_fixture_active',
          order_index: 1,
          round: 2,
          title: '2 Review',
          requires: '1 Build',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Verdict',
            description: 'Human review gate',
          },
          human_gate: true,
          loop_label: null,
          status: 'WaitingForYou',
          started_at_utc_ms: t0 + 10 * min,
          ended_at_utc_ms: null,
          duration_ms: 5 * min,
          tokens: { input_tokens: 2_000, output_tokens: 400 },
          agents: [
            {
              agent_id: 'agt_starter_qa',
              agent_name: 'QA',
              agent_role: 'Qa',
              model_label: 'claude-sonnet-4-6',
              status: 'WaitingForYou',
              duration_ms: 5 * min,
              tokens: { input_tokens: 2_000, output_tokens: 400 },
              cached_tokens: 0,
              note: null,
              consult_targets: [],
              incomplete_metrics: false,
            },
          ],
          outputs: [],
          conversation: [],
          activity: [
            {
              id: 'act_2',
              text: 'Waiting at human gate',
              timestamp_utc_ms: t0 + 15 * min,
            },
          ],
        },
      ],
      cards: [
        {
          id: 'crd_1',
          session_id: 'ses_fixture_active',
          code: 'C-1',
          title: 'Core parser',
          brief: 'Implement parser',
          column: 'Done',
          group_name: 'Core',
          tags: [],
          depends_on_codes: [],
          assigned_agent_name: 'Backend Dev',
          author_name: 'PM',
          round: 1,
          iteration: 1,
          max_iterations: 3,
          size: 'M',
          branch_name: null,
          commits_count: 1,
          passed_qa_first_try: true,
          sent_back_count: 0,
          total_tokens: 1_500,
          updated_at_utc_ms: t0 + 8 * min,
        },
        {
          id: 'crd_2',
          session_id: 'ses_fixture_active',
          code: 'C-2',
          title: 'Export contrast check',
          brief: 'Verify contrast',
          column: 'HumanReview',
          group_name: 'QA',
          tags: [],
          depends_on_codes: ['C-1'],
          assigned_agent_name: 'QA',
          author_name: 'PM',
          round: 2,
          iteration: 1,
          max_iterations: 3,
          size: 'S',
          branch_name: null,
          commits_count: 1,
          passed_qa_first_try: false,
          sent_back_count: 1,
          total_tokens: 900,
          updated_at_utc_ms: t0 + 15 * min,
        },
      ],
      timeline: [],
      assets: [],
      created_at_utc_ms: t0,
      updated_at_utc_ms: nowUtcMs,
    },
  ];
}

describe('HomeOverviewPage & FolderPickerModal Integration', () => {
  beforeEach(() => {
    useNavigationStore.getState().resetNavigation();
    useSessionStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('shows quiet one-line empty states with zero invented numbers across all four Home sections when no data exists', async () => {
    const agents = createStarterAgents();

    render(
      <HomeOverviewPage
        sessions={[]}
        agents={agents}
        projects={[]}
        onOpenNewSession={vi.fn()}
        onOpenSession={vi.fn()}
        onOpenProject={vi.fn()}
        onCreateProject={vi.fn().mockResolvedValue(null)}
        onDeleteProject={vi.fn().mockResolvedValue(true)}
      />,
    );

    expect(screen.getByTestId('home-needs-you-empty').textContent).toBe(
      'Nothing is waiting on you.',
    );
    expect(screen.queryByTestId('home-needs-you-count')).toBeNull();

    expect(screen.getByTestId('home-continue-empty').textContent).toBe(
      'No sessions yet. Start one to put an agent or a team to work.',
    );

    const last30 = screen.getByTestId('home-section-last-30-days');
    expect(screen.getByTestId('home-last-30-days-empty').textContent).toBe(
      'No activity in the last 30 days yet.',
    );
    expect(screen.queryByLabelText('30-day daily activity sparkline')).toBeNull();
    expect(last30.textContent).not.toContain('$0.00');
    expect(last30.textContent).not.toContain('API-eq');
    expect(last30.textContent).not.toContain('0 / 0');

    expect(screen.getByTestId('projects-empty-state')).toBeTruthy();
    expect(screen.queryByTestId('project-count-badge')).toBeNull();

    cleanup();

    // Fresh FlowWorkbench boot without pre-seeded sessions renders empty Home states cleanly
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    expect(screen.getByTestId('home-needs-you-empty')).toBeTruthy();
    expect(screen.getByTestId('home-continue-empty')).toBeTruthy();
    expect(screen.getByTestId('home-last-30-days-empty')).toBeTruthy();
    expect(await screen.findByTestId('projects-empty-state')).toBeTruthy();
    expect(screen.queryByTestId('nav-home-attention-count')).toBeNull();
  });

  it('renders all 4 Home sections (Needs you, Continue, The last 30 days, Projects), resolves attention, and opens sessions via Continue & turn dots', async () => {
    const sessions = makeHomeSessionsFixture();
    const agents = createStarterAgents();
    const project = makeProject();

    const onOpenSession = vi.fn<
      (sessionId: string, tab?: Session['turns'][number]['status'] extends string ? 'summary' | 'turn' | 'board' | 'plan' | 'graph' | 'usage' | 'assets' | 'timeline' | 'replay' : never) => void
    >();
    const onResolveAttention = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);

    render(
      <HomeOverviewPage
        sessions={sessions}
        agents={agents}
        projects={[project]}
        onOpenNewSession={vi.fn()}
        onOpenSession={onOpenSession}
        onResolveAttention={onResolveAttention}
        onOpenProject={vi.fn()}
        onCreateProject={vi.fn().mockResolvedValue(project)}
        onDeleteProject={vi.fn().mockResolvedValue(true)}
      />,
    );

    expect(screen.getByTestId('home-overview-page')).toBeTruthy();
    expect(screen.getByTestId('home-section-needs-you')).toBeTruthy();
    expect(screen.getByTestId('home-section-continue')).toBeTruthy();
    expect(screen.getByTestId('home-section-last-30-days')).toBeTruthy();
    expect(screen.getByTestId('home-section-projects')).toBeTruthy();

    // Legacy buttons must NOT exist on Home
    expect(screen.queryByText('Parallel Fan-Out')).toBeNull();
    expect(screen.queryByText('Bounded Loop')).toBeNull();

    // Needs you shows waiting items from starter sessions
    expect(Number(screen.getByTestId('home-needs-you-count').textContent)).toBeGreaterThan(0);

    // Clicking resolve on the first attention item triggers onResolveAttention
    const resolveButtons = screen.getAllByTestId(/^attention-resolve-/);
    expect(resolveButtons.length).toBeGreaterThan(0);
    const firstResolve = resolveButtons[0];
    if (firstResolve !== undefined) {
      fireEvent.click(firstResolve);
      await waitFor(() => {
        expect(onResolveAttention).toHaveBeenCalledTimes(1);
      });
    }

    // Continue section shows clickable turn dots and Continue button
    fireEvent.click(
      screen.getByTestId('continue-turn-dot-ses_fixture_active-trn_review'),
    );
    expect(onOpenSession).toHaveBeenCalledWith('ses_fixture_active', 'turn');

    fireEvent.click(
      screen.getByTestId('home-continue-session-ses_fixture_active'),
    );
    expect(onOpenSession).toHaveBeenCalledWith('ses_fixture_active');

    // Last 30 days displays CLI + API-eq cost and sparkline
    const last30 = screen.getByTestId('home-section-last-30-days');
    expect(last30.textContent).toContain('$0.00 CLI');
    expect(last30.textContent).toContain('API-eq');
    expect(screen.getByLabelText('30-day daily activity sparkline')).toBeTruthy();
  });

  it('opens FolderPickerModal from Home New Project form, selects a folder, and auto-fills root_path and Project Name', async () => {
    const browseMock = makeBrowseMock();
    const createdProject = makeProject({
      id: 'prj_neon',
      name: 'neon-studio',
      root_path: '/Users/dev/neon-studio',
    });
    const onCreateProject = vi
      .fn<(req: CreateProjectRequest) => Promise<Project | null>>()
      .mockResolvedValue(createdProject);

    render(
      <HomeOverviewPage
        sessions={[]}
        agents={[]}
        projects={[]}
        onOpenSession={vi.fn()}
        onOpenProject={vi.fn()}
        onCreateProject={onCreateProject}
        onDeleteProject={vi.fn().mockResolvedValue(true)}
        onBrowseDirectory={browseMock}
      />,
    );

    // Open New Project form
    fireEvent.click(screen.getByTestId('home-open-project-button'));
    expect(screen.getByTestId('new-project-form')).toBeTruthy();

    // Open FolderPickerModal via Browse...
    fireEvent.click(screen.getByTestId('browse-root-folder-button'));
    const modal = await screen.findByTestId('folder-picker-modal');

    // Navigate into neon-studio and select it
    await waitFor(() => {
      expect(within(modal).getByText('neon-studio')).toBeTruthy();
    });
    fireEvent.click(within(modal).getByTestId('folder-picker-enter-neon-studio'));
    await waitFor(() => {
      expect(browseMock).toHaveBeenCalledWith('/Users/dev/neon-studio', false);
    });
    fireEvent.click(within(modal).getByTestId('folder-picker-confirm'));

    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();

    const nameInput = screen.getByLabelText(/Project Name/i);
    const rootInput = screen.getByLabelText(/Workspace Root Folder/i);
    expect(nameInput instanceof HTMLInputElement ? nameInput.value : '').toBe(
      'neon-studio',
    );
    expect(rootInput instanceof HTMLInputElement ? rootInput.value : '').toBe(
      '/Users/dev/neon-studio',
    );
  });

  it('integrates FolderPickerModal in ProjectHomePage and FoldersTab', async () => {
    const browseMock = makeBrowseMock();
    const project = makeProject();

    function Harness(): ReactElement {
      const [currentProject, setCurrentProject] = useState<Project>(project);
      return (
        <div>
          <ProjectHomePage
            projects={[currentProject]}
            onOpenProject={vi.fn()}
            onCreateProject={vi.fn().mockResolvedValue(currentProject)}
            onDeleteProject={vi.fn().mockResolvedValue(true)}
            onBrowseDirectory={browseMock}
          />
          <FoldersTab
            project={currentProject}
            onUpdateFolders={(req: UpdateProjectRequest): Promise<Project> => {
              const updated: Project = {
                ...currentProject,
                asset_output_subdir:
                  req.asset_output_subdir ?? currentProject.asset_output_subdir,
              };
              setCurrentProject(updated);
              return Promise.resolve(updated);
            }}
            onBrowseDirectory={browseMock}
          />
        </div>
      );
    }

    render(<Harness />);

    // ProjectHomePage Browse... button opens FolderPickerModal
    fireEvent.click(screen.getByTestId('project-home-browse-folder'));
    const modal1 = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(modal1).getByText('neon-studio')).toBeTruthy();
    });
    fireEvent.click(within(modal1).getByText('neon-studio'));
    fireEvent.click(within(modal1).getByTestId('folder-picker-confirm'));
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();

    const homeRootInput = screen.getByLabelText(/Workspace Root Folder/i);
    expect(
      homeRootInput instanceof HTMLInputElement ? homeRootInput.value : '',
    ).toBe('/Users/dev/neon-studio');

    // FoldersTab Browse... button opens FolderPickerModal and fills path + label
    fireEvent.click(screen.getByTestId('link-folder-browse-button'));
    const modal2 = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(modal2).getByText('neon-studio')).toBeTruthy();
    });
    fireEvent.click(within(modal2).getByText('neon-studio'));
    fireEvent.click(within(modal2).getByTestId('folder-picker-confirm'));

    const linkPathInput = screen.getByLabelText(/Folder Path/i);
    const linkLabelInput = screen.getByLabelText(/^Label/i);
    expect(
      linkPathInput instanceof HTMLInputElement ? linkPathInput.value : '',
    ).toBe('/Users/dev/neon-studio');
    expect(
      linkLabelInput instanceof HTMLInputElement ? linkLabelInput.value : '',
    ).toBe('neon-studio');
  });

  it('wires Needs you attention pill on Home nav item, renders SessionWorkspace slot when openSession is called, and shows Starter Packs on Library without legacy template buttons', async () => {
    const fixtureSessions = makeHomeSessionsFixture();
    useSessionStore.getState().setSessions(fixtureSessions);

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        renderSessionWorkspace={(session): ReactElement => (
          <div data-testid="mock-session-workspace">{session.title}</div>
        )}
      />,
    );

    // Home nav item displays attention badge
    const attnBadge = screen.getByTestId('nav-home-attention-count');
    expect(Number(attnBadge.textContent)).toBeGreaterThan(0);

    // Clicking Continue opens renderSessionWorkspace
    fireEvent.click(
      screen.getByTestId('home-continue-session-ses_fixture_active'),
    );
    expect(screen.getByTestId('mock-session-workspace').textContent).toContain(
      'create a simple web calculator',
    );

    // Library shows built-in starter packs without Parallel Fan-Out or Bounded Loop
    fireEvent.click(screen.getByTestId('nav-item-library'));
    expect(screen.getByTestId('library-pack-single-agent')).toBeTruthy();
    expect(screen.getByTestId('library-pack-software-team')).toBeTruthy();
    expect(screen.getByTestId('library-pack-starter-agents')).toBeTruthy();
    expect(screen.queryByText('Parallel Fan-Out')).toBeNull();
    expect(screen.queryByText('Bounded Loop')).toBeNull();
  });

  it('opens the built-in 9-view SessionWorkspace and NewSessionModal directly from FlowWorkbench Home without Retrospective', async () => {
    const fixtureSessions = makeHomeSessionsFixture();
    useSessionStore.getState().setSessions(fixtureSessions);

    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);

    // Clicking Continue opens the real built-in SessionWorkspace with 9 tabs and no Retrospective
    fireEvent.click(
      screen.getByTestId('home-continue-session-ses_fixture_active'),
    );
    const tabsBar = await screen.findByTestId('session-menu-tabs');
    expect(within(tabsBar).getByTestId('session-tab-summary')).toBeTruthy();
    expect(within(tabsBar).getByTestId('session-tab-turn')).toBeTruthy();
    expect(within(tabsBar).getByTestId('session-tab-board')).toBeTruthy();
    expect(within(tabsBar).getByTestId('session-tab-plan')).toBeTruthy();
    expect(within(tabsBar).getByTestId('session-tab-graph')).toBeTruthy();
    expect(within(tabsBar).getByTestId('session-tab-usage')).toBeTruthy();
    expect(within(tabsBar).getByTestId('session-tab-assets')).toBeTruthy();
    expect(within(tabsBar).getByTestId('session-tab-timeline')).toBeTruthy();
    expect(within(tabsBar).getByTestId('session-tab-replay')).toBeTruthy();
    expect(within(tabsBar).queryByText(/Retrospective/i)).toBeNull();

    // Switching to Usage and clicking Open in the dashboard navigates to DashboardPage
    fireEvent.click(within(tabsBar).getByTestId('session-tab-usage'));
    fireEvent.click(screen.getByText('Open in the dashboard'));
    expect(screen.getByTestId('page-dashboard')).toBeTruthy();
    expect(screen.getByText('Usage by session')).toBeTruthy();
  });
});
