import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AssetCatalogRecord, AssetDetailResponse, AssetSource, AssetTry, ComparedRunFigures } from '@prometheon/contracts';
import { useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { AssetCatalogApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { AssetComparisonStrip } from './AssetComparisonStrip';
import { AssetsView } from './AssetsView';

const DESIGN_FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|\bdark:|transition-all/i;

function assertCleanDesign(container: HTMLElement): void {
  expect([window.innerWidth, window.innerHeight]).toEqual([1440, 900]);
  // No file is drawn inline; the one svg allowed is the shared select's chevron, hidden from
  // screen readers.
  expect(container.querySelector('iframe, object, embed, svg:not([aria-hidden="true"])')).toBeNull();
  const bad = Array.from(container.querySelectorAll('[class]'))
    .flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/))
    .filter((cls) => DESIGN_FORBIDDEN.test(cls));
  expect(bad).toEqual([]);
}

function rec(id: string, session_id: string, relative_path: string, mime: string, over: Partial<AssetCatalogRecord> = {}): AssetCatalogRecord {
  return {
    id, session_id, run_id: 'run_1', node_id: 'maker', iteration: 1, relative_path, invocation_id: `inv_${session_id}`,
    file: { hash: `h_${id}`, kind: mime.startsWith('model/') ? 'Model3d' : 'Image', mime, size_bytes: 2_048, filename: relative_path.split('/').pop() ?? id, producer_node: 'maker' },
    made_by: { by: 'try', try_id: `try_${id}` }, version: 1, collected_at_utc_ms: 1, ...over,
  };
}

function made(id: string, name: string, source: AssetSource, takenAt: number): AssetTry {
  return {
    id: `try_${id}`, run_id: 'run_1', node_id: 'maker', invocation_id: 'inv', agent_id: 'agt_maker', name, try_number: 1, source,
    started_at_utc_ms: 0, taken: { relative_path: 'x', candidates: [], taken_index: 0, at_utc_ms: takenAt },
  };
}

const PICTURE: AssetSource = { from: 'picture', prompt: 'a hero' };
const HERO_L = rec('asc_hero_l', 'ses_a', 'art/hero.png', 'image/png', { measures: { width_px: 1024, height_px: 512 } });
const CRATE_L = rec('asc_crate_l', 'ses_a', 'art/crate.glb', 'model/gltf-binary', { made_by: { by: 'not_reported' } });
const HERO_R = rec('asc_hero_r', 'ses_b', 'art/hero.png', 'image/png');
const MARK_R = rec('asc_mark_r', 'ses_b', 'art/mark.svg', 'image/svg+xml');
const TRIES: Readonly<Record<string, AssetTry>> = {
  asc_hero_l: made('hl', 'hero', PICTURE, 42_000),
  asc_hero_r: made('hr', 'hero', PICTURE, 30_000),
  asc_mark_r: made('mr', 'mark', { from: 'template', template_id: 'badge', values: {} }, 1_000),
};
const RUNS: Readonly<Record<string, ComparedRunFigures>> = {
  inv_ses_a: { duration_ms: 60_000, input_tokens: 10_000, output_tokens: 2_345, cost_usd: 0.12 },
  inv_ses_b: { duration_ms: 50_000, input_tokens: 900, output_tokens: 100 },
};

function fakeClient(): AssetCatalogApiClient {
  const bySession: Readonly<Record<string, readonly AssetCatalogRecord[]>> = { ses_a: [HERO_L, CRATE_L], ses_b: [MARK_R, HERO_R] };
  return {
    listSessionAssets: vi.fn<AssetCatalogApiClient['listSessionAssets']>((sid) => Promise.resolve({ assets: [...(bySession[sid] ?? [])] })),
    getSessionAsset: (_sid, aid) => {
      const asset = [HERO_L, CRATE_L, HERO_R, MARK_R].find((r) => r.id === aid);
      if (asset === undefined) return Promise.reject(new Error('gone'));
      const detail: AssetDetailResponse = { asset, versions: [], in_project: 'same', made: TRIES[aid] ?? null };
      return Promise.resolve(detail);
    },
    assetContentUrl: (sid, aid) => `http://daemon/api/sessions/${sid}/assets/${aid}/content`,
  };
}

const blobUrl = (hash: string): string => `http://daemon/api/assets/${hash}`;

beforeEach(() => {
  useSessionStore.getState().reset();
  useProjectStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
});
afterEach(cleanup);

