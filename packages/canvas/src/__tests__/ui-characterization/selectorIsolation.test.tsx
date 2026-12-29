import { Profiler, useContext } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { PlanWindowsContext } from '@prometheon/contracts';
import type { FlowGraph, Project, Session } from '@prometheon/contracts';
import {
  createFlowApiClient,
  createHarnessConfigApiClient,
  createLibraryApiClient,
  createPluginsApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  useAgentRosterStore,
  useAttentionStore,
  useCatalogStore,
  useConnectionStore,
  useFlowGraphStore,
  useLanguagesStore,
  useLibraryStore,
  useNavigationStore,
  usePlanMeterStore,
  usePluginsStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
  useWatchWallStore,
} from '@prometheon/domain';
import type {
  FlowApiClient,
  HarnessConfigApiClient,
  LibraryApiClient,
  PluginsApiClient,
  Spec002ApiClient,
  Spec003ApiClient,
  WatchWallReader,
  WatchWallStream,
} from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { LiveAnnouncer } from '@prometheon/ui';
import { FlowWorkbench, ShellAnnouncements } from '../../FlowWorkbench';
import { LibraryPage } from '../../library/LibraryPage';
import { WatchWallPage } from '../../pages/WatchWallPage';
import { AgentPluginsSection } from '../../plugins/AgentPluginsSection';
import { findProjectById } from '../../projectLookup';
import { createDefaultPluginRegistry } from '../../registry';
import { LanguagePacksPanel } from '../../settings/LanguagePacksPanel';
import { ModelsCatalogSettings } from '../../settings/ModelsCatalogSettings';
import { PluginsSectionView } from '../../settings/PluginsSection';
import { SettingsPage } from '../../settings/SettingsPage';

function makeProject(id: string, name: string, rootPath: string): Project {
  return {
    id,
    name,
    description: '',
    root_path: rootPath,
    asset_output_subdir: 'outputs',
    linked_folders: [],
    core_instruction: '',
    created_at_utc_ms: 1,
    updated_at_utc_ms: 1,
  };
}

function makeSimpleFlow(): FlowGraph {
  return {
    id: 'flw_iso_1',
    name: 'Isolation Flow',
    description: '',
    nodes: [
      {
        id: 'n_start',
        label: 'Start',
        position: { x: 0, y: 0 },
        kind: { Start: {} },
        inputs: [],
        outputs: [{ id: 'out', label: 'Start', data_type: 'Text', required: false, is_loop_feedback: false }],
      },
      {
        id: 'n_agent',
        label: 'Coder',
        position: { x: 240, y: 0 },
        kind: { Agent: { output_globs: [] } },
        inputs: [{ id: 'prompt', label: 'Prompt', data_type: 'Text', required: false, is_loop_feedback: false }],
        outputs: [{ id: 'text', label: 'Text', data_type: 'Text', required: false, is_loop_feedback: false }],
      },
    ],
    edges: [],
  };
}

function makeOfflineFlowClient(): FlowApiClient {
  const base = createFlowApiClient('http://127.0.0.1:8421');
  return {
    ...base,
    listFlows: vi.fn(async () => []),
    getFlow: vi.fn(async () => makeSimpleFlow()),
    saveFlow: vi.fn(async (graph) => graph),
    connectRunEvents: vi.fn(() => () => undefined),
    eventStreamClient: undefined,
  };
}

