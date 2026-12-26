import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ArtDirectionResponse,
  ArtifactRecord,
  AssetCatalogRecord,
  AssetKind,
  Blake3Hash,
  ProjectId,
  SessionAssetRecord,
  SessionViewProps,
  TurnId,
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
import { createArtDirectionApiClient, createAssetCatalogApiClient, useSessionStore } from '@prometheon/domain';
import type { ArtDirectionApiClient, AssetCatalogApiClient } from '@prometheon/domain';
import { ArtifactPreviewDrawer } from '@prometheon/inspectors';
import { resolveApiBaseUrl } from '../origin';
import { AssetDetailPanel, assetFacts } from './AssetDetailPanel';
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

interface Bucket<T> {
  readonly label: string;
  readonly items: readonly T[];
}

/** One bucket per key in first-seen order; no key: one bucket for the whole session. */
function groupItems<T>(items: readonly T[], keyOf: ((item: T) => string) | null): readonly Bucket<T>[] {
  if (items.length === 0) return [];
  if (keyOf === null) return [{ label: 'Session flow', items }];
  const map = new Map<string, T[]>();
  for (const item of items) {
    const key = keyOf(item);
    const known = map.get(key);
    if (known === undefined) map.set(key, [item]);
    else known.push(item);
  }
  return Array.from(map, ([label, list]) => ({ label, items: list }));
}

/** The newest content of each place and path: the list has every version as a row. */
function latestVersions(records: readonly AssetCatalogRecord[]): readonly AssetCatalogRecord[] {
  const byPlace = new Map<string, AssetCatalogRecord>();
  for (const record of records) {
    const key = `${record.folder_id ?? ''}\u0000${record.relative_path.toLowerCase()}`;
    const known = byPlace.get(key);
    if (known === undefined || record.version > known.version) byPlace.set(key, record);
  }
  return [...byPlace.values()];
}

const EMPTY_REFERENCE_HASHES: ReadonlySet<Blake3Hash> = new Set();

export interface AssetsViewProps extends SessionViewProps {
  /** Reads the session's collected files; by default the daemon's, when the screen has one. */
  readonly catalogClient?: AssetCatalogApiClient | undefined;
  /** Reads and updates the project's art direction; by default the daemon's, when the screen has one. */
  readonly artDirectionClient?: ArtDirectionApiClient | undefined;
}

