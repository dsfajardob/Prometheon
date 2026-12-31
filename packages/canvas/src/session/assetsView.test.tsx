import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Mock } from 'vitest';
import { ASSET_KINDS } from '@prometheon/contracts';
import type {
  AgentProfile,
  ArtDirectionResponse,
  ArtifactRecord,
  AssetCatalogRecord,
  AssetDetailResponse,
  AssetHandle,
  AssetKind,
  Session,
} from '@prometheon/contracts';
import { Spec002ApiError, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import type {
  ArtDirectionApiClient,
  AssetCatalogApiClient,
  DurableEventFrame,
  EventStreamClient,
  EventStreamListener,
} from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { AssetsView, oneRecordPerFile } from './AssetsView';
import { CardDetailContext } from './CardDetailDrawer';

const SESSION = 'ses_assets';
const DESIGN_FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|\bdark:|transition-all/i;

function assertCleanDesign(container: HTMLElement): void {
  expect([window.innerWidth, window.innerHeight]).toEqual([1440, 900]);
  expect(container.querySelector('iframe, object, embed')).toBeNull();
  const bad = Array.from(container.querySelectorAll('[class]'))
    .flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/))
    .filter((cls) => DESIGN_FORBIDDEN.test(cls));
  expect(bad).toEqual([]);
}

function handle(id: string, kind: AssetKind, mime: string, filename: string, size_bytes = 12_288): AssetHandle {
  return { hash: `h_${id}`, kind, mime, size_bytes, filename, producer_node: 'artist' };
}

function record(id: string, kind: AssetKind, mime: string, over: Partial<AssetCatalogRecord> = {}): AssetCatalogRecord {
  const relative_path = over.relative_path ?? `assets/${id}`;
  return {
    id, session_id: SESSION, run_id: 'run_1', node_id: 'artist', iteration: 1, relative_path,
    file: handle(id, kind, mime, relative_path.split('/').pop() ?? id),
    made_by: { by: 'not_reported' }, version: 1, collected_at_utc_ms: 1_765_000_000_000, ...over,
  };
}

const LOGO_V3 = record('asc_logo3', 'Image', 'image/png', {
  relative_path: 'assets/logo.png', version: 3, turn_id: 'trn_art', card_id: 'crd_1', agent_id: 'agt_art',
  measures: { width_px: 1024, height_px: 512 }, description: 'The logo, blue',
  made_by: { by: 'try', try_id: 'try_1' }, source_path: 'work/logo.xcf',
});
const LOGO_V2 = record('asc_logo2', 'Image', 'image/png', { relative_path: 'assets/logo.png', version: 2 });
const LOGO_V1 = record('asc_logo1', 'Image', 'image/png', { relative_path: 'assets/logo.png', version: 1 });
const THEME = record('asc_theme', 'Audio', 'audio/ogg', {
  relative_path: 'assets/theme.ogg', turn_id: 'trn_sfx', agent_id: 'agt_sfx',
  measures: { duration_ms: 12_000 }, description: '<b>loud</b> theme',
});
const BANNER = record('asc_banner', 'Image', 'image/webp', {
  relative_path: 'assets/banner.webp', made_by: { by: 'try', try_id: 'try_tpl' },
});
const MARK_SVG = record('asc_svg', 'Image', 'image/svg+xml', { relative_path: 'assets/mark.svg' });
const CLIP = record('asc_clip', 'Video', 'video/mp4', { relative_path: 'assets/clip.mp4', measures: { duration_ms: 8_000 } });
const LEVEL = record('asc_scene', 'Scene', 'text/html', { relative_path: 'assets/level' });
const CRATE = record('asc_glb', 'Model3d', 'model/gltf-binary', {
  relative_path: 'assets/crate.glb', preview_file: handle('crate_prev', 'Image', 'image/png', 'crate.png', 2048),
});
const SCRIPT = record('asc_code', 'Code', 'text/typescript', { relative_path: 'assets/app.ts' });

const CAND_0 = handle('cand_0', 'Image', 'image/png', 'logo-a.png', 10_240);
const CAND_1 = handle('cand_1', 'Image', 'image/png', 'logo-b.png', 12_288);

