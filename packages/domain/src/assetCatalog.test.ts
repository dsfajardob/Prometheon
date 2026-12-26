import { afterEach, describe, expect, it, vi } from 'vitest';
import type { LinkedFolderInput } from '@prometheon/contracts';
import { parseAgentOverride } from './apiClient';
import { createAssetCatalogApiClient, parseAssetCatalogRecord, parseAssetDetailResponse } from './assetCatalogApiClient';
import { createOverridesApiClient } from './overridesClient';
import { createSpec002ApiClient } from './spec002ApiClient';

afterEach(() => { vi.unstubAllGlobals(); });

const answer = (body: unknown): Response => new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } });
const stub = (body: unknown): ReturnType<typeof vi.fn> => {
  const fetchMock = vi.fn(async (): Promise<Response> => answer(body));
  vi.stubGlobal('fetch', fetchMock);
  return fetchMock;
};
const sentBody = (fetchMock: ReturnType<typeof vi.fn>): unknown => {
  const init: unknown = fetchMock.mock.calls[0]?.[1];
  const body = typeof init === 'object' && init !== null && 'body' in init ? init.body : undefined;
  return JSON.parse(typeof body === 'string' ? body : 'null');
};

const handle = { hash: 'h1', kind: 'Image', mime: 'image/png', size_bytes: 4, filename: 'hero.png', producer_node: 'artist' };
const minimal = {
  id: 'asc_1', run_id: 'run_1', node_id: 'artist', iteration: 0, relative_path: 'assets/hero.png',
  file: handle, made_by: { by: 'not_reported' }, version: 1, collected_at_utc_ms: 5,
};
const full = {
  ...minimal, id: 'asc_2', session_id: 'ses_1', turn_id: 'turn_1', card_id: null, invocation_id: 'inv_1', agent_id: 'agt_artist',
  folder_id: 'fld_1', measures: { width_px: 1024, height_px: 512, duration_ms: 12000 }, description: 'The hero.',
  made_by: { by: 'try', try_id: 'ast_1' }, version: 3, in_lfs: false,
};

describe('the asset catalog client', () => {
  it('reads a page of the list, leaving out what the daemon left out, and an unknown kind as Binary', async () => {
    const odd = { ...minimal, id: 'asc_3', file: { ...handle, kind: 'Hologram' } };
    const fetchMock = stub({ assets: [full, minimal, odd], next_before: 'asc_3' });
    const page = await createAssetCatalogApiClient('http://127.0.0.1:1/').listSessionAssets('ses 1', { before: 'asc_9', limit: 50 });
    expect(page).toEqual({ assets: [full, minimal, { ...odd, file: { ...handle, kind: 'Binary' } }], next_before: 'asc_3' });
    expect(Object.keys(page.assets[1] ?? {})).toEqual(Object.keys(minimal));
    expect(fetchMock).toHaveBeenCalledWith('http://127.0.0.1:1/api/sessions/ses%201/assets?before=asc_9&limit=50', { method: 'GET' });
  });

  it('reads one asset with its versions, how it was made, its scene and whether the folder still holds it', async () => {
    const made = {
      id: 'ast_1', session_id: 'ses_1', turn_id: null, card_id: null, run_id: 'run_1', node_id: 'artist', invocation_id: 'inv_1',
      agent_id: 'agt_artist', name: 'hero', try_number: 2,
      source: { from: 'picture', prompt: 'a hero', size: { width: 64, height: 64 }, references: [handle] },
      taken: { relative_path: 'assets/hero.png', candidates: [handle], taken_index: 0, at_utc_ms: 9, description: 'The hero.' },
      started_at_utc_ms: 7,
    };
    const scene = { entry: 'index.html', files: [{ path: 'index.html', hash: 'h2', mime: 'text/html', size_bytes: 10 }] };
    const detail = { asset: full, versions: [full, minimal], made, scene, in_project: 'changed' };
    const fetchMock = stub(detail);
    const client = createAssetCatalogApiClient('');
    expect(await client.getSessionAsset('ses_1', 'asc_2')).toEqual(detail);
    expect(fetchMock).toHaveBeenCalledWith('/api/sessions/ses_1/assets/asc_2', { method: 'GET' });
    expect(client.assetContentUrl('ses_1', 'asc 2')).toBe('/api/sessions/ses_1/assets/asc%202/content');
    for (const source of [{ from: 'template', template_id: 'tpl_1', values: { title: 'Hi' } }, { from: 'by_hand', request_id: 'prq_1' }, { from: 'code' }, { from: 'tool' }]) {
      expect(parseAssetDetailResponse({ ...detail, made: { ...made, source, taken: null } }).made).toEqual({ ...made, source, taken: null });
    }
  });

  it.each([
    ['an unknown way of making', { asset: { ...minimal, made_by: { by: 'magic' } }, versions: [], in_project: 'same' }],
    ['an unknown look at the folder', { asset: minimal, versions: [], in_project: 'moved' }],
    ['a record without its file', { asset: { ...minimal, file: undefined }, versions: [], in_project: 'same' }],
  ])('refuses %s', (_what, raw) => {
    expect(() => parseAssetDetailResponse(raw)).toThrow();
  });

  it('reads one record as the daemon wrote it', () => {
    expect(parseAssetCatalogRecord(full, 'record')).toEqual(full);
  });
});

