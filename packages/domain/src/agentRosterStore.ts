import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  AgentId,
  AgentProfile,
  AgentRuntimeConfig,
  CreateAgentProfileRequest,
  HarnessId,
  HarnessOverview,
  OutputContract,
  ProjectId,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { mapApiErrorsToFields } from './agentFormRules';
import type { HarnessConfigApiClient } from './harnessApiClient';
import { Spec002ApiError } from './spec002ApiClient';
import type { Spec002ApiClient } from './spec002ApiClient';
import type { WorkerApiClient } from './workerApiClient';

interface AgentRosterStoreData {
  readonly harnesses: readonly HarnessOverview[];
  readonly agents: readonly AgentProfile[];
  readonly loadingHarnesses: boolean;
  readonly loadingAgents: boolean;
  readonly errorMessage: string | null;
  readonly fieldErrors: Record<string, string>;
}

export interface AgentRosterStoreState extends AgentRosterStoreData {
  readonly loadHarnesses: (
    client: HarnessConfigApiClient,
    refresh?: boolean,
  ) => Promise<readonly HarnessOverview[]>;
  readonly loadAgents: (
    client: Spec002ApiClient,
    projectId?: ProjectId,
  ) => Promise<readonly AgentProfile[]>;
  readonly createAgent: (
    client: Spec002ApiClient,
    req: CreateAgentProfileRequest,
  ) => Promise<AgentProfile | null>;
  readonly updateAgent: (
    client: Spec002ApiClient,
    id: AgentId,
    req: UpdateAgentProfileRequest,
  ) => Promise<AgentProfile | null>;
  readonly duplicateAgent: (
    client: Spec002ApiClient,
    sourceAgent: AgentProfile,
    projectId?: ProjectId | null,
  ) => Promise<AgentProfile | null>;
  readonly deleteAgent: (
    client: Spec002ApiClient,
    id: AgentId,
  ) => Promise<boolean>;
  readonly uploadAgentAvatar: (
    client: WorkerApiClient,
    id: AgentId,
    file: Blob,
  ) => Promise<AgentProfile | null>;
  readonly deleteAgentAvatar: (
    client: WorkerApiClient,
    id: AgentId,
  ) => Promise<boolean>;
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

function createInitialData(): AgentRosterStoreData {
  return {
    harnesses: [],
    agents: [],
    loadingHarnesses: false,
    loadingAgents: false,
    errorMessage: null,
    fieldErrors: {},
  };
}

function cloneRuntime(runtime: AgentRuntimeConfig): AgentRuntimeConfig {
  switch (runtime.runtime_kind) {
    case 'cli_harness':
      return {
        runtime_kind: 'cli_harness',
        provider: runtime.provider,
        model: runtime.model,
        effort: runtime.effort ?? null,
        system_prompt: runtime.system_prompt,
        main_prompt: runtime.main_prompt,
        tools: {
          read: runtime.tools.read,
          edit: runtime.tools.edit,
          shell: runtime.tools.shell,
          web: runtime.tools.web,
          library_item_ids: [...runtime.tools.library_item_ids],
        },
      };
    case 'custom_program':
      return {
        runtime_kind: 'custom_program',
        source_path: runtime.source_path,
        approved_hash: runtime.approved_hash ?? null,
        recognized_framework: runtime.recognized_framework ?? null,
        enabled: runtime.enabled,
      };
    default: {
      const unreachable: never = runtime;
      return unreachable;
    }
  }
}

function cloneOutputContract(contract: OutputContract): OutputContract {
  switch (contract.kind) {
    case 'any':
      return { kind: 'any' };
    case 'text':
      return {
        kind: 'text',
        expected_files: [...contract.expected_files],
      };
    case 'code':
      return {
        kind: 'code',
        check_command: contract.check_command ?? null,
      };
    case 'data':
      return {
        kind: 'data',
        json_schema: contract.json_schema ?? null,
        ...(contract.fields !== undefined
          ? {
              fields:
                contract.fields !== null
                  ? contract.fields.map((item) => ({ ...item }))
                  : null,
            }
          : {}),
      };
    case 'verdict':
      return { kind: 'verdict' };
    case 'asset':
      return {
        kind: 'asset',
        accepted_mimes: [...contract.accepted_mimes],
      };
    case 'cards':
      return {
        kind: 'cards',
        placeholder_note: contract.placeholder_note ?? null,
      };
    default: {
      const unreachable: never = contract;
      return unreachable;
    }
  }
}

function pickUniqueCopyName(
  sourceAgent: AgentProfile,
  existingAgents: readonly AgentProfile[],
  targetProjectId: ProjectId | null,
): string {
  const existingNamesLower = new Set<string>();
  for (const agent of existingAgents) {
    if ((agent.project_id ?? null) === targetProjectId) {
      existingNamesLower.add(agent.name.trim().toLowerCase());
    }
  }
  if ((sourceAgent.project_id ?? null) === targetProjectId) {
    existingNamesLower.add(sourceAgent.name.trim().toLowerCase());
  }

  const baseName = sourceAgent.name.trim();
  const firstCandidate = `${baseName} Copy`;
  if (!existingNamesLower.has(firstCandidate.toLowerCase())) {
    return firstCandidate;
  }

  let suffix = 2;
  while (
    existingNamesLower.has(`${baseName} Copy ${String(suffix)}`.toLowerCase())
  ) {
    suffix += 1;
  }
  return `${baseName} Copy ${String(suffix)}`;
}

export const useAgentRosterStore: UseBoundStore<
  StoreApi<AgentRosterStoreState>
> = create<AgentRosterStoreState>((set, get) => ({
  ...createInitialData(),

  async loadHarnesses(
    client: HarnessConfigApiClient,
    refresh?: boolean,
  ): Promise<readonly HarnessOverview[]> {
    set({
      loadingHarnesses: true,
      errorMessage: null,
      fieldErrors: {},
    });
    try {
      const harnesses =
        refresh === true
          ? await client.refreshHarnesses()
          : await client.listHarnesses();
      set({
        harnesses,
        loadingHarnesses: false,
      });
      return harnesses;
    } catch (err: unknown) {
      set({
        loadingHarnesses: false,
        ...extractError(err),
      });
      return get().harnesses;
    }
  },

  async loadAgents(
    client: Spec002ApiClient,
    projectId?: ProjectId,
  ): Promise<readonly AgentProfile[]> {
    set({
      loadingAgents: true,
      errorMessage: null,
      fieldErrors: {},
    });
    try {
      const agents = await client.listAgents(projectId);
      set({
        agents,
        loadingAgents: false,
      });
      return agents;
    } catch (err: unknown) {
      set({
        loadingAgents: false,
        ...extractError(err),
      });
      return get().agents;
    }
  },

  async createAgent(
    client: Spec002ApiClient,
    req: CreateAgentProfileRequest,
  ): Promise<AgentProfile | null> {
    set({
      errorMessage: null,
      fieldErrors: {},
    });
    try {
      const created = await client.createAgent(req);
      set((state) => {
        const exists = state.agents.some((item) => item.id === created.id);
        const nextAgents = exists
          ? state.agents.map((item) => (item.id === created.id ? created : item))
          : [...state.agents, created];
        return { agents: nextAgents };
      });
      return created;
    } catch (err: unknown) {
      set(extractError(err));
      return null;
    }
  },

  async updateAgent(
    client: Spec002ApiClient,
    id: AgentId,
    req: UpdateAgentProfileRequest,
  ): Promise<AgentProfile | null> {
    set({
      errorMessage: null,
      fieldErrors: {},
    });
    try {
      const updated = await client.updateAgent(id, req);
      set((state) => {
        const exists = state.agents.some((item) => item.id === updated.id);
        const nextAgents = exists
          ? state.agents.map((item) => (item.id === updated.id ? updated : item))
          : [...state.agents, updated];
        return { agents: nextAgents };
      });
      return updated;
    } catch (err: unknown) {
      set(extractError(err));
      return null;
    }
  },

  async duplicateAgent(
    client: Spec002ApiClient,
    sourceAgent: AgentProfile,
    projectId?: ProjectId | null,
  ): Promise<AgentProfile | null> {
    const targetProjectId =
      projectId !== undefined ? projectId : (sourceAgent.project_id ?? null);
    const copyName = pickUniqueCopyName(
      sourceAgent,
      get().agents,
      targetProjectId,
    );
    const req: CreateAgentProfileRequest = {
      project_id: targetProjectId,
      name: copyName,
      role: sourceAgent.role,
      avatar_cas_hash: sourceAgent.avatar_cas_hash ?? null,
      runtime: cloneRuntime(sourceAgent.runtime),
      output_contract: cloneOutputContract(sourceAgent.output_contract),
      budgets: {
        timeout_secs: sourceAgent.budgets.timeout_secs,
        max_turns: sourceAgent.budgets.max_turns ?? null,
        max_consults: sourceAgent.budgets.max_consults ?? null,
      },
    };
    return get().createAgent(client, req);
  },

  async deleteAgent(client: Spec002ApiClient, id: AgentId): Promise<boolean> {
    set({
      errorMessage: null,
      fieldErrors: {},
    });
    try {
      await client.deleteAgent(id);
      set((state) => ({
        agents: state.agents.filter((item) => item.id !== id),
      }));
      return true;
    } catch (err: unknown) {
      set(extractError(err));
      return false;
    }
  },

  async uploadAgentAvatar(
    client: WorkerApiClient,
    id: AgentId,
    file: Blob,
  ): Promise<AgentProfile | null> {
    set({
      errorMessage: null,
      fieldErrors: {},
    });
    try {
      const updated = await client.uploadAgentAvatar(id, file);
      set((state) => ({
        agents: state.agents.map((item) => (item.id === updated.id ? updated : item)),
      }));
      return updated;
    } catch (err: unknown) {
      set(extractError(err));
      return null;
    }
  },

  async deleteAgentAvatar(
    client: WorkerApiClient,
    id: AgentId,
  ): Promise<boolean> {
    set({
      errorMessage: null,
      fieldErrors: {},
    });
    try {
      await client.deleteAgentAvatar(id);
      set((state) => ({
        agents: state.agents.map((item) => {
          if (item.id !== id || item.ui_meta === undefined || item.ui_meta === null) {
            return item;
          }
          return {
            ...item,
            ui_meta: {
              ...item.ui_meta,
              avatar_file: null,
            },
          };
        }),
      }));
      return true;
    } catch (err: unknown) {
      set(extractError(err));
      return false;
    }
  },

  clearErrors(): void {
    set({
      errorMessage: null,
      fieldErrors: {},
    });
  },

  reset(): void {
    set(createInitialData());
  },
}));

const installedHarnessesCache = new WeakMap<
  readonly HarnessOverview[],
  readonly HarnessOverview[]
>();

const agentsScopeCache = new WeakMap<
  readonly AgentProfile[],
  Map<string, readonly AgentProfile[]>
>();

export function selectHarnessById(
  harnessId: HarnessId,
): (state: AgentRosterStoreState) => HarnessOverview | undefined {
  return (state: AgentRosterStoreState): HarnessOverview | undefined =>
    state.harnesses.find(
      (harness) => harness.descriptor.harness_id === harnessId,
    );
}

export function selectInstalledHarnesses(
  state: AgentRosterStoreState,
): readonly HarnessOverview[] {
  const cached = installedHarnessesCache.get(state.harnesses);
  if (cached !== undefined) {
    return cached;
  }
  const filtered = state.harnesses.filter(
    (harness) => harness.detection.installed,
  );
  installedHarnessesCache.set(state.harnesses, filtered);
  return filtered;
}

export function selectIsHarnessInstalled(
  harnessId: HarnessId,
): (state: AgentRosterStoreState) => boolean {
  return (state: AgentRosterStoreState): boolean =>
    state.harnesses.some(
      (harness) =>
        harness.descriptor.harness_id === harnessId &&
        harness.detection.installed,
    );
}

export function selectAgentsForScope(
  projectId: ProjectId | null,
  includeGlobal: boolean = true,
): (state: AgentRosterStoreState) => readonly AgentProfile[] {
  const cacheKey = `${projectId ?? '__global__'}|${includeGlobal ? '1' : '0'}`;
  return (state: AgentRosterStoreState): readonly AgentProfile[] => {
    let byScope = agentsScopeCache.get(state.agents);
    if (byScope === undefined) {
      byScope = new Map<string, readonly AgentProfile[]>();
      agentsScopeCache.set(state.agents, byScope);
    }
    const cached = byScope.get(cacheKey);
    if (cached !== undefined) {
      return cached;
    }
    const filtered = state.agents.filter((agent) => {
      const ownerId = agent.project_id ?? null;
      if (projectId === null) {
        return ownerId === null;
      }
      return ownerId === projectId || (includeGlobal && ownerId === null);
    });
    byScope.set(cacheKey, filtered);
    return filtered;
  };
}
