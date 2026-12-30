import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  ChosenBranch,
  AgentId,
  ArtDirectionResponse,
  ArtReferenceId,
  CopySpecToProjectRequest,
  CopySpecToProjectResponse,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  FlowTemplateId,
  FolderPreflightReport,
  ImportProjectSpecRequest,
  LinkedFolder,
  LinkedFolderInput,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  ProjectSpecSummary,
  RagStrategyInfo,
  SaveArtDirectionRequest,
  SpecId,
  SpecProgressReport,
  SpecVersionDiff,
  TriggerId,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
  ContextFileId,
  ContextFileListResponse,
  ContextFileRecord,
  UpdateContextFileRequest,
} from '@prometheon/contracts';
import { formatApiDetailWithUnkeyedFields, mapApiErrorsToFields } from './agentFormRules';
import { ART_DIRECTION_CONFLICT_MESSAGE } from './artDirectionApiClient';
import type { ArtDirectionApiClient } from './artDirectionApiClient';
import { DEFAULT_RAG_STRATEGIES, Spec002ApiError } from './spec002ApiClient';
import type { ContextFilesApiClient } from './contextFilesApiClient';
import type {
  CreateFolderResponse,
  CreateLinkedFolderRequest,
  Spec002ApiClient,
} from './spec002ApiClient';

export type ProjectWorkspaceTab =
  | 'overview'
  | 'sessions'
  | 'dashboard'
  | 'triggers'
  | 'flows'
  | 'agents'
  | 'specs'
  | 'instruction'
  | 'art-direction'
  | 'folders'
  | 'settings';

export const PROJECT_WORKSPACE_TABS: readonly ProjectWorkspaceTab[] = [
  'overview',
  'sessions',
  'dashboard',
  'triggers',
  'flows',
  'agents',
  'specs',
  'instruction',
  'art-direction',
  'folders',
  'settings',
];

/** A trigger turns on only with a daily ceiling of at least one start: it never runs unbounded. */
export function canEnableTrigger(trigger: { readonly daily_ceiling: number }): boolean {
  return Number.isInteger(trigger.daily_ceiling) && trigger.daily_ceiling >= 1;
}

interface ProjectStoreData {
  readonly projects: readonly Project[];
  readonly activeProjectId: ProjectId | null;
  readonly activeTab: ProjectWorkspaceTab;
  /** The trigger the Triggers tab brings into view once, when opened from Home or a session. */
  readonly focusedTriggerId: TriggerId | null;
  readonly specs: readonly ProjectSpecSummary[];
  readonly includeArchivedSpecs: boolean;
  readonly activeSpecDetail: ProjectSpecDetail | null;
  readonly projectFlows: readonly ProjectFlowView[];
  readonly ragStrategies: readonly RagStrategyInfo[];
  readonly loadingProjects: boolean;
  readonly loadingWorkspace: boolean;
  readonly loadingRagStrategies: boolean;
  readonly folderBranchesById: Readonly<Record<string, readonly string[]>>;
  readonly folderPreflightById: Readonly<Record<string, FolderPreflightReport>>;
  readonly loadingFolderPreflightId: string | null;
  readonly specProgressById: Readonly<Record<string, SpecProgressReport>>;
  readonly loadingSpecProgressId: string | null;
  readonly specDiff: SpecVersionDiff | null;
  readonly loadingSpecDiff: boolean;
  readonly artDirectionByProject: Readonly<Record<string, ArtDirectionResponse>>;
  readonly loadingArtDirection: boolean;
  readonly savingArtDirection: boolean;
  readonly artDirectionConflict: string | null;
  readonly errorMessage: string | null;
  readonly fieldErrors: Record<string, string>;
  /** The open project's context files (FTR-FILES), kept with the project they were read for. */
  readonly contextFiles: { readonly projectId: ProjectId; readonly response: ContextFileListResponse } | null;
  readonly contextFilesBusy: boolean;
  /** Why the last context file action failed, such as a pin past 200 KB of text. */
  readonly contextFilesError: string | null;
}

