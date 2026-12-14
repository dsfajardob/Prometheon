import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AssetKind,
  Session,
  SessionAssetRecord,
} from '@prometheon/contracts';
import {
  Box,
  Code2,
  FileArchive,
  FileText,
  Film,
  Image as ImageIcon,
  ScrollText,
} from 'lucide-react';
import { formatAssetKindLabel, formatByteSize } from './sessionFormatters';

export interface AssetsViewProps {
  readonly session: Session;
}

type AssetGroupMode = 'flow' | 'turn' | 'agent';

const ASSET_KINDS: readonly AssetKind[] = [
  'Image',
  'Code',
  'Model3d',
  'Video',
  'Text',
  'Log',
  'Binary',
];

function renderKindIcon(kind: AssetKind): ReactElement {
  switch (kind) {
    case 'Image':
      return <ImageIcon className="h-4 w-4 text-status-success" />;
    case 'Model3d':
      return <Box className="h-4 w-4 text-status-running" />;
    case 'Video':
      return <Film className="h-4 w-4 text-status-warning" />;
    case 'Code':
      return <Code2 className="h-4 w-4 text-secondary-foreground" />;
    case 'Log':
      return <ScrollText className="h-4 w-4 text-muted-foreground" />;
    case 'Text':
      return <FileText className="h-4 w-4 text-muted-foreground" />;
    case 'Binary':
      return <FileArchive className="h-4 w-4 text-muted-foreground" />;
    default: {
      const unreachable: never = kind;
      return unreachable;
    }
  }
}

interface AssetBucket {
  readonly label: string;
  readonly items: readonly SessionAssetRecord[];
}

export function AssetsView(props: AssetsViewProps): ReactElement {
  const { session } = props;
  const [groupMode, setGroupMode] = useState<AssetGroupMode>('flow');
  const [kindFilter, setKindFilter] = useState<'ALL' | AssetKind>('ALL');

  const turnTitleById = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    for (const turn of session.turns) {
      map.set(turn.id, turn.title);
    }
    return map;
  }, [session.turns]);

  const filteredAssets = useMemo<readonly SessionAssetRecord[]>(() => {
    if (kindFilter === 'ALL') {
      return session.assets;
    }
    return session.assets.filter((asset) => asset.kind === kindFilter);
  }, [session.assets, kindFilter]);

  const groupedBuckets = useMemo<readonly AssetBucket[]>(() => {
    if (filteredAssets.length === 0) {
      return [];
    }
    if (groupMode === 'flow') {
      return [{ label: 'Session flow', items: filteredAssets }];
    }
    const order: string[] = [];
    const map = new Map<string, SessionAssetRecord[]>();
    for (const asset of filteredAssets) {
      const key =
        groupMode === 'turn'
          ? (asset.turn_id !== null && asset.turn_id !== undefined
              ? (turnTitleById.get(asset.turn_id) ?? asset.turn_id)
              : 'Unassigned turn')
          : asset.producer_agent;
      const existing = map.get(key);
      if (existing === undefined) {
        order.push(key);
        map.set(key, [asset]);
      } else {
        existing.push(asset);
      }
    }
    return order.map((label) => ({
      label,
      items: map.get(label) ?? [],
    }));
  }, [filteredAssets, groupMode, turnTitleById]);

  return (
    <div
      data-testid="session-view-assets"
      className="mx-auto max-w-6xl space-y-5 px-6 py-5 text-foreground"
    >
      {/* Filter bar */}
      <div className="flex flex-wrap items-center gap-2">
        <select
          aria-label="Group assets by"
          data-testid="assets-group-select"
          value={groupMode}
          onChange={(e) => {
            const val = e.target.value;
            if (val === 'flow' || val === 'turn' || val === 'agent') {
              setGroupMode(val);
            }
          }}
          className="rounded-lg border border-input bg-card px-3 py-1.5 text-xs text-card-foreground focus:border-ring focus:outline-none"
        >
          <option value="flow">By flow</option>
          <option value="turn">By turn</option>
          <option value="agent">By agent</option>
        </select>

        <select
          aria-label="Filter assets by kind"
          data-testid="assets-kind-select"
          value={kindFilter}
          onChange={(e) => {
            const val = e.target.value;
            if (val === 'ALL') {
              setKindFilter('ALL');
              return;
            }
            const found = ASSET_KINDS.find((k) => k === val);
            if (found !== undefined) {
              setKindFilter(found);
            }
          }}
          className="rounded-lg border border-input bg-card px-3 py-1.5 text-xs text-card-foreground focus:border-ring focus:outline-none"
        >
          <option value="ALL">Every kind</option>
          {ASSET_KINDS.map((kind) => (
            <option key={kind} value={kind}>
              {formatAssetKindLabel(kind)}
            </option>
          ))}
        </select>
      </div>

      {filteredAssets.length === 0 ? (
        <div
          data-testid="assets-empty-state"
          className="flex min-h-[210px] flex-col items-center justify-center rounded-xl border border-dashed border-border bg-muted/40 px-6 py-12 text-center"
        >
          <ImageIcon className="h-5 w-5 text-muted-foreground" />
          <h3 className="mt-3 text-xs font-semibold text-foreground">
            No assets yet
          </h3>
          <p className="mt-1.5 max-w-md text-xs text-muted-foreground">
            Pictures and other files that are not text appear here, as the agents of this session make them.
          </p>
        </div>
      ) : (
        <div className="space-y-5">
          {groupedBuckets.map((bucket) => (
            <section key={bucket.label} className="space-y-2.5">
              {groupMode !== 'flow' ? (
                <h3 className="text-xs font-medium tabular-nums text-muted-foreground">
                  {bucket.label} ({String(bucket.items.length)})
                </h3>
              ) : null}

              <div className="grid grid-cols-3 gap-3">
                {bucket.items.map((asset) => {
                  const turnTitle =
                    asset.turn_id !== null && asset.turn_id !== undefined
                      ? (turnTitleById.get(asset.turn_id) ?? asset.turn_id)
                      : null;
                  return (
                    <div
                      key={asset.id}
                      data-testid={`asset-card-${asset.id}`}
                      className="rounded-xl border border-border bg-card p-4 text-xs shadow-2xs"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex items-center gap-2.5">
                          <span className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-muted">
                            {renderKindIcon(asset.kind)}
                          </span>
                          <div>
                            <div className="font-medium text-card-foreground">
                              {asset.filename}
                            </div>
                            <div className="mt-0.5 text-[11px] tabular-nums text-muted-foreground">
                              {asset.mime} &middot;{' '}
                              {formatByteSize(asset.size_bytes)}
                            </div>
                          </div>
                        </div>
                        <span className="rounded border border-border bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                          {formatAssetKindLabel(asset.kind)}
                        </span>
                      </div>

                      <div className="mt-3 flex flex-wrap items-center justify-between gap-2 border-t border-border pt-2.5 text-[11px] text-muted-foreground">
                        <span>
                          by {asset.producer_agent}
                          {turnTitle !== null ? ` · ${turnTitle}` : ''}
                        </span>
                        {asset.blake3_hash !== null &&
                        asset.blake3_hash !== undefined ? (
                          <span className="rounded border border-border bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                            {asset.blake3_hash.slice(0, 16)}
                          </span>
                        ) : null}
                      </div>

                      {asset.preview_url_or_path !== null &&
                      asset.preview_url_or_path !== undefined ? (
                        <div className="mt-1.5 truncate font-mono text-[10px] text-muted-foreground">
                          {asset.preview_url_or_path}
                        </div>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            </section>
          ))}
        </div>
      )}
    </div>
  );
}
