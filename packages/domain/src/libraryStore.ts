import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  InstallLibrarySourceRequest,
  LibraryItemId,
  LibraryItemKind,
  LibraryScanPreview,
  LibraryScannedItem,
  LibrarySourceId,
  LibrarySourceRecord,
  LibraryUpdateDiff,
  LocalMcpServerConfig,
  PreviewLibrarySourceRequest,
  ProjectId,
} from '@prometheon/contracts';
import {
  LibraryHttpError,
  type LibraryApiClient,
  type UpdatePluginSettingsPayload,
} from './libraryApiClient';

export type LibraryGroupBy = 'source' | 'kind';
export type LibraryKindFilter = LibraryItemKind | 'all';

export interface LibraryStoreData {
  readonly sources: readonly LibrarySourceRecord[];
  readonly localMcpServers: readonly LocalMcpServerConfig[];
  readonly items: readonly LibraryScannedItem[];
  readonly activePreview: LibraryScanPreview | null;
  readonly activeUpdateDiff: LibraryUpdateDiff | null;
  readonly selectedItemDetail: LibraryScannedItem | null;
  readonly searchQuery: string;
  readonly kindFilter: LibraryKindFilter;
  readonly groupBy: LibraryGroupBy;
  readonly pickedItemId: LibraryItemId | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly deleteConflictAgents: readonly string[];
}

export interface LibraryStoreState extends LibraryStoreData {
  readonly refreshLibrary: (client: LibraryApiClient, projectId?: ProjectId) => Promise<void>;
  readonly previewSource: (client: LibraryApiClient, req: PreviewLibrarySourceRequest) => Promise<LibraryScanPreview | null>;
  readonly clearPreview: () => void;
  readonly installSource: (client: LibraryApiClient, sourceId: LibrarySourceId, req: InstallLibrarySourceRequest, projectId?: ProjectId) => Promise<LibrarySourceRecord | null>;
  readonly checkSourceUpdates: (client: LibraryApiClient, sourceId: LibrarySourceId) => Promise<LibraryUpdateDiff | null>;
  readonly applySourceUpdates: (client: LibraryApiClient, sourceId: LibrarySourceId, projectId?: ProjectId) => Promise<LibraryUpdateDiff | null>;
  readonly removeSource: (client: LibraryApiClient, sourceId: LibrarySourceId, projectId?: ProjectId) => Promise<boolean>;
  readonly loadItemDetail: (client: LibraryApiClient, itemId: LibraryItemId, projectId?: ProjectId) => Promise<LibraryScannedItem | null>;
  readonly saveLocalMcpServers: (client: LibraryApiClient, servers: readonly LocalMcpServerConfig[], projectId?: ProjectId) => Promise<readonly LocalMcpServerConfig[] | null>;
  readonly savePluginSettings: (client: LibraryApiClient, pluginId: string, payload: UpdatePluginSettingsPayload) => Promise<boolean>;
  readonly setSearchQuery: (query: string) => void;
  readonly setKindFilter: (kind: LibraryKindFilter) => void;
  readonly setGroupBy: (groupBy: LibraryGroupBy) => void;
  readonly setPickedItemId: (itemId: LibraryItemId | null) => void;
  readonly clearError: () => void;
  readonly resetLibraryStore: () => void;
}

function createInitialData(): LibraryStoreData {
  return {
    sources: [],
    localMcpServers: [],
    items: [],
    activePreview: null,
    activeUpdateDiff: null,
    selectedItemDetail: null,
    searchQuery: '',
    kindFilter: 'all',
    groupBy: 'source',
    pickedItemId: null,
    loading: false,
    error: null,
    deleteConflictAgents: [],
  };
}

function formatErrorMessage(err: unknown): string {
  return err instanceof Error ? err.message : 'An unexpected error occurred.';
}

const filteredItemsCache = new WeakMap<
  readonly LibraryScannedItem[],
  Map<string, readonly LibraryScannedItem[]>
>();

export function selectFilteredLibraryItems(
  state: Pick<LibraryStoreData, 'items' | 'searchQuery' | 'kindFilter'>,
): readonly LibraryScannedItem[] {
  const query = state.searchQuery.trim().toLowerCase();
  const cacheKey = `${state.kindFilter}\0${query}`;
  let byKey = filteredItemsCache.get(state.items);
  if (byKey === undefined) {
    byKey = new Map<string, readonly LibraryScannedItem[]>();
    filteredItemsCache.set(state.items, byKey);
  }
  const cached = byKey.get(cacheKey);
  if (cached !== undefined) return cached;

  const filtered = state.items.filter((item) => {
    if (state.kindFilter !== 'all' && item.kind !== state.kindFilter) return false;
    if (query.length === 0) return true;
    return (
      item.name.toLowerCase().includes(query) ||
      item.description.toLowerCase().includes(query) ||
      item.rel_path.toLowerCase().includes(query)
    );
  });
  byKey.set(cacheKey, filtered);
  return filtered;
}

