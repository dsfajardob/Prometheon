import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { PluginCopyFailure, PluginListEntry } from '@prometheon/contracts';
import { PluginsApiError } from './pluginsApiClient';
import type { PluginsApiClient } from './pluginsApiClient';

/** The projects where a change could not prepare a Git plugin's copy, with the plugin's name. */
export interface PluginCopyFailures {
  readonly name: string;
  readonly failures: readonly PluginCopyFailure[];
}

export interface PluginsStoreState {
  readonly installed: readonly PluginListEntry[];
  readonly available: readonly PluginListEntry[];
  readonly loaded: boolean;
  readonly error: string | null;
  /** The last change's copy failures (it still works elsewhere); cleared when a change starts. */
  readonly copyFailures: PluginCopyFailures | null;
  /** Reads the list; an answer that is not the latest request's is dropped. */
  readonly refresh: (client: PluginsApiClient) => Promise<void>;
  /** Runs one change of plugin `name`, keeps the copy failures it reports and reads the list again; a refusal is thrown. */
  readonly apply: (client: PluginsApiClient, name: string, change: () => Promise<readonly PluginCopyFailure[]>) => Promise<void>;
}

const messageOf = (err: unknown): string => (err instanceof Error ? err.message : String(err));

/** One sentence for a refused plugin change: the 409 codes in words, else the daemon's detail. */
export function pluginErrorSentence(err: unknown): string {
  const refusal = err instanceof PluginsApiError ? err.refusal : null;
  if (refusal?.code === 'run_in_progress') return 'A run is using it; try again when it ends.';
  if (refusal?.code === 'plugin_uninstalling') return 'The plugin is being uninstalled.';
  if (refusal?.code === 'in_use') {
    const templates = (refusal.session_templates ?? []).map((t) => `session template ${t}`);
    const users = [...refusal.agents.map((a) => `agent ${a}`), ...refusal.flows.map((f) => `flow ${f}`), ...templates];
    if (users.length > 0) return `It is in use by ${users.join(', ')}; remove it there first.`;
  }
  return messageOf(err);
}

let latestRefresh = 0;

export const usePluginsStore: UseBoundStore<StoreApi<PluginsStoreState>> = create<PluginsStoreState>((set, get) => ({
  installed: [], available: [], loaded: false, error: null, copyFailures: null,
  refresh: async (client) => {
    const request = ++latestRefresh;
    try {
      const list = await client.list();
      if (request === latestRefresh) set({ installed: list.installed, available: list.available, loaded: true, error: null });
    } catch (err: unknown) {
      if (request === latestRefresh) set({ loaded: true, error: messageOf(err) });
    }
  },
  apply: async (client, name, change) => {
    set({ copyFailures: null });
    const failures = await change();
    set({ copyFailures: failures.length > 0 ? { name, failures } : null });
    await get().refresh(client);
  },
}));