function makeOfflineSpec002Client(): Spec002ApiClient {
  return {
    ...createSpec002ApiClient('http://127.0.0.1:8421'),
    listProjects: vi.fn(async () => []),
    listAgents: vi.fn(async () => []),
  };
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function resetStores(): void {
  window.localStorage.clear();
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
  useSessionStore.getState().reset();
  useAgentRosterStore.setState({ agents: [], harnesses: [], errorMessage: null, fieldErrors: {} });
  useAttentionStore.setState({ items: [] });
  usePlanMeterStore.setState({ overview: null });
  useRunTelemetryStore.getState().reset();
  useConnectionStore.setState({ reach: 'online' });
  useLibraryStore.getState().resetLibraryStore();
  useLanguagesStore.setState({ list: null, error: null });
  useCatalogStore.setState({ saved: null, draft: null, dirty: false, status: 'idle', error: null, pendingDiffs: null });
  usePluginsStore.setState({ installed: [], available: [], loaded: false, error: null, copyFailures: null });
  useWatchWallStore.setState({
    agents: [],
    tiles: [],
    overflow: [],
    tails: {},
    live: {},
    inside: {},
    followed: [],
    loading: false,
    error: null,
  });
}

beforeEach(() => {
  resetStores();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  resetStores();
});

describe('PERF-002: FlowWorkbench root shell render isolation', () => {
  it('does not re-render FlowWorkbench shell when flowGraphStore nodes drag at 60 Hz, selection changes, or plan-meter 60s clock ticks', async () => {
    vi.useFakeTimers();
    const nowMs = Date.UTC(2026, 5, 1, 12, 0, 0);
    vi.setSystemTime(nowMs);

    const session = makeSession({ id: 'ses_iso', title: 'Active Session' });
    useSessionStore.setState({ sessions: [session] });
    useNavigationStore.getState().openSession(session.id);
    useFlowGraphStore.getState().loadFlow(makeSimpleFlow());

    const shellWorkspaceRenders = vi.fn<(s: Session) => void>();
    const planTicksSeen: number[] = [];

    function PlanClockObserver(): ReactElement {
      const view = useContext(PlanWindowsContext);
      if (view !== null) {
        planTicksSeen.push(view.nowUtcMs);
      }
      return <div data-testid="plan-observer">{view === null ? 'none' : String(view.nowUtcMs)}</div>;
    }

    const harnessClient: HarnessConfigApiClient = {
      ...createHarnessConfigApiClient('http://127.0.0.1:8421'),
      listHarnesses: vi.fn(async () => []),
      listFlowGraphTemplates: vi.fn(async () => []),
      seedDefaultAgents: vi.fn(async () => []),
    };

    const spec003Client: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:8421'),
      listSessions: vi.fn(async () => [session]),
      listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })),
      getRecoveryBanner: vi.fn(async () => ({ sessions: [], triggers_suspended: false })),
    };

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:8421"
        apiClient={makeOfflineFlowClient()}
        spec002Client={makeOfflineSpec002Client()}
        spec003Client={spec003Client}
        harnessClient={harnessClient}
        healthClient={{ getHealth: vi.fn(async () => ({ status: 'ok', version: '0.1.0' })) }}
        registry={createDefaultPluginRegistry()}
        renderSessionWorkspace={(s): ReactElement => {
          shellWorkspaceRenders(s);
          return <PlanClockObserver />;
        }}
      />,
    );
    await flushMicrotasks();

    const baselineCount = shellWorkspaceRenders.mock.calls.length;
    expect(baselineCount).toBeGreaterThanOrEqual(1);

    // 1. Simulate 10 consecutive 60 Hz node-drag position updates + node selection + graph edit.
    act(() => {
      for (let i = 1; i <= 10; i += 1) {
        useFlowGraphStore.getState().updateNodePosition('n_agent', { x: 240 + i * 5, y: i * 3 });
      }
      useFlowGraphStore.getState().selectNode('n_agent');
      useFlowGraphStore.getState().selectNode(null);
    });
    expect(shellWorkspaceRenders.mock.calls.length).toBe(baselineCount);

    // 2. Simulate plan-meter overview arrival + 60s clock tick: PlanWindowsContext updates,
    //    while FlowWorkbench itself (and renderSessionWorkspace) does NOT re-render!
    act(() => {
      usePlanMeterStore.setState({
        overview: {
          limit_events: [],
          thresholds: { warn_percent: 80, critical_percent: 95 },
          clis: [
            {
              harness_id: 'claude',
              login: 'signed_in',
              active_sessions: [],
              active_agents: [],
              at_limit_until_utc_ms: null,
              last_limit_at_utc_ms: null,
            },
          ],
          windows: [
            {
              harness_id: 'claude',
              read_at_utc_ms: nowMs,
              level: 'ok',
              sample: {
                window_key: '5h',
                label: '5h',
                used_percent: 25,
                resets_at_utc_ms: nowMs + 3_600_000,
              },
            },
          ],
        },
      });
    });
    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(planTicksSeen.length).toBeGreaterThanOrEqual(2);
    expect(shellWorkspaceRenders.mock.calls.length).toBe(baselineCount);

    // 3. Unrelated store updates (attention items, catalog saved, limit holds) do NOT re-render FlowWorkbench.
    act(() => {
      useAttentionStore.setState({
        items: [
          {
            id: 'att_iso',
            kind: 'HumanReviewGate',
            session_id: 'ses_iso',
            session_title: 'Active Session',
            turn_id: 'trn_1',
            project_id: 'prj_1',
            project_name: 'Proj',
            sentence: 'Approve',
            action_label: 'Review',
            waiting_since_utc_ms: nowMs,
          },
        ],
      });
      useCatalogStore.setState({ status: 'ready' });
      useRunTelemetryStore.setState({ limitHolds: [] });
    });
    expect(shellWorkspaceRenders.mock.calls.length).toBe(baselineCount);
  });
});