const DETAILS: Readonly<Record<string, AssetDetailResponse>> = {
  asc_logo3: {
    asset: LOGO_V3, versions: [LOGO_V1, LOGO_V2], in_project: 'changed',
    made: {
      id: 'try_1', run_id: 'run_1', node_id: 'artist', invocation_id: 'inv_1', agent_id: 'agt_art', name: 'logo',
      try_number: 1, source: { from: 'picture', prompt: 'a blue logo', seed: '42' },
      taken: { relative_path: 'assets/logo.png', candidates: [CAND_0, CAND_1], taken_index: 1, at_utc_ms: 2 },
      started_at_utc_ms: 1,
    },
    used_by: [
      { by: 'card', card_id: 'crd_1' },
      { by: 'turn', turn_id: 'trn_art' },
      { by: 'art_direction_reference', project_id: 'prj_art' },
    ],
  },
  asc_theme: { asset: THEME, versions: [], in_project: 'not_there' },
  asc_banner: {
    asset: BANNER, versions: [], in_project: 'same',
    made: {
      id: 'try_tpl', run_id: 'run_1', node_id: 'artist', invocation_id: 'inv_2', agent_id: 'agt_art', name: 'banner',
      try_number: 1, source: { from: 'template', template_id: 'hero-banner', values: {} }, started_at_utc_ms: 1,
    },
  },
  asc_svg: { asset: MARK_SVG, versions: [], in_project: 'same' },
  asc_clip: { asset: CLIP, versions: [], in_project: 'same' },
  asc_scene: { asset: LEVEL, versions: [], in_project: 'same', scene: { entry: 'index.html', files: [] } },
  asc_glb: { asset: CRATE, versions: [], in_project: 'same' },
  asc_code: { asset: SCRIPT, versions: [], in_project: 'same' },
};

type Lister = AssetCatalogApiClient['listSessionAssets'];

function fakeClient(
  pages: readonly (readonly AssetCatalogRecord[])[],
  extraDetails: Readonly<Record<string, AssetDetailResponse>> = {},
): AssetCatalogApiClient & { readonly listSessionAssets: Mock<Lister> } {
  let call = 0;
  const listSessionAssets = vi.fn<Lister>(() => {
    const assets = pages[Math.min(call, pages.length - 1)] ?? [];
    call += 1;
    return Promise.resolve({ assets: [...assets] });
  });
  return {
    listSessionAssets,
    getSessionAsset: (_sessionId, assetId) => {
      const detail = extraDetails[assetId] ?? DETAILS[assetId];
      return detail === undefined ? Promise.reject(new Error('gone')) : Promise.resolve(detail);
    },
    assetContentUrl: (sessionId, assetId) => `http://daemon/api/sessions/${sessionId}/assets/${assetId}/content`,
  };
}

const listeners: EventStreamListener[] = [];
const stream: EventStreamClient = {
  openSessionStream: (sessionId, listener) => {
    listeners.push(listener);
    return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: vi.fn() };
  },
  follow: vi.fn(), unfollow: vi.fn(), subscribeGlobal: () => () => {}, subscribeInvocation: () => () => {},
  getSessionLastSeq: () => 0, getGlobalLastSeq: () => 0, closeAll: vi.fn(),
};

function frame(sessionId: string, eventType: string): DurableEventFrame {
  return {
    seq: 1, ts_utc_ms: 1, session_id: sessionId, run_id: null, turn_id: null, card_id: null, node_id: 'artist', invocation_id: null,
    top_session_id: null, session_path: null, stream: 'session', eventType, event: { type: eventType, node_id: 'artist', kept: 1 },
  };
}

function artResponse(records: readonly AssetCatalogRecord[]): ArtDirectionResponse {
  return {
    art_direction: {
      style: '', palette: [], avoid: [], sizes: [],
      references: records.map((r, i) => ({ id: `arf_${String(i + 1)}`, file: r.file, added_at_utc_ms: 1 })),
    },
    revision: records.length,
  };
}