export function AssetsView(props: AssetsViewProps): ReactElement {
  const { session, agents, catalogClient: catalogClientProp, artDirectionClient: artDirectionClientProp } = props;
  const [groupMode, setGroupMode] = useState<AssetGroupMode>('flow');
  const [kindFilter, setKindFilter] = useState<'ALL' | AssetKind>('ALL');
  const artifactsClient = useSessionStore((state) => state.artifactsClient);
  const sessionClient = useSessionStore((state) => state.client);
  const stream = useSessionStore((state) => state.eventStreamClient);
  // Keyed by session so a switch shows an empty list until that session's own rows arrive.
  const [loaded, setLoaded] = useState<{ readonly sessionId: string; readonly list: readonly ArtifactRecord[] } | null>(null);
  const artifacts: readonly ArtifactRecord[] =
    artifactsClient !== null && loaded !== null && loaded.sessionId === session.id ? loaded.list : [];
  const catalogClient = useMemo<AssetCatalogApiClient | null>(
    () => catalogClientProp ?? (sessionClient !== null ? createAssetCatalogApiClient(resolveApiBaseUrl()) : null),
    [catalogClientProp, sessionClient],
  );
  const artDirectionClient = useMemo<ArtDirectionApiClient | null>(
    () => artDirectionClientProp ?? (sessionClient !== null ? createArtDirectionApiClient(resolveApiBaseUrl()) : null),
    [artDirectionClientProp, sessionClient],
  );
  const projectId =
    session.project_id !== null && session.project_id !== undefined && session.project_id.length > 0
      ? session.project_id
      : null;
  const activeProjectRef = useRef<ProjectId | null>(projectId);
  const [collected, setCollected] = useState<{ readonly sessionId: string; readonly list: readonly AssetCatalogRecord[] } | null>(null);
  const [artRefs, setArtRefs] = useState<{ readonly projectId: ProjectId; readonly hashes: ReadonlySet<Blake3Hash> } | null>(null);
  const [openId, setOpenId] = useState<string | null>(null);

  useEffect(() => {
    activeProjectRef.current = projectId;
  }, [projectId]);

  useEffect(() => {
    if (projectId === null || artDirectionClient === null) {
      return undefined;
    }
    let cancelled = false;
    artDirectionClient.getArtDirection(projectId).then(
      (response) => {
        if (!cancelled) {
          setArtRefs({
            projectId,
            hashes: new Set((response.art_direction.references ?? []).map((ref) => ref.file.hash)),
          });
        }
      },
      () => {
        if (!cancelled) setArtRefs({ projectId, hashes: EMPTY_REFERENCE_HASHES });
      },
    );
    return (): void => { cancelled = true; };
  }, [artDirectionClient, projectId]);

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

  // The collected files, read again each time the session's stream says a node kept some.
  useEffect(() => {
    if (catalogClient === null) {
      return undefined;
    }
    let cancelled = false;
    let latestRead = 0;
    const sessionId = session.id;
    const read = (): void => {
      latestRead += 1;
      const thisRead = latestRead;
      const keep = (list: readonly AssetCatalogRecord[]): void => {
        if (!cancelled && thisRead === latestRead) setCollected({ sessionId, list });
      };
      catalogClient.listSessionAssets(sessionId).then((page) => { keep(latestVersions(page.assets)); }, () => { keep([]); });
    };
    read();
    const handle = stream?.openSessionStream(sessionId, {
      onEvent: (frame) => {
        if (frame.stream === 'session' && frame.eventType === 'assets_collected' && frame.session_id === sessionId) read();
      },
    });
    return (): void => {
      cancelled = true;
      handle?.close();
    };
  }, [catalogClient, stream, session.id]);

  const turnTitleById = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    for (const turn of session.turns) {
      map.set(turn.id, turn.title);
    }
    return map;
  }, [session.turns]);
  const turnLabel = (turnId: TurnId | null | undefined): string =>
    turnId !== null && turnId !== undefined ? (turnTitleById.get(turnId) ?? turnId) : 'Unassigned turn';
  const agentName = (record: AssetCatalogRecord): string =>
    agents.find((agent) => agent.id === record.agent_id)?.name ?? record.agent_id ?? record.node_id;

  const collectedList = catalogClient !== null && collected !== null && collected.sessionId === session.id ? collected.list : [];
  const referenceHashes =
    projectId !== null && artDirectionClient !== null && artRefs !== null && artRefs.projectId === projectId
      ? artRefs.hashes
      : EMPTY_REFERENCE_HASHES;
  const handleReferenceAdded = (
    targetProjectId: ProjectId,
    response: ArtDirectionResponse,
    addedHash: Blake3Hash,
  ): void => {
    if (activeProjectRef.current !== targetProjectId) return;
    const hashes = new Set<Blake3Hash>((response.art_direction.references ?? []).map((ref) => ref.file.hash));
    hashes.add(addedHash);
    setArtRefs({ projectId: targetProjectId, hashes });
  };
  const usesCollected = collectedList.length > 0;
  const openRecord = collectedList.find((record) => record.id === openId) ?? null;
  const shownCollected = kindFilter === 'ALL' ? collectedList : collectedList.filter((record) => record.file.kind === kindFilter);
  const collectedBuckets = groupItems(
    shownCollected,
    groupMode === 'flow' ? null : groupMode === 'turn' ? (record) => turnLabel(record.turn_id) : agentName,
  );
  const filteredAssets = usesCollected
    ? []
    : kindFilter === 'ALL' ? session.assets : session.assets.filter((asset) => asset.kind === kindFilter);
  const groupedBuckets = groupItems<SessionAssetRecord>(
    filteredAssets,
    groupMode === 'flow' ? null : groupMode === 'turn' ? (asset) => turnLabel(asset.turn_id) : (asset) => asset.producer_agent,
  );
  const shownCount = usesCollected ? shownCollected.length : filteredAssets.length;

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

      {openRecord !== null && catalogClient !== null ? (
        <AssetDetailPanel
          sessionId={session.id}
          asset={openRecord}
          client={catalogClient}
          projectId={projectId}
          artDirectionClient={artDirectionClient}
          inReferences={referenceHashes.has(openRecord.file.hash)}
          onReferenceAdded={handleReferenceAdded}
          onClose={() => { setOpenId(null); }}
        />
      ) : null}

      {usesCollected ? (
        <div data-testid="collected-assets" className="space-y-5">
          {collectedBuckets.map((bucket) => (
            <section key={bucket.label} className="space-y-2.5">
              {groupMode !== 'flow' ? <SectionHeading title={bucket.label} count={bucket.items.length} /> : null}
              <ul className="divide-y divide-border rounded-lg border border-border bg-card">
                {bucket.items.map((record) => (
                  <li key={record.id}>
                    <button
                      type="button"
                      data-testid={`collected-asset-${record.id}`}
                      onClick={() => { setOpenId(record.id); }}
                      className="grid w-full grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-3 px-4 py-2.5 text-left text-xs transition-colors hover:bg-muted/50"
                    >
                      {renderKindIcon(record.file.kind)}
                      <span className="min-w-0">
                        <span className="block truncate font-mono text-card-foreground" title={record.relative_path}>{record.relative_path}</span>
                        {(record.description ?? '').length > 0 ? (
                          <span className="block truncate text-muted-foreground">{record.description}</span>
                        ) : null}
                      </span>
                      <span data-testid={`collected-asset-facts-${record.id}`} className="tabular-nums text-muted-foreground">
                        {assetFacts(record)}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </div>
      ) : null}

      {shownCount === 0 && artifacts.length === 0 ? (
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
