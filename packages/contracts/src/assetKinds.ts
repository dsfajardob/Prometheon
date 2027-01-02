import type { AssetKind } from './bindings';

/** Every kind of kept file, in the order of the Rust enum (new names are added at the end). */
export const ASSET_KINDS: readonly AssetKind[] = [
  'Text',
  'Code',
  'Image',
  'Video',
  'Model3d',
  'Log',
  'Binary',
  'Audio',
  'Font',
  'Scene',
  'Data',
];

/**
 * The one reader of a kind in TypeScript: a name of {@link ASSET_KINDS}, and anything else
 * (a kind a newer daemon writes, or no string at all) as `Binary`, the same as the daemon.
 */
export function readAssetKind(value: unknown): AssetKind {
  return ASSET_KINDS.find((kind) => kind === value) ?? 'Binary';
}