interface FakeArtClient extends ArtDirectionApiClient {
  readonly getArtDirection: Mock<ArtDirectionApiClient['getArtDirection']>;
  readonly uploadReference: Mock<ArtDirectionApiClient['uploadReference']>;
  readonly useAssetAsReference: Mock<ArtDirectionApiClient['useAssetAsReference']>;
}

function fakeArtClient(
  initial: readonly AssetCatalogRecord[] = [],
  promote?: ArtDirectionApiClient['useAssetAsReference'],
): FakeArtClient {
  let refs = [...initial];
  const getArtDirection = vi.fn<ArtDirectionApiClient['getArtDirection']>(() => Promise.resolve(artResponse(refs)));
  const uploadReference = vi.fn<ArtDirectionApiClient['uploadReference']>(() => Promise.reject(new Error('unexpected upload')));
  const useAssetAsReference = vi.fn<ArtDirectionApiClient['useAssetAsReference']>(
    promote ?? ((_projectId, req) => {
      refs = [...refs, [LOGO_V3, BANNER].find((r) => r.file.hash === req.hash) ?? LOGO_V3];
      return Promise.resolve(artResponse(refs));
    }),
  );
  return {
    getArtDirection, uploadReference, useAssetAsReference,
    saveArtDirection: vi.fn(() => Promise.resolve(artResponse(refs))),
    deleteReference: vi.fn(() => Promise.resolve(artResponse(refs))),
    referenceContentUrl: (projectId, refId) => `http://daemon/api/projects/${projectId}/art-direction/references/${refId}/content`,
  };
}

function mkAgent(id: string, name: string): AgentProfile {
  return {
    id, project_id: null, name, role: name, avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness', provider: 'LocalCli', model: 'default', effort: null,
      system_prompt: '', main_prompt: '{{prompt}}',
      tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
    },
    output_contract: { kind: 'asset', accepted_mimes: ['image/png'] },
    budgets: { timeout_secs: 60, max_turns: null, max_consults: null },
    created_at_utc_ms: 1, updated_at_utc_ms: 1,
  };
}

const AGENTS: readonly AgentProfile[] = [mkAgent('agt_art', 'Pixel Artist'), mkAgent('agt_sfx', 'Sound Designer')];

function baseSession(over: Partial<Session> = {}): Session {
  return makeSession({
    id: SESSION,
    title: 'Main Session',
    project_id: 'prj_art',
    turns: [
      makeTurn({ id: 'trn_art', session_id: SESSION, title: 'Art Pass' }),
      makeTurn({ id: 'trn_sfx', session_id: SESSION, title: 'Audio Pass' }),
    ],
    cards: [makeCard({ id: 'crd_1', session_id: SESSION, code: 'C-1', title: 'Brand Logo' })],
    ...over,
  });
}

function renderView(
  client: AssetCatalogApiClient,
  opts: {
    readonly session?: Session;
    readonly artDirectionClient?: ArtDirectionApiClient;
    readonly onSelectTurn?: (turnId: string) => void;
    readonly onOpenView?: (viewId: 'summary' | 'turn' | 'board' | 'plan' | 'graph' | 'usage' | 'assets' | 'timeline' | 'replay') => void;
    readonly onOpenCard?: (cardId: string) => void;
    readonly agents?: readonly AgentProfile[];
  } = {},
): ReturnType<typeof render> {
  const viewEl = (
    <AssetsView
      session={opts.session ?? baseSession()}
      agents={opts.agents ?? AGENTS}
      flows={[]}
      selectedTurnId={null}
      onSelectTurn={opts.onSelectTurn ?? vi.fn()}
      onOpenView={opts.onOpenView ?? vi.fn()}
      visibleViewIds={['turn', 'board', 'assets']}
      onAddTurn={vi.fn()}
      catalogClient={client}
      artDirectionClient={opts.artDirectionClient}
    />
  );
  return render(opts.onOpenCard !== undefined ? <CardDetailContext value={opts.onOpenCard}>{viewEl}</CardDetailContext> : viewEl);
}

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
  listeners.length = 0;
  useSessionStore.getState().reset();
  useProjectStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
  useSessionStore.getState().setEventStreamClient(stream);
});
afterEach(cleanup);

