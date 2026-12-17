import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { LocalServerProbe } from '@prometheon/contracts';
import type { WorkerApiClient } from './workerApiClient';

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
