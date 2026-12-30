import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  FlowSummary,
  PlansOverviewResponse,
  Project,
  RecoveryBannerSummary,
} from '@prometheon/contracts';
import {
  createFlowApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  findBuiltInFlowGraphTemplate,
  resolveShortcut,
  useAgentRosterStore,
  useConnectionStore,
  useNavigationStore,
  usePlanMeterStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  FlowApiClient,
  PlanMeterClient,
  RecoveryClient,
  Spec002ApiClient,
} from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
  Protected,
  ThemeProvider,
  ThemeToggle,
  Toaster,
  clearActiveThemePack,
  setThemePreference,
  toast,
} from '@prometheon/ui';
import { AppSidebar } from '../AppSidebar';
import { FlowWorkbench } from '../FlowWorkbench';
import { GlobalCommandPalette } from '../search/GlobalCommandPalette';
import { AppContextBar } from './nav/AppContextBar';
import { AppDock } from './nav/AppDock';
import { AppRail } from './nav/AppRail';
import { AppTopbar } from './nav/AppTopbar';

const PROJECT_ALPHA: Project = {
  id: 'prj_alpha',
  name: 'Alpha Studio',
  description: 'Core studio repo',
  root_path: '/workspace/alpha-studio',
  asset_output_subdir: 'outputs',
  linked_folders: [
    {
      id: 'fld_alpha',
      path: '/workspace/alpha-studio',
      label: 'Alpha',
      is_primary_output: true,
      access: 'ReadWrite',
      is_writable_on_disk: true,
      git_branch: 'main',
      description: '',
    },
  ],
  core_instruction: '',
  created_at_utc_ms: 1_700_000_000_000,
  updated_at_utc_ms: 1_700_000_100_000,
};

const FLOW_ACTIVE: FlowSummary = {
  id: 'flow_live',
  name: 'Ship Flow',
  description: 'Active flow',
  node_count: 3,
  edge_count: 2,
  updated_at_ms: 1_700_000_000_000,
};

const FLOW_ARCHIVED: FlowSummary = {
  id: 'flow_archived',
  name: 'Old Flow',
  description: 'Archived flow',
  node_count: 2,
  edge_count: 1,
  updated_at_ms: 1_699_000_000_000,
  archived_at_utc_ms: 1_699_500_000_000,
};

function makeRecoveryClient(overrides: Partial<RecoveryClient> = {}): RecoveryClient {
  const base = createSpec003ApiClient('http://127.0.0.1:4310');
  return {
    ...base,
    getRecoveryBanner: vi.fn(async () => ({ sessions: [], triggers_suspended: false })),
    resumeAllStopped: vi.fn(async () => ({ sessions: [], triggers_suspended: false })),
    dismissRecoveryBanner: vi.fn(async () => ({ sessions: [], triggers_suspended: false })),
    emergencyStop: vi.fn(async () => ({
      stopped_session_ids: [],
      cut_run_count: 0,
      triggers_suspended: false,
      elapsed_ms: 12,
      stopped_at_utc_ms: 1_700_000_000_000,
    })),
    resumeTriggers: vi.fn(async () => ({ sessions: [], triggers_suspended: false })),
    ...overrides,
  };
}

beforeEach(() => {
  window.localStorage.clear();
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
  useSessionStore.getState().reset();
  useAgentRosterStore.getState().reset();
  usePlanMeterStore.setState({ overview: null, error: null, refreshing: false });
  useConnectionStore.setState({ reach: 'online' });
  toast.clear();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  toast.clear();
  vi.restoreAllMocks();
});

