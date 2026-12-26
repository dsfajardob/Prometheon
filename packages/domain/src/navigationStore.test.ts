import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  APP_PAGES,
  useNavigationStore,
} from './navigationStore';
import type { AppPage } from './navigationStore';
import { computeRunningNowStrips } from './sessionRules';
import { SIDEBAR_PREFS_STORAGE_KEY, parseSidebarPrefs, sortPinnedFirst } from './sidebarPrefs';
import { makeExec, makeSession, makeTurn } from './testing/sessionFixtures';

describe('useNavigationStore', () => {
  beforeEach(() => {
    window.localStorage.clear();
    useNavigationStore.getState().resetNavigation();
  });

  afterEach(() => {
    window.localStorage.clear();
  });

  it('starts on the home page with clean navigation state at 1440x900 baseline and no legacy project fields', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const state = useNavigationStore.getState();
    expect(state.activePage).toBe('home');
    expect(state.activeSessionId).toBeNull();
    expect(state.activeSessionTab).toBe('summary');
    expect(state.activeHarnessId).toBeNull();
    expect(state.sidebarCollapsed).toBe(false);
    expect(state.beforeLeaveGuard).toBeNull();
    expect('projects' in state).toBe(false);
    expect('activeProjectId' in state).toBe(false);
    expect('addProject' in state).toBe(false);
    expect('removeProject' in state).toBe(false);
    expect('selectProject' in state).toBe(false);
    expect(window.localStorage.getItem('prometheon.projects.v1')).toBeNull();
  });

  it('switches across all 8 AppPages and toggles sidebar state', () => {
    const expectedPages: readonly AppPage[] = [
      'home',
      'search',
      'dashboard',
      'watch',
      'agents',
      'library',
      'flows',
      'builder',
    ];
    expect(APP_PAGES).toEqual(expectedPages);

    for (const page of expectedPages) {
      useNavigationStore.getState().setActivePage(page);
      expect(useNavigationStore.getState().activePage).toBe(page);
    }

    expect(useNavigationStore.getState().sidebarCollapsed).toBe(false);
    useNavigationStore.getState().toggleSidebar();
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(true);
    useNavigationStore.getState().toggleSidebar();
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(false);

    useNavigationStore.getState().setSidebarCollapsed(true);
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(true);
  });

  it('opens, switches tabs, closes sessions, and clears activeSessionId when clicking home', () => {
    useNavigationStore.getState().setActivePage('agents');
    useNavigationStore.getState().openSession('ses_01', 'board');
    expect(useNavigationStore.getState().activePage).toBe('home');
    expect(useNavigationStore.getState().activeSessionId).toBe('ses_01');
    expect(useNavigationStore.getState().activeSessionTab).toBe('board');

    useNavigationStore.getState().setActiveSessionTab('plan');
    expect(useNavigationStore.getState().activeSessionTab).toBe('plan');

    // Navigating to a non-home page preserves activeSessionId
    useNavigationStore.getState().setActivePage('agents');
    expect(useNavigationStore.getState().activePage).toBe('agents');
    expect(useNavigationStore.getState().activeSessionId).toBe('ses_01');

    // Clicking Home clears activeSessionId so the Home overview is shown
    useNavigationStore.getState().setActivePage('home');
    expect(useNavigationStore.getState().activePage).toBe('home');
    expect(useNavigationStore.getState().activeSessionId).toBeNull();

    // Default tab when opening without explicit tab is summary, and closeSession clears it
    useNavigationStore.getState().openSession('ses_02');
    expect(useNavigationStore.getState().activeSessionId).toBe('ses_02');
    expect(useNavigationStore.getState().activeSessionTab).toBe('summary');
    useNavigationStore.getState().closeSession();
    expect(useNavigationStore.getState().activeSessionId).toBeNull();
  });

  it('opens one Settings section and keeps it when Settings is opened again', () => {
    useNavigationStore.getState().openSettings('appearance');
    expect(useNavigationStore.getState()).toMatchObject({ activePage: 'settings', settingsSectionId: 'appearance' });
    useNavigationStore.getState().setActivePage('home');
    useNavigationStore.getState().setActivePage('settings');
    expect(useNavigationStore.getState().settingsSectionId).toBe('appearance');
  });

  it('opens and closes harness screens under Agents and clears activeHarnessId on Agents or reset', () => {
    expect(useNavigationStore.getState().activeHarnessId).toBeNull();

    useNavigationStore.getState().openHarness('Antigravity');
    expect(useNavigationStore.getState().activePage).toBe('agents');
    expect(useNavigationStore.getState().activeHarnessId).toBe('Antigravity');

    useNavigationStore.getState().setActivePage('agents');
    expect(useNavigationStore.getState().activePage).toBe('agents');
    expect(useNavigationStore.getState().activeHarnessId).toBeNull();

    useNavigationStore.getState().openHarness('ClaudeCode');
    expect(useNavigationStore.getState().activeHarnessId).toBe('ClaudeCode');
    useNavigationStore.getState().closeHarness();
    expect(useNavigationStore.getState().activeHarnessId).toBeNull();

    useNavigationStore.getState().openHarness('Codex');
    useNavigationStore.getState().resetNavigation();
    expect(useNavigationStore.getState().activeHarnessId).toBeNull();
  });

  it('respects beforeLeaveGuard on page, session, and harness transitions', () => {
    let blockedCount = 0;
    useNavigationStore.getState().setBeforeLeaveGuard(() => {
      blockedCount += 1;
      return false;
    });

    useNavigationStore.getState().setActivePage('flows');
    expect(useNavigationStore.getState().activePage).toBe('home');
    expect(blockedCount).toBe(1);

    useNavigationStore.getState().openHarness('Codex');
    expect(useNavigationStore.getState().activePage).toBe('home');
    expect(blockedCount).toBe(2);

    useNavigationStore.getState().setBeforeLeaveGuard(null);
    useNavigationStore.getState().setActivePage('flows');
    expect(useNavigationStore.getState().activePage).toBe('flows');
  });

  it('opens the Glossary as a page of its own', () => {
    useNavigationStore.getState().setActivePage('glossary');
    expect(useNavigationStore.getState().activePage).toBe('glossary');
  });

  it('stores sidebar preferences per browser and reads them back', () => {
    const nav = useNavigationStore.getState();
    nav.setSidebarCollapsed(true);
    nav.setSidebarWidth(300);
    nav.togglePinnedProject('prj_a');
    nav.togglePinnedFlow('flow_a');
    nav.toggleExpandedProject('prj_b');
    nav.setShowArchived(true);
    const stored = window.localStorage.getItem(SIDEBAR_PREFS_STORAGE_KEY);
    expect(parseSidebarPrefs(stored)).toEqual({
      collapsed: true,
      sidebarWidthPx: 300,
      pinnedProjectIds: ['prj_a'],
      pinnedFlowIds: ['flow_a'],
      expandedProjectIds: ['prj_b'],
      showArchived: true,
    });

    // A reset reads the browser's preferences back instead of clearing them.
    useNavigationStore.getState().resetNavigation();
    expect(useNavigationStore.getState()).toMatchObject({ sidebarCollapsed: true, sidebarWidthPx: 300, pinnedFlowIds: ['flow_a'] });

    // Pinning again unpins.
    useNavigationStore.getState().togglePinnedProject('prj_a');
    expect(useNavigationStore.getState().pinnedProjectIds).toEqual([]);
  });

  it('recovers from corrupt or partial stored preferences field by field', () => {
    const defaults = parseSidebarPrefs(null);
    expect(defaults).toEqual({
      collapsed: false, sidebarWidthPx: 240, pinnedProjectIds: [], pinnedFlowIds: [], expandedProjectIds: [], showArchived: false,
    });
    for (const raw of ['{not json', '[1,2]', 'null', '42']) expect(parseSidebarPrefs(raw)).toEqual(defaults);
    window.localStorage.setItem(
      SIDEBAR_PREFS_STORAGE_KEY,
      JSON.stringify({ collapsed: 'yes', sidebarWidthPx: 'wide', pinnedProjectIds: ['prj_a', 7, 'prj_a'], showArchived: true }),
    );
    useNavigationStore.getState().resetNavigation();
    expect(useNavigationStore.getState()).toMatchObject({
      sidebarCollapsed: false, sidebarWidthPx: 240, pinnedProjectIds: ['prj_a'], pinnedFlowIds: [], showArchived: true,
    });
  });

  it('clamps the sidebar width to 200-360 px', () => {
    const cases: readonly (readonly [number, number])[] = [[120, 200], [199.6, 200], [280, 280], [360.4, 360], [900, 360], [Number.NaN, 240]];
    for (const [asked, kept] of cases) {
      useNavigationStore.getState().setSidebarWidth(asked);
      expect(useNavigationStore.getState().sidebarWidthPx).toBe(kept);
      expect(parseSidebarPrefs(JSON.stringify({ sidebarWidthPx: asked })).sidebarWidthPx).toBe(kept);
    }
  });

  it('orders pinned items first and keeps each group in its order', () => {
    const items = [{ id: 'a' }, { id: 'b' }, { id: 'c' }, { id: 'd' }];
    expect(sortPinnedFirst(items, ['d', 'b'], (item) => item.id).map((item) => item.id)).toEqual(['b', 'd', 'a', 'c']);
    expect(sortPinnedFirst(items, [], (item) => item.id)).toEqual(items);
  });

  it('projects running sessions into running-now strips', () => {
    const now = 1_000_000;
    const running = makeSession({
      id: 'ses_run',
      status: 'Running',
      created_at_utc_ms: now - 90_000,
      turns: [
        makeTurn({ id: 'trn_2', order_index: 2, status: 'Pending', started_at_utc_ms: null }),
        makeTurn({ id: 'trn_0', order_index: 0, status: 'Done', started_at_utc_ms: now - 60_000 }),
        makeTurn({
          id: 'trn_1',
          order_index: 1,
          status: 'Running',
          started_at_utc_ms: now - 20_000,
          agents: [
            makeExec({ agent_id: 'dev', status: 'Running' }),
            makeExec({ agent_id: 'dev', status: 'Running' }),
            makeExec({ agent_id: 'qa', status: 'Done' }),
            makeExec({ agent_id: null, status: 'Running' }),
          ],
        }),
        makeTurn({ id: 'trn_3', order_index: 3, status: 'Skipped', started_at_utc_ms: null }),
      ],
    });
    const strips = computeRunningNowStrips(
      [makeSession({ id: 'ses_paused', status: 'Paused' }), running, makeSession({ id: 'ses_empty', status: 'Running', created_at_utc_ms: now + 5, turns: [] })],
      now,
    );
    expect(strips.map((strip) => strip.session.id)).toEqual(['ses_run', 'ses_empty']);
    const [strip, empty] = strips;
    expect(strip?.turnDots).toEqual([
      { turnId: 'trn_0', status: 'Done' },
      { turnId: 'trn_1', status: 'Running' },
      { turnId: 'trn_2', status: 'Pending' },
      { turnId: 'trn_3', status: 'Skipped' },
    ]);
    expect(strip?.workingAgentIds).toEqual(['dev']);
    expect(strip?.elapsedMs).toBe(90_000);
    expect(strip?.progressRatio).toBe(0.5);
    expect(empty).toMatchObject({ turnDots: [], workingAgentIds: [], elapsedMs: 0, progressRatio: 0 });
  });

  it('counts sessions whose work still goes on as running now', () => {
    const statuses = ['Running', 'Pausing', 'BetweenRounds', 'Paused', 'NeedsYou', 'Completed'] as const;
    const sessions = statuses.map((status) => makeSession({ id: `ses_${status}`, status }));
    expect(computeRunningNowStrips(sessions, 0).map((strip) => strip.session.status)).toEqual(['Running', 'Pausing', 'BetweenRounds']);
  });
});
