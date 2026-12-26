import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AssetCatalogRecord, AssetDetailResponse, AssetDiffPair, AssetHandle, CardDiffFile, LinkedFolder, OpenGate, ReviewComment,
} from '@prometheon/contracts';
import { createSpec003ApiClient, parseMediaCommentAnchor, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { DurableEventFrame, EventStreamClient, EventStreamListener } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { CardReviewPanel } from './CardReviewPanel';

const DESIGN_FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|\bdark:|transition-all/i;
const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
const urlOf = (input: RequestInfo | URL): string => (typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);
const readBody = (req?: RequestInit): Record<string, unknown> => {
  const parsed: unknown = JSON.parse(typeof req?.body === 'string' ? req.body : '{}');
  return typeof parsed === 'object' && parsed !== null && !Array.isArray(parsed) ? Object.fromEntries(Object.entries(parsed)) : {};
};
const strField = (rec: Record<string, unknown>, key: string, fb = ''): string => (typeof rec[key] === 'string' ? rec[key] : fb);
const numField = (rec: Record<string, unknown>, key: string): number => (typeof rec[key] === 'number' ? rec[key] : 0);
const rect200x100 = (): DOMRect => ({ left: 0, top: 0, width: 200, height: 100, right: 200, bottom: 100, x: 0, y: 0, toJSON: () => ({}) }) satisfies DOMRect;

const FOLDER: LinkedFolder = {
  id: 'fld_art', path: '/repo/art', label: 'Art', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, description: '', is_git_repo: true, link_status: 'Ready',
};
const mkHandle = (hash: string, kind: AssetHandle['kind'], mime: string, filename: string): AssetHandle => ({ hash, kind, mime, size_bytes: 2048, filename, producer_node: 'artist_1' });
const mkAsset = (id: string, relative_path: string, file: AssetHandle, extra: Partial<AssetCatalogRecord> = {}): AssetCatalogRecord => ({
  id, session_id: 'ses_m', card_id: 'crd_1', run_id: 'run_1', node_id: 'artist_1', iteration: 1, folder_id: 'fld_art',
  relative_path, file, made_by: { by: 'not_reported' }, version: 2, collected_at_utc_ms: 10, ...extra,
});
const mkDiffFile = (path: string, over: Partial<CardDiffFile> = {}): CardDiffFile => ({
  path, old_path: null, status: 'added', insertions: 0, deletions: 0, is_binary: true, is_image: false, is_large_or_generated: false, patch_hash: `h_${path}`, viewed: false, hunks: null, ...over,
});

const ASSETS: readonly AssetCatalogRecord[] = [
  mkAsset('asc_hero', 'assets/hero.png', mkHandle('h_hero_0', 'Image', 'image/png', 'hero.png'), { made_by: { by: 'try', try_id: 'try_1' }, measures: { width_px: 640, height_px: 360 } }),
  mkAsset('asc_svg', 'assets/icon.svg', mkHandle('h_svg', 'Image', 'image/svg+xml', 'icon.svg')),
  mkAsset('asc_aud', 'assets/theme.ogg', mkHandle('h_aud', 'Audio', 'audio/ogg', 'theme.ogg'), { measures: { duration_ms: 12_000 } }),
  mkAsset('asc_vid', 'assets/clip.mp4', mkHandle('h_vid', 'Video', 'video/mp4', 'clip.mp4'), { measures: { duration_ms: 8_000 } }),
  mkAsset('asc_scn', 'scenes/demo', mkHandle('h_scn', 'Scene', 'text/html', 'index.html')),
  mkAsset('asc_3d', 'models/crate.glb', mkHandle('h_3d', 'Model3d', 'model/gltf-binary', 'crate.glb')),
];
const DIFF_PAIRS: Readonly<Record<string, AssetDiffPair>> = {
  asc_hero: { change: 'modified', before: { asset_id: 'asc_hero_v1', relative_path: 'assets/hero.png', kind: 'Image', mime: 'image/png', size_bytes: 1800, version: 1, measures: { width_px: 640, height_px: 360 } }, after: { asset_id: 'asc_hero', relative_path: 'assets/hero.png', kind: 'Image', mime: 'image/png', size_bytes: 2048, version: 2, measures: { width_px: 640, height_px: 360 } } },
  asc_svg: { change: 'modified', before: { asset_id: 'asc_svg_v1', relative_path: 'assets/icon.svg', kind: 'Image', mime: 'image/svg+xml', size_bytes: 60, version: 1, svg_text: '<svg><circle r="4"/></svg>' }, after: { asset_id: 'asc_svg', relative_path: 'assets/icon.svg', kind: 'Image', mime: 'image/svg+xml', size_bytes: 64, version: 2, svg_text: '<svg><circle r="8"/></svg>' } },
  asc_aud: { change: 'added', after: { asset_id: 'asc_aud', relative_path: 'assets/theme.ogg', kind: 'Audio', mime: 'audio/ogg', size_bytes: 2048, version: 1, measures: { duration_ms: 12_000 } } },
  asc_vid: { change: 'modified', before: { commit_sha: 'base1', relative_path: 'assets/clip.mp4', kind: 'Video', mime: 'video/mp4', size_bytes: 4000, measures: { duration_ms: 8_000 } }, after: { asset_id: 'asc_vid', relative_path: 'assets/clip.mp4', kind: 'Video', mime: 'video/mp4', size_bytes: 4096, version: 2, measures: { duration_ms: 8_000 } } },
};
const DETAILS: Readonly<Record<string, AssetDetailResponse>> = {
  asc_hero: { asset: ASSETS[0]!, versions: [], in_project: 'same', made: { id: 'try_1', session_id: 'ses_m', card_id: 'crd_1', run_id: 'run_1', node_id: 'artist_1', invocation_id: 'inv_1', agent_id: 'agt_1', name: 'hero', try_number: 1, source: { from: 'picture', prompt: 'hero' }, started_at_utc_ms: 1, taken: { relative_path: 'assets/hero.png', taken_index: 0, at_utc_ms: 2, candidates: [mkHandle('h_hero_0', 'Image', 'image/png', 'hero_0.png'), mkHandle('h_hero_1', 'Image', 'image/png', 'hero_1.png')] } } },
  asc_scn: { asset: ASSETS[4]!, versions: [], in_project: 'same', scene: { entry: 'index.html', files: [{ path: 'index.html', hash: 'h_scn', mime: 'text/html', size_bytes: 512 }] } },
};
const DIFF = {
  base_sha: 'base1', head_sha: 'head1', since_last_review: false, from_saved_artifact: false, summary: { files: [], insertions: 0, deletions: 0 },
  files: [mkDiffFile('assets/hero.png', { status: 'modified', is_image: true }), mkDiffFile('assets/icon.svg', { status: 'modified', is_binary: false }), mkDiffFile('assets/theme.ogg'), mkDiffFile('assets/clip.mp4', { status: 'modified' }), mkDiffFile('scenes/demo/index.html', { is_binary: false }), mkDiffFile('models/crate.glb')],
};

function setup() {
  const card = makeCard({ id: 'crd_1', session_id: 'ses_m', code: 'C-1', column: 'HumanReview', folder_id: 'fld_art', branch_name: 'b/C-1' });
  const session = makeSession({ id: 'ses_m', project_id: 'prj_m', project_name: 'demo', status: 'NeedsYou', folder_bindings: [{ folder_id: 'fld_art', target_branch: 'main', session_branch: null }], turns: [makeTurn({ id: 'trn_rev', session_id: 'ses_m', title: 'Review', status: 'WaitingForYou' })], cards: [card] });
  const gate: OpenGate = { gate_id: 'gat_1', session_id: 'ses_m', kind: 'approve_card', version: 1, prompt: 'Review C-1', turn_id: 'trn_rev', card_id: 'crd_1', opened_at_utc_ms: 1 };
  let comments: ReviewComment[] = [];
  const created: Record<string, unknown>[] = [];
  const swaps: Record<string, unknown>[] = [];
  let seq = 0;

  vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL, req?: RequestInit): Promise<Response> => {
    const url = urlOf(input);
    const method = req?.method ?? 'GET';
    if (url.includes('/api/git/identity')) return Promise.resolve(json({ global: null, stale: false, read: true, commands: [], folders: [] }));
    if (url.includes('/reviews') || url.includes('/advice')) return Promise.resolve(json([]));
    if (url.endsWith('/api/attention')) return Promise.resolve(json({ items: [], notices: [], activity: [] }));
    if (url.includes('/select-candidate') && method === 'POST') {
      const body = readBody(req);
      const assetId = strField(body, 'asset_id');
      const idx = numField(body, 'candidate_index');
      swaps.push(body);
      const comment: ReviewComment = { id: `cmt_${String(++seq)}`, session_id: 'ses_m', card_id: 'crd_1', folder_id: 'fld_art', commit_sha: 'head1', path: 'assets/hero.png', side: 'New', start_line: 0, end_line: 0, line_text: '', body: `Select candidate #${String(idx + 1)}`, state: 'Open', anchor_status: 'Anchored', created_at_ms: seq, updated_at_ms: seq, asset_id: assetId, media_anchor: { kind: 'candidate_choice', try_id: 'try_1', candidate_index: idx } };
      comments = [...comments, comment];
      return Promise.resolve(json({ comment, swap: { comment_id: comment.id, session_id: 'ses_m', card_id: 'crd_1', asset_id: assetId, try_id: 'try_1', candidate_index: idx, created_at_ms: seq } }));
    }
    if (url.includes('/comments') && method === 'POST') {
      const body = readBody(req);
      created.push(body);
      const comment: ReviewComment = {
        id: `cmt_${String(++seq)}`, session_id: 'ses_m', card_id: 'crd_1', folder_id: strField(body, 'folder_id', 'fld_art'), commit_sha: strField(body, 'commit_sha', 'head1'),
        path: strField(body, 'path'), side: 'New', start_line: numField(body, 'start_line'), end_line: numField(body, 'end_line'), line_text: strField(body, 'line_text'), body: strField(body, 'body'),
        state: 'Draft', anchor_status: 'Anchored', created_at_ms: seq, updated_at_ms: seq,
        ...(typeof body['asset_id'] === 'string' ? { asset_id: body['asset_id'] } : {}),
        ...(body['media_anchor'] != null ? { media_anchor: parseMediaCommentAnchor(body['media_anchor']) } : {}),
      };
      comments = [...comments, comment];
      return Promise.resolve(json(comment, 201));
    }
    if (url.includes('/comments') && method === 'GET') return Promise.resolve(json(comments));
    if (url.includes('/decide') && method === 'POST') { comments = comments.map((c) => (c.state === 'Draft' ? { ...c, state: 'Open' } : c)); return Promise.resolve(json({}, 202)); }
    if (url.includes('/diff-pair')) { const id = /\/assets\/([^/]+)\/diff-pair/.exec(url)?.[1] ?? ''; return Promise.resolve(DIFF_PAIRS[id] !== undefined ? json(DIFF_PAIRS[id]) : json({}, 404)); }
    if (/\/assets\/([^/]+)$/.test(url)) { const id = /\/assets\/([^/]+)$/.exec(url)?.[1] ?? ''; return Promise.resolve(DETAILS[id] !== undefined ? json(DETAILS[id]) : json({}, 404)); }
    if (url.endsWith('/assets')) return Promise.resolve(json({ assets: ASSETS }));
    if (url.includes('/diff')) return Promise.resolve(json(DIFF));
    return Promise.resolve(json(session));
  }));

  const client = { ...createSpec003ApiClient('http://daemon'), connectSessionEvents: () => () => {} };
  useSessionStore.setState({ sessions: [session], gates: [gate], client });
  return { session, card, created, swaps };
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  localStorage.clear();
  useSessionStore.getState().reset();
  useProjectStore.setState({ projects: [{ id: 'prj_m', name: 'demo', description: '', root_path: '/repo/art', asset_output_subdir: 'a', linked_folders: [FOLDER], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1 }] });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useProjectStore.getState().reset(); });

