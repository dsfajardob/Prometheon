import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { HarnessId, SessionViewTab } from '@prometheon/contracts';

export type AppPage =
  | 'home'
  | 'dashboard'
  | 'watch'
  | 'agents'
  | 'library'
  | 'flows';

export interface ProjectEntry {
  readonly id: string;
  readonly name: string;
  readonly repoPath: string;
  readonly description: string;
  readonly isDefault: boolean;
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

export const DEFAULT_PROJECT_ID: string = 'project-local-workspace';
export const PROJECTS_STORAGE_KEY: string = 'prometheon.projects.v1';

export interface NavigationStoreState {
  readonly activePage: AppPage;
  readonly activeSessionId: string | null;
  readonly activeSessionTab: SessionViewTab;
  readonly activeHarnessId: HarnessId | null;
  readonly sidebarCollapsed: boolean;
  readonly projects: readonly ProjectEntry[];
  readonly activeProjectId: string;
  readonly setActivePage: (page: AppPage) => void;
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

const DEFAULT_PROJECT: ProjectEntry = {
  id: DEFAULT_PROJECT_ID,
  name: 'Current Workspace',
  repoPath: '.',
  description: 'Local host Git repository',
  isDefault: true,
  createdAtMs: 0,
};

function createDefaultProjects(): readonly ProjectEntry[] {
  return [DEFAULT_PROJECT];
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
  const isDefault = value['isDefault'];
  const createdAtMs = value['createdAtMs'];

  if (
    typeof id !== 'string' ||
    id.trim().length === 0 ||
    typeof name !== 'string' ||
    name.trim().length === 0 ||
    typeof repoPath !== 'string' ||
    repoPath.trim().length === 0 ||
    typeof description !== 'string' ||
    typeof isDefault !== 'boolean' ||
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
    isDefault,
    createdAtMs,
  };
}

export function parseStoredProjects(
  raw: string | null,
): readonly ProjectEntry[] {
  if (raw === null || raw.trim().length === 0) {
    return createDefaultProjects();
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return createDefaultProjects();
  }

  if (!Array.isArray(parsed)) {
    return createDefaultProjects();
  }

  const validProjects: ProjectEntry[] = [];
  const seenIds = new Set<string>();

  for (const item of parsed) {
    const entry = parseProjectEntry(item);
    if (entry === null || seenIds.has(entry.id)) {
      continue;
    }
    seenIds.add(entry.id);
    validProjects.push(entry);
  }

  if (validProjects.length === 0) {
    return createDefaultProjects();
  }

  return validProjects;
}

export function getStorage(): Storage | null {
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
  const storage = getStorage();
  if (storage === null) {
    return createDefaultProjects();
  }
  try {
    return parseStoredProjects(storage.getItem(PROJECTS_STORAGE_KEY));
  } catch {
    return createDefaultProjects();
  }
}

function persistProjectsToStorage(projects: readonly ProjectEntry[]): void {
  const storage = getStorage();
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
  const storage = getStorage();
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
const initialActiveProjectId: string =
  initialProjects.find((project) => project.id === DEFAULT_PROJECT_ID)?.id ??
  initialProjects[0]?.id ??
  DEFAULT_PROJECT_ID;

export const useNavigationStore: UseBoundStore<StoreApi<NavigationStoreState>> =
  create<NavigationStoreState>((set, get) => ({
    activePage: 'home',
    activeSessionId: null,
    activeSessionTab: 'summary',
    activeHarnessId: null,
    sidebarCollapsed: false,
    projects: initialProjects,
    activeProjectId: initialActiveProjectId,

    setActivePage(page: AppPage): void {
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
        isDefault: false,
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
      if (
        target === undefined ||
        target.isDefault ||
        target.id === DEFAULT_PROJECT_ID
      ) {
        return;
      }

      const filtered = state.projects.filter(
        (project) => project.id !== projectId,
      );
      const nextProjects =
        filtered.length === 0 ? createDefaultProjects() : filtered;

      let nextActiveProjectId = state.activeProjectId;
      if (state.activeProjectId === projectId) {
        const fallbackDefault = nextProjects.find(
          (project) => project.isDefault || project.id === DEFAULT_PROJECT_ID,
        );
        nextActiveProjectId =
          fallbackDefault?.id ?? nextProjects[0]?.id ?? DEFAULT_PROJECT_ID;
      }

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
        projects: createDefaultProjects(),
        activeProjectId: DEFAULT_PROJECT_ID,
      });
    },
  }));

export function selectActiveProject(
  state: NavigationStoreState,
): ProjectEntry | undefined {
  return state.projects.find((project) => project.id === state.activeProjectId);
}