export interface ProjectStoreState extends ProjectStoreData {
  readonly loadContextFiles: (client: ContextFilesApiClient, projectId: ProjectId) => Promise<void>;
  readonly uploadContextFile: (client: ContextFilesApiClient, projectId: ProjectId, file: Blob, filename: string) => Promise<ContextFileRecord | null>;
  readonly updateContextFile: (client: ContextFilesApiClient, projectId: ProjectId, id: ContextFileId, req: UpdateContextFileRequest) => Promise<ContextFileRecord | null>;
  readonly removeContextFile: (client: ContextFilesApiClient, projectId: ProjectId, id: ContextFileId) => Promise<boolean>;
  /** Turns the project's specifications as context on or off, keeping its other settings. */
  readonly setIncludeSpecsAsContext: (client: Spec002ApiClient, files: ContextFilesApiClient, project: Project, include: boolean) => Promise<boolean>;
  readonly clearContextFilesError: () => void;
  readonly loadProjects: (
    client: Spec002ApiClient,
  ) => Promise<readonly Project[]>;
  readonly selectProject: (
    client: Spec002ApiClient,
    projectId: ProjectId | null,
  ) => Promise<void>;
  readonly setActiveTab: (tab: ProjectWorkspaceTab) => void;
  /** Shows the Triggers tab with this trigger brought into view; null only forgets it. */
  readonly focusTrigger: (triggerId: TriggerId | null) => void;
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
    deleteBranches?: readonly ChosenBranch[],
  ) => Promise<boolean>;
  readonly loadProjectWorkspace: (
    client: Spec002ApiClient,
    projectId: ProjectId,
  ) => Promise<void>;
  readonly listProjectRagStrategies: (
    client: Spec002ApiClient,
    projectId: ProjectId,
  ) => Promise<readonly RagStrategyInfo[]>;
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
  readonly copySpecToProject: (client: Spec002ApiClient, specId: SpecId, version?: number, folderId?: string) => Promise<CopySpecToProjectResponse | null>;
  readonly importSpec: (client: Spec002ApiClient, projectId: ProjectId, req: ImportProjectSpecRequest) => Promise<ProjectSpecDetail | null>;
  readonly loadSpecProgress: (client: Spec002ApiClient, specId: SpecId) => Promise<SpecProgressReport | null>;
  readonly loadSpecDiff: (client: Spec002ApiClient, specId: SpecId, verA: number, verB: number) => Promise<SpecVersionDiff | null>;
  readonly updateFlowBinding: (client: Spec002ApiClient, projectId: ProjectId, flowId: FlowTemplateId, slotAssignments: Record<string, AgentId>) => Promise<ProjectFlowView | null>;
  readonly loadProjectFolders: (client: Spec002ApiClient, projectId: ProjectId) => Promise<readonly LinkedFolder[]>;
  readonly createProjectFolder: (client: Spec002ApiClient, projectId: ProjectId, req: CreateLinkedFolderRequest) => Promise<CreateFolderResponse | null>;
  readonly updateLinkedFolder: (client: Spec002ApiClient, projectId: ProjectId, folderId: string, req: LinkedFolderInput) => Promise<LinkedFolder | null>;
  readonly deleteLinkedFolder: (client: Spec002ApiClient, projectId: ProjectId, folderId: string) => Promise<boolean>;
  readonly loadFolderBranches: (client: Spec002ApiClient, folderId: string) => Promise<readonly string[]>;
  readonly loadFolderPreflight: (client: Spec002ApiClient, folderId: string) => Promise<FolderPreflightReport | null>;
  readonly loadArtDirection: (client: ArtDirectionApiClient, projectId: ProjectId) => Promise<ArtDirectionResponse | null>;
  readonly saveArtDirection: (client: ArtDirectionApiClient, projectId: ProjectId, req: SaveArtDirectionRequest) => Promise<ArtDirectionResponse | null>;
  readonly uploadArtReference: (client: ArtDirectionApiClient, projectId: ProjectId, file: Blob, name: string, note?: string) => Promise<ArtDirectionResponse | null>;
  readonly deleteArtReference: (client: ArtDirectionApiClient, projectId: ProjectId, referenceId: ArtReferenceId) => Promise<ArtDirectionResponse | null>;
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
      errorMessage: formatApiDetailWithUnkeyedFields(err.detail, err.fields),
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
    activeTab: 'overview',
    focusedTriggerId: null,
    specs: [],
    includeArchivedSpecs: false,
    activeSpecDetail: null,
    projectFlows: [],
    ragStrategies: [],
    loadingProjects: false,
    loadingWorkspace: false,
    loadingRagStrategies: false,
    folderBranchesById: {},
    folderPreflightById: {},
    loadingFolderPreflightId: null,
    specProgressById: {},
    loadingSpecProgressId: null,
    specDiff: null,
    loadingSpecDiff: false,
    artDirectionByProject: {},
    loadingArtDirection: false,
    savingArtDirection: false,
    artDirectionConflict: null,
    errorMessage: null,
    fieldErrors: {},
    contextFiles: null,
    contextFilesBusy: false,
    contextFilesError: null,
  };
}

