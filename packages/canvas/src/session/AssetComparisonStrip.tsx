import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  AssetTry,
  AssetWay,
  Blake3Hash,
  ComparedAsset,
  ComparedAssetPair,
  ComparedRunFigures,
  SessionId,
} from '@prometheon/contracts';
import { alignComparedSessionAssets, compareAsset, isPassiveRasterImageMime, latestAssetVersions, soleAgentWay } from '@prometheon/contracts';
import { useAgentRosterStore } from '@prometheon/domain';
import type { AssetCatalogApiClient } from '@prometheon/domain';
import { Badge, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import {
  formatAssetKindLabel,
  formatAssetMeasures,
  formatAssetWay,
  formatByteSize,
  formatDurationCompact,
  formatTokensCompact,
  formatUsd,
} from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface ComparedSessionRef {
  readonly id: SessionId;
  readonly title: string;
}

export interface AssetComparisonStripProps {
  /** Two sessions of one flow; each side reads its whole tree (child sessions included). */
  readonly left: ComparedSessionRef;
  readonly right: ComparedSessionRef;
  readonly client: AssetCatalogApiClient;
  /** Reads the run that made an asset (`GET /api/invocations/{id}`); without it no tokens or cost show. */
  readonly loadInvocation?: ((invocationId: string) => Promise<ComparedRunFigures>) | undefined;
  /** Where a kept blob is served, for the preview picture of a file that cannot be shown itself. */
  readonly blobUrl: (hash: Blake3Hash) => string;
  /** The agents, to name the way of a file no try reported; by default the roster's. */
  readonly agents?: readonly AgentProfile[] | undefined;
}

type AgentWays = ReadonlyMap<string, AssetWay>;

async function readSide(
  client: AssetCatalogApiClient,
  sessionId: SessionId,
  loadInvocation: AssetComparisonStripProps['loadInvocation'],
  agentWays: AgentWays,
): Promise<ComparedAsset[]> {
  const page = await client.listSessionAssets(sessionId, { tree: true });
  // One read per run: a run that made several assets is asked once.
  const runs = new Map<string, Promise<ComparedRunFigures | null>>();
  const runOf = (invocationId: string | null | undefined): Promise<ComparedRunFigures | null> => {
    if (invocationId == null || loadInvocation === undefined) return Promise.resolve(null);
    const known = runs.get(invocationId);
    if (known !== undefined) return known;
    const read = loadInvocation(invocationId).catch(() => null);
    runs.set(invocationId, read);
    return read;
  };
  return Promise.all(latestAssetVersions(page.assets).map(async (record) => {
    const madeRead: Promise<AssetTry | null> = record.made_by.by === 'try'
      ? client.getSessionAsset(sessionId, record.id).then((detail) => detail.made ?? null, () => null)
      : Promise.resolve(null);
    const [made, run] = await Promise.all([madeRead, runOf(record.invocation_id)]);
    return compareAsset(record, made, run, record.agent_id != null ? (agentWays.get(record.agent_id) ?? null) : null);
  }));
}

type StripState =
  | { readonly key: string; readonly kind: 'loaded'; readonly pairs: readonly ComparedAssetPair[] }
  | { readonly key: string; readonly kind: 'error' };

/** How it was made and what it took, in one line of figures. */
function figuresOf(asset: ComparedAsset): string {
  const { record } = asset;
  return [
    formatByteSize(record.file.size_bytes),
    formatAssetMeasures(record.measures),
    asset.duration_ms !== null ? tr('assetCompare.madeIn', { duration: formatDurationCompact(asset.duration_ms) }) : null,
    asset.tokens !== null ? tr('output.tokens', { n: formatTokensCompact(asset.tokens) }) : null,
    asset.cost_usd != null ? formatUsd(asset.cost_usd) : null,
  ].filter((piece): piece is string => piece !== null).join(' · ');
}

function SideCell(props: {
  readonly asset: ComparedAsset | null;
  readonly sessionId: SessionId;
  readonly testId: string;
  readonly client: AssetCatalogApiClient;
  readonly blobUrl: (hash: Blake3Hash) => string;
}): ReactElement {
  const { asset, sessionId, testId, client } = props;
  if (asset === null) {
    return (
      <div data-testid={testId} className="flex min-h-24 items-center justify-center rounded-lg border border-dashed border-border text-xs text-muted-foreground">
        {tr('assetCompare.notHere')}
      </div>
    );
  }
  const { record } = asset;
  const contentUrl = client.assetContentUrl(sessionId, record.id);
  const thumb = isPassiveRasterImageMime(record.file.mime)
    ? contentUrl
    : record.preview_file != null && isPassiveRasterImageMime(record.preview_file.mime)
      ? props.blobUrl(record.preview_file.hash)
      : null;
  return (
    <div {...part('card')} data-testid={testId} className="flex min-h-24 gap-3 rounded-lg border border-border bg-card p-2.5 text-xs shadow-card">
      <div {...part('well')} className="flex size-20 shrink-0 flex-col items-center justify-center gap-1.5 overflow-hidden rounded-md bg-muted/60 text-muted-foreground">
        {thumb !== null ? (
          <img src={thumb} alt={record.relative_path} loading="lazy" className="h-full w-full object-cover" />
        ) : (
          <>
            <span className="text-2xs">{formatAssetKindLabel(record.file.kind)}</span>
            <a {...part('link')} href={contentUrl} download={record.file.filename} data-testid={`${testId}-download`}>
              <Badge>{tr('handover.download')}</Badge>
            </a>
          </>
        )}
      </div>
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <span className="truncate font-mono font-medium text-card-foreground" title={record.relative_path}>{record.relative_path}</span>
        <span data-testid={`${testId}-way`} className="text-muted-foreground">
          {asset.way !== null ? formatAssetWay(asset.way) : tr('assetCompare.noWay')}
        </span>
        <span data-testid={`${testId}-figures`} className="text-2xs tabular-nums text-muted-foreground" title={tr('assetCompare.figuresHint')}>
          {figuresOf(asset)}
        </span>
      </div>
    </div>
  );
}

/** The collected assets of two sessions of one flow side by side, each place on one row. */
export function AssetComparisonStrip(props: AssetComparisonStripProps): ReactElement {
  const { left, right, client, loadInvocation, blobUrl } = props;
  useI18n();
  const rosterAgents = useAgentRosterStore((s) => s.agents);
  const agents = props.agents ?? rosterAgents;
  const agentWays = useMemo<AgentWays>(() => new Map(agents.flatMap((agent): [string, AssetWay][] => {
    const sole = soleAgentWay(agent);
    return sole !== null ? [[agent.id, sole]] : [];
  })), [agents]);
  const key = `${left.id}\u0000${right.id}`;
  const [state, setState] = useState<StripState | null>(null);

  useEffect(() => {
    let live = true;
    Promise.all([readSide(client, left.id, loadInvocation, agentWays), readSide(client, right.id, loadInvocation, agentWays)]).then(
      ([l, r]) => { if (live) setState({ key, kind: 'loaded', pairs: alignComparedSessionAssets(l, r) }); },
      () => { if (live) setState({ key, kind: 'error' }); },
    );
    return (): void => { live = false; };
  }, [client, loadInvocation, left.id, right.id, key, agentWays]);

  const shown = state !== null && state.key === key ? state : null;
  const pairs = shown?.kind === 'loaded' ? shown.pairs : [];
  const both = pairs.filter((p) => p.left !== null && p.right !== null).length;
  const onlyLeft = pairs.filter((p) => p.right === null).length;
  const onlyRight = pairs.filter((p) => p.left === null).length;

  return (
    <section data-testid="asset-comparison-strip" className="space-y-2.5">
      <div className="grid grid-cols-2 gap-3 text-xs font-medium text-foreground">
        <span className="truncate">{left.title}</span>
        <span className="truncate">{right.title}</span>
      </div>
      {shown === null ? (
        <p className="text-xs text-muted-foreground">{tr('assetCompare.reading')}</p>
      ) : shown.kind === 'error' ? (
        <p role="alert" className="text-xs text-status-error">{tr('assetCompare.unread')}</p>
      ) : pairs.length === 0 ? (
        <p className="text-xs text-muted-foreground">{tr('assetCompare.none')}</p>
      ) : (
        <>
          <p data-testid="asset-comparison-counts" className="text-2xs tabular-nums text-muted-foreground">
            {tr('assetCompare.counts', { both, onlyLeft, left: left.title, onlyRight, right: right.title })}
          </p>
          {pairs.map((pair, i) => (
            <div key={pair.key} data-testid={`asset-pair-${String(i)}`} data-paired={pair.left !== null && pair.right !== null} className="grid grid-cols-2 gap-3">
              <SideCell asset={pair.left} sessionId={left.id} testId={`asset-pair-${String(i)}-left`} client={client} blobUrl={blobUrl} />
              <SideCell asset={pair.right} sessionId={right.id} testId={`asset-pair-${String(i)}-right`} client={client} blobUrl={blobUrl} />
            </div>
          ))}
        </>
      )}
    </section>
  );
}
