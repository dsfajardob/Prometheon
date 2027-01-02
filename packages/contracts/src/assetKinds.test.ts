import { describe, expect, it } from 'vitest';
import { ASSET_KINDS, readAssetKind } from './assetKinds';

describe('readAssetKind', () => {
  it('lists the eleven kinds in the order of the Rust enum', () => {
    expect(ASSET_KINDS).toEqual([
      'Text', 'Code', 'Image', 'Video', 'Model3d', 'Log', 'Binary', 'Audio', 'Font', 'Scene', 'Data',
    ]);
  });

  it.each<{ readonly raw: unknown; readonly kind: string }>([
    ...ASSET_KINDS.map((kind) => ({ raw: kind, kind })),
    { raw: 'Hologram', kind: 'Binary' },
    { raw: 'image', kind: 'Binary' },
    { raw: '', kind: 'Binary' },
    { raw: 3, kind: 'Binary' },
    { raw: null, kind: 'Binary' },
    { raw: undefined, kind: 'Binary' },
  ])('reads $raw as $kind', ({ raw, kind }) => {
    expect(readAssetKind(raw)).toBe(kind);
  });
});
