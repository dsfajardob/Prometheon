import type { AgentProfile, AssetCatalogRecord, AssetSource, AssetTry, AssetWay, InvocationRecord } from './bindings';

/** What the run that made an asset spent, as its invocation record holds it. */
export type ComparedRunFigures = Pick<InvocationRecord, 'duration_ms' | 'input_tokens' | 'output_tokens' | 'cost_usd'>;

/** One collected asset of one side of a comparison: how it was made and what making it took. */
export interface ComparedAsset {
  readonly record: AssetCatalogRecord;
  /** How it was made: its try's way, else its agent's only way; null when neither says. */
  readonly way: AssetWay | null;
  /** The name its try gave it; the file name when no try reported one. */
  readonly name: string;
  /** How long making it took: its try, else the whole run; null when neither is known. */
  readonly duration_ms: number | null;
  /** The tokens of the run that made it (a run may make more than one asset); null when unknown. */
  readonly tokens: number | null;
  readonly cost_usd: number | null;
}

/** One place of the comparison: the same `(relative_path, name, way)` in either session or both. */
export interface ComparedAssetPair {
  readonly key: string;
  readonly relative_path: string;
  readonly name: string;
  readonly way: AssetWay | null;
  readonly left: ComparedAsset | null;
  readonly right: ComparedAsset | null;
}

/** The newest content of each session, folder and path: the catalog lists every version as a row. */
export function latestAssetVersions(records: readonly AssetCatalogRecord[]): AssetCatalogRecord[] {
  const byPlace = new Map<string, AssetCatalogRecord>();
  for (const record of records) {
    const key = `${record.session_id ?? ''}\u0000${record.folder_id ?? ''}\u0000${record.relative_path.toLowerCase()}`;
    const known = byPlace.get(key);
    if (known === undefined || record.version > known.version) byPlace.set(key, record);
  }
  return [...byPlace.values()];
}

/** A source names its way: the two lists are kept alike by this signature. */
function wayOf(source: AssetSource): AssetWay {
  return source.from;
}

/**
 * The one way an asset worker makes files when its agent allows only one (each studio maker
 * does): a file it wrote without the asset tools was still made that way. `null` for any other
 * agent.
 */
export function soleAgentWay(agent: AgentProfile | undefined): AssetWay | null {
  if (agent === undefined || agent.runtime.runtime_kind !== 'cli_harness') return null;
  const ways = agent.runtime.asset_worker?.ways ?? [];
  return ways.length === 1 ? (ways[0] ?? null) : null;
}

/**
 * One asset with what its try (`made`) and its run (`run`) say; either may be unknown. With no
 * try, `agentWay` (the [`soleAgentWay`] of the agent that made it) names its way.
 */
export function compareAsset(
  record: AssetCatalogRecord,
  made: AssetTry | null,
  run: ComparedRunFigures | null,
  agentWay: AssetWay | null = null,
): ComparedAsset {
  const taken = made?.taken;
  const tryMs = made !== null && taken != null ? taken.at_utc_ms - made.started_at_utc_ms : null;
  return {
    record,
    way: made !== null ? wayOf(made.source) : agentWay,
    name: made !== null && made.name.length > 0 ? made.name : record.file.filename,
    duration_ms: tryMs !== null && tryMs >= 0 ? tryMs : (run?.duration_ms ?? null),
    tokens: run !== null ? run.input_tokens + run.output_tokens : null,
    cost_usd: run?.cost_usd ?? null,
  };
}

function pairKey(asset: ComparedAsset): string {
  return `${asset.record.relative_path}\u0000${asset.name}\u0000${asset.way ?? ''}`;
}

/** The later content wins: higher version, then later kept, then the larger id, so ties never depend on order. */
function isNewer(a: AssetCatalogRecord, b: AssetCatalogRecord): boolean {
  if (a.version !== b.version) return a.version > b.version;
  if (a.collected_at_utc_ms !== b.collected_at_utc_ms) return a.collected_at_utc_ms > b.collected_at_utc_ms;
  return a.id > b.id;
}

function newestByKey(side: readonly ComparedAsset[]): Map<string, ComparedAsset> {
  const byKey = new Map<string, ComparedAsset>();
  for (const asset of side) {
    const key = pairKey(asset);
    const known = byKey.get(key);
    if (known === undefined || isNewer(asset.record, known.record)) byKey.set(key, asset);
  }
  return byKey;
}

/**
 * The collected assets of two sessions of one flow, paired by `(relative_path, name, way)`: one
 * row per place, the newest content of each side in it, in path, name and way order whatever
 * order the lists came in. A place one session has and the other has not keeps a null side.
 */
export function alignComparedSessionAssets(
  left: readonly ComparedAsset[],
  right: readonly ComparedAsset[],
): ComparedAssetPair[] {
  const leftByKey = newestByKey(left);
  const rightByKey = newestByKey(right);
  const keys = [...new Set([...leftByKey.keys(), ...rightByKey.keys()])].toSorted((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  return keys.flatMap((key): ComparedAssetPair[] => {
    const l = leftByKey.get(key) ?? null;
    const r = rightByKey.get(key) ?? null;
    const shown = l ?? r;
    if (shown === null) return [];
    return [{ key, relative_path: shown.record.relative_path, name: shown.name, way: shown.way, left: l, right: r }];
  });
}