describe('AssetsView responsive tile wall, ?tree=true, grouping & 11-kind filter (MEDIA-05, 1440x900)', () => {
  it('renders a responsive tile wall with raster & preview thumbnails, skips SVG img, falls back cleanly, and reloads on SSE', async () => {
    const client = fakeClient([[THEME], [LOGO_V3, THEME, LOGO_V2, LOGO_V1, MARK_SVG, CRATE]]);
    const { container } = renderView(client);
    await screen.findByTestId('collected-asset-asc_theme');
    expect(client.listSessionAssets).toHaveBeenCalledWith(SESSION);

    act(() => { for (const l of listeners) l.onEvent?.(frame('ses_other', 'assets_collected')); });
    act(() => { for (const l of listeners) l.onEvent?.(frame(SESSION, 'turn_started')); });
    expect(client.listSessionAssets).toHaveBeenCalledTimes(1);

    act(() => { for (const l of listeners) l.onEvent?.(frame(SESSION, 'assets_collected')); });
    const logoTile = await screen.findByTestId('collected-asset-asc_logo3');
    expect(client.listSessionAssets).toHaveBeenCalledTimes(2);
    expect(within(logoTile).getByTestId('collected-asset-thumb-asc_logo3').getAttribute('src')).toBe(`http://daemon/api/sessions/${SESSION}/assets/asc_logo3/content`);
    expect(within(logoTile).getByTestId('collected-asset-facts-asc_logo3').textContent).toBe('Image · 12.0 KB · 1024 × 512 · Version 3');
    expect(within(logoTile).getByTestId('collected-asset-facts-asc_logo3').className).toContain('tabular-nums');
    expect(screen.getByTestId('collected-asset-thumb-asc_glb').getAttribute('src')).toBe('http://daemon/api/assets/h_crate_prev');
    expect(screen.queryByTestId('collected-asset-thumb-asc_svg')).toBeNull();
    expect(screen.queryByTestId('collected-asset-asc_logo2')).toBeNull();
    expect(within(screen.getByTestId('collected-asset-asc_theme')).getByText('<b>loud</b> theme')).toBeDefined();
    expect(document.querySelector('b')).toBeNull();
    assertCleanDesign(container);
  });

  it('fetches ?tree=true when the session has child sessions and groups by flow/factory, turn, card, way, and agent', async () => {
    const childSession = makeSession({
      id: 'ses_art_factory', title: 'Art Factory',
      child_of: { parent_session_id: SESSION, top_session_id: SESSION, parent_node_id: 'n_art', parent_run_key: 'k', attempt: 1, depth: 1, session_path: [SESSION], start_commits: {} },
    });
    useSessionStore.setState({ sessions: [baseSession(), childSession] });
    const childAsset = record('asc_child', 'Image', 'image/png', {
      session_id: 'ses_art_factory', relative_path: 'assets/sprite.png', agent_id: 'agt_art', turn_id: 'trn_art',
    });
    const client = fakeClient([[LOGO_V3, THEME, BANNER, childAsset]]);
    const { container } = renderView(client);

    await screen.findByTestId('collected-asset-asc_child');
    expect(client.listSessionAssets).toHaveBeenCalledWith(SESSION, { tree: true });
    expect(screen.getByTestId('assets-group-Main Session')).toBeDefined();
    expect(screen.getByTestId('assets-group-Art Factory')).toBeDefined();

    const groupSelect = screen.getByTestId('assets-group-select');
    // The shared select of @prometheon/ui: its label is a real one, kept for screen readers.
    expect(screen.getByLabelText('Group assets by', { selector: 'select' })).toBe(groupSelect);
    expect(container.querySelector('label[for="assets-group-select"]')?.className).toContain('sr-only');
    const groupCases: readonly { readonly mode: string; readonly expectedGroups: readonly string[] }[] = [
      { mode: 'turn', expectedGroups: ['Art Pass', 'Audio Pass', 'Unassigned turn'] },
      { mode: 'card', expectedGroups: ['C-1 · Brand Logo', 'No card'] },
      { mode: 'way', expectedGroups: ["Its CLI's picture maker", 'Template', 'Not reported'] },
      { mode: 'agent', expectedGroups: ['Pixel Artist', 'Sound Designer', 'artist'] },
    ];
    for (const c of groupCases) {
      fireEvent.change(groupSelect, { target: { value: c.mode } });
      for (const label of c.expectedGroups) {
        expect(await screen.findByTestId(`assets-group-${label}`)).toBeDefined();
      }
    }
    assertCleanDesign(container);
  });

  it('filters across all 11 AssetKinds and falls back to Session.assets when catalog is empty', async () => {
    const allEleven = ASSET_KINDS.map((kind, i) => record(`asc_k_${String(i)}`, kind, kind === 'Image' ? 'image/png' : 'application/octet-stream', { relative_path: `assets/f_${kind}` }));
    const { container } = renderView(fakeClient([allEleven]));
    await screen.findByTestId('collected-asset-asc_k_0');

    const kindSelect = screen.getByTestId('assets-kind-select');
    expect(ASSET_KINDS).toHaveLength(11);
    for (const [i, kind] of ASSET_KINDS.entries()) {
      fireEvent.change(kindSelect, { target: { value: kind } });
      expect(screen.getByTestId(`collected-asset-asc_k_${String(i)}`)).toBeDefined();
      expect(screen.getAllByTestId(/^collected-asset-asc_k_/)).toHaveLength(1);
    }
    assertCleanDesign(container);

    cleanup();
    const emptyClient = fakeClient([[]]);
    const legacy = baseSession({
      assets: [{ id: 'ast_1', filename: 'old.png', kind: 'Image', mime: 'image/png', size_bytes: 10, producer_agent: 'Artist', created_at_utc_ms: 1 }],
    });
    renderView(emptyClient, { session: legacy });
    await waitFor(() => { expect(emptyClient.listSessionAssets).toHaveBeenCalledWith(SESSION); });
    expect(await screen.findByTestId('asset-card-ast_1')).toBeDefined();
  });
});

