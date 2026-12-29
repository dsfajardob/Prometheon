import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { EffectivePreferences, LocalServerProbe, ProjectId } from '@prometheon/contracts';
import { Spec002ApiError } from './wireHelpers';
import type { AppSettingsWithSetup, WorkerApiClient } from './workerApiClient';

/** The last answer of the user's local model server, shared by Settings and the agent form. */
export interface LocalModelsState {
  readonly probe: LocalServerProbe | null;
  readonly checking: boolean;
  /** Checks the given address, or the saved one without it; a failed request reads as unreachable. */
  check(client: Pick<WorkerApiClient, 'checkLocalModels'>, url?: string): Promise<LocalServerProbe>;
}

const NO_MODELS: readonly string[] = [];

/** The chat models a reachable server listed; none otherwise. */
export function localChatModels(probe: LocalServerProbe | null): readonly string[] {
  return probe?.status === 'reachable' ? probe.chat_models : NO_MODELS;
}

export const useLocalModelsStore: UseBoundStore<StoreApi<LocalModelsState>> = create<LocalModelsState>((set) => ({
  probe: null,
  checking: false,
  check: async (client, url) => {
    set({ checking: true });
    let probe: LocalServerProbe;
    try {
      probe = await client.checkLocalModels(url);
    } catch (err: unknown) {
      probe = { status: 'unreachable', message: err instanceof Error && err.message.trim().length > 0 ? err.message : 'The check failed.' };
    }
    set({ probe, checking: false });
    return probe;
  },
}));

type SettingsClient = Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'getEffectivePreferences'>;

/** The user's settings file and the preferences in force, read once at start by every screen. */
export interface AppSettingsState {
  /** The user's settings file as saved: only the keys the user set. */
  readonly settings: AppSettingsWithSetup;
  /** The user's preferences in force, each with its source; null until loaded. */
  readonly effective: EffectivePreferences | null;
  /** The preferences in force for each project loaded with `loadForProject`. */
  readonly projectEffective: Readonly<Record<ProjectId, EffectivePreferences>>;
  readonly loading: boolean;
  /** The daemon's message per field of the last refused write; empty after a saved one. */
  readonly fieldErrors: Readonly<Record<string, string>>;
  load(client: SettingsClient): Promise<void>;
  loadForProject(client: SettingsClient, projectId: ProjectId): Promise<void>;
  /** Sends only the top-level keys that differ from the saved ones (`null` removes a key); true when saved. */
  patch(client: SettingsClient, changes: AppSettingsWithSetup): Promise<boolean>;
}

function changedKeys(saved: AppSettingsWithSetup, changes: AppSettingsWithSetup): AppSettingsWithSetup {
  const savedRec: Readonly<Record<string, unknown>> = saved;
  return Object.fromEntries(
    Object.entries(changes).filter(([key, value]) => JSON.stringify(savedRec[key] ?? null) !== JSON.stringify(value ?? null)),
  );
}

function projectEffectiveById(ids: readonly ProjectId[], values: readonly EffectivePreferences[]): Record<ProjectId, EffectivePreferences> {
  return Object.fromEntries(ids.flatMap((id, i) => { const p = values[i]; return p === undefined ? [] : [[id, p]]; }));
}

function refusalByField(err: unknown, keys: readonly string[]): Record<string, string> {
  if (err instanceof Spec002ApiError && err.fields.length > 0) {
    return Object.fromEntries(err.fields.map((f) => [f.field, f.message]));
  }
  const message = err instanceof Error && err.message.trim().length > 0 ? err.message : 'The change was not saved.';
  return Object.fromEntries(keys.map((key) => [key, message]));
}

export const useAppSettingsStore: UseBoundStore<StoreApi<AppSettingsState>> = create<AppSettingsState>((set, get) => ({
  settings: {},
  effective: null,
  projectEffective: {},
  loading: false,
  fieldErrors: {},
  load: async (client) => {
    set({ loading: true });
    // The projects already loaded are read again too, as after a saved write.
    const projectIds = Object.keys(get().projectEffective);
    try {
      // A project that fails to load (deleted meanwhile) keeps its last value and never
      // stops the user layer from refreshing.
      const [settings, effective, projects] = await Promise.all([
        client.getSettings(),
        client.getEffectivePreferences(null),
        Promise.allSettled(projectIds.map((id) => client.getEffectivePreferences(id))),
      ]);
      const loaded = projectIds.flatMap((id, i) => { const r = projects[i]; return r?.status === 'fulfilled' ? [{ id, value: r.value }] : []; });
      set((state) => ({
        settings,
        effective,
        projectEffective: { ...state.projectEffective, ...projectEffectiveById(loaded.map((l) => l.id), loaded.map((l) => l.value)) },
      }));
    } finally {
      set({ loading: false });
    }
  },
  loadForProject: async (client, projectId) => {
    const effective = await client.getEffectivePreferences(projectId);
    set((state) => ({ projectEffective: { ...state.projectEffective, [projectId]: effective } }));
  },
  patch: async (client, changes) => {
    const body = changedKeys(get().settings, changes);
    const keys = Object.keys(body);
    if (keys.length === 0) return true;
    let settings: AppSettingsWithSetup;
    try {
      settings = await client.patchSettings(body);
    } catch (err: unknown) {
      set({ fieldErrors: refusalByField(err, keys) });
      return false;
    }
    set({ settings, fieldErrors: {} });
    const projectIds = Object.keys(get().projectEffective);
    try {
      const [effective, ...projects] = await Promise.all([
        client.getEffectivePreferences(null),
        ...projectIds.map((id) => client.getEffectivePreferences(id)),
      ]);
      set({ effective, projectEffective: projectEffectiveById(projectIds, projects) });
    } catch {
      // The write is saved; the values in force refresh on the next load.
    }
    return true;
  },
}));
