import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  AgentProfile, CatalogHarnessEntry, CatalogModelEntry, CatalogRefreshDiff, HarnessId,
  HarnessModelDef, HarnessOverview, ModelCatalogOverridesFile, RemovedModelWarning,
} from '@prometheon/contracts';
import type { CatalogApiClient } from './catalogApiClient';

const emptyEntry = (harnessId: HarnessId): CatalogHarnessEntry => ({ harness_id: harnessId, cli_models: [], user_overrides: [] });

/** Shipped models overlaid by CLI models and user overrides (user > cli > shipped), as the daemon merges them. */
export function mergeHarnessCatalog(shipped: readonly HarnessModelDef[], entry: CatalogHarnessEntry | undefined): CatalogModelEntry[] {
  const cli = new Map((entry?.cli_models ?? []).map((m) => [m.id, m]));
  const user = new Map((entry?.user_overrides ?? []).map((m) => [m.id, m]));
  const removed = new Set(entry?.removed_model_ids ?? []);
  const seen = new Set<string>();
  const merged: CatalogModelEntry[] = [];
  for (const model of [...shipped, ...cli.values(), ...user.values()]) {
    if (seen.has(model.id)) continue;
    seen.add(model.id);
    const userModel = user.get(model.id);
    const cliModel = cli.get(model.id);
    const chosen = userModel ?? cliModel ?? model;
    merged.push({
      model: chosen,
      provenance: userModel !== undefined ? 'user' : cliModel !== undefined ? 'cli' : 'shipped',
      removed: removed.has(model.id) && userModel === undefined ? true : null,
    });
  }
  return merged;
}

/** Agents whose model their harness's catalog no longer lists. Only harnesses with a saved entry are checked; nothing is changed. */
export function findRemovedModelWarnings(
  agents: readonly AgentProfile[], harnesses: readonly HarnessOverview[], catalog: ModelCatalogOverridesFile | null,
): RemovedModelWarning[] {
  const warnings: RemovedModelWarning[] = [];
  for (const agent of agents) {
    if (agent.runtime.runtime_kind !== 'cli_harness') continue;
    const missing = agent.runtime.model.trim();
    const harnessId = agent.runtime.provider;
    const entry = catalog?.harnesses?.[harnessId];
    const descriptor = harnesses.find((h) => h.descriptor.harness_id === harnessId)?.descriptor;
    if (missing === '' || entry === undefined || descriptor === undefined) continue;
    const active = mergeHarnessCatalog(descriptor.models, entry).filter((e) => e.removed !== true).map((e) => e.model.id);
    if (active.includes(missing)) continue;
    const fallback = entry.default_model ?? descriptor.default_model ?? null;
    const suggested = fallback !== null && active.includes(fallback) ? [fallback, ...active.filter((id) => id !== fallback)] : active;
    warnings.push({ agent_id: agent.id, agent_name: agent.name, harness_id: harnessId, missing_model: missing, suggested_replacements: suggested });
  }
  return warnings;
}

/** Applies accepted refresh diffs: added and changed models become CLI models, removed ones are marked removed. */
export function applyCatalogRefreshDiffs(
  file: ModelCatalogOverridesFile, diffs: readonly CatalogRefreshDiff[], nowMs: number,
): ModelCatalogOverridesFile {
  const harnesses: Record<HarnessId, CatalogHarnessEntry> = { ...file.harnesses };
  for (const diff of diffs) {
    const harnessId = diff.harness_id;
    if (harnessId === undefined || harnessId === null) continue;
    const entry = harnesses[harnessId] ?? emptyEntry(harnessId);
    const cli = new Map((entry.cli_models ?? []).map((m) => [m.id, m]));
    const removed = new Set(entry.removed_model_ids ?? []);
    for (const model of [...diff.added.map((a) => a.model), ...diff.changed.map((c) => c.after)]) {
      cli.set(model.id, model);
      removed.delete(model.id);
    }
    for (const { model } of diff.removed) {
      cli.delete(model.id);
      removed.add(model.id);
    }
    harnesses[harnessId] = { ...entry, cli_models: [...cli.values()], removed_model_ids: [...removed], refreshed_at_utc_ms: nowMs };
  }
  return { ...file, harnesses };
}