export function createLibraryStore(): UseBoundStore<StoreApi<LibraryStoreState>> {
  return create<LibraryStoreState>((set, get) => ({
    ...createInitialData(),

    async refreshLibrary(client, projectId): Promise<void> {
      set({ loading: true, error: null, deleteConflictAgents: [] });
      try {
        const [sources, localMcpServers, items] = await Promise.all([
          client.listSources(),
          client.listLocalMcpServers(),
          client.listItems(projectId),
        ]);
        set({ sources, localMcpServers, items, loading: false });
      } catch (err: unknown) {
        set({ loading: false, error: formatErrorMessage(err) });
      }
    },

    async previewSource(client, req): Promise<LibraryScanPreview | null> {
      set({ loading: true, error: null });
      try {
        const preview = await client.previewSource(req);
        set({ activePreview: preview, loading: false });
        return preview;
      } catch (err: unknown) {
        set({ loading: false, error: formatErrorMessage(err) });
        return null;
      }
    },

    clearPreview(): void {
      set({ activePreview: null });
    },

    async installSource(client, sourceId, req, projectId): Promise<LibrarySourceRecord | null> {
      set({ loading: true, error: null });
      try {
        const record = await client.installSource(sourceId, req);
        const [sources, items] = await Promise.all([client.listSources(), client.listItems(projectId)]);
        set({ sources, items, activePreview: null, loading: false });
        return record;
      } catch (err: unknown) {
        set({ loading: false, error: formatErrorMessage(err) });
        return null;
      }
    },

    async checkSourceUpdates(client, sourceId): Promise<LibraryUpdateDiff | null> {
      set({ loading: true, error: null });
      try {
        const diff = await client.updateSource(sourceId, { apply: false });
        set({ activeUpdateDiff: diff, loading: false });
        return diff;
      } catch (err: unknown) {
        set({ loading: false, error: formatErrorMessage(err) });
        return null;
      }
    },

    async applySourceUpdates(client, sourceId, projectId): Promise<LibraryUpdateDiff | null> {
      set({ loading: true, error: null });
      try {
        const diff = await client.updateSource(sourceId, { apply: true });
        const [sources, items] = await Promise.all([client.listSources(), client.listItems(projectId)]);
        set({ activeUpdateDiff: diff, sources, items, loading: false });
        return diff;
      } catch (err: unknown) {
        set({ loading: false, error: formatErrorMessage(err) });
        return null;
      }
    },

    async removeSource(client, sourceId, projectId): Promise<boolean> {
      set({ loading: true, error: null, deleteConflictAgents: [] });
      try {
        await client.deleteSource(sourceId);
        const [sources, items] = await Promise.all([client.listSources(), client.listItems(projectId)]);
        const currentDiff = get().activeUpdateDiff;
        const currentDetail = get().selectedItemDetail;
        set({
          sources,
          items,
          activeUpdateDiff: currentDiff?.source_id === sourceId ? null : currentDiff,
          selectedItemDetail: currentDetail?.source_id === sourceId ? null : currentDetail,
          loading: false,
        });
        return true;
      } catch (err: unknown) {
        if (err instanceof LibraryHttpError && err.status === 409) {
          set({ loading: false, error: err.message, deleteConflictAgents: err.referencingAgents ?? [] });
          return false;
        }
        set({ loading: false, error: formatErrorMessage(err), deleteConflictAgents: [] });
        return false;
      }
    },

    async loadItemDetail(client, itemId, projectId): Promise<LibraryScannedItem | null> {
      set({ loading: true, error: null });
      try {
        const item = await client.getItem(itemId, projectId);
        set({ selectedItemDetail: item, loading: false });
        return item;
      } catch (err: unknown) {
        set({ loading: false, error: formatErrorMessage(err) });
        return null;
      }
    },

    async saveLocalMcpServers(client, servers, projectId): Promise<readonly LocalMcpServerConfig[] | null> {
      set({ loading: true, error: null });
      try {
        const saved = await client.saveLocalMcpServers(servers);
        const items = await client.listItems(projectId);
        set({ localMcpServers: saved, items, loading: false });
        return saved;
      } catch (err: unknown) {
        set({ loading: false, error: formatErrorMessage(err) });
        return null;
      }
    },

    async savePluginSettings(client, pluginId, payload): Promise<boolean> {
      set({ loading: true, error: null });
      try {
        await client.updatePluginSettings(pluginId, payload);
        const items = await client.listItems(payload.project_id);
        set({ items, loading: false });
        return true;
      } catch (err: unknown) {
        set({ loading: false, error: formatErrorMessage(err) });
        return false;
      }
    },

    setSearchQuery: (query): void => set({ searchQuery: query }),
    setKindFilter: (kind): void => set({ kindFilter: kind }),
    setGroupBy: (groupBy): void => set({ groupBy }),
    setPickedItemId: (itemId): void => set({ pickedItemId: itemId }),
    clearError: (): void => set({ error: null, deleteConflictAgents: [] }),
    resetLibraryStore: (): void => set(createInitialData()),
  }));
}

export const useLibraryStore: UseBoundStore<StoreApi<LibraryStoreState>> = createLibraryStore();