describe('Assets tab cards keep file names, pixel art and working files readable (FINDINGS #25, 1440x900)', () => {
  it('shows the file name past a long folder, draws small pictures whole and crisp, and names a working file by its type', async () => {
    const SHEET = record('asc_sheet', 'Image', 'image/png', {
      relative_path: 'assets/agt_studio_sprite_maker/robot_walk_sheet.png', measures: { width_px: 128, height_px: 32 },
    });
    const WORKING = record('asc_ase', 'Binary', 'application/octet-stream', { relative_path: 'assets/agt_studio_sprite_maker/robot_walk.aseprite' });
    const { container } = renderView(fakeClient([[SHEET, WORKING, LOGO_V3]]));
    const sheet = await screen.findByTestId('collected-asset-asc_sheet');

    // The title: first folder, the folders between (cut from their start when narrow), the name whole.
    const title = within(sheet).getByTestId('collected-asset-title-asc_sheet');
    expect(title.getAttribute('title')).toBe('assets/agt_studio_sprite_maker/robot_walk_sheet.png');
    expect(within(title).getByText('assets/agt_studio_sprite_maker/robot_walk_sheet.png').className).toBe('sr-only');
    // Drawn first folder, folders between, name, from the right: the first folder is what wraps away.
    const line = within(sheet).getByTestId('collected-asset-title-asc_sheet-line');
    expect(line.getAttribute('aria-hidden')).toBe('true');
    expect(line.className).toContain('flex-row-reverse');
    expect(Array.from(line.children).map((el) => el.textContent).reverse().join('')).toBe('assets/agt_studio_sprite_maker/robot_walk_sheet.png');
    expect(within(sheet).getByTestId('collected-asset-title-asc_sheet-name').textContent).toBe('robot_walk_sheet.png');
    const between = within(title).getByText('agt_studio_sprite_maker/');
    expect(between.getAttribute('dir')).toBe('ltr');
    expect(between.parentElement?.getAttribute('dir')).toBe('rtl');
    // Seen in the app: the name must not give way before the folders do.
    expect(within(sheet).getByTestId('collected-asset-title-asc_sheet-name').className).toContain('shrink-0');
    expect(between.parentElement?.className).toContain('min-w-[4ch]');

    // A 128 × 32 sheet shows every frame with hard pixels; a 1024 px logo stays smooth, also whole.
    const thumb = within(sheet).getByTestId('collected-asset-thumb-asc_sheet');
    expect(thumb.className).toContain('object-contain');
    expect(thumb.className).not.toContain('object-cover');
    expect(thumb.getAttribute('data-pixelated')).toBe('true');
    expect(thumb.className).toContain('[image-rendering:pixelated]');
    const logo = screen.getByTestId('collected-asset-thumb-asc_logo3');
    expect(logo.getAttribute('data-pixelated')).toBeNull();
    expect(logo.className).toContain('object-contain');

    // The working file: its name and a plain type word, never a nameless "Binary" with a MIME type.
    const working = screen.getByTestId('collected-asset-asc_ase');
    expect(within(working).getByTestId('collected-asset-title-asc_ase-name').textContent).toBe('robot_walk.aseprite');
    expect(within(working).getByTestId('collected-asset-type-asc_ase').textContent).toBe('Aseprite file');
    expect(within(working).getByTestId('collected-asset-facts-asc_ase').textContent).toBe('Aseprite file · 12.0 KB');
    expect(working.textContent).not.toContain('Binary');
    expect(working.textContent).not.toContain('application/octet-stream');
    assertCleanDesign(container);
  });
});