let contextFilesRequestSeq = 0;

function contextFilesErrorText(err: unknown): string {
  if (err instanceof Spec002ApiError) {
    const field = err.fields[0]?.message;
    return field ?? err.detail;
  }
  return err instanceof Error ? err.message : 'The context files could not be changed.';
}

function updateProjectLinkedFolders(
  projects: readonly Project[],
  projectId: ProjectId,
  updater: (folders: readonly LinkedFolder[]) => LinkedFolder[],
): readonly Project[] {
  return projects.map((item) =>
    item.id === projectId ? { ...item, linked_folders: updater(item.linked_folders) } : item,
  );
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
let ragStrategiesRequestSeq = 0;
let artDirectionRequestSeq = 0;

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
        // Archived projects too: views find them by id; each list hides them itself.
        const projects = await client.listProjects({ includeArchived: true });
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
              ragStrategies: [],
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
        ragStrategiesRequestSeq += 1;
        set({
          activeProjectId: null,
          specs: [],
          activeSpecDetail: null,
          projectFlows: [],
          ragStrategies: [],
          loadingWorkspace: false,
          loadingRagStrategies: false,
          folderBranchesById: {},
          folderPreflightById: {},
          loadingFolderPreflightId: null,
          specProgressById: {},
          loadingSpecProgressId: null,
          specDiff: null,
          loadingSpecDiff: false,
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
          ragStrategies: [],
        });
      }
      await get().loadProjectWorkspace(client, projectId);
    },

    setActiveTab(tab: ProjectWorkspaceTab): void {
      set({ activeTab: tab });
    },

    focusTrigger(triggerId: TriggerId | null): void {
      set(triggerId === null ? { focusedTriggerId: null } : { activeTab: 'triggers', focusedTriggerId: triggerId });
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
          activeTab: 'overview',
          specs: [],
          activeSpecDetail: null,
          projectFlows: [],
          ragStrategies: [],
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
      deleteBranches?: readonly ChosenBranch[],
    ): Promise<boolean> {
      set({
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        await (deleteBranches !== undefined && deleteBranches.length > 0 ? client.deleteProject(id, deleteBranches) : client.deleteProject(id));
        set((state) => {
          const nextProjects = state.projects.filter((item) => item.id !== id);
          if (state.activeProjectId === id) {
            workspaceRequestSeq += 1;
            ragStrategiesRequestSeq += 1;
            return {
              projects: nextProjects,
              activeProjectId: null,
              specs: [],
              activeSpecDetail: null,
              projectFlows: [],
              ragStrategies: [],
              loadingWorkspace: false,
              loadingRagStrategies: false,
              folderBranchesById: {},
              folderPreflightById: {},
              loadingFolderPreflightId: null,
              specProgressById: {},
              loadingSpecProgressId: null,
              specDiff: null,
              loadingSpecDiff: false,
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

    async listProjectRagStrategies(
      client: Spec002ApiClient,
      projectId: ProjectId,
    ): Promise<readonly RagStrategyInfo[]> {
      ragStrategiesRequestSeq += 1;
      const reqSeq = ragStrategiesRequestSeq;
      set({
        loadingRagStrategies: true,
        errorMessage: null,
        fieldErrors: {},
      });
      try {
        const strategies = await client.listProjectRagStrategies(projectId);
        if (reqSeq !== ragStrategiesRequestSeq) {
          return get().ragStrategies;
        }
        const activeId = get().activeProjectId;
        if (activeId !== null && activeId !== projectId) {
          set({ loadingRagStrategies: false });
          return get().ragStrategies;
        }
        set({
          ragStrategies: strategies,
          loadingRagStrategies: false,
        });
        return strategies;
      } catch (err: unknown) {
        if (reqSeq !== ragStrategiesRequestSeq) {
          return get().ragStrategies;
        }
        const isNotFoundOrOffline =
          err instanceof Spec002ApiError
            ? err.status === 404
            : err instanceof Error;
        if (isNotFoundOrOffline) {
          const fallback = DEFAULT_RAG_STRATEGIES.map((item) => ({ ...item }));
          set({
            ragStrategies: fallback,
            loadingRagStrategies: false,
          });
          return fallback;
        }
        set({
          loadingRagStrategies: false,
          ...extractError(err),
        });
        return get().ragStrategies;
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

    async copySpecToProject(client, specId, version, folderId) {
      set({ errorMessage: null, fieldErrors: {} });
      try {
        const req: CopySpecToProjectRequest = { ...(version !== undefined ? { version } : {}), ...(folderId !== undefined ? { folder_id: folderId } : {}) };
        return await client.copySpecToProject(specId, req);
      } catch (err: unknown) { set(extractError(err)); return null; }
    },
    async importSpec(client, projectId, req) {
      set({ errorMessage: null, fieldErrors: {} });
      if (!client.importProjectSpec) return null;
      try {
        const detail = await client.importProjectSpec(projectId, req);
        set((s) => s.activeProjectId !== null && s.activeProjectId !== projectId ? s : { specs: upsertSpecSummary(s.specs, detail.spec), activeSpecDetail: detail, specDiff: null });
        return detail;
      } catch (err: unknown) { set(extractError(err)); return null; }
    },
    async loadSpecProgress(client, specId) {
      if (!client.getSpecProgress) return null;
      set({ loadingSpecProgressId: specId });
      try {
        const r = await client.getSpecProgress(specId);
        set((s) => ({ specProgressById: { ...s.specProgressById, [specId]: r }, loadingSpecProgressId: s.loadingSpecProgressId === specId ? null : s.loadingSpecProgressId }));
        return r;
      } catch (err: unknown) { set((s) => ({ loadingSpecProgressId: s.loadingSpecProgressId === specId ? null : s.loadingSpecProgressId, ...extractError(err) })); return null; }
    },
    async loadSpecDiff(client, specId, verA, verB) {
      if (!client.diffSpecVersions) return null;
      set({ loadingSpecDiff: true, errorMessage: null });
      try { const d = await client.diffSpecVersions(specId, verA, verB); set({ specDiff: d, loadingSpecDiff: false }); return d; }
      catch (err: unknown) { set({ loadingSpecDiff: false, ...extractError(err) }); return null; }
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

    async loadProjectFolders(client, projectId) {
      if (!client.listProjectFolders) return [];
      try { const fs = await client.listProjectFolders(projectId); set((s) => ({ projects: updateProjectLinkedFolders(s.projects, projectId, () => fs) })); return fs; }
      catch (err: unknown) { set(extractError(err)); return []; }
    },
    async createProjectFolder(client, projectId, req) {
      set({ errorMessage: null, fieldErrors: {} });
      if (!client.createProjectFolder) return null;
      try {
        const res = await client.createProjectFolder(projectId, req);
        if (res.kind === 'linked') set((s) => ({ projects: updateProjectLinkedFolders(s.projects, projectId, (fs) => fs.some((f) => f.id === res.folder.id) ? fs.map((f) => (f.id === res.folder.id ? res.folder : f)) : [...fs, res.folder]) }));
        return res;
      } catch (err: unknown) { set(extractError(err)); return null; }
    },
    async updateLinkedFolder(client, projectId, folderId, req) {
      set({ errorMessage: null, fieldErrors: {} });
      if (!client.updateFolder) return null;
      try { const u = await client.updateFolder(folderId, req); set((s) => ({ projects: updateProjectLinkedFolders(s.projects, projectId, (fs) => fs.map((f) => (f.id === folderId ? u : f))) })); return u; }
      catch (err: unknown) { set(extractError(err)); return null; }
    },
    async deleteLinkedFolder(client, projectId, folderId) {
      set({ errorMessage: null, fieldErrors: {} });
      if (!client.deleteFolder) return false;
      try { await client.deleteFolder(folderId); set((s) => ({ projects: updateProjectLinkedFolders(s.projects, projectId, (fs) => fs.filter((f) => f.id !== folderId)) })); return true; }
      catch (err: unknown) { set(extractError(err)); return false; }
    },
    async loadFolderBranches(client, folderId) {
      if (!client.listFolderBranches) return [];
      try { const b = await client.listFolderBranches(folderId); set((s) => ({ folderBranchesById: { ...s.folderBranchesById, [folderId]: b } })); return b; }
      catch { return get().folderBranchesById[folderId] ?? []; }
    },
    async loadFolderPreflight(client, folderId) {
      if (!client.getFolderPreflight) return null;
      set({ loadingFolderPreflightId: folderId });
      try { const r = await client.getFolderPreflight(folderId); set((s) => ({ folderPreflightById: { ...s.folderPreflightById, [folderId]: r }, loadingFolderPreflightId: s.loadingFolderPreflightId === folderId ? null : s.loadingFolderPreflightId })); return r; }
      catch (err: unknown) { set((s) => ({ loadingFolderPreflightId: s.loadingFolderPreflightId === folderId ? null : s.loadingFolderPreflightId, ...extractError(err) })); return null; }
    },

    async loadArtDirection(client, projectId) {
      artDirectionRequestSeq += 1;
      const reqSeq = artDirectionRequestSeq;
      set({ loadingArtDirection: true, artDirectionConflict: null, errorMessage: null, fieldErrors: {} });
      try {
        const res = await client.getArtDirection(projectId);
        if (reqSeq !== artDirectionRequestSeq) return get().artDirectionByProject[projectId] ?? null;
        set((s) => ({ artDirectionByProject: { ...s.artDirectionByProject, [projectId]: res }, loadingArtDirection: false }));
        return res;
      } catch (err: unknown) {
        if (reqSeq !== artDirectionRequestSeq) return null;
        set({ loadingArtDirection: false, ...extractError(err) });
        return null;
      }
    },
    async saveArtDirection(client, projectId, req) {
      set({ savingArtDirection: true, artDirectionConflict: null, errorMessage: null, fieldErrors: {} });
      try {
        const res = await client.saveArtDirection(projectId, req);
        set((s) => ({ artDirectionByProject: { ...s.artDirectionByProject, [projectId]: res }, savingArtDirection: false }));
        return res;
      } catch (err: unknown) {
        if (err instanceof Spec002ApiError && err.status === 409) {
          set({ savingArtDirection: false, artDirectionConflict: ART_DIRECTION_CONFLICT_MESSAGE, errorMessage: null, fieldErrors: {} });
          return null;
        }
        set({ savingArtDirection: false, ...extractError(err) });
        return null;
      }
    },
    async uploadArtReference(client, projectId, file, name, note) {
      set({ savingArtDirection: true, artDirectionConflict: null, errorMessage: null, fieldErrors: {} });
      try {
        const res = await client.uploadReference(projectId, file, name, note);
        set((s) => ({ artDirectionByProject: { ...s.artDirectionByProject, [projectId]: res }, savingArtDirection: false }));
        return res;
      } catch (err: unknown) { set({ savingArtDirection: false, ...extractError(err) }); return null; }
    },
    async deleteArtReference(client, projectId, referenceId) {
      set({ savingArtDirection: true, artDirectionConflict: null, errorMessage: null, fieldErrors: {} });
      try {
        const res = await client.deleteReference(projectId, referenceId);
        set((s) => ({ artDirectionByProject: { ...s.artDirectionByProject, [projectId]: res }, savingArtDirection: false }));
        return res;
      } catch (err: unknown) { set({ savingArtDirection: false, ...extractError(err) }); return null; }
    },

    clearErrors(): void {
      set({
        artDirectionConflict: null,
        errorMessage: null,
        fieldErrors: {},
      });
    },

    async loadContextFiles(client: ContextFilesApiClient, projectId: ProjectId): Promise<void> {
      contextFilesRequestSeq += 1;
      const seq = contextFilesRequestSeq;
      try {
        const response = await client.list(projectId);
        if (seq === contextFilesRequestSeq) set({ contextFiles: { projectId, response } });
      } catch (err: unknown) {
        if (seq === contextFilesRequestSeq) set({ contextFilesError: contextFilesErrorText(err) });
      }
    },

    // Keeps an earlier error: a pick of several files reports each one that failed (the caller
    // clears the error once, before the pick).
    async uploadContextFile(client: ContextFilesApiClient, projectId: ProjectId, file: Blob, filename: string): Promise<ContextFileRecord | null> {
      set({ contextFilesBusy: true });
      try {
        const record = await client.upload(projectId, file, filename);
        await get().loadContextFiles(client, projectId);
        return record;
      } catch (err: unknown) {
        set({ contextFilesError: contextFilesErrorText(err) });
        return null;
      } finally {
        set({ contextFilesBusy: false });
      }
    },

    async updateContextFile(client: ContextFilesApiClient, projectId: ProjectId, id: ContextFileId, req: UpdateContextFileRequest): Promise<ContextFileRecord | null> {
      set({ contextFilesBusy: true, contextFilesError: null });
      try {
        const record = await client.update(id, req);
        await get().loadContextFiles(client, projectId);
        return record;
      } catch (err: unknown) {
        set({ contextFilesError: contextFilesErrorText(err) });
        return null;
      } finally {
        set({ contextFilesBusy: false });
      }
    },

    async removeContextFile(client: ContextFilesApiClient, projectId: ProjectId, id: ContextFileId): Promise<boolean> {
      set({ contextFilesBusy: true, contextFilesError: null });
      try {
        await client.remove(id);
        await get().loadContextFiles(client, projectId);
        return true;
      } catch (err: unknown) {
        set({ contextFilesError: contextFilesErrorText(err) });
        return false;
      } finally {
        set({ contextFilesBusy: false });
      }
    },

    async setIncludeSpecsAsContext(client: Spec002ApiClient, files: ContextFilesApiClient, project: Project, include: boolean): Promise<boolean> {
      set({ contextFilesBusy: true, contextFilesError: null });
      try {
        const settings = { ...(project.settings ?? {}), include_specs_as_context: include };
        const updated = await client.updateProject(project.id, { settings });
        set((state) => ({ projects: upsertProject(state.projects, updated, true) }));
        await get().loadContextFiles(files, project.id);
        return true;
      } catch (err: unknown) {
        set({ contextFilesError: contextFilesErrorText(err) });
        return false;
      } finally {
        set({ contextFilesBusy: false });
      }
    },

    clearContextFilesError(): void {
      set({ contextFilesError: null });
    },

    reset(): void {
      contextFilesRequestSeq += 1;
      workspaceRequestSeq += 1;
      ragStrategiesRequestSeq += 1;
      artDirectionRequestSeq += 1;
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
