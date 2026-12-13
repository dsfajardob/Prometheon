import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  AgentId,
  CopySpecToProjectRequest,
  CopySpecToProjectResponse,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  FlowTemplateId,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  ProjectSpecSummary,
  SpecId,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
} from '@prometheon/contracts';
import { mapApiErrorsToFields } from './agentFormRules';
import { Spec002ApiError } from './spec002ApiClient';
import type { Spec002ApiClient } from './spec002ApiClient';

export type ProjectWorkspaceTab =
  | 'flows'
  | 'agents'
  | 'specs'
  | 'instruction'
  | 'folders';

export const PROJECT_WORKSPACE_TABS: readonly ProjectWorkspaceTab[] = [
  'flows',
  'agents',
  'specs',
  'instruction',
  'folders',
];

interface ProjectStoreData {
  readonly projects: readonly Project[];
  readonly activeProjectId: ProjectId | null;
  readonly activeTab: ProjectWorkspaceTab;
  readonly specs: readonly ProjectSpecSummary[];
  readonly includeArchivedSpecs: boolean;
  readonly activeSpecDetail: ProjectSpecDetail | null;
  readonly projectFlows: readonly ProjectFlowView[];
  readonly loadingProjects: boolean;
  readonly loadingWorkspace: boolean;
  readonly errorMessage: string | null;
  readonly fieldErrors: Record<string, string>;
}

export interface ProjectStoreState extends ProjectStoreData {
  readonly loadProjects: (
    client: Spec002ApiClient,
  ) => Promise<readonly Project[]>;
  readonly selectProject: (
    client: Spec002ApiClient,
    projectId: ProjectId | null,
  ) => Promise<void>;
  readonly setActiveTab: (tab: ProjectWorkspaceTab) => void;
  readonly setIncludeArchivedSpecs: (
    client: Spec002ApiClient,
    include: boolean,
  ) => Promise<void>;
  readonly createProject: (
    client: Spec002ApiClient,
    req: CreateProjectRequest,
  ) => Promise<Project | null>;
  readonly updateProject: (
    client: Spec002ApiClient,
    id: ProjectId,
    req: UpdateProjectRequest,
  ) => Promise<Project | null>;
  readonly deleteProject: (
    client: Spec002ApiClient,
    id: ProjectId,
  ) => Promise<boolean>;
  readonly loadProjectWorkspace: (
    client: Spec002ApiClient,
    projectId: ProjectId,
  ) => Promise<void>;
  readonly createSpec: (
    client: Spec002ApiClient,
    projectId: ProjectId,
    req: CreateProjectSpecRequest,
  ) => Promise<ProjectSpecDetail | null>;
  readonly selectSpec: (
    client: Spec002ApiClient,
    specId: SpecId | null,
  ) => Promise<ProjectSpecDetail | null>;
  readonly updateSpec: (
    client: Spec002ApiClient,
    specId: SpecId,
    req: UpdateProjectSpecRequest,
  ) => Promise<ProjectSpecDetail | null>;
  readonly copySpecToProject: (
    client: Spec002ApiClient,
    specId: SpecId,
    version?: number,
  ) => Promise<CopySpecToProjectResponse | null>;
  readonly updateFlowBinding: (
    client: Spec002ApiClient,
    projectId: ProjectId,
    flowId: FlowTemplateId,
    slotAssignments: Record<string, AgentId>,
  ) => Promise<ProjectFlowView | null>;
  readonly clearErrors: () => void;
  readonly reset: () => void;
}

interface ExtractedError {
  readonly errorMessage: string;
  readonly fieldErrors: Record<string, string>;
}

function extractError(err: unknown): ExtractedError {
  if (err instanceof Spec002ApiError) {
    return {
      errorMessage: err.detail,
      fieldErrors: mapApiErrorsToFields(err.fields),
    };
  }
  if (err instanceof Error) {
    return {
      errorMessage: err.message,
      fieldErrors: {},
    };
  }
  return {
    errorMessage: 'An unexpected error occurred.',
    fieldErrors: {},
  };
}

function createInitialData(): ProjectStoreData {
  return {
    projects: [],
    activeProjectId: null,
    activeTab: 'flows',
    specs: [],
    includeArchivedSpecs: false,
    activeSpecDetail: null,
    projectFlows: [],
    loadingProjects: false,
    loadingWorkspace: false,
    errorMessage: null,
    fieldErrors: {},
  };
}

function upsertProject(
  projects: readonly Project[],
  updated: Project,
  prependIfNew: boolean,
): readonly Project[] {
  const exists = projects.some((item) => item.id === updated.id);
  if (exists) {
    return projects.map((item) => (item.id === updated.id ? updated : item));
  }
  return prependIfNew ? [updated, ...projects] : [...projects, updated];
}

