import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  act,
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
  AttentionItem,
  BrowseDirectoryResponse,
  CreateProjectRequest,
  FlowGraph,
  FlowNode,
  LinkedFolder,
  OpenGate,
  Project,
  Session,
  UpdateProjectRequest,
} from '@prometheon/contracts';
import {
  createEventStreamClient,
  createFlowApiClient,
  createSpec003ApiClient,
  createBlankTurnAwareFlow,
  createStarterAgents,
  useNavigationStore,
  useAttentionStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type { AttentionFrame, AttentionRow, DashboardApiClient, EventStreamClient, EventStreamListener, Spec003ApiClient } from '@prometheon/domain';
import type {
  ActivityCalendarResponse, ActivityDay, ActivityDayDetail, FlowSummary, HomeStripResponse, MoneyBreakdown, RecentConsumptionSummary,
} from '@prometheon/contracts';
import { DashboardClientContext } from '../dashboard/dashboardLinks';
import { ActivityCalendarSection } from './ActivityCalendarSection';
import {
  makeCard,
  makeExec,
  makeSession,
  makeTurn,
} from '@prometheon/domain/testing';
import { FlowWorkbench } from '../FlowWorkbench';
import { FlowsTab, FoldersTab, ProjectHomePage } from '../workspace';
import { SessionWorkspace } from '../session/SessionWorkspace';
import { HomeOverviewPage } from './HomeOverviewPage';
import { FlowRunFacts } from '../flows/FlowsOverviewPage';
import { SessionTurnLine } from '../session/SessionTurnLine';
import { AgentAvatarStack, RunningNowSection } from './RunningNowSection';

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

/** What the daemon lists for `makeHomeSessionsFixture`: its waiting review turn and its card in Human review. */
function seedDaemonRows(nowUtcMs: number = Date.now()): readonly AttentionRow[] {
  const base = { session_id: 'ses_fixture_active', session_title: 'create a simple web calculator with graphics plot feature', project_id: 'prj_01JCALCULADORA', project_name: 'calculadora' };
  const items: AttentionRow[] = [
    { ...base, id: 'att_turn_trn_review', kind: 'HumanReviewGate', turn_id: 'trn_review', sentence: "Turn '2 Review' requires human review", action_label: 'Review', waiting_since_utc_ms: nowUtcMs },
    { ...base, id: 'att_card_review_crd_2', kind: 'HumanReviewGate', card_id: 'crd_2', card_code: 'C-2', sentence: "Card C-2 is ready for human review", action_label: 'Review', waiting_since_utc_ms: nowUtcMs - 1 },
  ];
  useAttentionStore.setState({ items, loaded: true });
  return items;
}

function makeHomeSessionsFixture(nowUtcMs: number = Date.now()): readonly Session[] {
  const t0 = nowUtcMs - 20 * 60_000;
  const min = 60_000;
  return [
    makeSession({
      id: 'ses_fixture_active',
      project_id: 'prj_01JCALCULADORA',
      project_name: 'calculadora',
      title: 'create a simple web calculator with graphics plot feature',
      status: 'NeedsYou',
      delivered_round: 1,
      current_round: 2,
      active_turn_id: 'trn_review',
      turns: [
        makeTurn({
          id: 'trn_build',
          session_id: 'ses_fixture_active',
          order_index: 0,
          round: 1,
          title: '1 Build',
          started_at_utc_ms: t0,
          ended_at_utc_ms: t0 + 10 * min,
          duration_ms: 10 * min,
          tokens: { input_tokens: 12_000, output_tokens: 3_500 },
          agents: [
            makeExec({
              agent_id: 'agt_starter_backend',
              agent_name: 'Backend Dev',
              duration_ms: 10 * min,
              tokens: { input_tokens: 12_000, output_tokens: 3_500 },
            }),
          ],
        }),
        makeTurn({
          id: 'trn_review',
          session_id: 'ses_fixture_active',
          order_index: 1,
          round: 2,
          title: '2 Review',
          human_gate: true,
          status: 'WaitingForYou',
          started_at_utc_ms: t0 + 10 * min,
          duration_ms: 5 * min,
          tokens: { input_tokens: 2_000, output_tokens: 400 },
          agents: [
            makeExec({
              agent_id: 'agt_starter_qa',
              agent_name: 'QA',
              agent_role: 'Qa',
              status: 'WaitingForYou',
              duration_ms: 5 * min,
              tokens: { input_tokens: 2_000, output_tokens: 400 },
            }),
          ],
        }),
      ],
      cards: [
        makeCard({
          id: 'crd_1',
          session_id: 'ses_fixture_active',
          code: 'C-1',
          column: 'Done',
          updated_at_utc_ms: t0 + 8 * min,
        }),
        makeCard({
          id: 'crd_2',
          session_id: 'ses_fixture_active',
          code: 'C-2',
          column: 'HumanReview',
          round: 2,
          updated_at_utc_ms: t0 + 15 * min,
        }),
      ],
      created_at_utc_ms: t0,
      updated_at_utc_ms: nowUtcMs,
    }),
  ];
}

describe('HomeOverviewPage & FolderPickerModal Integration', () => {
  beforeEach(() => {
    useNavigationStore.getState().resetNavigation();
    useSessionStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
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
      'Nothing needs you.',
    );
    expect(screen.queryByTestId('home-needs-you-count')).toBeNull();

    // An empty section is left out; Projects keeps its add action.
    expect(screen.queryByTestId('home-section-continue')).toBeNull();
    expect(screen.queryByTestId('home-section-running-now')).toBeNull();
    expect(screen.getByTestId('home-open-project-button')).toBeTruthy();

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

    // Fresh FlowWorkbench boot without pre-seeded sessions renders empty Home states cleanly;
    // with a daemon it cannot read, the last 30 days say nothing rather than guess.
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    expect(screen.getByTestId('home-needs-you-empty')).toBeTruthy();
    expect(screen.queryByTestId('home-section-continue')).toBeNull();
    expect(screen.queryByTestId('home-recent-consumption')).toBeNull();
    expect(screen.getByTestId('home-section-last-30-days').textContent).not.toMatch(/not priced|not reported|0 \/ 0|0 of 0/);
    expect(await screen.findByTestId('projects-empty-state')).toBeTruthy();
    expect(screen.queryByTestId('nav-home-attention-count')).toBeNull();
  });

  it('shows calm fixed wording with the raw error only in title when the daemon is unreachable', async () => {
    useSessionStore.getState().reset();
    try {
      const failingClient = {
        ...createSpec003ApiClient('http://127.0.0.1:4310'),
        listSessions: vi
          .fn<() => Promise<Session[]>>()
          .mockRejectedValue(new TypeError('Failed to fetch')),
      };
      await useSessionStore.getState().loadSessions(failingClient);

      render(
        <HomeOverviewPage
          sessions={[]}
          agents={[]}
          projects={[]}
          onOpenSession={vi.fn()}
          onOpenProject={vi.fn()}
          onCreateProject={vi.fn().mockResolvedValue(null)}
          onDeleteProject={vi.fn().mockResolvedValue(true)}
        />,
      );

      const errorLine = screen.getByTestId('home-continue-error');
      expect(errorLine.textContent).toBe(
        "Can't reach the daemon. Your sessions will show here when it's back.",
      );
      expect(errorLine.getAttribute('title')).toBe('Failed to fetch');
      expect(errorLine.textContent).not.toContain('Failed to fetch');
      expect(screen.queryByTestId('home-continue-empty')).toBeNull();
      expect(
        screen.getByTestId('home-section-continue').textContent,
      ).not.toContain('No sessions yet');

      act(() => {
        useSessionStore.setState({ errorMessage: null });
      });

      expect(screen.queryByTestId('home-continue-error')).toBeNull();
      expect(screen.queryByTestId('home-section-continue')).toBeNull();
    } finally {
      useSessionStore.getState().reset();
    }
  });

  it('renders all 4 Home sections (Needs you, Continue, The last 30 days, Projects), opens a review without a gate where it waits, and opens sessions via Continue & turn dots', () => {
    const sessions = makeHomeSessionsFixture();
    const agents = createStarterAgents();
    const project = makeProject();

    const onOpenSession = vi.fn<
      (sessionId: string, tab?: Session['turns'][number]['status'] extends string ? 'summary' | 'turn' | 'board' | 'plan' | 'graph' | 'usage' | 'assets' | 'timeline' | 'replay' : never) => void
    >();
    const onResolveAttention = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    seedDaemonRows();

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

    // A review asked without a gate opens at its turn, a card in review on the Board: nothing is decided from here.
    fireEvent.click(screen.getByTestId('attention-open-session-att_turn_trn_review'));
    expect(onOpenSession).toHaveBeenLastCalledWith('ses_fixture_active', 'turn');
    fireEvent.click(screen.getByTestId('attention-open-session-att_card_review_crd_2'));
    expect(onOpenSession).toHaveBeenLastCalledWith('ses_fixture_active', 'board');
    expect(onResolveAttention).not.toHaveBeenCalled();
    onOpenSession.mockClear();

    // Continue section shows clickable turn dots and Continue button
    fireEvent.click(
      screen.getByTestId('continue-turn-dot-ses_fixture_active-trn_review'),
    );
    expect(onOpenSession).toHaveBeenCalledWith('ses_fixture_active', 'turn');

    fireEvent.click(
      screen.getByTestId('home-continue-session-ses_fixture_active'),
    );
    expect(onOpenSession).toHaveBeenCalledWith('ses_fixture_active');

    // Last 30 days: one quiet line of what was measured (money nobody priced is not drawn, never $0); no sparkline.
    const last30 = screen.getByTestId('home-section-last-30-days');
    expect(screen.queryByTestId('recent-billed')).toBeNull();
    expect(last30.textContent).not.toMatch(/not priced|API-equivalent|0 of 0/);
    expect(last30.textContent).toContain('Cards done1 of 2');
    expect(screen.queryByLabelText('30-day daily activity sparkline')).toBeNull();
  });

  it('opens FolderPickerModal directly from Home Open project button, selects a folder, and opens Create Project dialog pre-filled', async () => {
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

    // Clicking "Open project" launches FolderPickerModal directly (explorer-first, no off-screen inline form)
    fireEvent.click(screen.getByTestId('home-open-project-button'));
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
    expect(await screen.findByTestId('new-project-form')).toBeTruthy();

    const nameInput = screen.getByLabelText(/Project Name/i);
    const rootInput = screen.getByLabelText(/Workspace Root Folder/i);
    expect(nameInput instanceof HTMLInputElement ? nameInput.value : '').toBe(
      'neon-studio',
    );
    expect(rootInput instanceof HTMLInputElement ? rootInput.value : '').toBe(
      '/Users/dev/neon-studio',
    );

    // Browse... inside the Create Project dialog also re-opens FolderPickerModal
    fireEvent.click(screen.getByTestId('browse-root-folder-button'));
    expect(await screen.findByTestId('folder-picker-modal')).toBeTruthy();
  });

  it('integrates FolderPickerModal in ProjectHomePage and FoldersTab and passes initGit on folder creation', async () => {
    const browseMock = makeBrowseMock();
    const onCreateDirectory = vi.fn(
      async (
        parentPath: string,
        name: string,
      ): Promise<BrowseDirectoryResponse> => ({
        current_path: parentPath,
        parent_path: '/Users',
        is_writable_on_disk: true,
        git_branch: null,
        shortcuts: [{ label: 'Home', path: '/Users/dev' }],
        entries: [
          {
            name,
            path: `${parentPath}/${name}`,
            is_writable_on_disk: true,
            git_branch: 'main',
            is_hidden: false,
          },
        ],
      }),
    );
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
            onCreateDirectory={onCreateDirectory}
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
            onCreateDirectory={onCreateDirectory}
          />
        </div>
      );
    }

    render(<Harness />);

    // ProjectHomePage Browse... button opens FolderPickerModal and requests initGit on new folder
    fireEvent.click(screen.getByTestId('project-home-browse-folder'));
    const modal1 = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(modal1).getByText('neon-studio')).toBeTruthy();
    });
    fireEvent.click(within(modal1).getByTestId('folder-picker-new-folder-toggle'));
    fireEvent.change(within(modal1).getByTestId('folder-picker-new-folder-input'), {
      target: { value: 'fresh-project' },
    });
    fireEvent.click(within(modal1).getByTestId('folder-picker-create-folder'));
    await waitFor(() => {
      expect(onCreateDirectory).toHaveBeenCalledWith('/Users/dev', 'fresh-project', { initGit: true });
    });
    fireEvent.click(within(modal1).getByTestId('folder-picker-confirm'));
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();

    const homeRootInput = screen.getByLabelText(/Workspace Root Folder/i);
    expect(
      homeRootInput instanceof HTMLInputElement ? homeRootInput.value : '',
    ).toBe('/Users/dev/fresh-project');

    // FoldersTab Browse... button opens FolderPickerModal, requests initGit on new folder, and fills path + label
    fireEvent.click(screen.getByTestId('link-folder-browse-button'));
    const modal2 = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(modal2).getByText('neon-studio')).toBeTruthy();
    });
    fireEvent.click(within(modal2).getByTestId('folder-picker-new-folder-toggle'));
    fireEvent.change(within(modal2).getByTestId('folder-picker-new-folder-input'), {
      target: { value: 'linked-repo' },
    });
    fireEvent.click(within(modal2).getByTestId('folder-picker-create-folder'));
    await waitFor(() => {
      expect(onCreateDirectory).toHaveBeenCalledWith('/Users/dev', 'linked-repo', { initGit: true });
    });
    fireEvent.click(within(modal2).getByTestId('folder-picker-confirm'));

    const linkPathInput = screen.getByLabelText(/Folder Path/i);
    const linkLabelInput = screen.getByLabelText(/^Label/i);
    expect(
      linkPathInput instanceof HTMLInputElement ? linkPathInput.value : '',
    ).toBe('/Users/dev/linked-repo');
    expect(
      linkLabelInput instanceof HTMLInputElement ? linkLabelInput.value : '',
    ).toBe('linked-repo');
  });

  it('wires Needs you attention pill on Home nav item, renders SessionWorkspace slot when openSession is called, and shows Starter Packs on Library without legacy template buttons', async () => {
    const fixtureSessions = makeHomeSessionsFixture();
    useSessionStore.getState().setSessions(fixtureSessions);
    // The sidebar counts what the daemon listed, as Home does.
    const rows = seedDaemonRows();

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
    expect(Number(attnBadge.textContent)).toBe(rows.length);
    expect(attnBadge.textContent).toBe(screen.getByTestId('home-needs-you-count').textContent);

    // Clicking Continue opens renderSessionWorkspace
    fireEvent.click(
      screen.getByTestId('home-continue-session-ses_fixture_active'),
    );
    expect(screen.getByTestId('mock-session-workspace').textContent).toContain(
      'create a simple web calculator',
    );

    // Library shows empty-by-default library page without Parallel Fan-Out or Bounded Loop
    fireEvent.click(screen.getByTestId('nav-item-library'));
    expect(await screen.findByTestId('page-library')).toBeTruthy();
    expect(screen.getByTestId('library-empty-state')).toBeTruthy();
    expect(screen.getByTestId('library-install-open')).toBeTruthy();
    expect(screen.queryByText('Parallel Fan-Out')).toBeNull();
    expect(screen.queryByText('Bounded Loop')).toBeNull();
  });

  it('watches what waits once for the app, counts it on the tab and beside Home from each frame, and releases the watch', () => {
    useAttentionStore.getState().reset();
    let onAttention: ((frame: AttentionFrame) => void) | undefined;
    const unsubscribe = vi.fn();
    // The plan meter listens on the same global stream (for `plans_changed`): only the attention
    // watch is counted here.
    const subscribeGlobal = vi.fn((listener: EventStreamListener) => { onAttention = listener.onAttention ?? onAttention; return unsubscribe; });
    const attentionWatches = (): number => subscribeGlobal.mock.calls.filter(([l]) => l.onAttention !== undefined).length;
    const stream: EventStreamClient = { ...createEventStreamClient({ baseUrl: 'http://127.0.0.1:4310' }), subscribeGlobal };
    const apiClient = { ...createFlowApiClient('http://127.0.0.1:4310'), eventStreamClient: (): EventStreamClient => stream };
    const view = render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" apiClient={apiClient} />);
    view.rerender(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" apiClient={apiClient} />);
    expect(attentionWatches()).toBe(1);
    expect(document.title).toBe('Prometheon');
    const waits = (id: string): AttentionRow => ({ id, kind: 'BlockedCard', session_id: 'ses_x', session_title: 'S', project_name: 'P', sentence: `Card ${id} is blocked`, action_label: 'Look', waiting_since_utc_ms: 1 });
    act(() => { onAttention?.({ seq: 0, ts_utc_ms: 1, attention: { items: [waits('a'), waits('b')], notices: [{ ...waits('n'), kind: 'QuotaWarning' }], activity: [] } }); });
    expect(document.title).toBe('(2) Prometheon');
    expect(screen.getByTestId('nav-home-attention-count').textContent).toBe('2');
    expect(screen.getByTestId('home-needs-you-count').textContent).toBe('2');
    act(() => { onAttention?.({ seq: 0, ts_utc_ms: 2, attention: { items: [], notices: [], activity: [] } }); });
    expect(document.title).toBe('Prometheon');
    expect(screen.queryByTestId('nav-home-attention-count')).toBeNull();
    view.unmount();
    expect(unsubscribe).toHaveBeenCalledTimes(subscribeGlobal.mock.calls.length);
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
    fireEvent.click(await screen.findByText('Open in the dashboard'));
    expect(await screen.findByTestId('page-dashboard')).toBeTruthy();
    expect(await screen.findByText('Usage by session')).toBeTruthy();
  });

  it('shows unavailable projects as Folder unavailable in project lists and disables Run in FlowsTab without deleting anything', () => {
    const unavailable = makeProject({ id: 'prj_locked', name: 'Locked Repo', root_path: '/Users/dev/locked-repo', available: false });
    const onDeleteProject = vi.fn().mockResolvedValue(true);
    render(
      <>
        <HomeOverviewPage
          sessions={[]}
          agents={[]}
          projects={[unavailable]}
          onOpenSession={vi.fn()}
          onOpenProject={vi.fn()}
          onCreateProject={vi.fn().mockResolvedValue(null)}
          onDeleteProject={onDeleteProject}
        />
        <FlowsTab
          project={unavailable}
          projectFlows={[{
            template: { id: 'flw_single_agent', name: 'Single Agent', summary: '', role_slots: [], slot_edges: [], loop_backs: [] },
            binding: { project_id: unavailable.id, flow_template_id: 'flw_single_agent', slot_assignments: {}, updated_at_utc_ms: 1_765_000_000_000 },
            slot_readiness: [],
            ready_to_run: true,
          }]}
          agents={[]}
          harnesses={[]}
          specs={[]}
          onAssignSlot={vi.fn()}
          onRunSingleAgentFlow={vi.fn()}
        />
      </>,
    );
    expect(screen.getByTestId('project-unavailable-prj_locked').textContent).toBe('Folder unavailable');
    fireEvent.change(screen.getByTestId('single-agent-brief-input'), { target: { value: 'Try running' } });
    expect(screen.getByTestId('run-single-agent-button').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('single-agent-unavailable-hint').textContent).toBe('Folder unavailable');
    expect(onDeleteProject).not.toHaveBeenCalled();
  });
});

