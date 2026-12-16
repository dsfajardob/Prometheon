import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  APP_PAGES,
  parseStoredProjects,
  PROJECTS_STORAGE_KEY,
  selectActiveProject,
  useNavigationStore,
} from './navigationStore';
import type { AppPage, ProjectEntry } from './navigationStore';

describe('useNavigationStore', () => {
  beforeEach(() => {
    window.localStorage.clear();
    useNavigationStore.getState().resetNavigation();
  });

  afterEach(() => {
    window.localStorage.clear();
  });

  it('starts on the home page with no seeded project at 1440x900 baseline', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const state = useNavigationStore.getState();
    expect(state.activePage).toBe('home');
    expect(state.activeSessionId).toBeNull();
    expect(state.activeSessionTab).toBe('summary');
    expect(state.sidebarCollapsed).toBe(false);
    expect(state.activeProjectId).toBeNull();
    expect(state.projects).toEqual([]);
    expect(selectActiveProject(state)).toBeUndefined();
  });

  it('switches across all 7 AppPages and toggles sidebar state', () => {
    const expectedPages: readonly AppPage[] = [
      'home',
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

  it('adds, selects, and removes projects with localStorage persistence', () => {
    const added = useNavigationStore.getState().addProject({
      name: '  Prometheon Core  ',
      repoPath: '  /Users/dev/prometheon  ',
      description: '  Main Rust + TS monorepo  ',
    });

    expect(added.name).toBe('Prometheon Core');
    expect(added.repoPath).toBe('/Users/dev/prometheon');
    expect(added.description).toBe('Main Rust + TS monorepo');
    expect(useNavigationStore.getState().activeProjectId).toBe(added.id);
    expect(selectActiveProject(useNavigationStore.getState())).toEqual(added);

    // Persisted cleanly in localStorage
    const rawStored = window.localStorage.getItem(PROJECTS_STORAGE_KEY);
    expect(rawStored).not.toBeNull();
    const reparsed = parseStoredProjects(rawStored);
    expect(reparsed.length).toBe(1);
    expect(reparsed[0]?.id).toBe(added.id);

    // Duplicate name produces a distinct ID
    const second = useNavigationStore.getState().addProject({
      name: 'Prometheon Core',
      repoPath: '/Users/dev/prometheon-worktree',
    });
    expect(second.id).not.toBe(added.id);
    expect(second.description).toBe('');
    expect(useNavigationStore.getState().activeProjectId).toBe(second.id);

    // Selecting existing project works; unknown ID is ignored
    useNavigationStore.getState().selectProject(added.id);
    expect(useNavigationStore.getState().activeProjectId).toBe(added.id);
    useNavigationStore.getState().selectProject('nonexistent-project-id');
    expect(useNavigationStore.getState().activeProjectId).toBe(added.id);

    // Removing the currently active project falls back to the next remaining project, then null
    useNavigationStore.getState().removeProject(added.id);
    expect(useNavigationStore.getState().activeProjectId).toBe(second.id);
    expect(
      useNavigationStore
        .getState()
        .projects.some((project) => project.id === added.id),
    ).toBe(false);

    useNavigationStore.getState().removeProject(second.id);
    expect(useNavigationStore.getState().projects).toEqual([]);
    expect(useNavigationStore.getState().activeProjectId).toBeNull();

    // Rejects blank name or repoPath
    expect(() =>
      useNavigationStore.getState().addProject({
        name: '   ',
        repoPath: '/tmp/repo',
      }),
    ).toThrow();
    expect(() =>
      useNavigationStore.getState().addProject({
        name: 'Valid Name',
        repoPath: '   ',
      }),
    ).toThrow();
  });

  it('recovers cleanly from malformed or invalid localStorage payloads and hydrates persisted projects', async () => {
    // Pure parser recovery tests (including stripping legacy "." default entries)
    expect(parseStoredProjects(null)).toEqual([]);
    expect(parseStoredProjects('{not-valid-json')).toEqual([]);
    expect(parseStoredProjects('{"wrong":"shape"}')).toEqual([]);
    expect(parseStoredProjects('[]')).toEqual([]);
    expect(
      parseStoredProjects(JSON.stringify([{ id: '', name: 123 }])),
    ).toEqual([]);
    expect(
      parseStoredProjects(
        JSON.stringify([
          {
            id: 'project-local-workspace',
            name: 'Current Workspace',
            repoPath: '.',
            description: 'Local host Git repository',
            isDefault: true,
            createdAtMs: 0,
          },
          {
            id: 'project-dot',
            name: 'Dot Repo',
            repoPath: '.',
            description: '',
            createdAtMs: 1,
          },
        ]),
      ),
    ).toEqual([]);

    // Fresh store module reload with malformed JSON recovers without throwing
    window.localStorage.setItem(PROJECTS_STORAGE_KEY, '{corrupt json!!!');
    vi.resetModules();
    const recoveredModule = await import('./navigationStore');
    expect(recoveredModule.useNavigationStore.getState().projects).toEqual([]);
    expect(
      recoveredModule.useNavigationStore.getState().activeProjectId,
    ).toBeNull();

    // Fresh store module reload with persisted custom projects hydrates cleanly
    const persistedProjects: readonly ProjectEntry[] = [
      {
        id: 'project-alpha',
        name: 'Alpha Repo',
        repoPath: '/Users/dev/alpha',
        description: 'Hydrated project',
        createdAtMs: 1_700_000_000_000,
      },
      {
        id: 'project-beta',
        name: 'Beta Repo',
        repoPath: '/Users/dev/beta',
        description: '',
        createdAtMs: 1_700_000_000_100,
      },
    ];
    window.localStorage.setItem(
      PROJECTS_STORAGE_KEY,
      JSON.stringify([
        ...persistedProjects,
        { id: 'bad-entry', name: null },
      ]),
    );
    vi.resetModules();
    const hydratedModule = await import('./navigationStore');
    const hydratedState = hydratedModule.useNavigationStore.getState();
    expect(hydratedState.projects).toEqual(persistedProjects);
    expect(hydratedState.activeProjectId).toBe('project-alpha');
    expect(hydratedModule.selectActiveProject(hydratedState)).toEqual(
      persistedProjects[0],
    );

    // resetNavigation clears localStorage and restores empty projects list
    hydratedState.resetNavigation();
    expect(window.localStorage.getItem(PROJECTS_STORAGE_KEY)).toBeNull();
    expect(hydratedModule.useNavigationStore.getState().projects).toEqual([]);
    expect(
      hydratedModule.useNavigationStore.getState().activeProjectId,
    ).toBeNull();
  });
});