describe('the output path override and the folder asset rules, both ways', () => {
  it('keeps asset_output_path in a node, project or session override, and leaves it out when unset', async () => {
    expect(parseAgentOverride({ model: 'm', asset_output_path: 'assets/{agent}' }, 'o')).toEqual({ model: 'm', asset_output_path: 'assets/{agent}' });
    expect(parseAgentOverride({ model: 'm' }, 'o')).toEqual({ model: 'm' });

    const row = (patch: object): object => ({ scope_key: 'agt_a', agent_id: 'agt_a', override_patch: patch, revision: 1, updated_at_utc_ms: 1 });
    const fetchMock = stub({ agent_overrides: [row({ asset_output_path: 'art/{card}' }), row({ model: 'm' })] });
    const client = createOverridesApiClient('');
    const read = await client.upsertProjectAgentOverrides('prj_1', {
      updates: [{ agent_id: 'agt_a', override_patch: { asset_output_path: 'art/{card}' }, expected_revision: 0, replace: false }],
    });
    expect(read.agent_overrides.map((r) => r.override_patch)).toEqual([{ asset_output_path: 'art/{card}' }, { model: 'm' }]);
    expect(sentBody(fetchMock)).toMatchObject({ updates: [{ override_patch: { asset_output_path: 'art/{card}' } }] });
  });

  it('reads the resolved output path, and nothing when the daemon sends none', async () => {
    const settings = {
      agent_id: 'agt_a', provider: 'codex', system_prompt: '', main_prompt: '', sub_agents: false, library_item_ids: [],
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] }, knowledge_enabled: false, brain_write: false,
      budgets: { timeout_secs: 60, max_turns: 2, max_consults: 0 }, fallback_models: [], context_mode: 'fresh', env_names: [], enabled: true, runnable: true, provenance: {},
    };
    stub({ ...settings, asset_output_path: 'assets/{way}' });
    expect((await createOverridesApiClient('').getResolvedAgentSettings('prj_1', 'agt_a')).asset_output_path).toBe('assets/{way}');
    stub(settings);
    expect('asset_output_path' in (await createOverridesApiClient('').getResolvedAgentSettings('prj_1', 'agt_a'))).toBe(false);
  });

  it('keeps a folder asset rules as sent, an empty list included, and sends them only when set', async () => {
    const folder = {
      id: 'fld_1', path: '/tmp/repo', label: 'Repo', is_primary_output: true, access: 'ReadWrite',
      is_writable_on_disk: true, git_branch: 'main', description: '',
    };
    const ruled = [{ asset_paths: ['art/**'], max_file_bytes: 2097152 }, { asset_paths: [] }, null];
    stub([...ruled.map((asset_rules) => ({ ...folder, asset_rules })), folder]);
    const read = await createSpec002ApiClient('').listProjectFolders?.('prj_1');
    expect(read?.map((f) => f.asset_rules)).toEqual([...ruled, undefined]);
    expect(Object.keys(read?.[3] ?? {})).not.toContain('asset_rules');

    const input: LinkedFolderInput = { path: '/tmp/repo', label: 'Repo', is_primary_output: true, access: 'ReadWrite', description: '' };
    const ruledInput: LinkedFolderInput = { ...input, asset_rules: { asset_paths: [] } };
    for (const sent of [ruledInput, input]) {
      const fetchMock = stub(folder);
      await createSpec002ApiClient('').updateFolder?.('fld_1', sent);
      expect(sentBody(fetchMock)).toEqual(sent);
    }
    expect(Object.keys(input)).not.toContain('asset_rules');
  });
});