describe('AssetComparisonStrip (STUDIO-03B, 1440x900)', () => {
  it('shows paired and unpaired assets side by side with way, measures, time, tokens and cost', async () => {
    const client = fakeClient();
    const loadInvocation = vi.fn((id: string) => {
      const run = RUNS[id];
      return run === undefined ? Promise.reject(new Error('gone')) : Promise.resolve(run);
    });
    const { container } = render(
      <AssetComparisonStrip left={{ id: 'ses_a', title: 'Monday' }} right={{ id: 'ses_b', title: 'Tuesday' }}
        client={client} loadInvocation={loadInvocation} blobUrl={blobUrl} />,
    );
    const hero = await screen.findByTestId('asset-pair-1');
    expect(client.listSessionAssets).toHaveBeenCalledWith('ses_a', { tree: true });
    expect(client.listSessionAssets).toHaveBeenCalledWith('ses_b', { tree: true });
    expect(loadInvocation.mock.calls.map(([id]) => id).toSorted()).toEqual(['inv_ses_a', 'inv_ses_b']);
    expect(screen.getByTestId('asset-comparison-counts').textContent).toBe('1 in both · 1 only in Monday · 1 only in Tuesday');

    // art/crate.glb (here only), art/hero.png (both), art/mark.svg (there only)
    expect(hero.getAttribute('data-paired')).toBe('true');
    expect(screen.getByTestId('asset-pair-1-left-way').textContent).toBe("Its CLI's picture maker");
    const figures = screen.getByTestId('asset-pair-1-left-figures');
    expect(figures.textContent).toBe('2.0 KB · 1024 × 512 · Made in 42 s · 12.3k tokens · $0.12');
    expect(figures.className).toContain('tabular-nums');
    expect(screen.getByTestId('asset-pair-1-right-figures').textContent).toBe('2.0 KB · Made in 30 s · 1k tokens');
    expect(within(hero).getAllByRole('img').map((img) => img.getAttribute('src'))).toEqual([
      'http://daemon/api/sessions/ses_a/assets/asc_hero_l/content',
      'http://daemon/api/sessions/ses_b/assets/asc_hero_r/content',
    ]);

    expect(screen.getByTestId('asset-pair-0').getAttribute('data-paired')).toBe('false');
    expect(screen.getByTestId('asset-pair-0-right').textContent).toBe('Not in this session');
    expect(screen.getByTestId('asset-pair-0-left-way').textContent).toBe('Way not reported');
    const download = screen.getByTestId('asset-pair-0-left-download');
    expect([download.getAttribute('href'), download.getAttribute('download')]).toEqual(['http://daemon/api/sessions/ses_a/assets/asc_crate_l/content', 'crate.glb']);
    expect(screen.getByTestId('asset-pair-2-left').textContent).toBe('Not in this session');
    expect(screen.getByTestId('asset-pair-2-right-way').textContent).toBe('Template');
    expect(within(screen.getByTestId('asset-pair-2-right')).queryByRole('img')).toBeNull();
    expect(screen.getByTestId('asset-pair-2-right-download')).toBeDefined();
    assertCleanDesign(container);
  });
});

describe('AssetsView "Compare with another session" (STUDIO-03B)', () => {
  it('offers only sessions of the same flow and swaps the wall for the strip', async () => {
    const here = makeSession({ id: 'ses_a', title: 'Monday', flow_id: 'flw_art', created_at_utc_ms: 3 });
    const other = makeSession({ id: 'ses_b', title: 'Tuesday', flow_id: 'flw_art', created_at_utc_ms: 2 });
    useSessionStore.setState({ sessions: [here, other, makeSession({ id: 'ses_c', title: 'Elsewhere', flow_id: 'flw_code' })] });
    const { container } = render(
      <AssetsView session={here} agents={[]} flows={[]} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenView={vi.fn()}
        visibleViewIds={['assets']} onAddTurn={vi.fn()} catalogClient={fakeClient()} />,
    );
    await screen.findByTestId('collected-asset-asc_hero_l');
    const select = screen.getByRole('combobox', { name: 'Compare with another session' });
    expect(within(select).getAllByRole('option').map((o) => o.textContent)).toEqual(['Compare with another session', 'Tuesday']);

    fireEvent.change(select, { target: { value: 'ses_b' } });
    expect(await screen.findByTestId('asset-pair-1')).toBeDefined();
    expect(screen.queryByTestId('assets-tile-wall')).toBeNull();
    expect(screen.queryByTestId('assets-group-select')).toBeNull();
    expect(screen.getByTestId('asset-comparison-strip').querySelector('svg')).toBeNull();
    assertCleanDesign(container);

    fireEvent.change(select, { target: { value: '' } });
    expect(screen.queryByTestId('asset-comparison-strip')).toBeNull();
    expect(screen.getByTestId('assets-tile-wall')).toBeDefined();
  });

  it('offers nothing when no other session ran the same flow', async () => {
    const here = makeSession({ id: 'ses_a', title: 'Monday', flow_id: 'flw_art' });
    useSessionStore.setState({ sessions: [here, makeSession({ id: 'ses_c', flow_id: 'flw_code' })] });
    render(
      <AssetsView session={here} agents={[]} flows={[]} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenView={vi.fn()}
        visibleViewIds={['assets']} onAddTurn={vi.fn()} catalogClient={fakeClient()} />,
    );
    await screen.findByTestId('collected-asset-asc_hero_l');
    expect(screen.queryByTestId('assets-compare-select')).toBeNull();
  });
});