describe('Trigger starts: session action, attribution, Needs you and keeping awake', () => {
  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
    useProjectStore.getState().reset();
    useNavigationStore.getState().resetNavigation();
  });

  it('makes an off trigger from a session, shows who started it, and opens the Triggers tab', async () => {
    const sessionToTrigger = vi.fn<NonNullable<Spec003ApiClient['sessionToTrigger']>>(async (_sessionId, req) => ({
      id: 'trg_2', project_id: 'prj_01JCALCULADORA', name: req.name ?? '', enabled: false, kind: req.kind, overlap: 'queue',
      daily_ceiling: req.daily_ceiling, created_at_utc_ms: 0, updated_at_utc_ms: 0,
      launch: { project_id: 'prj_01JCALCULADORA', project_name: null, flow_id: 'flw_nightly', title: 'T', brief: '', yolo_enabled: false, turns: [] },
    }));
    const session = makeSession({
      id: 'ses_trig', project_id: 'prj_01JCALCULADORA', flow_id: 'flw_nightly', status: 'Completed',
      trigger_attribution: { trigger_id: 'trg_1', trigger_name: 'Nightly build', idempotency_key: 'k', fired_at_utc_ms: Date.UTC(2026, 11, 18, 2, 0) },
    });
    render(<SessionWorkspace session={session} activeTab="summary" agents={[]} spec003Client={{ ...createSpec003ApiClient('http://127.0.0.1:1'), sessionToTrigger }} onChangeTab={vi.fn()} onBackToHome={vi.fn()} />);
    expect(screen.getByTestId('session-trigger-attribution').textContent).toMatch(/^Started by Nightly build, \S/);
    fireEvent.click(screen.getByTestId('session-controls-trigger'));
    expect(screen.queryByTestId('session-control-finish')).toBeNull();
    fireEvent.click(screen.getByTestId('session-make-trigger'));
    await waitFor(() => { expect(useProjectStore.getState().activeTab).toBe('triggers'); });
    // The daemon copies the launch from what the session stored.
    expect(sessionToTrigger).toHaveBeenCalledWith('ses_trig', { name: session.title, kind: { kind: 'local_call' }, overlap: 'queue', daily_ceiling: 1 });
    expect(useProjectStore.getState().activeProjectId).toBe('prj_01JCALCULADORA');
    expect(useProjectStore.getState().focusedTriggerId).toBe('trg_2');
  });

  it('names dropped stored-file attachments when making a trigger from a session', async () => {
    const infoSpy = vi.spyOn(await import('@prometheon/ui').then((m) => m.toast), 'info');
    try {
      const sessionToTrigger = vi.fn<NonNullable<Spec003ApiClient['sessionToTrigger']>>(async (_sessionId, req) => ({
        id: 'trg_3', project_id: 'prj_01JCALCULADORA', name: req.name ?? '', enabled: false, kind: req.kind, overlap: 'queue',
        daily_ceiling: req.daily_ceiling, created_at_utc_ms: 0, updated_at_utc_ms: 0,
        launch: { project_id: 'prj_01JCALCULADORA', project_name: null, flow_id: 'flw_nightly', title: 'T', brief: '', yolo_enabled: false, turns: [] },
      }));
      const hash = 'a'.repeat(64);
      const session = makeSession({
        id: 'ses_att', project_id: 'prj_01JCALCULADORA', flow_id: 'flw_nightly', status: 'Completed',
        launch_snapshot: {
          flow: {
            schema_version: 1, flow_id: 'flw_nightly', name: 'N', description: '', is_template: false,
            engine_class: 'TurnRoundFlowEngine',
            start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
            end_node: { node_id: 'end', label: 'End', position: { x: 9, y: 0 } },
            turns: [], inputs: [], loops: [], agents: [], connections: [],
          },
          skipped_step_ids: [],
          launched_at_utc_ms: 1,
          attachments: [
            { name: 'mock.png', path: `/api/assets/${hash}`, kind: 'Image', hash },
            { name: 'note.txt', path: 'aGVsbG8=', kind: 'Text' },
          ],
        },
      });
      render(<SessionWorkspace session={session} activeTab="summary" agents={[]} spec003Client={{ ...createSpec003ApiClient('http://127.0.0.1:1'), sessionToTrigger }} onChangeTab={vi.fn()} onBackToHome={vi.fn()} />);
      fireEvent.click(screen.getByTestId('session-controls-trigger'));
      fireEvent.click(screen.getByTestId('session-make-trigger'));
      await waitFor(() => { expect(useProjectStore.getState().focusedTriggerId).toBe('trg_3'); });
      expect(infoSpy).toHaveBeenCalledWith('Stored attachments were not copied to the trigger: mock.png');
    } finally {
      infoSpy.mockRestore();
    }
  });

  it('keeps held triggers from the one attention read: nav count, Home item, and Open trigger', async () => {
    const held: AttentionItem = {
      id: 'att_trigger_trg_1', trigger_id: 'trg_1', kind: 'BlockedTrigger', session_id: '', session_title: '', project_id: 'prj_01JCALCULADORA',
      project_name: 'calculadora', sentence: "Trigger 'Nightly build' did not start its session.", action_label: 'Open trigger', waiting_since_utc_ms: Date.now(),
    };
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:1'), listAttention: async () => ({ items: [held], notices: [], activity: [] }) });
    await useSessionStore.getState().loadGates();
    expect(useAttentionStore.getState().items).toEqual([held]);
    const workbench = render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    expect(screen.getByTestId('nav-home-attention-count').textContent).toBe('1');
    expect(screen.getByTestId('attention-item-att_trigger_trg_1').textContent).toContain('calculadora · ');
    expect(screen.queryByTestId('attention-open-session-att_trigger_trg_1')).toBeNull();
    workbench.unmount();
    // The app's watch ended with it and dropped the list; Home alone shows what it is given.
    expect(useAttentionStore.getState().items).toEqual([]);
    useAttentionStore.setState({ items: [held], loaded: true });
    const onOpenProject = vi.fn();
    render(<HomeOverviewPage sessions={[]} agents={[]} projects={[]} onOpenSession={vi.fn()} onOpenProject={onOpenProject} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
    fireEvent.click(screen.getByTestId('attention-open-trigger-att_trigger_trg_1'));
    expect(onOpenProject).toHaveBeenCalledWith('prj_01JCALCULADORA');
    expect(useProjectStore.getState().activeTab).toBe('triggers');
    expect(useProjectStore.getState().focusedTriggerId).toBe('trg_1');
  });

});