function upsertSpecSummary(
  specs: readonly ProjectSpecSummary[],
  summary: ProjectSpecSummary,
): readonly ProjectSpecSummary[] {
  const exists = specs.some((item) => item.id === summary.id);
  if (exists) {
    return specs.map((item) => (item.id === summary.id ? summary : item));
  }
  return [summary, ...specs];
}

let workspaceRequestSeq = 0;

export const useProjectStore: UseBoundStore<StoreApi<ProjectStoreState>> =
  create<ProjectStoreState>((set, get) => ({
    ...createInitialData(),

    async loadProjects(client: Spec002ApiClient): Promise<readonly Project[]> {
      set({
        loadingProjects: true,
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const projects = await client.listProjects();
        set((state) => {
          const activeStillExists =
            state.activeProjectId !== null &&
            projects.some((item) => item.id === state.activeProjectId);
          if (state.activeProjectId !== null && !activeStillExists) {
            return {
              projects,
              activeProjectId: null,
              specs: [],
              activeSpecDetail: null,
              projectFlows: [],
              loadingProjects: false,
            };
          }
          return {
            projects,
            loadingProjects: false,
          };
        });
        return projects;
      } catch (err: unknown) {
        set({
          loadingProjects: false,
          ...extractError(err),
        });
        return get().projects;
      }
    },

    async selectProject(
      client: Spec002ApiClient,
      projectId: ProjectId | null,
    ): Promise<void> {
      if (projectId === null) {
        workspaceRequestSeq += 1;
        set({
          activeProjectId: null,
          specs: [],
          activeSpecDetail: null,
          projectFlows: [],
          loadingWorkspace: false,
          errorMessage: null,
          fieldErrors: {},
        });
        return;
      }

      if (get().activeProjectId !== projectId) {
        set({
          activeProjectId: projectId,
          specs: [],
          activeSpecDetail: null,
          projectFlows: [],
        });
      }
      await get().loadProjectWorkspace(client, projectId);
    },

    setActiveTab(tab: ProjectWorkspaceTab): void {
      set({ activeTab: tab });
    },

    async setIncludeArchivedSpecs(
      client: Spec002ApiClient,
      include: boolean,
    ): Promise<void> {
      set({
        includeArchivedSpecs: include,
        errorMessage: null,
        fieldErrors: {},
      });
      const activeProjectId = get().activeProjectId;
      if (activeProjectId === null) {
        return;
      }
      try {
        const specs = await client.listProjectSpecs(activeProjectId, include);
        set((state) => {
          if (state.activeProjectId !== activeProjectId) {
            return state;
          }
          const keepDetail =
            state.activeSpecDetail !== null &&
            specs.some((item) => item.id === state.activeSpecDetail?.spec.id);
          return {
            specs,
            activeSpecDetail: keepDetail ? state.activeSpecDetail : null,
          };
        });
      } catch (err: unknown) {
        set(extractError(err));
      }
    },

    async createProject(
      client: Spec002ApiClient,
      req: CreateProjectRequest,
    ): Promise<Project | null> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const created = await client.createProject(req);
        set((state) => ({
          projects: upsertProject(state.projects, created, true),
          activeProjectId: created.id,
          activeTab: 'flows',
          specs: [],
          activeSpecDetail: null,
          projectFlows: [],
        }));
        return created;
      } catch (err: unknown) {
        set(extractError(err));
        return null;
      }
    },

    async updateProject(
      client: Spec002ApiClient,
      id: ProjectId,
      req: UpdateProjectRequest,
    ): Promise<Project | null> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const updated = await client.updateProject(id, req);
        set((state) => ({
          projects: upsertProject(state.projects, updated, true),
        }));
        return updated;
      } catch (err: unknown) {
        set(extractError(err));
        return null;
      }
    },

    async deleteProject(
      client: Spec002ApiClient,
      id: ProjectId,
    ): Promise<boolean> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        await client.deleteProject(id);
        set((state) => {
          const nextProjects = state.projects.filter((item) => item.id !== id);
          if (state.activeProjectId === id) {
            workspaceRequestSeq += 1;
            return {
              projects: nextProjects,
              activeProjectId: null,
              specs: [],
              activeSpecDetail: null,
              projectFlows: [],
              loadingWorkspace: false,
            };
          }
          return {
            projects: nextProjects,
          };
        });
        return true;
      } catch (err: unknown) {
        set(extractError(err));
        return false;
      }
    },

    async loadProjectWorkspace(
      client: Spec002ApiClient,
      projectId: ProjectId,
    ): Promise<void> {
      workspaceRequestSeq += 1;
      const reqSeq = workspaceRequestSeq;
      set({
        activeProjectId: projectId,
        loadingWorkspace: true,
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const includeArchived = get().includeArchivedSpecs;
        const [project, specs, projectFlows] = await Promise.all([
          client.getProject(projectId),
          client.listProjectSpecs(projectId, includeArchived),
          client.listProjectFlows(projectId),
        ]);
        if (reqSeq !== workspaceRequestSeq) {
          return;
        }
        set((state) => {
          const keepDetail =
            state.activeSpecDetail !== null &&
            state.activeSpecDetail.spec.project_id === projectId &&
            specs.some((item) => item.id === state.activeSpecDetail?.spec.id);
          return {
            projects: upsertProject(state.projects, project, true),
            activeProjectId: projectId,
            specs,
            activeSpecDetail: keepDetail ? state.activeSpecDetail : null,
            projectFlows,
            loadingWorkspace: false,
          };
        });
      } catch (err: unknown) {
        if (reqSeq !== workspaceRequestSeq) {
          return;
        }
        set({
          loadingWorkspace: false,
          ...extractError(err),
        });
      }
    },

    async createSpec(
      client: Spec002ApiClient,
      projectId: ProjectId,
      req: CreateProjectSpecRequest,
    ): Promise<ProjectSpecDetail | null> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const detail = await client.createProjectSpec(projectId, req);
        set((state) => {
          if (
            state.activeProjectId !== null &&
            state.activeProjectId !== projectId
          ) {
            return state;
          }
          return {
            specs: upsertSpecSummary(state.specs, detail.spec),
            activeSpecDetail: detail,
          };
        });
        return detail;
      } catch (err: unknown) {
        set(extractError(err));
        return null;
      }
    },

    async selectSpec(
      client: Spec002ApiClient,
      specId: SpecId | null,
    ): Promise<ProjectSpecDetail | null> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      if (specId === null) {
        set({ activeSpecDetail: null });
        return null;
      }
      try {
        const detail = await client.getSpec(specId);
        set({ activeSpecDetail: detail });
        return detail;
      } catch (err: unknown) {
        set(extractError(err));
        return null;
      }
    },

    async updateSpec(
      client: Spec002ApiClient,
      specId: SpecId,
      req: UpdateProjectSpecRequest,
    ): Promise<ProjectSpecDetail | null> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const detail = await client.updateSpec(specId, req);
        set((state) => {
          const hideArchived =
            !state.includeArchivedSpecs && detail.spec.status === 'Archived';
          const nextSpecs = hideArchived
            ? state.specs.filter((item) => item.id !== specId)
            : upsertSpecSummary(state.specs, detail.spec);
          return {
            specs: nextSpecs,
            activeSpecDetail: detail,
          };
        });
        return detail;
      } catch (err: unknown) {
        set(extractError(err));
        return null;
      }
    },

    async copySpecToProject(
      client: Spec002ApiClient,
      specId: SpecId,
      version?: number,
    ): Promise<CopySpecToProjectResponse | null> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const req: CopySpecToProjectRequest =
          version !== undefined ? { version } : {};
        return await client.copySpecToProject(specId, req);
      } catch (err: unknown) {
        set(extractError(err));
        return null;
      }
    },

    async updateFlowBinding(
      client: Spec002ApiClient,
      projectId: ProjectId,
      flowId: FlowTemplateId,
      slotAssignments: Record<string, AgentId>,
    ): Promise<ProjectFlowView | null> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const updatedView = await client.updateProjectFlowBinding(
          projectId,
          flowId,
          { slot_assignments: slotAssignments },
        );
        set((state) => {
          const exists = state.projectFlows.some(
            (flow) => flow.template.id === flowId,
          );
          const nextFlows = exists
            ? state.projectFlows.map((flow) =>
                flow.template.id === flowId ? updatedView : flow,
              )
            : [...state.projectFlows, updatedView];
          return {
            projectFlows: nextFlows,
          };
        });
        return updatedView;
      } catch (err: unknown) {
        set(extractError(err));
        return null;
      }
    },

    clearErrors(): void {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
    },

    reset(): void {
      workspaceRequestSeq += 1;
      set(createInitialData());
    },
  }));

export function selectActiveProjectRecord(
  state: ProjectStoreState,
): Project | null {
  if (state.activeProjectId === null) {
    return null;
  }
  return (
    state.projects.find((project) => project.id === state.activeProjectId) ??
    null
  );
}