describe('AssetsView browser-check fixes (epic 015, 1440x900)', () => {
  const artifact = (id: string, relative_path: string, type: ArtifactRecord['type'], mime: string): ArtifactRecord => ({
    id, session_id: SESSION, turn_id: 'trn_art', producer: 'artist', iteration: 0, name: relative_path.split('/').pop() ?? id,
    relative_path, type, mime, blake3_hash: `h_${id}`, size_bytes: 10, created_at_utc_ms: 1,
  });

  it('lists only the kinds it has, shows a tool-made file once (in the wall), names a studio maker\'s way and marks references solidly', async () => {
    const listArtifacts = vi.fn(() => Promise.resolve([artifact('art_logo', 'assets/logo.png', 'image', 'image/png'), artifact('art_notes', 'outputs/notes.md', 'document', 'text/markdown')]));
    useSessionStore.getState().setArtifactsClient({ listArtifacts, contentUrl: (id) => `http://daemon/api/artifacts/${id}/content`, loadText: () => Promise.resolve('') });
    const templateMaker: AgentProfile = {
      ...mkAgent('agt_tpl', 'Template Maker'),
      runtime: {
        runtime_kind: 'cli_harness', provider: 'LocalCli', model: 'default', effort: null, system_prompt: '', main_prompt: '{{prompt}}',
        tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
        asset_worker: { ways: ['template'], output_path: 'assets/{way}', candidate_count: 1 },
      },
    };
    const studioFile = record('asc_studio', 'Image', 'image/svg+xml', { relative_path: 'assets/template/badge.svg', agent_id: 'agt_tpl' });
    const { container } = renderView(fakeClient([[LOGO_V3, THEME, studioFile]]), { agents: [...AGENTS, templateMaker], artDirectionClient: fakeArtClient([LOGO_V3]) });
    await screen.findByTestId('collected-asset-asc_studio');

    const kinds = within(screen.getByTestId('assets-kind-select')).getAllByRole('option').map((o) => o.textContent);
    expect(kinds).toEqual(['Every kind', 'Image', 'Sound']);

    await screen.findByTestId('artifact-row-art_notes');
    expect(screen.queryByTestId('artifact-row-art_logo')).toBeNull();

    fireEvent.change(screen.getByTestId('assets-group-select'), { target: { value: 'way' } });
    expect(await screen.findByTestId('assets-group-Template')).toBeDefined();
    expect(within(screen.getByTestId('assets-group-Template')).getByTestId('collected-asset-asc_studio')).toBeDefined();

    const reference = await screen.findByTestId('collected-asset-reference-asc_logo3');
    expect(reference.className).toContain('bg-popover');
    expect(reference.className).not.toMatch(/bg-status-accent\/\d/);
    expect(screen.getByRole('option', { name: 'By flow' })).toBeDefined();
    assertCleanDesign(container);
  });
});

