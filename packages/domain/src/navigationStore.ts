import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { HarnessId, SessionViewTab } from '@prometheon/contracts';

export type AppPage =
  | 'home'
  | 'dashboard'
  | 'watch'
  | 'agents'
  | 'library'
  | 'flows'
  | 'settings';

export interface ProjectEntry {
  readonly id: string;
  readonly name: string;
  readonly repoPath: string;
  readonly description: string;
  readonly createdAtMs: number;
}

export interface AddProjectInput {
  readonly name: string;
  readonly repoPath: string;
  readonly description?: string;
}

export const APP_PAGES: readonly AppPage[] = [
  'home',
  'dashboard',
  'watch',
  'agents',
  'library',
  'flows',
];

export const PROJECTS_STORAGE_KEY: string = 'prometheon.projects.v1';

export interface NavigationStoreState {
  readonly activePage: AppPage;
  readonly activeSessionId: string | null;
  readonly activeSessionTab: SessionViewTab;
  readonly activeHarnessId: HarnessId | null;
  readonly sidebarCollapsed: boolean;
  readonly projects: readonly ProjectEntry[];
  readonly activeProjectId: string | null;
  readonly beforeLeaveGuard: ((proceed: () => void) => boolean) | null;
  readonly setActivePage: (page: AppPage) => void;
  readonly setBeforeLeaveGuard: (
    guard: ((proceed: () => void) => boolean) | null,
  ) => void;
  readonly openSession: (sessionId: string, tab?: SessionViewTab) => void;
  readonly closeSession: () => void;
  readonly setActiveSessionTab: (tab: SessionViewTab) => void;
  readonly openHarness: (harnessId: HarnessId) => void;
  readonly closeHarness: () => void;
  readonly toggleSidebar: () => void;
  readonly setSidebarCollapsed: (collapsed: boolean) => void;
  readonly selectProject: (projectId: string) => void;
  readonly addProject: (input: AddProjectInput) => ProjectEntry;
  readonly removeProject: (projectId: string) => void;
  readonly resetNavigation: () => void;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function parseProjectEntry(value: unknown): ProjectEntry | null {
  if (!isRecord(value)) {
    return null;
  }

  const id = value['id'];
  const name = value['name'];
  const repoPath = value['repoPath'];
  const description = value['description'];
  const createdAtMs = value['createdAtMs'];

  if (
    typeof id !== 'string' ||
    id.trim().length === 0 ||
    typeof name !== 'string' ||
    name.trim().length === 0 ||
    typeof repoPath !== 'string' ||
    repoPath.trim().length === 0 ||
    typeof description !== 'string' ||
    typeof createdAtMs !== 'number' ||
    !Number.isFinite(createdAtMs)
  ) {
    return null;
  }

  return {
    id: id.trim(),
    name: name.trim(),
    repoPath: repoPath.trim(),
    description: description.trim(),
    createdAtMs,
  };
}

export function parseStoredProjects(
  raw: string | null,
): readonly ProjectEntry[] {
  if (raw === null || raw.trim().length === 0) {
    return [];
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }

  if (!Array.isArray(parsed)) {
    return [];
  }

  const validProjects: ProjectEntry[] = [];
  const seenIds = new Set<string>();

  for (const item of parsed) {
    const entry = parseProjectEntry(item);
    if (entry === null || entry.repoPath === '.' || seenIds.has(entry.id)) {
      continue;
    }
    seenIds.add(entry.id);
    validProjects.push(entry);
  }

  return validProjects;
}

export function getLocalStorage(): Storage | null {
  try {
    const storage = globalThis.localStorage;
    if (
      typeof storage === 'object' &&
      storage !== null &&
      typeof storage.getItem === 'function' &&
      typeof storage.setItem === 'function' &&
      typeof storage.removeItem === 'function'
    ) {
      return storage;
    }
    return null;
  } catch {
    return null;
  }
}

function hydrateProjectsFromStorage(): readonly ProjectEntry[] {
  const storage = getLocalStorage();
  if (storage === null) {
    return [];
  }
  try {
    return parseStoredProjects(storage.getItem(PROJECTS_STORAGE_KEY));
  } catch {
    return [];
  }
}

function persistProjectsToStorage(projects: readonly ProjectEntry[]): void {
  const storage = getLocalStorage();
  if (storage === null) {
    return;
  }
  try {
    storage.setItem(PROJECTS_STORAGE_KEY, JSON.stringify(projects));
  } catch {
    // Ignore storage persistence errors in constrained browser environments.
  }
}

function clearProjectsStorage(): void {
  const storage = getLocalStorage();
  if (storage === null) {
    return;
  }
  try {
    storage.removeItem(PROJECTS_STORAGE_KEY);
  } catch {
    // Ignore storage cleanup errors in constrained browser environments.
  }
}

function generateProjectId(
  name: string,
  existingProjects: readonly ProjectEntry[],
): string {
  const slug = name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
  const base = `project-${slug.length > 0 ? slug : 'repo'}`;
  const existingIds = new Set<string>(
    existingProjects.map((project) => project.id),
  );
  if (!existingIds.has(base)) {
    return base;
  }
  let suffix = 2;
  while (existingIds.has(`${base}-${String(suffix)}`)) {
    suffix += 1;
  }
  return `${base}-${String(suffix)}`;
}

const initialProjects: readonly ProjectEntry[] = hydrateProjectsFromStorage();
const initialActiveProjectId: string | null = initialProjects[0]?.id ?? null;

export const useNavigationStore: UseBoundStore<StoreApi<NavigationStoreState>> =
  create<NavigationStoreState>((set, get) => ({
    activePage: 'home',
    activeSessionId: null,
    activeSessionTab: 'summary',
    activeHarnessId: null,
    sidebarCollapsed: false,
    projects: initialProjects,
    activeProjectId: initialActiveProjectId,
    beforeLeaveGuard: null,

    setBeforeLeaveGuard(
      guard: ((proceed: () => void) => boolean) | null,
    ): void {
      set({ beforeLeaveGuard: guard });
    },

    setActivePage(page: AppPage): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && page !== activePage) {
        const allowed = beforeLeaveGuard(() => {
          set({ beforeLeaveGuard: null });
          get().setActivePage(page);
        });
        if (!allowed) {
          return;
        }
      }
      if (page === 'home') {
        set({ activePage: 'home', activeSessionId: null });
        return;
      }
      if (page === 'agents') {
        set({ activePage: 'agents', activeHarnessId: null });
        return;
      }
      set({ activePage: page });
    },

    openSession(sessionId: string, tab?: SessionViewTab): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && activePage !== 'home') {
        const allowed = beforeLeaveGuard(() => {
          set({ beforeLeaveGuard: null });
          get().openSession(sessionId, tab);
        });
        if (!allowed) {
          return;
        }
      }
      set({
        activePage: 'home',
        activeSessionId: sessionId,
        activeSessionTab: tab ?? 'summary',
      });
    },

    closeSession(): void {
      set({ activeSessionId: null });
    },

    setActiveSessionTab(tab: SessionViewTab): void {
      set({ activeSessionTab: tab });
    },

    openHarness(harnessId: HarnessId): void {
      const { beforeLeaveGuard, activePage } = get();
      if (beforeLeaveGuard !== null && activePage !== 'agents') {
        const allowed = beforeLeaveGuard(() => {
          set({ beforeLeaveGuard: null });
          get().openHarness(harnessId);
        });
        if (!allowed) {
          return;
        }
      }
      set({
        activePage: 'agents',
        activeHarnessId: harnessId,
      });
    },

    closeHarness(): void {
      set({ activeHarnessId: null });
    },

    toggleSidebar(): void {
      set((state) => ({ sidebarCollapsed: !state.sidebarCollapsed }));
    },

    setSidebarCollapsed(collapsed: boolean): void {
      set({ sidebarCollapsed: collapsed });
    },

    selectProject(projectId: string): void {
      set((state) => {
        const exists = state.projects.some(
          (project) => project.id === projectId,
        );
        if (!exists || state.activeProjectId === projectId) {
          return state;
        }
        return { activeProjectId: projectId };
      });
    },

    addProject(input: AddProjectInput): ProjectEntry {
      const name = input.name.trim();
      const repoPath = input.repoPath.trim();
      const description = (input.description ?? '').trim();

      if (name.length === 0) {
        throw new Error('Project name must not be empty.');
      }
      if (repoPath.length === 0) {
        throw new Error('Project repository path must not be empty.');
      }

      const state = get();
      const entry: ProjectEntry = {
        id: generateProjectId(name, state.projects),
        name,
        repoPath,
        description,
        createdAtMs: Date.now(),
      };
      const nextProjects = [...state.projects, entry];
      persistProjectsToStorage(nextProjects);
      set({
        projects: nextProjects,
        activeProjectId: entry.id,
      });
      return entry;
    },

    removeProject(projectId: string): void {
      const state = get();
      const target = state.projects.find((project) => project.id === projectId);
      if (target === undefined) {
        return;
      }

      const nextProjects = state.projects.filter(
        (project) => project.id !== projectId,
      );
      const nextActiveProjectId =
        state.activeProjectId === projectId
          ? (nextProjects[0]?.id ?? null)
          : state.activeProjectId;

      persistProjectsToStorage(nextProjects);
      set({
        projects: nextProjects,
        activeProjectId: nextActiveProjectId,
      });
    },

    resetNavigation(): void {
      clearProjectsStorage();
      set({
        activePage: 'home',
        activeSessionId: null,
        activeSessionTab: 'summary',
        activeHarnessId: null,
        sidebarCollapsed: false,
        projects: [],
        activeProjectId: null,
        beforeLeaveGuard: null,
      });
    },
  }));

export function selectActiveProject(
  state: NavigationStoreState,
): ProjectEntry | undefined {
  if (state.activeProjectId === null) {
    return undefined;
  }
  return state.projects.find((project) => project.id === state.activeProjectId);
}