describe('PERF-010: Whole-store replacement & non-session selector isolation', () => {
  it('LibraryPage ignores unrelated pickedItemId mutations and re-renders on subscribed searchQuery changes', async () => {
    const onRender = vi.fn();
    const libraryClient: LibraryApiClient = {
      ...createLibraryApiClient({ baseUrl: 'http://127.0.0.1:8421' }),
      listSources: vi.fn(async () => []),
      listLocalMcpServers: vi.fn(async () => []),
      listItems: vi.fn(async () => []),
    };

    render(
      <Profiler id="library-page" onRender={onRender}>
        <LibraryPage libraryClient={libraryClient} />
      </Profiler>,
    );
    await flushMicrotasks();

    const afterMount = onRender.mock.calls.length;
    act(() => {
      useLibraryStore.getState().setPickedItemId('item_unrelated');
    });
    expect(onRender.mock.calls.length).toBe(afterMount);

    act(() => {
      useLibraryStore.getState().setSearchQuery('skill');
    });
    expect(onRender.mock.calls.length).toBe(afterMount + 1);
  });

  it('ModelsCatalogSettings ignores unrelated status transitions and re-renders on subscribed error updates', () => {
    const onRender = vi.fn();
    render(
      <Profiler id="models-catalog" onRender={onRender}>
        <ModelsCatalogSettings harnesses={[]} catalogClient={null} />
      </Profiler>,
    );

    const afterMount = onRender.mock.calls.length;
    act(() => {
      useCatalogStore.setState({ status: 'loading' });
      useCatalogStore.setState({ status: 'ready' });
    });
    expect(onRender.mock.calls.length).toBe(afterMount);

    act(() => {
      useCatalogStore.setState({ error: 'Catalog unavailable' });
    });
    expect(onRender.mock.calls.length).toBe(afterMount + 1);
  });

  it('LanguagePacksPanel and PluginsSectionView ignore unrelated store mutations', async () => {
    const langRender = vi.fn();
    render(
      <Profiler id="lang-packs" onRender={langRender}>
        <LanguagePacksPanel />
      </Profiler>,
    );
    await flushMicrotasks();
    const langAfterMount = langRender.mock.calls.length;
    act(() => {
      useLanguagesStore.setState((s) => ({ refresh: s.refresh }));
    });
    expect(langRender.mock.calls.length).toBe(langAfterMount);
    act(() => {
      useLanguagesStore.setState({ error: 'Pack read failed' });
    });
    expect(langRender.mock.calls.length).toBe(langAfterMount + 1);

    const pluginsRender = vi.fn();
    const pluginsClient: PluginsApiClient = {
      ...createPluginsApiClient('http://127.0.0.1:8421'),
      list: vi.fn(async () => ({ installed: [], available: [] })),
    };

    render(
      <Profiler id="plugins-section" onRender={pluginsRender}>
        <PluginsSectionView
          client={pluginsClient}
          activeProject={{ id: 'prj_explicit', name: 'Explicit' }}
          focusedEntryId={null}
          onDirtyChange={vi.fn()}
        />
      </Profiler>,
    );
    await flushMicrotasks();
    const pluginsAfterMount = pluginsRender.mock.calls.length;
    // Because activeProject prop is explicitly provided, projectStore changes must not re-render PluginsSectionView.
    act(() => {
      useProjectStore.setState({
        projects: [makeProject('prj_other', 'Other', '/tmp/other')],
        activeProjectId: 'prj_other',
      });
    });
    expect(pluginsRender.mock.calls.length).toBe(pluginsAfterMount);

    act(() => {
      usePluginsStore.setState({ error: 'Plugin list failed' });
    });
    expect(pluginsRender.mock.calls.length).toBe(pluginsAfterMount + 1);
  });

  it('WatchWallPage ignores high-frequency live/tails frames when tiles, overflow, and inside are unchanged', async () => {
    const onRender = vi.fn();
    const reader: WatchWallReader = {
      getWatchActive: vi.fn(async () => ({ invocations: [] })),
    };
    const stream: WatchWallStream = {
      subscribeGlobal: vi.fn(() => () => undefined),
      subscribeInvocation: vi.fn(() => () => undefined),
    };

    render(
      <Profiler id="watch-wall" onRender={onRender}>
        <WatchWallPage
          apiBaseUrl="http://127.0.0.1:8421"
          reader={reader}
          stream={stream}
          secondScreen={false}
          onSecondScreenChange={vi.fn()}
        />
      </Profiler>,
    );
    await flushMicrotasks();

    const afterMount = onRender.mock.calls.length;
    act(() => {
      useWatchWallStore.setState({
        tails: { inv_1: ['line 1', 'line 2'] },
        live: {
          inv_1: {
            text: 'streaming chunk',
            tokens: { input_tokens: 10, output_tokens: 20 },
            toolCalls: [],
            toolCallsTotal: 0,
            incomplete: false,
          },
        },
      });
    });
    expect(onRender.mock.calls.length).toBe(afterMount);

    // Changing inside active_subagents updates the header counter.
    act(() => {
      useWatchWallStore.setState({
        inside: {
          inv_1: {
            active_subagents: 2,
          },
        },
      });
    });
    expect(onRender.mock.calls.length).toBe(afterMount + 1);
  });

  it('ShellAnnouncements ignores session updates when no session is open and ignores token ticks on active turn', () => {
    const onRender = vi.fn();
    const turn = makeTurn({ id: 'trn_1', title: 'Build', status: 'Running' });
    const session = makeSession({ id: 'ses_1', turns: [turn], active_turn_id: 'trn_1' });

    render(
      <>
        <LiveAnnouncer />
        <Profiler id="shell-announcements" onRender={onRender}>
          <ShellAnnouncements />
        </Profiler>
      </>,
    );

    const beforeUnrelated = onRender.mock.calls.length;
    // activeSessionId is null: session list updates must NOT re-render ShellAnnouncements.
    act(() => {
      useSessionStore.setState({ sessions: [session] });
    });
    expect(onRender.mock.calls.length).toBe(beforeUnrelated);

    // Open session, then mutate only active turn's tokens/duration_ms (id/status/title unchanged).
    act(() => {
      useNavigationStore.setState({ activeSessionId: 'ses_1' });
    });
    const afterOpen = onRender.mock.calls.length;
    act(() => {
      useSessionStore.setState({
        sessions: [
          makeSession({
            id: 'ses_1',
            turns: [{ ...turn, duration_ms: 5_000, tokens: { input_tokens: 500, output_tokens: 300 } }],
            active_turn_id: 'trn_1',
          }),
        ],
      });
    });
    expect(onRender.mock.calls.length).toBe(afterOpen);

    // Changing status DOES re-render and announce.
    act(() => {
      useSessionStore.setState({
        sessions: [
          makeSession({
            id: 'ses_1',
            turns: [{ ...turn, status: 'Done' }],
            active_turn_id: 'trn_1',
          }),
        ],
      });
    });
    expect(onRender.mock.calls.length).toBe(afterOpen + 1);
    expect(screen.getByTestId('live-announcer').textContent).toBe('Turn “Build” is done.');
  });

  it('findProjectById and AgentPluginsSection look up projects in O(1) without re-rendering on sibling project updates', () => {
    const p1 = makeProject('prj_1', 'Alpha', '/work/alpha');
    const p2 = makeProject('prj_2', 'Beta', '/work/beta');
    const projects = [p1, p2];
    expect(findProjectById(projects, 'prj_1')).toBe(p1);
    expect(findProjectById(projects, 'prj_2')).toBe(p2);
    expect(findProjectById(projects, 'prj_missing')).toBeUndefined();
    expect(findProjectById(projects, null)).toBeUndefined();

    useProjectStore.setState({ projects, activeProjectId: 'prj_1' });
    const onRender = vi.fn();
    render(
      <Profiler id="agent-plugins" onRender={onRender}>
        <AgentPluginsSection projectId="prj_1" agentId="agt_1" />
      </Profiler>,
    );
    const afterMount = onRender.mock.calls.length;
    // Updating sibling project p2 keeps prj_1's root_path identical -> 0 re-renders.
    act(() => {
      useProjectStore.setState({
        projects: [p1, { ...p2, name: 'Beta Renamed' }],
      });
    });
    expect(onRender.mock.calls.length).toBe(afterMount);
  });
});

describe('PERF-012: SettingsPage memoized search & guarded nav-focus effect', () => {
  it('focuses the chosen section nav button on exiting search without running focus scan on unrelated renders', async () => {
    const registry = createDefaultPluginRegistry();
    const { rerender } = render(<SettingsPage registry={registry} />);
    await flushMicrotasks();

    const nav = screen.getByRole('navigation', { name: 'Settings sections' });
    const qsaSpy = vi.spyOn(nav, 'querySelectorAll');

    // Unrelated re-renders while not searching must NOT trigger the [data-section-nav] DOM scan.
    rerender(<SettingsPage registry={registry} harnesses={[]} />);
    expect(qsaSpy).not.toHaveBeenCalled();

    const search = screen.getByTestId('settings-search');
    fireEvent.change(search, { target: { value: 'Keyboard' } });
    fireEvent.click(screen.getByTestId('settings-search-hit-keyboard-section'));

    const navBtn = screen.getByTestId('settings-nav-keyboard');
    expect(document.activeElement).toBe(navBtn);
    expect(qsaSpy).toHaveBeenCalledTimes(1);
  });
});
