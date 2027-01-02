import { describe, expect, it } from 'vitest';
import type { AssetCatalogRecord, AssetSource, AssetTry } from './bindings';
import type { ComparedAsset } from './assetComparison';
import { alignComparedSessionAssets, compareAsset, latestAssetVersions } from './assetComparison';

function rec(id: string, relative_path: string, over: Partial<AssetCatalogRecord> = {}): AssetCatalogRecord {
  return {
    id, session_id: 'ses_a', run_id: 'run_1', node_id: 'maker', iteration: 1, relative_path,
    file: { hash: `h_${id}`, kind: 'Image', mime: 'image/png', size_bytes: 10, filename: relative_path.split('/').pop() ?? id, producer_node: 'maker' },
    made_by: { by: 'try', try_id: `try_${id}` }, version: 1, collected_at_utc_ms: 100, ...over,
  };
}

function made(name: string, source: AssetSource, started: number, takenAt: number | null): AssetTry {
  return {
    id: `try_${name}`, run_id: 'run_1', node_id: 'maker', invocation_id: 'inv_1', agent_id: 'agt_maker', name, try_number: 1, source,
    started_at_utc_ms: started,
    ...(takenAt !== null ? { taken: { relative_path: 'x', candidates: [], taken_index: 0, at_utc_ms: takenAt } } : {}),
  };
}

const TEMPLATE: AssetSource = { from: 'template', template_id: 'badge', values: {} };
const PICTURE: AssetSource = { from: 'picture', prompt: 'a hero' };
const RUN = { duration_ms: 9_000, input_tokens: 1_200, output_tokens: 300, cost_usd: 0.05 };

const at = (id: string, path: string, way: AssetSource | null, over: Partial<AssetCatalogRecord> = {}): ComparedAsset =>
  compareAsset(rec(id, path, over), way !== null ? made('hero', way, 0, 1) : null, null);

describe('compareAsset', () => {
  it.each<[string, AssetTry | null, typeof RUN | null, Partial<ComparedAsset>]>([
    ['try timing wins over the run', made('hero', PICTURE, 1_000, 4_000), RUN, { way: 'picture', name: 'hero', duration_ms: 3_000, tokens: 1_500, cost_usd: 0.05 }],
    ['an untaken try falls back to the run', made('hero', TEMPLATE, 1_000, null), RUN, { way: 'template', duration_ms: 9_000 }],
    ['nothing reported', null, null, { way: null, name: 'hero.png', duration_ms: null, tokens: null, cost_usd: null }],
  ])('%s', (_name, try_, run, want) => {
    expect(compareAsset(rec('a', 'art/hero.png'), try_, run)).toMatchObject(want);
  });
});

describe('alignComparedSessionAssets', () => {
  it.each<[string, ComparedAsset[], ComparedAsset[], [string, string | null, string | null][]]>([
    ['pairs by path, name and way; unpaired keep a null side', [
      at('l_hero', 'art/hero.png', PICTURE), at('l_logo', 'art/logo.png', TEMPLATE),
    ], [
      at('r_logo', 'art/logo.png', TEMPLATE), at('r_crate', 'art/crate.png', TEMPLATE),
    ], [['art/crate.png', null, 'r_crate'], ['art/hero.png', 'l_hero', null], ['art/logo.png', 'l_logo', 'r_logo']]],
    ['another way is another place', [at('l_hero', 'art/hero.png', PICTURE)], [at('r_hero', 'art/hero.png', TEMPLATE)],
      [['art/hero.png', 'l_hero', null], ['art/hero.png', null, 'r_hero']]],
    ['the newest content of a place is kept, whatever the order', [
      at('l_v2', 'art/hero.png', PICTURE, { version: 2 }), at('l_v3', 'art/hero.png', PICTURE, { version: 3 }), at('l_v1', 'art/hero.png', PICTURE),
    ], [at('r_b', 'art/hero.png', PICTURE, { collected_at_utc_ms: 5 }), at('r_a', 'art/hero.png', PICTURE, { collected_at_utc_ms: 5 })],
      [['art/hero.png', 'l_v3', 'r_b']]],
  ])('%s', (_name, left, right, want) => {
    const rows = (l: ComparedAsset[], r: ComparedAsset[]): [string, string | null, string | null][] =>
      alignComparedSessionAssets(l, r).map((p) => [p.relative_path, p.left?.record.id ?? null, p.right?.record.id ?? null]);
    expect(rows(left, right)).toEqual(want);
    expect(rows(left.toReversed(), right.toReversed())).toEqual(want);
  });
});

describe('latestAssetVersions', () => {
  it('keeps the newest version of each session, folder and path', () => {
    const kept = latestAssetVersions([
      rec('v1', 'art/Hero.png'), rec('v2', 'art/hero.png', { version: 2 }), rec('other', 'art/hero.png', { folder_id: 'site' }),
    ]);
    expect(kept.map((r) => r.id)).toEqual(['v2', 'other']);
  });
});