describe('card gate media diff review (MEDIA-04C)', () => {
  it('renders image, SVG, audio, video, scene, and 3D assets via CardMediaDiffBlock at 1440x900 with DESIGN.md tokens only', async () => {
    const ctx = setup();
    const { container } = render(<CardReviewPanel session={ctx.session} card={ctx.card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded />);
    const hero = await screen.findByTestId('card-media-diff-assets/hero.png');
    expect(within(hero).getByTestId('media-compare-mode-slider')).toBeTruthy();
    expect(within(hero).getByTestId('media-pin-overlay-surface')).toBeTruthy();
    const svgBlock = screen.getByTestId('card-media-diff-assets/icon.svg');
    fireEvent.click(await within(svgBlock).findByTestId('media-compare-svg-toggle'));
    expect(within(svgBlock).getByTestId('media-compare-svg-diff').textContent).toContain('<svg><circle r="8"/></svg>');
    expect(within(screen.getByTestId('card-media-diff-assets/theme.ogg')).getByTestId('media-audio-player').getAttribute('src')).toBe('http://daemon/api/sessions/ses_m/assets/asc_aud/content');
    expect(within(screen.getByTestId('card-media-diff-assets/clip.mp4')).getByTestId('media-video-after').querySelector('video')?.getAttribute('src')).toBe('http://daemon/api/sessions/ses_m/assets/asc_vid/content');
    const sceneLink = await within(screen.getByTestId('card-media-diff-scenes/demo/index.html')).findByTestId('asset-scene-open-tab');
    expect(sceneLink.getAttribute('href')).toBe('http://daemon/api/sessions/ses_m/assets/asc_scn/scene/index.html');
    expect(sceneLink.getAttribute('target')).toBe('_blank');
    expect(within(screen.getByTestId('card-media-diff-models/crate.glb')).getByTestId('asset-download-link').getAttribute('download')).toBe('crate.glb');
    expect(container.querySelector('iframe, object, embed, svg:not(.lucide)')).toBeNull();
    expect(Array.from(container.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/)).filter((c) => DESIGN_FORBIDDEN.test(c))).toEqual([]);
  });

  it('pins Draft point, box, and timestamp comments and promotes them on CardReviewPanel Send back', async () => {
    const ctx = setup();
    render(<CardReviewPanel session={ctx.session} card={ctx.card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded />);
    const hero = await screen.findByTestId('card-media-diff-assets/hero.png');
    const surface = within(hero).getByTestId('media-pin-overlay-surface');
    vi.spyOn(surface, 'getBoundingClientRect').mockImplementation(rect200x100);

    const pinAndSubmit = (trigger: () => void, scope: HTMLElement, body: string): void => {
      trigger();
      fireEvent.change(within(scope).getByRole('textbox'), { target: { value: body } });
      fireEvent.click(within(scope).getByRole('button', { name: 'Comment' }));
    };
    pinAndSubmit(() => { fireEvent.pointerDown(surface, { button: 0, clientX: 50, clientY: 50, pointerId: 1 }); fireEvent.pointerUp(surface, { clientX: 50, clientY: 50, pointerId: 1 }); }, hero, 'Brighten emblem');
    await waitFor(() => { expect(screen.getByTestId('media-pin-cmt_1')).toBeTruthy(); });
    expect(screen.getByTestId('comment-state-cmt_1').textContent).toBe('Draft');
    // A plain chip; the figures stay in its title.
    expect(screen.getByTestId('comment-media-anchor-cmt_1').textContent).toBe('Point');
    expect(screen.getByTestId('comment-media-anchor-cmt_1').getAttribute('title')).toContain('point (0.25, 0.5');

    pinAndSubmit(() => { fireEvent.pointerDown(surface, { button: 0, clientX: 20, clientY: 20, pointerId: 2 }); fireEvent.pointerMove(surface, { clientX: 100, clientY: 70, pointerId: 2 }); fireEvent.pointerUp(surface, { clientX: 100, clientY: 70, pointerId: 2 }); }, hero, 'Crop top margin');
    await waitFor(() => { expect(screen.getByTestId('media-pin-cmt_2')).toBeTruthy(); });
    expect(screen.getByTestId('comment-media-anchor-cmt_2').textContent).toBe('Box');
    expect(screen.getByTestId('comment-media-anchor-cmt_2').getAttribute('title')).toContain('box (0.1, 0.2, 0.4x0.5');

    const audioBlock = screen.getByTestId('card-media-diff-assets/theme.ogg');
    const audio = within(audioBlock).getByTestId('media-audio-player');
    Object.defineProperty(audio, 'currentTime', { value: 3.25, configurable: true });
    fireEvent.timeUpdate(audio);
    pinAndSubmit(() => { fireEvent.click(within(audioBlock).getByTestId('media-pin-timestamp-btn')); }, audioBlock, 'Trim click here');
    await waitFor(() => { expect(screen.getByTestId('comment-media-anchor-cmt_3').textContent).toBe('0:03'); });
    expect(screen.getByTestId('comment-media-anchor-cmt_3').getAttribute('title')).toContain('timestamp 00:03.250');
    expect(ctx.created.map((c) => parseMediaCommentAnchor(c['media_anchor']).kind)).toEqual(['image_point', 'image_box', 'media_timestamp']);

    await waitFor(() => { expect(screen.getByTestId('card-review-send-back').textContent).toContain('3 drafts'); });
    fireEvent.click(screen.getByTestId('card-review-send-back'));
    fireEvent.click(screen.getByTestId('card-review-send-back-submit'));
    await waitFor(() => { expect(['cmt_1', 'cmt_2', 'cmt_3'].map((id) => screen.getByTestId(`comment-state-${id}`).textContent)).toEqual(['Open', 'Open', 'Open']); });
  });

  it('asks once in words, then invokes selectCandidate when choosing an alternate candidate', async () => {
    const ctx = setup();
    const listeners: EventStreamListener[] = [];
    const stream: EventStreamClient = {
      openSessionStream: (sessionId, listener) => { listeners.push(listener); return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: vi.fn() }; },
      follow: vi.fn(), unfollow: vi.fn(), subscribeGlobal: () => () => {}, subscribeInvocation: () => () => {},
      getSessionLastSeq: () => 0, getGlobalLastSeq: () => 0, closeAll: vi.fn(),
    };
    useSessionStore.getState().setEventStreamClient(stream);
    render(<CardReviewPanel session={ctx.session} card={ctx.card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded />);
    fireEvent.click(await screen.findByTestId('media-candidate-1'));
    const confirm = await screen.findByTestId('media-candidate-confirm');
    expect(confirm.textContent).toContain('Use candidate 2?');
    expect(confirm.textContent).toContain('No agent runs again');
    fireEvent.click(within(confirm).getByTestId('media-candidate-confirm-cancel'));
    expect(screen.queryByTestId('media-candidate-confirm')).toBeNull();
    expect(ctx.swaps).toEqual([]);

    fireEvent.click(screen.getByTestId('media-candidate-1'));
    fireEvent.click(within(await screen.findByTestId('media-candidate-confirm')).getByTestId('media-candidate-confirm-use'));
    await waitFor(() => { expect(ctx.swaps).toEqual([{ asset_id: 'asc_hero', candidate_index: 1 }]); });
    const chip = await screen.findByTestId('comment-media-anchor-cmt_1');
    expect(chip.textContent).toBe('Candidate 2');
    expect(chip.getAttribute('title')).not.toContain('try');

    // The swap lands when the card keeps the picked file: the open drawer reads its assets and diff again.
    const reads = (): number => vi.mocked(fetch).mock.calls.filter(([input]) => urlOf(input).endsWith('/assets')).length;
    const before = reads();
    const kept = (cardId: string): DurableEventFrame => ({
      seq: 9, ts_utc_ms: 9, session_id: 'ses_m', run_id: null, turn_id: null, card_id: cardId, node_id: 'artist_1', invocation_id: null,
      top_session_id: null, session_path: null, stream: 'session', eventType: 'assets_collected', event: { type: 'assets_collected' },
    });
    act(() => { for (const l of listeners) l.onEvent?.(kept('crd_other')); });
    expect(reads()).toBe(before);
    act(() => { for (const l of listeners) l.onEvent?.(kept('crd_1')); });
    await waitFor(() => { expect(reads()).toBe(before + 1); });
  });
});
