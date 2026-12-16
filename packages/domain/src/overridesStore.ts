import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  AgentId, AgentOverride, DisabledNodeEffect, FlowId, NodeId,
  ProjectAgentOverridesResponse, ProjectId,
} from '@prometheon/contracts';
import { OverridesConflictError } from './overridesClient';
import type { OverridesApiClient } from './overridesClient';
import { Spec002ApiError } from './spec002ApiClient';

export interface OverridesStoreData {
  readonly byProjectId: Readonly<Record<string, ProjectAgentOverridesResponse>>;
  readonly loading: boolean;
  readonly error: string | null;
  readonly conflictMessage: string | null;
}

export interface OverridesStoreState extends OverridesStoreData {
  readonly loadProjectOverrides: (client: OverridesApiClient, projectId: ProjectId) => Promise<ProjectAgentOverridesResponse | null>;
  readonly saveAgentOverridePatch: (client: OverridesApiClient, projectId: ProjectId, agentId: AgentId | null, patch: AgentOverride) => Promise<ProjectAgentOverridesResponse | null>;
  readonly resetAgentOverride: (client: OverridesApiClient, projectId: ProjectId, agentId: AgentId | null) => Promise<ProjectAgentOverridesResponse | null>;
  readonly predictFlowDisabledEffects: (client: OverridesApiClient, flowId: FlowId, disabledNodeIds: readonly NodeId[]) => Promise<readonly DisabledNodeEffect[]>;
  readonly clearError: () => void;
  readonly reset: () => void;
}

const INITIAL_DATA: OverridesStoreData = { byProjectId: {}, loading: false, error: null, conflictMessage: null };

function findExpectedRevision(cached: ProjectAgentOverridesResponse | undefined, agentId: AgentId | null): number | null {
  if (cached === undefined) return null;
  if (agentId === null) return cached.all_agents?.revision ?? null;
  return cached.agent_overrides.find((row) => row.agent_id === agentId)?.revision ?? null;
}

function formatErrorMessage(err: unknown): string {
  if (err instanceof Spec002ApiError) return err.detail;
  return err instanceof Error ? err.message : 'Unexpected overrides error';
}

export function createOverridesStore(): UseBoundStore<StoreApi<OverridesStoreState>> {
  return create<OverridesStoreState>((set, get) => {
    async function runUpsert(
      client: OverridesApiClient, projectId: ProjectId, agentId: AgentId | null,
      overridePatch: AgentOverride, replace: boolean,
    ): Promise<ProjectAgentOverridesResponse | null> {
      const expectedRevision = findExpectedRevision(get().byProjectId[projectId], agentId);
      set({ loading: true, error: null, conflictMessage: null });
      try {
        const res = await client.upsertProjectAgentOverrides(projectId, {
          updates: [{ agent_id: agentId, override_patch: overridePatch, ...(expectedRevision !== null ? { expected_revision: expectedRevision } : {}), replace }],
        });
        set((state) => ({ byProjectId: { ...state.byProjectId, [projectId]: res }, loading: false }));
        return res;
      } catch (err: unknown) {
        if (err instanceof OverridesConflictError) {
          set({ loading: false, conflictMessage: err.detail });
          return null;
        }
        set({ loading: false, error: formatErrorMessage(err) });
        return null;
      }
    }

    return {
      ...INITIAL_DATA,
      async loadProjectOverrides(client, projectId) {
        set({ loading: true, error: null, conflictMessage: null });
        try {
          const res = await client.getProjectAgentOverrides(projectId);
          set((state) => ({ byProjectId: { ...state.byProjectId, [projectId]: res }, loading: false }));
          return res;
        } catch (err: unknown) {
          set({ loading: false, error: formatErrorMessage(err) });
          return null;
        }
      },
      saveAgentOverridePatch: (client, projectId, agentId, patch) => runUpsert(client, projectId, agentId, patch, false),
      resetAgentOverride: (client, projectId, agentId) => runUpsert(client, projectId, agentId, {}, true),
      async predictFlowDisabledEffects(client, flowId, disabledNodeIds) {
        set({ loading: true, error: null, conflictMessage: null });
        try {
          const effects = await client.predictDisabledEffects(flowId, { disabled_node_ids: [...disabledNodeIds] });
          set({ loading: false });
          return effects;
        } catch (err: unknown) {
          set({ loading: false, error: formatErrorMessage(err) });
          return [];
        }
      },
      clearError: () => set({ error: null, conflictMessage: null }),
      reset: () => set(INITIAL_DATA),
    };
  });
}

export const useOverridesStore: UseBoundStore<StoreApi<OverridesStoreState>> = createOverridesStore();