function upsertUserModel(file: ModelCatalogOverridesFile, harnessId: HarnessId, model: HarnessModelDef): ModelCatalogOverridesFile {
  const entry = file.harnesses?.[harnessId] ?? emptyEntry(harnessId);
  const overrides = (entry.user_overrides ?? []).filter((m) => m.id !== model.id);
  return { ...file, harnesses: { ...file.harnesses, [harnessId]: { ...entry, user_overrides: [...overrides, model] } } };
}

export interface CatalogStoreState {
  readonly saved: ModelCatalogOverridesFile | null;
  /** What the editor shows; differs from `saved` while `dirty`. */
  readonly draft: ModelCatalogOverridesFile | null;
  readonly dirty: boolean;
  readonly status: 'idle' | 'loading' | 'ready' | 'error';
  readonly error: string | null;
  /** A refresh preview waiting for the user to accept or discard it. */
  readonly pendingDiffs: readonly CatalogRefreshDiff[] | null;
  readonly load: (client: CatalogApiClient) => Promise<void>;
  readonly ensureLoaded: (client: CatalogApiClient) => void;
  readonly editModel: (harnessId: HarnessId, model: HarnessModelDef) => void;
  readonly discardEdits: () => void;
  readonly save: (client: CatalogApiClient) => Promise<void>;
  readonly previewRefresh: (client: CatalogApiClient) => Promise<void>;
  readonly acceptRefresh: (client: CatalogApiClient) => Promise<void>;
  readonly discardRefresh: () => void;
}

const message = (err: unknown): string => (err instanceof Error ? err.message : 'Catalog request failed');

export const useCatalogStore: UseBoundStore<StoreApi<CatalogStoreState>> = create<CatalogStoreState>((set, get) => ({
  saved: null,
  draft: null,
  dirty: false,
  status: 'idle',
  error: null,
  pendingDiffs: null,

  async load(client: CatalogApiClient): Promise<void> {
    if (get().status === 'idle') set({ status: 'loading' });
    try {
      const saved = await client.getCatalog();
      // A background refetch never replaces edits the user has not saved.
      set((s) => ({ saved, draft: s.dirty ? s.draft : saved, status: 'ready', error: null }));
    } catch (err: unknown) {
      set({ status: 'error', error: message(err) });
    }
  },

  ensureLoaded(client: CatalogApiClient): void {
    if (get().status === 'idle') void get().load(client);
  },

  editModel(harnessId: HarnessId, model: HarnessModelDef): void {
    const base = get().draft ?? get().saved;
    if (base === null) return;
    set({ draft: upsertUserModel(base, harnessId, model), dirty: true });
  },

  discardEdits(): void {
    set((s) => ({ draft: s.saved, dirty: false }));
  },

  async save(client: CatalogApiClient): Promise<void> {
    const draft = get().draft;
    if (draft === null) return;
    try {
      const saved = await client.putCatalog(draft);
      set({ saved, draft: saved, dirty: false, error: null });
    } catch (err: unknown) {
      set({ error: message(err) });
    }
  },

  async previewRefresh(client: CatalogApiClient): Promise<void> {
    try {
      set({ pendingDiffs: await client.refreshCatalog(), error: null });
    } catch (err: unknown) {
      set({ error: message(err) });
    }
  },

  async acceptRefresh(client: CatalogApiClient): Promise<void> {
    const { saved, pendingDiffs } = get();
    if (saved === null || pendingDiffs === null) return;
    const now = Date.now();
    try {
      const next = await client.putCatalog(applyCatalogRefreshDiffs(saved, pendingDiffs, now));
      set((s) => ({
        saved: next,
        draft: s.dirty && s.draft !== null ? applyCatalogRefreshDiffs(s.draft, pendingDiffs, now) : next,
        pendingDiffs: null,
        error: null,
      }));
    } catch (err: unknown) {
      set({ error: message(err) });
    }
  },

  discardRefresh(): void {
    set({ pendingDiffs: null });
  },
}));
