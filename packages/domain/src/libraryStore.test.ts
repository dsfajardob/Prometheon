import { beforeEach, describe, expect, it } from 'vitest';
import type {
  LibraryScanPreview,
  LibraryScannedItem,
  LibrarySourceRecord,
  LibraryUpdateDiff,
  LocalMcpServerConfig,
} from '@prometheon/contracts';
import {
  LibraryHttpError,
  createLibraryApiClient,
  type LibraryApiClient,
} from './libraryApiClient';
import {
  createLibraryStore,
  selectFilteredLibraryItems,
  useLibraryStore,
} from './libraryStore';

interface RecordedRequest {
  readonly url: string;
  readonly method: string;
  readonly body: string;
}

function makeItem(overrides: Partial<LibraryScannedItem> = {}): LibraryScannedItem {
  return {
    id: 'src_gh_1:skills/rust-check.md',
    source_id: 'src_gh_1',
    kind: 'Skill',
    name: 'Rust Check',
    description: 'Verifies clippy and tests cleanly.',
    rel_path: 'skills/rust-check.md',
    env_names: [],
    warnings: [],
    enabled: true,
    usage_count: 0,
    cli_support: [{ harness_id: 'ClaudeCode', level: 'Native' }],
    ...overrides,
  };
}

function makeMockServer(
  handler: (req: RecordedRequest) => Response | Promise<Response>,
): {
  readonly client: LibraryApiClient;
  readonly requests: RecordedRequest[];
} {
  const requests: RecordedRequest[] = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    const url =
      typeof input === 'string'
        ? input
        : input instanceof URL
          ? input.href
          : input.url;
    const req: RecordedRequest = {
      url,
      method: init?.method ?? 'GET',
      body: typeof init?.body === 'string' ? init.body : '',
    };
    requests.push(req);
    return handler(req);
  };
  return {
    client: createLibraryApiClient({
      baseUrl: 'http://127.0.0.1:4321/',
      fetchImpl,
    }),
    requests,
  };
}

