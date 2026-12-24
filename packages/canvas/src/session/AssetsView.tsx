import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ArtifactRecord,
  AssetKind,
  SessionAssetRecord,
  SessionViewProps,
} from '@prometheon/contracts';
import { ASSET_KINDS, readAssetKind } from '@prometheon/contracts';
import {
  AppWindow,
  AudioLines,
  Box,
  Code2,
  Database,
  FileArchive,
  FileText,
  Film,
  Image as ImageIcon,
  ScrollText,
  Type as TypeIcon,
} from 'lucide-react';
import { FIELD_CLASS, SectionHeading } from '@prometheon/ui';
import { useSessionStore } from '@prometheon/domain';
import { ArtifactPreviewDrawer } from '@prometheon/inspectors';
import { formatAssetKindLabel, formatByteSize } from './sessionFormatters';

type AssetGroupMode = 'flow' | 'turn' | 'agent';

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
    case 'Audio':
      return <AudioLines className="h-4 w-4 text-status-warning" />;
    case 'Font':
      return <TypeIcon className="h-4 w-4 text-secondary-foreground" />;
    case 'Scene':
      return <AppWindow className="h-4 w-4 text-status-accent" />;
    case 'Data':
      return <Database className="h-4 w-4 text-status-running" />;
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

export function AssetsView(props: SessionViewProps): ReactElement {
  const { session } = props;
  const [groupMode, setGroupMode] = useState<AssetGroupMode>('flow');
  const [kindFilter, setKindFilter] = useState<'ALL' | AssetKind>('ALL');
  const artifactsClient = useSessionStore((state) => state.artifactsClient);
  // Keyed by session so a switch shows an empty list until that session's own rows arrive.
  const [loaded, setLoaded] = useState<{ readonly sessionId: string; readonly list: readonly ArtifactRecord[] } | null>(null);
  const artifacts: readonly ArtifactRecord[] =
    artifactsClient !== null && loaded !== null && loaded.sessionId === session.id ? loaded.list : [];

  useEffect(() => {
    if (artifactsClient === null) {
      return undefined;
    }
    let cancelled = false;
    const sessionId = session.id;
    artifactsClient.listArtifacts({ session_id: sessionId }).then(
      (list) => { if (!cancelled) setLoaded({ sessionId, list }); },
      () => { if (!cancelled) setLoaded({ sessionId, list: [] }); },
    );
    return (): void => { cancelled = true; };
  }, [artifactsClient, session.id]);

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
      className="mx-auto max-w-6xl space-y-5 px-6 pt-4 pb-12 text-foreground"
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
          className={FIELD_CLASS}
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
            setKindFilter(val === 'ALL' ? 'ALL' : readAssetKind(val));
          }}
          className={FIELD_CLASS}
        >
          <option value="ALL">Every kind</option>
          {ASSET_KINDS.map((kind) => (
            <option key={kind} value={kind}>
              {formatAssetKindLabel(kind)}
            </option>
          ))}
        </select>
      </div>

      {artifactsClient !== null ? (
        <ArtifactPreviewDrawer
          artifacts={artifacts}
          contentUrl={artifactsClient.contentUrl}
          loadText={artifactsClient.loadText}
        />
      ) : null}

      {filteredAssets.length === 0 && artifacts.length === 0 ? (
        <div
          data-testid="assets-empty-state"
          className="text-[13px] text-muted-foreground"
        >
          <p>
            No assets yet. Pictures and other files that are not text appear here, as the agents of this session make them.
          </p>
        </div>
      ) : filteredAssets.length === 0 ? null : (
        <div className="space-y-5">
          {groupedBuckets.map((bucket) => (
            <section key={bucket.label} className="space-y-2.5">
              {groupMode !== 'flow' ? (
                <SectionHeading
                  title={bucket.label}
                  count={bucket.items.length}
                />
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
                      className="rounded-lg border border-border bg-card p-4 text-xs shadow-card"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex items-center gap-2.5">
                          <span className="flex size-8 shrink-0 items-center justify-center rounded-md bg-muted">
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
                        <span className="shrink-0 rounded-sm bg-secondary px-1.5 py-0.5 text-[11px] text-secondary-foreground">
                          {formatAssetKindLabel(asset.kind)}
                        </span>
                      </div>

                      <div className="mt-3 flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground">
                        <span>
                          by {asset.producer_agent}
                          {turnTitle !== null ? ` · ${turnTitle}` : ''}
                        </span>
                        {asset.blake3_hash !== null &&
                        asset.blake3_hash !== undefined ? (
                          <span
                            className="font-mono text-[11px] text-muted-foreground"
                            title={asset.blake3_hash}
                          >
                            {asset.blake3_hash.slice(0, 16)}
                          </span>
                        ) : null}
                      </div>

                      {asset.preview_url_or_path !== null &&
                      asset.preview_url_or_path !== undefined ? (
                        <div
                          className="mt-1.5 truncate font-mono text-[11px] text-muted-foreground"
                          title={asset.preview_url_or_path}
                        >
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

export default AssetsView;