describe('AssetDetailModal preview/player, versions, candidates, used_by & Use as reference (MEDIA-05, 1440x900)', () => {
  it('opens Dialog with preview, tabular-nums measures, provenance, side-by-side versions & candidates, used_by links, Copy path, Download & Use as reference', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const onSelectTurn = vi.fn();
    const onOpenView = vi.fn();
    const onOpenCard = vi.fn();
    const artClient = fakeArtClient([BANNER]);

    const { container } = renderView(fakeClient([[LOGO_V3, BANNER]]), {
      artDirectionClient: artClient, onSelectTurn, onOpenView, onOpenCard,
    });

    fireEvent.click(await screen.findByTestId('collected-asset-asc_logo3'));
    const modal = await screen.findByTestId('asset-detail-modal');
    expect(modal.getAttribute('role')).toBe('dialog');
    expect(within(modal).getByTestId('asset-media-image').getAttribute('src')).toBe(`http://daemon/api/sessions/${SESSION}/assets/asc_logo3/content`);
    expect(within(modal).getByTestId('asset-detail-measures').className).toContain('tabular-nums');
    expect(within(modal).getByTestId('asset-detail-measures').textContent).toContain('1024 × 512');
    expect((await within(modal).findByTestId('asset-detail-made')).textContent).toBe("Its CLI's picture maker · a blue logo");
    expect(within(modal).getByTestId('asset-detail-folder').textContent).toBe('Changed in the folder since');

    // Side-by-side versions & candidates
    expect(within(modal).getByTestId('asset-version-compare')).toBeDefined();
    expect(within(modal).getByTestId('media-compare-side-by-side')).toBeDefined();
    expect(within(modal).getAllByTestId(/^asset-version-asc_/).map((el) => el.getAttribute('data-testid'))).toEqual(['asset-version-asc_logo2', 'asset-version-asc_logo1']);
    const candidates = within(modal).getByTestId('asset-detail-candidates');
    expect(within(candidates).getAllByTestId(/^asset-candidate-\d+$/)).toHaveLength(2);
    expect(within(within(candidates).getByTestId('asset-candidate-1')).getByText('Selected')).toBeDefined();

    // Copy path & Download
    fireEvent.click(within(modal).getByTestId('asset-copy-path-btn'));
    await waitFor(() => { expect(writeText).toHaveBeenCalledWith('assets/logo.png'); });
    expect(within(modal).getByTestId('asset-download-link').getAttribute('href')).toBe(`http://daemon/api/sessions/${SESSION}/assets/asc_logo3/content`);

    // Use as reference
    const refBtn = within(modal).getByTestId('asset-detail-use-as-reference');
    fireEvent.click(refBtn);
    await waitFor(() => {
      expect(artClient.useAssetAsReference).toHaveBeenCalledWith('prj_art', { hash: 'h_asc_logo3', name: 'logo.png' });
    });
    expect(artClient.uploadReference).not.toHaveBeenCalled();
    expect((await within(modal).findByTestId('asset-detail-reference-added')).textContent).toContain('reference picture');
    expect(refBtn.hasAttribute('disabled')).toBe(true);

    // used_by navigation links: card, turn, art_direction_reference
    fireEvent.click(within(modal).getByTestId('asset-used-by-card-crd_1'));
    expect(onOpenCard).toHaveBeenCalledWith('crd_1');
    expect(screen.queryByTestId('asset-detail-modal')).toBeNull();

    fireEvent.click(screen.getByTestId('collected-asset-asc_logo3'));
    const modal2 = await screen.findByTestId('asset-detail-modal');
    fireEvent.click(await within(modal2).findByTestId('asset-used-by-turn-trn_art'));
    expect(onSelectTurn).toHaveBeenCalledWith('trn_art');
    expect(onOpenView).toHaveBeenCalledWith('turn');

    fireEvent.click(screen.getByTestId('collected-asset-asc_logo3'));
    const modal3 = await screen.findByTestId('asset-detail-modal');
    fireEvent.click(await within(modal3).findByTestId('asset-used-by-art-direction-prj_art'));
    expect(useProjectStore.getState().activeProjectId).toBe('prj_art');
    expect(useProjectStore.getState().activeTab).toBe('art-direction');
    expect(useNavigationStore.getState().activeSessionId).toBeNull();
    assertCleanDesign(container);
  });

  it.each([
    { label: 'audio', item: THEME, viewerTestId: 'media-audio-player', notReported: true },
    { label: 'video', item: CLIP, viewerTestId: 'media-video-player', notReported: true },
    { label: 'scene', item: LEVEL, viewerTestId: 'asset-scene-open-tab', notReported: true },
    { label: 'SVG', item: MARK_SVG, viewerTestId: null, notReported: true },
    { label: 'code', item: SCRIPT, viewerTestId: null, notReported: true },
  ])('renders $label safely without iframe or Use as reference and shows "Not reported" when provenance is unset', async ({ item, viewerTestId, notReported }) => {
    const artClient = fakeArtClient();
    const { container } = renderView(fakeClient([[item]]), { artDirectionClient: artClient });
    fireEvent.click(await screen.findByTestId(`collected-asset-${item.id}`));
    const modal = await screen.findByTestId('asset-detail-modal');
    if (notReported) expect((await within(modal).findByTestId('asset-detail-made')).textContent).toBe('Not reported');
    if (viewerTestId !== null) expect(within(modal).getByTestId(viewerTestId)).toBeDefined();
    expect(within(modal).queryByTestId('asset-media-image')).toBeNull();
    expect(within(modal).queryByTestId('asset-detail-use-as-reference')).toBeNull();
    expect(within(modal).getByTestId('asset-copy-path-btn')).toBeDefined();
    expect(within(modal).getByTestId('asset-download-link').getAttribute('href')).toBe(`http://daemon/api/sessions/${SESSION}/assets/${item.id}/content`);
    assertCleanDesign(container);
  });

  it('hides Use as reference without project_id and surfaces a 422 too_many sentence inline', async () => {
    const artClientNoProject = fakeArtClient();
    renderView(fakeClient([[LOGO_V3]]), { session: baseSession({ project_id: null }), artDirectionClient: artClientNoProject });
    fireEvent.click(await screen.findByTestId('collected-asset-asc_logo3'));
    const noProjModal = await screen.findByTestId('asset-detail-modal');
    await within(noProjModal).findByTestId('asset-detail-made');
    expect(within(noProjModal).queryByTestId('asset-detail-use-as-reference')).toBeNull();
    expect(artClientNoProject.getArtDirection).not.toHaveBeenCalled();

    cleanup();
    const sentence = 'At most 6 reference pictures. Remove one first.';
    const artClientErr = fakeArtClient([], () =>
      Promise.reject(new Spec002ApiError(422, sentence, [{ field: 'references', code: 'too_many', message: sentence }])),
    );
    renderView(fakeClient([[LOGO_V3]]), { artDirectionClient: artClientErr });
    fireEvent.click(await screen.findByTestId('collected-asset-asc_logo3'));
    const modal = await screen.findByTestId('asset-detail-modal');
    const btn = await within(modal).findByTestId('asset-detail-use-as-reference');
    fireEvent.click(btn);
    const err = await within(modal).findByTestId('asset-detail-reference-error');
    expect(err.getAttribute('role')).toBe('alert');
    expect(err.textContent).toBe(sentence);
    expect(btn.hasAttribute('disabled')).toBe(false);
  });
});

describe('one document, one entry (browser check 9)', () => {
  it('lists a file recorded twice once, as the record that knows its type', () => {
    const plain = record('asc_doc1', 'Text', 'text/plain', { relative_path: 'jump-notes.md' });
    const md = record('asc_doc2', 'Text', 'text/markdown', { relative_path: 'docs/jump-notes.md', file: { ...plain.file, mime: 'text/markdown' } });
    const sameBytes = record('asc_doc3', 'Text', 'text/plain', { relative_path: 'other.md', file: { ...plain.file } });
    expect(oneRecordPerFile([plain, md, sameBytes]).map((r) => r.id)).toEqual(['asc_doc2', 'asc_doc3']);
  });
});
