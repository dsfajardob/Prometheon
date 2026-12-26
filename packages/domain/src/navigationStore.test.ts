import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  APP_PAGES,
  useNavigationStore,
} from './navigationStore';
import type { AppPage } from './navigationStore';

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
});