describe('Needs you offers for a card only what the daemon does', () => {
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); });
  const review = makeTurn({ id: 'trn_rev', session_id: 'ses_c', title: 'Review', status: 'WaitingForYou' });
  const session = makeSession({
    id: 'ses_c', status: 'NeedsYou', turns: [review],
    cards: [
      makeCard({ id: 'crd_b', session_id: 'ses_c', code: 'C-1', column: 'Blocked' }),
      makeCard({ id: 'crd_r', session_id: 'ses_c', code: 'C-2', column: 'HumanReview' }),
    ],
  });
  const gate = (over: Partial<OpenGate>): OpenGate => ({ gate_id: 'gat_1', session_id: 'ses_c', kind: 'approve_card', version: 1, prompt: 'Approve C-2', turn_id: 'trn_rev', card_id: 'crd_r', opened_at_utc_ms: 1, ...over });
  // Rows as the daemon words them; Home only chooses which of its buttons each row gets.
  const daemonRow = (id: string, over: Partial<AttentionRow>): AttentionRow => ({
    id, kind: 'HumanReviewGate', session_id: 'ses_c', session_title: 'S', project_name: 'P', sentence: id, action_label: 'Review', waiting_since_utc_ms: 1, ...over,
  });
  const blockedRow = daemonRow('att_card_blocked_crd_b', { kind: 'BlockedCard', card_id: 'crd_b', card_code: 'C-1', action_label: 'Look' });
  const cardRow = daemonRow('att_card_review_crd_r', { card_id: 'crd_r', card_code: 'C-2' });
  function show(gates: readonly OpenGate[], rows: readonly AttentionRow[]): { readonly onOpenSession: ReturnType<typeof vi.fn>; readonly onResolveAttention: ReturnType<typeof vi.fn> } {
    useSessionStore.setState({ gates: [...gates] });
    useAttentionStore.setState({ items: rows, loaded: true });
    const onOpenSession = vi.fn();
    const onResolveAttention = vi.fn().mockResolvedValue(undefined);
    render(<HomeOverviewPage sessions={[session]} agents={[]} projects={[]} onOpenSession={onOpenSession} onResolveAttention={onResolveAttention} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
    return { onOpenSession, onResolveAttention };
  }

  it('a Blocked card only opens the board and calls no route', () => {
    const { onOpenSession, onResolveAttention } = show([], [blockedRow]);
    const row = screen.getByTestId('attention-item-att_card_blocked_crd_b');
    expect(within(row).getAllByRole('button').map((b) => b.textContent)).toEqual(['Look']);
    fireEvent.click(within(row).getByText('Look'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_c', 'board');
    expect(onResolveAttention).not.toHaveBeenCalled();
  });

  it.each([
    ['its own gate, whose diff it opens', [gate({})], daemonRow('att_gate_gat_1', { card_id: 'crd_r', card_code: 'C-2', turn_id: 'trn_rev', gate: gate({}) }), { sessionId: 'ses_c', cardId: 'crd_r', expanded: false }],
    ['no gate', [], cardRow, null],
  ] as const)('a card in Human review with %s opens the board from its one button', (_name, gates, listed, diff) => {
    useSessionStore.getState().closeCardDiff();
    const { onOpenSession, onResolveAttention } = show(gates, [listed]);
    const row = screen.getByTestId(`attention-item-${listed.id}`);
    expect(within(row).getAllByRole('button').map((b) => b.textContent)).toEqual(['Review']);
    fireEvent.click(within(row).getByText('Review'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_c', 'board');
    expect(useSessionStore.getState().cardDiff).toEqual(diff);
    expect(onResolveAttention).not.toHaveBeenCalled();
  });

  it('the turn that waits at a card gate only opens the board: the daemon refuses to go on with it', () => {
    const { onOpenSession, onResolveAttention } = show([gate({})], [daemonRow('att_turn_trn_rev', { kind: 'TurnWaitingForYou', turn_id: 'trn_rev', action_label: 'Continue' })]);
    const row = screen.getByTestId('attention-item-att_turn_trn_rev');
    expect(within(row).getAllByRole('button').map((b) => b.textContent)).toEqual(['Continue']);
    fireEvent.click(within(row).getByText('Continue'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_c', 'board');
    expect(onResolveAttention).not.toHaveBeenCalled();
  });
});

describe('ActivityCalendarSection (CALENDAR-03, 1440x900)', () => {
  const day = (iso: string, inRange: boolean, sessions: number, cards: number, tokens: number, lv: number): ActivityDay => ({
    day_iso: iso, in_range: inRange, sessions, delivered_cards: cards, tokens,
    levels: { sessions: lv, delivered_cards: cards > 0 ? 4 : 0, tokens: tokens > 0 ? 2 : 0, plan_share: 0 },
  });
  // One week, Monday 2026-11-30 to Sunday 2026-12-06; the window starts on Tuesday.
  const calendar: ActivityCalendarResponse = {
    months: 1, offset_minutes: 0, from_day_iso: '2026-12-01', to_day_iso: '2026-12-06',
    days: [
      day('2026-11-30', false, 0, 0, 0, 0),
      day('2026-12-01', true, 2, 0, 500, 4),
      day('2026-12-02', true, 1, 3, 0, 2),
      day('2026-12-03', true, 0, 0, 0, 0),
      day('2026-12-04', true, 0, 0, 0, 0),
      day('2026-12-05', true, 0, 0, 0, 0),
      day('2026-12-06', true, 0, 0, 0, 0),
    ],
  };
  const detail: ActivityDayDetail = {
    day: calendar.days[2] ?? day('x', true, 0, 0, 0, 0),
    sessions: [{ session_id: 'ses_b', title: 'Ship it', project_name: 'P', status: 'Completed', started: true, delivered_cards: 3, tokens: 0 }],
  };

  it('switches the metric, moves by keyboard, opens a day and reconciles with the table', async () => {
    const getActivityDay = vi.fn(() => Promise.resolve(detail));
    const onOpenSession = vi.fn();
    render(<ActivityCalendarSection client={{ getActivityCalendar: () => Promise.resolve(calendar), getActivityDay }} offsetMinutes={0} onOpenSession={onOpenSession} />);
    const first = await screen.findByTestId('activity-day-2026-12-01');
    expect(first.getAttribute('data-level')).toBe('4');
    expect(first.getAttribute('aria-label')).toBe('2026-12-01: 2 sessions');
    expect(screen.getByTestId('activity-day-2026-11-30').hasAttribute('disabled')).toBe(true);

    fireEvent.click(screen.getByTestId('activity-metric-delivered_cards'));
    expect(screen.getByTestId('activity-metric-delivered_cards').getAttribute('aria-pressed')).toBe('true');
    expect(first.getAttribute('data-level')).toBe('0');
    expect(screen.getByTestId('activity-day-2026-12-02').getAttribute('aria-label')).toBe('2026-12-02: 3 delivered cards');

    first.focus();
    fireEvent.keyDown(first, { key: 'ArrowDown' });
    const second = screen.getByTestId('activity-day-2026-12-02');
    expect(document.activeElement).toBe(second);
    fireEvent.keyDown(second, { key: 'ArrowUp' });
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(first);
    fireEvent.keyDown(first, { key: 'ArrowDown' });
    fireEvent.keyDown(second, { key: 'Enter' });
    await waitFor(() => { expect(getActivityDay).toHaveBeenCalledWith('2026-12-02', 0); });
    const list = await screen.findByTestId('activity-day-list');
    fireEvent.click(within(list).getByText('Ship it'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_b');

    fireEvent.click(screen.getByTestId('activity-table-toggle'));
    const rows = within(screen.getByTestId('activity-table')).getAllByRole('row').slice(1);
    expect(rows.map((r) => r.getAttribute('data-testid'))).toEqual(['activity-row-2026-12-01', 'activity-row-2026-12-02']);
    const cells = within(screen.getByTestId('activity-row-2026-12-02')).getAllByRole('cell').map((c) => c.textContent);
    expect(cells).toEqual([String(detail.day.sessions), String(detail.day.delivered_cards), String(detail.day.tokens), 'not reported']);
    expect(detail.sessions.reduce((n, s) => n + s.delivered_cards, 0)).toBe(Number(cells[1]));
  });
});

describe('Home sections, flow facts and running turn avatars (HOME-03, 1440x900)', () => {
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); useAttentionStore.getState().reset(); });

  const now = Date.now();
  const running = makeSession({
    id: 'ses_run', project_id: 'prj_01JCALCULADORA', project_name: 'calculadora', title: 'Plot graphs', status: 'Running',
    created_at_utc_ms: now - 20 * 60_000, updated_at_utc_ms: now,
    turns: [
      makeTurn({ id: 'trn_a', session_id: 'ses_run', order_index: 0, status: 'Done', started_at_utc_ms: now - 25 * 60_000 }),
      makeTurn({
        id: 'trn_b', session_id: 'ses_run', order_index: 1, status: 'Running', started_at_utc_ms: now - 10 * 60_000,
        agents: [makeExec({ agent_id: 'agt_starter_backend', agent_name: 'Backend Dev', status: 'Running' }), makeExec({ agent_id: 'agt_starter_qa', agent_name: 'QA', status: 'Done' })],
      }),
    ],
  });
  const idle = (id: string, at: number): Session => makeSession({ id, title: id, status: 'Paused', created_at_utc_ms: at, updated_at_utc_ms: at, turns: [] });

  it('renders Needs you, Running now, Continue (three), Projects, Flows and templates and What happened in that order', () => {
    useAttentionStore.setState({ items: [], notices: [], activity: [{ id: 'act_1', kind: null, sentence: 'Turn 1 finished', session_title: 'Plot graphs', project_name: 'calculadora', session_id: 'ses_run', at_utc_ms: now }], loaded: true });
    const onOpenFlows = vi.fn();
    const onOpenFlow = vi.fn();
    render(
      <HomeOverviewPage
        sessions={[running, idle('ses_1', now - 1), idle('ses_2', now - 2), idle('ses_3', now - 3), idle('ses_4', now - 4)]}
        agents={createStarterAgents()} projects={[makeProject()]}
        flows={[
          { id: 'flw_ran', name: 'Ran flow', description: '', node_count: 3, edge_count: 2, updated_at_ms: 1, session_count: 4, last_run_at_utc_ms: now - 3_600_000 },
          { id: 'flw_new', name: 'Never told', description: '', node_count: 3, edge_count: 2, updated_at_ms: 2 },
        ]}
        onOpenFlow={onOpenFlow} onOpenFlows={onOpenFlows}
        onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()}
      />,
    );
    const order = ['needs-you', 'running-now', 'continue', 'last-30-days', 'projects', 'flows', 'what-happened'].map((id) => screen.getByTestId(`home-section-${id}`));
    order.slice(1).forEach((section, i) => {
      expect(order[i]?.compareDocumentPosition(section)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    });
    expect(document.querySelector('[data-testid="home-section-needs-you"]')?.textContent).not.toMatch(/setup|checklist/i);

    // Running now: turn dots, the working agent only, the progress meter and the session's live duration.
    expect(screen.getByTestId('home-running-dot-ses_run-trn_a').getAttribute('data-shape')).toBe('done');
    expect(screen.getByTestId('home-running-dot-ses_run-trn_b').getAttribute('data-shape')).toBe('running');
    expect(screen.getByTestId('home-running-agents-ses_run-agt_starter_backend')).toBeTruthy();
    expect(screen.queryByTestId('home-running-agents-ses_run-agt_starter_qa')).toBeNull();
    expect(screen.getByTestId('home-running-progress-ses_run').getAttribute('aria-valuenow')).toBe('50');
    // The session's own duration (it started 20 min ago), the same as its page and the top bar show; it moves each second.
    const elapsed = screen.getByTestId('home-running-elapsed-ses_run');
    expect(elapsed.textContent).toMatch(/^20:0\d$/);
    expect(elapsed.getAttribute('data-live')).toBe('true');

    // One pulsing dot per row: the session's, never its running turn's too.
    const row = screen.getByTestId('home-running-ses_run');
    expect([...row.querySelectorAll('.animate-pulse')].filter((dot) => !dot.classList.contains('animate-none!'))).toHaveLength(1);

    // Continue lists three, none of them running now; flows show the daemon's counts and nothing it did not report.
    expect(within(screen.getByTestId('home-section-continue')).getAllByTestId(/^home-continue-card-/)).toHaveLength(3);
    expect(screen.queryByTestId('home-continue-card-ses_run')).toBeNull();
    expect(screen.getByTestId('flow-runs-flw_ran').textContent).toBe('4 runs');
    expect(screen.getByTestId('flow-last-run-flw_ran').textContent).toBe('1 hour ago');
    expect(screen.queryByTestId('flow-run-facts-flw_new')).toBeNull();
    fireEvent.click(within(screen.getByTestId('home-flow-flw_ran')).getByText('Ran flow'));
    expect(onOpenFlow).toHaveBeenCalledWith('flw_ran');
    fireEvent.click(screen.getByTestId('home-new-flow'));
    fireEvent.click(screen.getByTestId('home-import-flow'));
    expect(onOpenFlows.mock.calls).toEqual([['new_flow'], ['import_json']]);
  });

  it('shows the agents of a flow graph on its card, and the working agents inside a running turn circle', () => {
    const graph: FlowGraph = { ...createBlankTurnAwareFlow(), id: 'flw_g' };
    const agentNode = (id: string, agentId: string): FlowNode => ({
      id, label: id, position: { x: 0, y: 0 }, inputs: [], outputs: [], kind: { Agent: { agent_id: agentId, output_globs: [] } },
    });
    render(<FlowRunFacts flowId={graph.id} summary={undefined} graph={{ ...graph, nodes: [agentNode('n1', 'agt_a'), agentNode('n2', 'agt_b'), agentNode('n3', 'agt_a')] }} />);
    expect(screen.getByTestId('flow-agents-flw_g-agt_a')).toBeTruthy();
    expect(screen.getByTestId('flow-agents-flw_g-agt_b')).toBeTruthy();
    expect(screen.queryByTestId('flow-runs-flw_g')).toBeNull();
    cleanup();

    render(<SessionTurnLine session={running} selectedTurnId={null} onSelectTurn={vi.fn()} client={null} />);
    expect(within(screen.getByTestId('turn-line-node-trn_b')).getByTestId('turn-line-agents-trn_b-agt_starter_backend')).toBeTruthy();
    expect(within(screen.getByTestId('turn-line-node-trn_a')).queryByTestId(/^turn-line-agents-/)).toBeNull();
  });

  it('draws a project agent\'s uploaded picture in the avatar stacks, else the picture beside its definition', () => {
    const [starter, second] = createStarterAgents(2);
    if (starter === undefined || second === undefined || second.ui_meta == null) throw new Error('two starter agents');
    const uploaded = { ...starter, project_id: 'prj_1', avatar_cas_hash: 'd'.repeat(64) };
    const withFile = { ...second, ui_meta: { ...second.ui_meta, avatar_file: 'avatar.png' } };
    render(<AgentAvatarStack agentIds={[uploaded.id, withFile.id]} agents={[uploaded, withFile]} testId="stack" />);
    expect(screen.getByTestId(`stack-${uploaded.id}`).getAttribute('src')).toMatch(new RegExp(`/api/assets/${'d'.repeat(64)}$`));
    expect(screen.getByTestId(`stack-${withFile.id}`).getAttribute('src')).toMatch(/avatar\?v=\d+$/);
  });

  it('Running now reads the running session\'s project agents, so a project agent\'s uploaded picture shows (browser check 1)', async () => {
    const [starter] = createStarterAgents(1);
    if (starter === undefined) throw new Error('a starter agent');
    const painter = { ...starter, id: 'agt_starter_backend', project_id: 'prj_01JCALCULADORA', avatar_cas_hash: 'e'.repeat(64) };
    const listAgents = vi.fn().mockResolvedValue([painter]);
    render(<RunningNowSection sessions={[running]} agents={[]} agentsClient={{ listAgents }} onOpenSession={vi.fn()} />);
    await waitFor(() => {
      expect(screen.getByTestId('home-running-agents-ses_run-agt_starter_backend').getAttribute('src')).toMatch(new RegExp(`/api/assets/${'e'.repeat(64)}$`));
    });
    expect(listAgents).toHaveBeenCalledWith('prj_01JCALCULADORA');
  });
});

describe('Home is three lists with quiet numbers (UIFIX-CALM, 1440x900)', () => {
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); useAttentionStore.getState().reset(); });

  const unpriced: MoneyBreakdown = { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 7, billed_priced_runs: 0, billed_unpriced_runs: 0, plan_priced_runs: 0, plan_unpriced_runs: 7 };
  // What the seeded fake-CLI instance reports: 7 runs in 3 sessions, none priced, none finished.
  const seeded: RecentConsumptionSummary = { days: 30, tokens: 1_155, sessions: 3, runs: 7, tokens_not_reported: 0, money: unpriced };
  const noneFinished: HomeStripResponse = { from_utc_ms: 0, to_utc_ms: 1, sessions: 0, succeeded: 0, failed: 0, cards_done: 0, tokens: 0, duration_ms: 0, days: [] };
  const flows: readonly FlowSummary[] = [{ id: 'flw_ran', name: 'Ran flow', description: '', node_count: 3, edge_count: 2, updated_at_ms: 1, session_count: 4 }];

  function renderHome(recent: RecentConsumptionSummary, strip: HomeStripResponse, sessions: readonly Session[] = []): void {
    const client: DashboardApiClient = {
      dashboard: () => Promise.reject(new Error('unused')), dashboardCsv: () => Promise.resolve(new Blob([])),
      recent: () => Promise.resolve(recent), forgetProject: () => Promise.resolve(),
    };
    render(
      <DashboardClientContext value={client}>
        <HomeOverviewPage
          sessions={sessions} agents={[]} projects={[]} flows={flows} dashboardClient={{ getHomeStrip: () => Promise.resolve(strip) }}
          onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()}
        />
      </DashboardClientContext>,
    );
  }

  it('the seeded numbers: what was measured on one line, no unknown, one What happened and no calendar or sparkline', async () => {
    useAttentionStore.setState({ items: [], notices: [], activity: [{ id: 'act_1', kind: null, sentence: 'Turn 1 finished', session_title: 'Plot graphs', project_name: 'calculadora', session_id: 'ses_1', at_utc_ms: Date.now() }], loaded: true });
    renderHome(seeded, noneFinished, [makeSession({ id: 'ses_1', status: 'Running' })]);
    const line = await screen.findByTestId('home-recent-consumption');
    expect([...line.querySelectorAll('dt')].map((d) => d.textContent)).toEqual(['Sessions', 'Runs', 'Tokens']);
    expect([within(line).getByTestId('recent-sessions').textContent, within(line).getByTestId('recent-runs').textContent]).toEqual(['3', '7']);
    const page = screen.getByTestId('home-overview-page').textContent ?? '';
    for (const dead of ['not priced', 'not reported', 'Too few to say', '0 of 0', '0 / 0']) expect(page).not.toContain(dead);
    expect(screen.getAllByText('What happened')).toHaveLength(1);
    expect(screen.queryByTestId('activity-calendar')).toBeNull();
    expect(screen.queryByLabelText('30-day daily activity sparkline')).toBeNull();
  });

  it('draws a zero beside a figure that says something, and Billed once a run was priced', async () => {
    const priced: MoneyBreakdown = { billed_usd: 1.5, plan_api_equivalent_usd: 0, unpriced_runs: 0, billed_priced_runs: 7, billed_unpriced_runs: 0, plan_priced_runs: 0, plan_unpriced_runs: 0 };
    renderHome({ ...seeded, money: priced }, { ...noneFinished, sessions: 2, succeeded: 2 });
    await waitFor(() => { expect(screen.getByTestId('home-strip-cards').textContent).toBe('0'); });
    expect(screen.getByTestId('home-strip-sessions').textContent).toBe('2 of 2');
    expect(screen.getByTestId('home-strip-time').textContent).toBe('0 min');
    expect(screen.getByTestId('recent-billed').textContent).toBe('$1.50');
  });

  it('is one sentence with its link when nothing was measured', async () => {
    renderHome({ days: 30, tokens: 0, sessions: 0, runs: 0, tokens_not_reported: 0, money: { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 0 } }, noneFinished);
    expect((await screen.findByTestId('home-last-30-days-empty')).textContent).toBe('No activity in the last 30 days yet.');
    expect(screen.getByTestId('home-open-dashboard')).toBeTruthy();
    expect(screen.queryByTestId('home-recent-consumption')).toBeNull();
  });

  it('offers three starter templates before the first session and none after; the flows used last stay', () => {
    const templates: FlowGraph[] = Array.from({ length: 9 }, (_, i) => ({ ...createBlankTurnAwareFlow(), id: `tpl_${String(i)}`, name: `Template ${String(i)}` }));
    const page = (sessions: readonly Session[]): ReactElement => (
      <HomeOverviewPage sessions={sessions} agents={[]} projects={[]} templates={templates} flows={flows}
        onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />
    );
    render(page([]));
    const before = screen.getByTestId('home-section-flows');
    expect(within(before).getAllByTestId(/^flow-template-card-/).map((card) => card.getAttribute('data-testid'))).toEqual(['flow-template-card-tpl_0', 'flow-template-card-tpl_1', 'flow-template-card-tpl_2']);
    expect(within(before).getByTestId('home-flow-flw_ran')).toBeTruthy();
    cleanup();
    render(page([makeSession({ id: 'ses_1', status: 'Paused' })]));
    const after = screen.getByTestId('home-section-flows');
    expect(within(after).queryByTestId('flow-template-gallery')).toBeNull();
    expect(within(after).getByTestId('flow-runs-flw_ran').textContent).toBe('4 runs');
    expect(within(after).getByRole('heading').textContent).toBe('Flows');
  });
});
