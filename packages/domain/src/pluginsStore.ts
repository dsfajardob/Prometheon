import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { PluginCopyFailure, PluginListEntry } from '@prometheon/contracts';
import { PluginsApiError } from './pluginsApiClient';
import type { PluginsApiClient } from './pluginsApiClient';

export interface PluginsStoreState {
  readonly installed: readonly PluginListEntry[];
  readonly available: readonly PluginListEntry[];
  readonly loaded: boolean;
  readonly error: string | null;
  /** Projects where the last change could not prepare a Git plugin's copy (it still works elsewhere). */
  readonly copyFailures: readonly PluginCopyFailure[];
  readonly refresh: (client: PluginsApiClient) => Promise<void>;
  /** Runs one change, keeps the copy failures it reports and reads the list again; a refusal is thrown. */
  readonly apply: (client: PluginsApiClient, change: () => Promise<readonly PluginCopyFailure[]>) => Promise<void>;
}

const messageOf = (err: unknown): string => (err instanceof Error ? err.message : String(err));

/** One sentence for a refused plugin change: the 409 codes in words, else the daemon's detail. */
export function pluginErrorSentence(err: unknown): string {
  const refusal = err instanceof PluginsApiError ? err.refusal : null;
  if (refusal?.code === 'run_in_progress') return 'A run is using it; try again when it ends.';
  if (refusal?.code === 'in_use') {
    const users = [...refusal.agents.map((a) => `agent ${a}`), ...refusal.flows.map((f) => `flow ${f}`)];
    return `It is in use by ${users.join(', ')}; remove it there first.`;
  }
  return messageOf(err);
}

export const usePluginsStore: UseBoundStore<StoreApi<PluginsStoreState>> = create<PluginsStoreState>((set, get) => ({
  installed: [], available: [], loaded: false, error: null, copyFailures: [],
  refresh: async (client) => {
    try {
      const list = await client.list();
      set({ installed: list.installed, available: list.available, loaded: true, error: null });
    } catch (err: unknown) {
      set({ loaded: true, error: messageOf(err) });
    }
  },
  apply: async (client, change) => {
    set({ copyFailures: await change() });
    await get().refresh(client);
  },
}));