describe('libraryStore & libraryApiClient', () => {
  beforeEach(() => {
    useLibraryStore.getState().resetLibraryStore();
  });

  it('starts with empty initial state', () => {
    const store = createLibraryStore();
    const state = store.getState();
    expect(state.sources).toEqual([]);
    expect(state.localMcpServers).toEqual([]);
    expect(state.items).toEqual([]);
    expect(state.activePreview).toBeNull();
    expect(state.activeUpdateDiff).toBeNull();
    expect(state.selectedItemDetail).toBeNull();
    expect(state.searchQuery).toBe('');
    expect(state.kindFilter).toBe('all');
    expect(state.groupBy).toBe('source');
    expect(state.pickedItemId).toBeNull();
    expect(state.loading).toBe(false);
    expect(state.error).toBeNull();
    expect(state.deleteConflictAgents).toEqual([]);
  });

  it('previews a source and installs a subset of selected_item_ids', async () => {
    const itemA = makeItem({
      id: 'src_gh_1:skills/alpha.md',
      name: 'Alpha Skill',
      rel_path: 'skills/alpha.md',
    });
    const itemB = makeItem({
      id: 'src_gh_1:commands/beta.md',
      kind: 'Command',
      name: 'Beta Command',
      rel_path: 'commands/beta.md',
    });
    const preview: LibraryScanPreview = {
      source_location: 'https://github.com/acme/skills',
      kind: 'GitHub',
      normalized_url: 'https://github.com/acme/skills',
      git_ref: 'main',
      pinned_commit: 'abc123def456',
      items: [itemA, itemB],
      warnings: [],
      truncated: false,
    };
    const installedSource: LibrarySourceRecord = {
      id: 'src_gh_1',
      kind: 'GitHub',
      location: 'https://github.com/acme/skills',
      git_ref: 'main',
      pinned_commit: 'abc123def456',
      enabled_item_ids: [itemA.id],
      added_at_utc_ms: 1700000000000,
    };

    let installed = false;
    const { client, requests } = makeMockServer((req) => {
      if (req.method === 'POST' && req.url.endsWith('/api/library/sources')) {
        return new Response(JSON.stringify(preview), { status: 200 });
      }
      if (
        req.method === 'POST' &&
        req.url.endsWith('/api/library/sources/src_gh_1/install')
      ) {
        installed = true;
        return new Response(JSON.stringify(installedSource), { status: 200 });
      }
      if (req.method === 'GET' && req.url.endsWith('/api/library/sources')) {
        return new Response(
          JSON.stringify(installed ? [installedSource] : []),
          { status: 200 },
        );
      }
      if (req.method === 'GET' && req.url.endsWith('/api/library/items')) {
        return new Response(JSON.stringify(installed ? [itemA] : []), {
          status: 200,
        });
      }
      return new Response('Not found', { status: 404 });
    });

    const store = createLibraryStore();
    const gotPreview = await store
      .getState()
      .previewSource(client, { location: 'https://github.com/acme/skills' });

    expect(gotPreview).toEqual(preview);
    expect(store.getState().activePreview).toEqual(preview);

    const record = await store.getState().installSource(client, 'src_gh_1', {
      location: 'https://github.com/acme/skills',
      pinned_commit: 'abc123def456',
      selected_item_ids: [itemA.id],
    });

    expect(record).toEqual(installedSource);
    expect(store.getState().activePreview).toBeNull();
    expect(store.getState().sources).toEqual([installedSource]);
    expect(store.getState().items).toEqual([itemA]);

    const installReq = requests.find((r) => r.url.endsWith('/install'));
    expect(JSON.parse(installReq?.body ?? '{}')).toEqual({
      location: 'https://github.com/acme/skills',
      pinned_commit: 'abc123def456',
      selected_item_ids: [itemA.id],
    });
  });

  it('checks updates with apply=false and applies updates with apply=true refreshing items', async () => {
    const initialItem = makeItem({ id: 'src_gh_1:skills/v1.md', name: 'V1' });
    const addedItem = makeItem({
      id: 'src_gh_1:skills/v2.md',
      name: 'V2',
      rel_path: 'skills/v2.md',
    });
    const diff: LibraryUpdateDiff = {
      source_id: 'src_gh_1',
      old_commit: 'commit-1',
      new_commit: 'commit-2',
      added: [addedItem],
      removed_ids: [],
      unchanged_count: 1,
    };

    let applied = false;
    const { client, requests } = makeMockServer((req) => {
      if (
        req.method === 'POST' &&
        req.url.endsWith('/api/library/sources/src_gh_1/update')
      ) {
        const parsed: unknown = JSON.parse(req.body);
        if (typeof parsed === 'object' && parsed !== null && 'apply' in parsed && parsed.apply === true) {
          applied = true;
        }
        return new Response(JSON.stringify(diff), { status: 200 });
      }
      if (req.method === 'GET' && req.url.endsWith('/api/library/sources')) {
        return new Response(JSON.stringify([]), { status: 200 });
      }
      if (req.method === 'GET' && req.url.endsWith('/api/library/items')) {
        return new Response(
          JSON.stringify(applied ? [initialItem, addedItem] : [initialItem]),
          { status: 200 },
        );
      }
      return new Response('Not found', { status: 404 });
    });

    const store = createLibraryStore();
    const checkDiff = await store.getState().checkSourceUpdates(client, 'src_gh_1');
    expect(checkDiff).toEqual(diff);
    expect(store.getState().activeUpdateDiff).toEqual(diff);
    expect(store.getState().items).toEqual([]);

    const applyDiff = await store.getState().applySourceUpdates(client, 'src_gh_1');
    expect(applyDiff).toEqual(diff);
    expect(store.getState().items).toEqual([initialItem, addedItem]);

    const updateBodies: unknown[] = requests
      .filter((r) => r.url.endsWith('/update'))
      .map((r): unknown => JSON.parse(r.body));
    expect(updateBodies).toEqual([{ apply: false }, { apply: true }]);
  });

  it('handles HTTP 409 delete conflict and exposes deleteConflictAgents', async () => {
    const { client } = makeMockServer((req) => {
      if (
        req.method === 'DELETE' &&
        req.url.endsWith('/api/library/sources/src_gh_1')
      ) {
        return new Response(
          JSON.stringify({
            code: 'SOURCE_IN_USE',
            message: 'Source is still referenced by agents.',
            fields: {
              referencing_agents: ['Planner', 'Rust Reviewer'],
            },
          }),
          { status: 409 },
        );
      }
      return new Response('Not found', { status: 404 });
    });

    const store = createLibraryStore();
    const deleted = await store.getState().removeSource(client, 'src_gh_1');
    expect(deleted).toBe(false);
    expect(store.getState().deleteConflictAgents).toEqual([
      'Planner',
      'Rust Reviewer',
    ]);
    expect(store.getState().error).toBe('Source is still referenced by agents.');

    store.getState().clearError();
    expect(store.getState().error).toBeNull();
    expect(store.getState().deleteConflictAgents).toEqual([]);
  });

  it('extracts referencingAgents from 409 message fallback in LibraryHttpError', async () => {
    const { client } = makeMockServer(() =>
      new Response(
        JSON.stringify({
          code: 'SOURCE_IN_USE',
          message: 'Cannot remove source; referenced by agents: Architect, Coder',
        }),
        { status: 409 },
      ),
    );

    await expect(client.deleteSource('src_gh_1')).rejects.toMatchObject({
      status: 409,
      code: 'SOURCE_IN_USE',
      referencingAgents: ['Architect', 'Coder'],
    });
    try {
      await client.deleteSource('src_gh_1');
    } catch (err: unknown) {
      expect(err).toBeInstanceOf(LibraryHttpError);
    }
  });

  it('filters items via selectFilteredLibraryItems and tracks pickedItemId', () => {
    const items: readonly LibraryScannedItem[] = [
      makeItem({
        id: 'a',
        kind: 'Skill',
        name: 'Git Bisect Helper',
        description: 'Finds regression commits',
        rel_path: 'skills/git-bisect.md',
      }),
      makeItem({
        id: 'b',
        kind: 'McpServer',
        name: 'Linear',
        description: 'Issue tracker tools',
        rel_path: 'mcp/linear.json',
      }),
      makeItem({
        id: 'c',
        kind: 'Rule',
        name: 'Strict TypeScript',
        description: 'No any casts in domain',
        rel_path: 'rules/strict-ts.md',
      }),
    ];

    const byName = selectFilteredLibraryItems({
      items,
      searchQuery: 'LINEAR',
      kindFilter: 'all',
    });
    expect(byName.map((i) => i.id)).toEqual(['b']);

    const byDesc = selectFilteredLibraryItems({
      items,
      searchQuery: 'regression',
      kindFilter: 'Skill',
    });
    expect(byDesc.map((i) => i.id)).toEqual(['a']);

    const byRelPath = selectFilteredLibraryItems({
      items,
      searchQuery: 'strict-ts.md',
      kindFilter: 'Rule',
    });
    expect(byRelPath.map((i) => i.id)).toEqual(['c']);

    const store = createLibraryStore();
    store.getState().setPickedItemId('b');
    expect(store.getState().pickedItemId).toBe('b');
    store.getState().setPickedItemId(null);
    expect(store.getState().pickedItemId).toBeNull();
  });

  it('loads item detail, saves local MCP servers, and updates plugin settings with project_id', async () => {
    const mcpServer: LocalMcpServerConfig = {
      id: 'local_mcp:github',
      name: 'GitHub MCP',
      command: 'npx',
      args: ['-y', '@modelcontextprotocol/server-github'],
      env_names: ['GITHUB_TOKEN'],
      enabled: true,
      one_at_a_time: false,
    };
    const detail = makeItem({
      id: 'builtin:git-master',
      kind: 'Plugin',
      name: 'Git Master',
      content_preview: '# Git Master',
    });

    const { client, requests } = makeMockServer((req) => {
      if (
        req.method === 'GET' &&
        req.url.includes('/api/library/items/builtin%3Agit-master?project_id=proj_1')
      ) {
        return new Response(JSON.stringify(detail), { status: 200 });
      }
      if (req.method === 'PUT' && req.url.endsWith('/api/library/local-mcp')) {
        return new Response(JSON.stringify([mcpServer]), { status: 200 });
      }
      if (req.method === 'GET' && req.url.includes('/api/library/items')) {
        return new Response(JSON.stringify([detail]), { status: 200 });
      }
      if (
        req.method === 'PUT' &&
        req.url.endsWith('/api/library/plugins/git-master/settings')
      ) {
        return new Response(null, { status: 204 });
      }
      return new Response('Not found', { status: 404 });
    });

    const store = createLibraryStore();
    const gotDetail = await store
      .getState()
      .loadItemDetail(client, 'builtin:git-master', 'proj_1');
    expect(gotDetail).toEqual(detail);
    expect(store.getState().selectedItemDetail).toEqual(detail);

    const savedMcp = await store
      .getState()
      .saveLocalMcpServers(client, [mcpServer], 'proj_1');
    expect(savedMcp).toEqual([mcpServer]);
    expect(store.getState().localMcpServers).toEqual([mcpServer]);

    const ok = await store.getState().savePluginSettings(client, 'git-master', {
      enabled: true,
      settings: { max_depth: 5 },
      project_id: 'proj_1',
    });
    expect(ok).toBe(true);
    const settingsReq = requests.find((r) => r.url.endsWith('/settings'));
    expect(JSON.parse(settingsReq?.body ?? '{}')).toEqual({
      enabled: true,
      settings: { max_depth: 5 },
      project_id: 'proj_1',
    });
  });
});