describe('Wave 3 upper menu fixes & Projects navigation across every nav model', () => {
  it('compact ThemeToggle toggles directly light <-> dark on every click without a dead system click', () => {
    setThemePreference('dark');
    render(
      <ThemeProvider>
        <ThemeToggle compact />
      </ThemeProvider>,
    );
    const toggle = screen.getByTestId('theme-toggle');
    expect(toggle.className).toContain('cursor-pointer');
    expect(document.documentElement.classList.contains('dark')).toBe(true);

    // Click 1: dark -> light immediately (no dead dark -> system click)
    fireEvent.click(toggle);
    expect(document.documentElement.classList.contains('dark')).toBe(false);

    // Click 2: light -> dark immediately
    fireEvent.click(toggle);
    expect(document.documentElement.classList.contains('dark')).toBe(true);

    // Click 3: dark -> light again
    fireEvent.click(toggle);
    expect(document.documentElement.classList.contains('dark')).toBe(false);
  });

  it('portals PopoverContent directly to document.body while forwarding data-protected and closing on Escape', () => {
    render(
      <Protected level="guarded" as="div">
        <div data-testid="clipped-header" style={{ overflow: 'hidden' }}>
          <Popover>
            <PopoverTrigger testId="portal-trigger">Open</PopoverTrigger>
            <PopoverContent testId="portal-surface">
              <p>Portal body</p>
            </PopoverContent>
          </Popover>
        </div>
      </Protected>,
    );

    const trigger = screen.getByTestId('portal-trigger');
    expect(trigger.className).toContain('cursor-pointer');
    fireEvent.click(trigger);

    const surface = screen.getByTestId('portal-surface');
    expect(surface.parentElement).toBe(document.body);
    expect(screen.getByTestId('clipped-header').contains(surface)).toBe(false);
    expect(surface.getAttribute('data-protected')).toBe('guarded');

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByTestId('portal-surface')).toBeNull();
  });

  it('AppContextBar: NavBrand navigates home & closes session, Server status opens Diagnostics, and screen title never stays stuck on a session', () => {
    const session = makeSession({ id: 'ses_live', title: 'Fix Auth Flow', project_id: PROJECT_ALPHA.id });
    useProjectStore.setState({ projects: [PROJECT_ALPHA], activeProjectId: PROJECT_ALPHA.id });
    useSessionStore.getState().setSessions([session]);
    useNavigationStore.getState().openSession('ses_live');

    render(
      <AppContextBar
        savedFlows={[FLOW_ACTIVE]}
        activeFlowId=""
        onSelectFlow={vi.fn()}
        planMeterClient={null}
      />,
    );

    // On Home with an open session, title shows the session title.
    expect(screen.getByTestId('context-bar-title').textContent).toBe('Fix Auth Flow');

    // Switching to another page while activeSessionId is preserved shows the page label, NOT the stale session title.
    act(() => {
      useNavigationStore.getState().setActivePage('agents');
    });
    expect(screen.getByTestId('context-bar-title').textContent).toBe('Agents');

    // On Projects with an active project, title shows the active project name.
    act(() => {
      useNavigationStore.getState().setActivePage('projects');
    });
    expect(screen.getByTestId('context-bar-title').textContent).toBe('Alpha Studio');

    // Clicking Server status opens Diagnostics.
    const statusBtn = screen.getByTestId('sidebar-server-status');
    expect(statusBtn.tagName).toBe('BUTTON');
    fireEvent.click(statusBtn);
    expect(useNavigationStore.getState().activePage).toBe('diagnostics');

    // Clicking NavBrand goes Home, closes the active session, and resets the title to "Home" even while a project remains active.
    fireEvent.click(screen.getByTestId('nav-brand-button'));
    expect(useNavigationStore.getState().activePage).toBe('home');
    expect(useNavigationStore.getState().activeSessionId).toBeNull();
    expect(screen.getByTestId('context-bar-title').textContent).toBe('Home');
  });

  it('AppContextBar is purely informative: removes Project/Saved flows/Agent library triggers and renders live Claude, Antigravity, and Codex quota pills with Refresh and Open Plans', async () => {
    const now = Date.now();
    const initialOverview: PlansOverviewResponse = {
      windows: [
        {
          harness_id: 'ClaudeCode',
          sample: { window_key: 'five_hour', label: '5-hour', used_percent: 24, resets_at_utc_ms: now + 3_600_000 },
          read_at_utc_ms: now,
          level: 'ok',
          stale: false,
          reset_since: false,
          exhausted_until_utc_ms: null,
        },
        {
          harness_id: 'ClaudeCode',
          sample: { window_key: 'seven_day', label: '7-day', used_percent: 62, resets_at_utc_ms: now + 86_400_000 },
          read_at_utc_ms: now,
          level: 'warning',
          stale: false,
          reset_since: false,
          exhausted_until_utc_ms: null,
        },
        {
          harness_id: 'Antigravity',
          sample: { window_key: 'gemini_5h', label: 'Gemini 5h', used_percent: 12, resets_at_utc_ms: now + 7_200_000 },
          read_at_utc_ms: now,
          level: 'ok',
          stale: false,
          reset_since: false,
          exhausted_until_utc_ms: null,
        },
      ],
      limit_events: [],
      thresholds: { warn_percent: 60, critical_percent: 85 },
      clis: [],
      stores_left_out: 0,
    };
    const refreshedOverview: PlansOverviewResponse = {
      ...initialOverview,
      windows: [
        ...initialOverview.windows,
        {
          harness_id: 'Codex',
          sample: { window_key: 'five_hour', label: '5-hour', used_percent: 5, resets_at_utc_ms: now + 5_400_000 },
          read_at_utc_ms: now,
          level: 'ok',
          stale: false,
          reset_since: false,
          exhausted_until_utc_ms: null,
        },
      ],
    };
    const refreshPlansMock = vi.fn(async () => refreshedOverview);
    const planMeterClient: PlanMeterClient = {
      plans: vi.fn(async () => initialOverview),
      refreshPlans: refreshPlansMock,
      savePlanThresholds: vi.fn(async (t) => t),
    };

    render(
      <AppContextBar
        savedFlows={[FLOW_ACTIVE, FLOW_ARCHIVED]}
        activeFlowId=""
        onSelectFlow={vi.fn()}
        planMeterClient={planMeterClient}
      />,
    );

    // Project, Saved flows, and Global agent library triggers are removed from AppContextBar
    expect(screen.queryByTestId('context-bar-project-trigger')).toBeNull();
    expect(screen.queryByTestId('context-bar-flows-trigger')).toBeNull();
    expect(screen.queryByTestId('sidebar-global-agent-library')).toBeNull();

    // Informative quota strip renders Claude, Antigravity, and Codex pills in order
    expect(screen.getByTestId('context-bar-quota-strip')).toBeTruthy();
    await waitFor(() => {
      expect(screen.getByTestId('quota-pill-value-claude').textContent).toBe('62%');
      expect(screen.getByTestId('quota-pill-value-antigravity').textContent).toBe('12%');
      expect(screen.getByTestId('quota-pill-value-codex').textContent).toBe('—');
    });

    // Clicking Claude pill opens a portaled detail popover with 5-hour + 7-day windows, Refresh, and Open Plans
    fireEvent.click(screen.getByTestId('quota-pill-claude'));
    const claudePopover = screen.getByTestId('quota-popover-claude');
    expect(claudePopover.parentElement).toBe(document.body);
    expect(claudePopover.textContent).toContain('5-hour');
    expect(claudePopover.textContent).toContain('7-day');
    expect(claudePopover.textContent).toContain('62% used');
    expect(claudePopover.textContent).toContain('38% left');

    // Refresh calls POST /api/plans/refresh and updates Codex pill live
    fireEvent.click(within(claudePopover).getByTestId('quota-popover-refresh'));
    await waitFor(() => {
      expect(refreshPlansMock).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId('quota-pill-value-codex').textContent).toBe('5%');
    });

    // Open Plans navigates to 'plans' and closes the popover
    fireEvent.click(within(claudePopover).getByTestId('quota-popover-open-plans'));
    expect(useNavigationStore.getState().activePage).toBe('plans');
    expect(screen.queryByTestId('quota-popover-claude')).toBeNull();
  });

  it('AppTopbar: Project v exposes All projects + New project and closes when navigating to another page', () => {
    const onAddProject = vi.fn();
    const onSelectWorkspaceProject = vi.fn();
    useProjectStore.setState({ projects: [PROJECT_ALPHA], activeProjectId: PROJECT_ALPHA.id });

    render(
      <AppTopbar
        savedFlows={[FLOW_ACTIVE]}
        activeFlowId=""
        onSelectFlow={vi.fn()}
        onAddProject={onAddProject}
        onSelectWorkspaceProject={onSelectWorkspaceProject}
        spec002Client={createSpec002ApiClient('http://127.0.0.1:4310')}
        planMeterClient={null}
      />,
    );

    fireEvent.click(screen.getByTestId('topbar-project-trigger'));
    expect(screen.getByTestId('topbar-all-projects-button')).toBeTruthy();
    expect(screen.getByTestId('topbar-new-project-button')).toBeTruthy();

    fireEvent.click(screen.getByTestId('topbar-new-project-button'));
    expect(onAddProject).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('topbar-project-panel')).toBeNull();

    fireEvent.click(screen.getByTestId('topbar-project-trigger'));
    fireEvent.click(screen.getByTestId('topbar-all-projects-button'));
    expect(onSelectWorkspaceProject).toHaveBeenCalledWith(null);
    expect(useNavigationStore.getState().activePage).toBe('projects');
  });

  it('Stop everything displays visible toast feedback for idle stop, active stop, and failure', async () => {
    // 1. Idle stop
    const idleClient = makeRecoveryClient({
      emergencyStop: vi.fn(async () => ({
        stopped_session_ids: [],
        cut_run_count: 0,
        triggers_suspended: false,
        elapsed_ms: 5,
        stopped_at_utc_ms: 1_700_000_000_000,
      })),
      getRecoveryBanner: vi.fn(async () => ({ sessions: [], triggers_suspended: false })),
    });
    const { rerender } = render(
      <>
        <AppContextBar
          savedFlows={[]}
          activeFlowId=""
          onSelectFlow={vi.fn()}
          recoveryClient={idleClient}
          planMeterClient={null}
        />
        <Toaster />
      </>,
    );

    fireEvent.click(screen.getByTestId('sidebar-stop-everything'));
    expect(await screen.findByText('Nothing running to stop.')).toBeTruthy();

    // 2. Active stop (stopped 2 sessions & cut 1 run)
    act(() => {
      toast.clear();
    });
    const activeClient = makeRecoveryClient({
      emergencyStop: vi.fn(async () => ({
        stopped_session_ids: ['ses_1', 'ses_2'],
        cut_run_count: 1,
        triggers_suspended: true,
        elapsed_ms: 25,
        stopped_at_utc_ms: 1_700_000_000_000,
      })),
      getRecoveryBanner: vi.fn(
        async (): Promise<RecoveryBannerSummary> => ({
          sessions: [
            {
              session_id: 'ses_1',
              title: 'One',
              workspace: 'Alpha',
              pause_reason: { reason: 'emergency_stop' },
              stopped_at_utc_ms: 1_700_000_000_000,
            },
          ],
          triggers_suspended: true,
        }),
      ),
    });
    rerender(
      <>
        <AppContextBar
          savedFlows={[]}
          activeFlowId=""
          onSelectFlow={vi.fn()}
          recoveryClient={activeClient}
          planMeterClient={null}
        />
        <Toaster />
      </>,
    );

    fireEvent.click(screen.getByTestId('sidebar-stop-everything'));
    expect(await screen.findByText('Stopped 2 sessions and cut 1 run.')).toBeTruthy();

    // 3. Failure toast
    act(() => {
      toast.clear();
    });
    const failClient = makeRecoveryClient({
      emergencyStop: vi.fn(async () => {
        throw new Error('daemon unreachable');
      }),
    });
    rerender(
      <>
        <AppContextBar
          savedFlows={[]}
          activeFlowId=""
          onSelectFlow={vi.fn()}
          recoveryClient={failClient}
          planMeterClient={null}
        />
        <Toaster />
      </>,
    );

    fireEvent.click(screen.getByTestId('sidebar-stop-everything'));
    await waitFor(() => {
      const matches = screen.getAllByText(/Could not stop everything: daemon unreachable/);
      expect(matches.length).toBe(2);
    });
    expect(screen.getByTestId('sidebar-stop-everything-error').textContent).toContain(
      'daemon unreachable',
    );
  });

  it('Projects navigation item works across AppDock (default base), AppSidebar, AppTopbar, AppRail, GlobalCommandPalette, and g p shortcut', () => {
    // Keyboard shortcut g -> p resolves to Projects
    const gPress = resolveShortcut(
      { key: 'g', metaKey: false, ctrlKey: false, altKey: false, editable: false, dialogOpen: false },
      false,
      true,
    );
    expect(gPress.pendingGo).toBe(true);
    const pPress = resolveShortcut(
      { key: 'p', metaKey: false, ctrlKey: false, altKey: false, editable: false, dialogOpen: false },
      true,
      true,
    );
    expect(pPress.action).toEqual({ kind: 'go', page: 'projects' });

    // AppDock
    const { unmount: unmountDock } = render(
      <AppDock savedFlows={[]} activeFlowId="" onSelectFlow={vi.fn()} />,
    );
    fireEvent.click(screen.getByTestId('nav-item-projects'));
    expect(useNavigationStore.getState().activePage).toBe('projects');
    unmountDock();

    // AppSidebar
    useNavigationStore.getState().setActivePage('home');
    const { unmount: unmountSidebar } = render(
      <AppSidebar savedFlows={[]} activeFlowId="" onSelectFlow={vi.fn()} planMeterClient={null} />,
    );
    fireEvent.click(screen.getByTestId('nav-item-projects'));
    expect(useNavigationStore.getState().activePage).toBe('projects');
    unmountSidebar();

    // AppTopbar
    useNavigationStore.getState().setActivePage('home');
    const { unmount: unmountTopbar } = render(
      <AppTopbar savedFlows={[]} activeFlowId="" onSelectFlow={vi.fn()} planMeterClient={null} />,
    );
    fireEvent.click(screen.getByTestId('nav-item-projects'));
    expect(useNavigationStore.getState().activePage).toBe('projects');
    unmountTopbar();

    // AppRail
    useNavigationStore.getState().setActivePage('home');
    const { unmount: unmountRail } = render(
      <AppRail savedFlows={[]} activeFlowId="" onSelectFlow={vi.fn()} />,
    );
    fireEvent.click(screen.getByTestId('nav-item-projects'));
    expect(useNavigationStore.getState().activePage).toBe('projects');
    unmountRail();

    // GlobalCommandPalette includes Go to Projects
    const onGoTo = vi.fn();
    render(
      <GlobalCommandPalette
        open
        onOpenChange={vi.fn()}
        settingsSections={[]}
        needsYou={[]}
        onGoTo={onGoTo}
        onStartSession={vi.fn()}
        onOpenSettings={vi.fn()}
        onOpenNeedsYou={vi.fn()}
        onOpenHit={vi.fn()}
      />,
    );
    const paletteItem = screen.getByTestId('palette-page-projects');
    expect(paletteItem.textContent).toContain('Projects');
    fireEvent.click(paletteItem);
    expect(onGoTo).toHaveBeenCalledWith('projects');
  });

  it('NavFooterActions help menu mounts cleanly under document.body so clicking Glossary works from top bars', async () => {
    render(
      <AppContextBar
        savedFlows={[]}
        activeFlowId=""
        onSelectFlow={vi.fn()}
        planMeterClient={null}
      />,
    );

    fireEvent.click(screen.getByTestId('nav-help-menu'));
    const helpMenu = screen.getByTestId('nav-help-menu-content');
    expect(helpMenu.parentElement).toBe(document.body);
    fireEvent.click(within(helpMenu).getByTestId('help-menu-glossary'));
    await waitFor(() => {
      expect(useNavigationStore.getState().activePage).toBe('glossary');
    });
  });

  it('FlowWorkbench under default dock theme opens Projects directory & active project center panel and guards Saved flows against beforeLeaveGuard', async () => {
    const getFlowMock = vi.fn(async () => findBuiltInFlowGraphTemplate('tpl_parallel_fanout'));
    const apiClient: FlowApiClient = {
      ...createFlowApiClient('http://127.0.0.1:4310'),
      listFlows: vi.fn(async () => [FLOW_ACTIVE]),
      getFlow: getFlowMock,
    };
    const spec002Client: Spec002ApiClient = {
      ...createSpec002ApiClient('http://127.0.0.1:4310'),
      listProjects: vi.fn(async () => [PROJECT_ALPHA]),
      getProject: vi.fn(async () => PROJECT_ALPHA),
      listAgents: vi.fn(async () => []),
      listProjectSpecs: vi.fn(async () => []),
      listProjectFlows: vi.fn(async () => []),
      listProjectRagStrategies: vi.fn(async () => []),
    };

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={apiClient}
        spec002Client={spec002Client}
      />,
    );

    // Default base theme mounts AppDock + informative AppContextBar with quota strip
    expect(screen.getByTestId('app-dock')).toBeTruthy();
    expect(screen.getByTestId('app-context-bar')).toBeTruthy();
    expect(screen.getByTestId('context-bar-quota-strip')).toBeTruthy();
    expect(screen.queryByTestId('context-bar-project-trigger')).toBeNull();
    expect(screen.queryByTestId('context-bar-flows-trigger')).toBeNull();

    // Clicking Projects in the dock opens the Projects directory, then clicking Alpha Studio opens Overview center panel
    fireEvent.click(screen.getByTestId('nav-item-projects'));
    expect(await screen.findByTestId('projects-directory')).toBeTruthy();
    const openBtn = await screen.findByTestId(`projects-directory-open-${PROJECT_ALPHA.id}`);
    fireEvent.click(openBtn);
    expect(await screen.findByTestId('project-workspace-view')).toBeTruthy();
    expect(await screen.findByTestId('project-overview-tab')).toBeTruthy();

    // Setting a blocking beforeLeaveGuard prevents navigating away via dock Flows button until proceed() runs
    let deferredProceed: (() => void) | null = null;
    act(() => {
      useNavigationStore.getState().setBeforeLeaveGuard((proceed) => {
        deferredProceed = proceed;
        return false;
      });
    });

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    expect(useNavigationStore.getState().activePage).toBe('projects');

    // Confirming the guard proceeds cleanly to Flows
    act(() => {
      deferredProceed?.();
    });
    await waitFor(() => {
      expect(useNavigationStore.getState().activePage).toBe('flows');
    });
    expect(getFlowMock).not.toHaveBeenCalled();
  });
});
