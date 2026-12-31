import { useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ArtDirectionResponse,
  ArtifactRecord,
  AssetCatalogId,
  AssetCatalogRecord,
  AssetKind,
  AssetUsedBy,
  Blake3Hash,
  ProjectId,
  SessionAssetRecord,
  SessionId,
  SessionViewProps,
  TurnId,
} from '@prometheon/contracts';
import { ASSET_KINDS, isPassiveRasterImageMime, latestAssetVersions, readAssetKind, soleAgentWay } from '@prometheon/contracts';
import { Badge, Icon, NativeSelect, SectionHeading, cn, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import {
  createArtDirectionApiClient,
  createAssetCatalogApiClient,
  useNavigationStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type { ArtDirectionApiClient, AssetCatalogApiClient } from '@prometheon/domain';
import { ArtifactPreviewDrawer } from '@prometheon/inspectors';
import { resolveApiBaseUrl } from '../origin';
import { AssetComparisonStrip } from './AssetComparisonStrip';
import { AssetDetailModal } from './AssetDetailModal';
import { CardDetailContext } from './cardDetailContext';
import { useSessionTree } from './SessionTreeBreadcrumb';
import { assetFacts, assetPathParts, formatAssetKindLabel, formatAssetSource, formatAssetTypeWord, formatAssetWay, formatByteSize, isSmallPicture } from './sessionFormatters';

type AssetGroupMode = 'flow' | 'turn' | 'card' | 'way' | 'agent';

function renderKindIcon(kind: AssetKind): ReactElement {
  switch (kind) {
    case 'Image':
      return <Icon name="image" className="h-4 w-4 text-status-success" />;
    case 'Model3d':
      return <Icon name="box" className="h-4 w-4 text-status-running" />;
    case 'Video':
      return <Icon name="film" className="h-4 w-4 text-status-warning" />;
    case 'Code':
      return <Icon name="code-2" className="h-4 w-4 text-secondary-foreground" />;
    case 'Log':
      return <Icon name="scroll-text" className="h-4 w-4 text-muted-foreground" />;
    case 'Text':
      return <Icon name="file-text" className="h-4 w-4 text-muted-foreground" />;
    case 'Binary':
      return <Icon name="file-archive" className="h-4 w-4 text-muted-foreground" />;
    case 'Audio':
      return <Icon name="audio-lines" className="h-4 w-4 text-status-warning" />;
    case 'Font':
      return <Icon name="type" className="h-4 w-4 text-secondary-foreground" />;
    case 'Scene':
      return <Icon name="app-window" className="h-4 w-4 text-status-accent" />;
    case 'Data':
      return <Icon name="database" className="h-4 w-4 text-status-running" />;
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

const baseName = (path: string): string => path.split(/[\\/]/).pop() ?? path;
const fileKey = (record: AssetCatalogRecord): string => `${record.file.hash}/${baseName(record.relative_path)}`;
const vagueMime = (mime: string): boolean => mime === 'text/plain' || mime === 'application/octet-stream';

/**
 * One record per file: a file recorded twice (the same bytes under the same name, kept by its
 * node and seen as written) is listed once, as the record that knows its type best.
 */
export function oneRecordPerFile(records: readonly AssetCatalogRecord[]): readonly AssetCatalogRecord[] {
  const kept = new Map<string, AssetCatalogRecord>();
  for (const record of records) {
    const key = fileKey(record);
    const before = kept.get(key);
    if (before === undefined || (vagueMime(before.file.mime) && !vagueMime(record.file.mime))) kept.set(key, record);
  }
  return kept.size === records.length ? records : [...kept.values()];
}

/** One bucket per key in first-seen order; no key: one bucket for the whole session. */
function groupItems<T>(items: readonly T[], keyOf: ((item: T) => string) | null): readonly Bucket<T>[] {
  if (items.length === 0) return [];
  if (keyOf === null) return [{ label: translate(getLocale(), 'assets.sessionFlow'), items }];
  const map = new Map<string, T[]>();
  for (const item of items) {
    const key = keyOf(item);
    const known = map.get(key);
    if (known === undefined) map.set(key, [item]);
    else known.push(item);
  }
  return Array.from(map, ([label, list]) => ({ label, items: list }));
}

/**
 * A kept file's path on one line that never hides its name. Room permitting, the whole path; then
 * the folders between are cut from their start ("assets/…sprite_maker/walk.png"); when even the
 * first folder does not fit beside the name it leaves the line ("…sprite_maker/walk.png"). The
 * whole path is on the title and is what a screen reader reads.
 */
function AssetPathTitle(props: { readonly path: string; readonly testId: string }): ReactElement {
  const { head, middle, name } = assetPathParts(props.path);
  return (
    <span data-testid={props.testId} title={props.path} className="flex min-w-0 font-mono font-medium text-card-foreground">
      <span className="sr-only">{props.path}</span>
      {/*
        Laid out from the right and wrapped onto a hidden second line: the name is placed first, the
        folders between keep at least "…" and three letters and grow into the room left, and the first folder is the
        one that wraps away when it does not fit.
      */}
      <span aria-hidden="true" data-testid={`${props.testId}-line`} className="flex h-[1lh] min-w-0 flex-row-reverse flex-wrap content-start justify-end overflow-hidden">
        <span data-testid={`${props.testId}-name`} className="max-w-full shrink-0 truncate">{name}</span>
        {/* Never cut below "…" and three letters (a shorter one stays whole): past that the first folder leaves instead. */}
        {/* Right to left so it is cut from its start; the folders inside read left to right, their slash last. */}
        {middle.length > 0 ? <span dir="rtl" className={cn('max-w-max shrink grow basis-0 truncate', middle.length > 4 ? 'min-w-[4ch]' : 'min-w-max')}><bdi dir="ltr">{`${middle}/`}</bdi></span> : null}
        {head.length > 0 ? <span className="shrink-0">{`${head}/`}</span> : null}
      </span>
    </span>
  );
}

const GROUP_MODES: readonly AssetGroupMode[] = ['flow', 'turn', 'card', 'way', 'agent'];
const EMPTY_REFERENCE_HASHES: ReadonlySet<Blake3Hash> = new Set();
const EMPTY_WAYS: Readonly<Record<string, string>> = {};

export interface AssetsViewProps extends SessionViewProps {
  /** Reads the session's collected files; by default the daemon's, when the screen has one. */
  readonly catalogClient?: AssetCatalogApiClient | undefined;
  /** Reads and updates the project's art direction; by default the daemon's, when the screen has one. */
  readonly artDirectionClient?: ArtDirectionApiClient | undefined;
}

export function AssetsView(props: AssetsViewProps): ReactElement {
  const { session, agents, flows, onSelectTurn, onOpenView, visibleViewIds, catalogClient: catalogClientProp, artDirectionClient: artDirectionClientProp } = props;
  const { t: tr } = useI18n();
  const [groupMode, setGroupMode] = useState<AssetGroupMode>('flow');
  const [kindFilter, setKindFilter] = useState<'ALL' | AssetKind>('ALL');
  const artifactsClient = useSessionStore((state) => state.artifactsClient);
  const sessionClient = useSessionStore((state) => state.client);
  const allSessions = useSessionStore((state) => state.sessions);
  const stream = useSessionStore((state) => state.eventStreamClient);
  const openCardDetail = useContext(CardDetailContext);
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
  const baseUrl = useMemo<string>(() => {
    const probe = catalogClient?.assetContentUrl(session.id, 'probe') ?? '';
    const idx = probe.indexOf('/api/sessions/');
    return (idx > 0 ? probe.slice(0, idx) : resolveApiBaseUrl()).replace(/\/+$/, '');
  }, [catalogClient, session.id]);
  const blobUrl = (hash: Blake3Hash): string => `${baseUrl}/api/assets/${encodeURIComponent(hash)}`;
  const sceneUrl = (assetId: AssetCatalogId, entry: string): string =>
    `${baseUrl}/api/sessions/${encodeURIComponent(session.id)}/assets/${encodeURIComponent(assetId)}/scene/${entry.split('/').map(encodeURIComponent).join('/')}`;
  const hasChildSessions = useMemo<boolean>(() => (
    (session.launch_snapshot?.flow.subflow_nodes?.length ?? 0) > 0 ||
    allSessions.some((s) => s.child_of?.parent_session_id === session.id || s.child_of?.top_session_id === session.id) ||
    (session.flow_id != null && flows.find((f) => f.id === session.flow_id)?.nodes.some((n) => 'SubFlow' in n.kind) === true)
  ), [session.launch_snapshot, session.id, session.flow_id, allSessions, flows]);
  const tree = useSessionTree(sessionClient, session.id, hasChildSessions);
  const projectId =
    session.project_id !== null && session.project_id !== undefined && session.project_id.length > 0
      ? session.project_id
      : null;
  const activeProjectRef = useRef<ProjectId | null>(projectId);
  const [collected, setCollected] = useState<{ readonly sessionId: string; readonly list: readonly AssetCatalogRecord[] } | null>(null);
  const [artRefs, setArtRefs] = useState<{ readonly projectId: ProjectId; readonly hashes: ReadonlySet<Blake3Hash> } | null>(null);
  const [waysCache, setWaysCache] = useState<{ readonly sessionId: string; readonly byId: Readonly<Record<string, string>> } | null>(null);
  const [openId, setOpenId] = useState<string | null>(null);
  const [compare, setCompare] = useState<{ readonly sessionId: SessionId; readonly otherId: SessionId } | null>(null);
  // Only another session of the same flow can be compared, as on the compare page.
  const sameFlowSessions = useMemo(
    () => (session.flow_id == null ? [] : allSessions
      .filter((s) => s.id !== session.id && s.flow_id === session.flow_id)
      .toSorted((a, b) => b.created_at_utc_ms - a.created_at_utc_ms)),
    [allSessions, session.id, session.flow_id],
  );
  const compareWith = compare !== null && compare.sessionId === session.id
    ? (sameFlowSessions.find((s) => s.id === compare.otherId) ?? null)
    : null;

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
      const req = hasChildSessions
        ? catalogClient.listSessionAssets(sessionId, { tree: true })
        : catalogClient.listSessionAssets(sessionId);
      req.then((page) => { keep(latestAssetVersions(page.assets)); }, () => { keep([]); });
    };
    read();
    const handle = stream?.openSessionStream(sessionId, {
      onEvent: (frame) => {
        if (frame.stream !== 'session' || frame.eventType !== 'assets_collected') return;
        const inTree = hasChildSessions && (frame.top_session_id === sessionId || frame.session_path?.includes(sessionId) === true);
        if (frame.session_id === sessionId || inTree) read();
      },
    });
    return (): void => {
      cancelled = true;
      handle?.close();
    };
  }, [catalogClient, stream, session.id, hasChildSessions]);

  const collectedList = useMemo<readonly AssetCatalogRecord[]>(
    () => (catalogClient !== null && collected !== null && collected.sessionId === session.id ? oneRecordPerFile(collected.list) : []),
    [catalogClient, collected, session.id],
  );
  const wayByAssetId = waysCache !== null && waysCache.sessionId === session.id ? waysCache.byId : EMPTY_WAYS;

  useEffect(() => {
    if (groupMode !== 'way' || catalogClient === null) return undefined;
    const missing = collectedList.filter((r) => r.made_by.by === 'try' && wayByAssetId[r.id] === undefined);
    if (missing.length === 0) return undefined;
    let cancelled = false;
    const sid = session.id;
    void Promise.all(missing.map(async (rec): Promise<readonly [string, string]> => {
      try {
        const d = await catalogClient.getSessionAsset(sid, rec.id);
        return [rec.id, d.made != null ? formatAssetSource(d.made.source).way : translate(getLocale(), 'ui.agentCard.notReported')];
      } catch { return [rec.id, translate(getLocale(), 'ui.agentCard.notReported')]; }
    })).then((pairs) => {
      if (!cancelled) setWaysCache((prev) => ({ sessionId: sid, byId: { ...(prev?.sessionId === sid ? prev.byId : {}), ...Object.fromEntries(pairs) } }));
    });
    return (): void => { cancelled = true; };
  }, [groupMode, catalogClient, collectedList, session.id, wayByAssetId]);

  const turnTitleById = useMemo<ReadonlyMap<string, string>>(() => new Map(session.turns.map((t) => [t.id, t.title])), [session.turns]);
  const cardLabelById = useMemo<ReadonlyMap<string, string>>(() => new Map(session.cards.map((c) => [c.id, `${c.code} · ${c.title}`])), [session.cards]);
  const sessionTitleById = useMemo<ReadonlyMap<SessionId, string>>(() => {
    const map = new Map<SessionId, string>([[session.id, session.title.length > 0 ? session.title : translate(getLocale(), 'assets.thisSession')]]);
    for (const s of allSessions) if (s.title.length > 0) map.set(s.id, s.title);
    for (const r of tree?.rows ?? []) if (r.title.length > 0) map.set(r.session_id, r.title);
    return map;
  }, [session.id, session.title, allSessions, tree]);
  const turnLabel = (turnId: TurnId | null | undefined): string =>
    turnId !== null && turnId !== undefined ? (turnTitleById.get(turnId) ?? turnId) : tr('assets.unassignedTurn');
  const cardLabel = (cardId: string | null | undefined): string =>
    cardId !== null && cardId !== undefined ? (cardLabelById.get(cardId) ?? cardId) : tr('usage.noCard');
  const flowLabel = (sid: SessionId | null | undefined): string =>
    sid == null ? (sessionTitleById.get(session.id) ?? tr('assets.sessionFlow')) : (sessionTitleById.get(sid) ?? sid);
  // A file no try reported was still made the one way its agent allows, when it allows one.
  const wayLabel = (record: AssetCatalogRecord): string => {
    if (record.made_by.by === 'try') return wayByAssetId[record.id] ?? tr('assets.assetTool');
    const sole = soleAgentWay(agents.find((agent) => agent.id === record.agent_id));
    return sole !== null ? formatAssetWay(sole) : tr('ui.agentCard.notReported');
  };
  const agentName = (record: AssetCatalogRecord): string =>
    agents.find((agent) => agent.id === record.agent_id)?.name ?? record.agent_id ?? record.node_id;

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
  const handleNavigateUsedBy = (entry: AssetUsedBy): void => {
    setOpenId(null);
    switch (entry.by) {
      case 'card':
        if (openCardDetail !== null) openCardDetail(entry.card_id);
        else if (visibleViewIds.includes('board')) onOpenView('board');
        return;
      case 'turn':
        onSelectTurn(entry.turn_id);
        if (visibleViewIds.includes('turn')) onOpenView('turn');
        return;
      case 'art_direction_reference':
        useProjectStore.setState({ activeProjectId: entry.project_id });
        useProjectStore.getState().setActiveTab('art-direction');
        useNavigationStore.getState().closeSession();
        useNavigationStore.getState().setActivePage('home');
        return;
      default: { const unreachable: never = entry; return unreachable; }
    }
  };
  const usesCollected = collectedList.length > 0;
  const openRecord = collectedList.find((record) => record.id === openId) ?? null;
  const shownCollected = kindFilter === 'ALL' ? collectedList : collectedList.filter((record) => record.file.kind === kindFilter);
  const hasMultipleSessions = hasChildSessions || shownCollected.some((r) => r.session_id != null && r.session_id !== session.id);
  const collectedKeyOf = (mode: AssetGroupMode): ((record: AssetCatalogRecord) => string) | null => {
    switch (mode) {
      case 'flow': return hasMultipleSessions ? (record) => flowLabel(record.session_id) : null;
      case 'turn': return (record) => turnLabel(record.turn_id);
      case 'card': return (record) => cardLabel(record.card_id);
      case 'way': return wayLabel;
      case 'agent': return agentName;
      default: return mode satisfies never;
    }
  };
  const collectedBuckets = groupItems(shownCollected, collectedKeyOf(groupMode));
  const filteredAssets = usesCollected
    ? []
    : kindFilter === 'ALL' ? session.assets : session.assets.filter((asset) => asset.kind === kindFilter);
  const groupedBuckets = groupItems<SessionAssetRecord>(
    filteredAssets,
    groupMode === 'flow' ? null
      : groupMode === 'turn' ? (asset) => turnLabel(asset.turn_id)
      : groupMode === 'card' ? () => tr('usage.noCard')
      : groupMode === 'way' ? () => tr('ui.agentCard.notReported')
      : (asset) => asset.producer_agent,
  );
  const shownCount = usesCollected ? shownCollected.length : filteredAssets.length;
  // Only the kinds this session has, and the one chosen so the choice stays shown.
  const presentKinds = new Set<AssetKind>(usesCollected ? collectedList.map((record) => record.file.kind) : session.assets.map((asset) => asset.kind));
  const kindOptions: readonly NativeSelectOption[] = [
    { value: 'ALL', label: tr('assets.everyKind') },
    ...ASSET_KINDS.filter((kind) => presentKinds.has(kind) || kind === kindFilter).map((kind) => ({ value: kind, label: formatAssetKindLabel(kind) })),
  ];
  // A file the wall shows (a tool's, or one a node kept) is not listed again with the artifacts.
  const wallPaths = new Set(collectedList.map((record) => record.relative_path));
  const wallFiles = new Set(collectedList.map(fileKey));
  const listedArtifacts = usesCollected
    ? artifacts.filter((artifact) => !wallPaths.has(artifact.relative_path) && !wallFiles.has(`${artifact.blake3_hash}/${baseName(artifact.relative_path)}`))
    : artifacts;
  const showCollectedHeadings = groupMode !== 'flow' || hasMultipleSessions || collectedBuckets.length > 1;

  return (
    <div
      data-testid="session-view-assets"
      className="mx-auto max-w-6xl space-y-5 px-6 pt-4 pb-12 text-foreground"
    >
      {/* Filter bar */}
      <div className="flex flex-wrap items-center gap-2">
        {compareWith !== null ? null : (
          <>
            <NativeSelect
              id="assets-group-select"
              label={tr('assets.groupBy')}
              labelHidden
              testId="assets-group-select"
              value={groupMode}
              options={GROUP_MODES.map((mode) => ({ value: mode, label: tr(`assets.groupBy.${mode}`) }))}
              onChange={(val) => {
                if (val === 'flow' || val === 'turn' || val === 'card' || val === 'way' || val === 'agent') {
                  setGroupMode(val);
                }
              }}
            />
            <NativeSelect
              id="assets-kind-select"
              label={tr('assets.filterKind')}
              labelHidden
              testId="assets-kind-select"
              value={kindFilter}
              options={kindOptions}
              onChange={(val) => { setKindFilter(val === 'ALL' ? 'ALL' : readAssetKind(val)); }}
            />
          </>
        )}
        {catalogClient !== null && sameFlowSessions.length > 0 ? (
          <NativeSelect
            id="assets-compare-select"
            label={tr('assets.compare')}
            labelHidden
            testId="assets-compare-select"
            className="ml-auto"
            value={compareWith?.id ?? ''}
            placeholder={tr(compareWith === null ? 'assets.compare' : 'assets.stopComparing')}
            options={sameFlowSessions.map((s) => ({ value: s.id, label: s.title.length > 0 ? s.title : s.id }))}
            onChange={(id) => { setCompare(id === '' ? null : { sessionId: session.id, otherId: id }); }}
          />
        ) : null}
      </div>

      {compareWith === null && artifactsClient !== null ? (
        <ArtifactPreviewDrawer
          artifacts={listedArtifacts}
          contentUrl={artifactsClient.contentUrl}
          loadText={artifactsClient.loadText}
        />
      ) : null}

      {openRecord !== null && catalogClient !== null ? (
        <AssetDetailModal
          session={session}
          asset={openRecord}
          client={catalogClient}
          blobUrl={blobUrl}
          sceneUrl={sceneUrl}
          projectId={projectId}
          artDirectionClient={artDirectionClient}
          inReferences={referenceHashes.has(openRecord.file.hash)}
          onReferenceAdded={handleReferenceAdded}
          onNavigateUsedBy={handleNavigateUsedBy}
          onClose={() => { setOpenId(null); }}
        />
      ) : null}

      {compareWith === null && usesCollected && catalogClient !== null ? (
        <div data-testid="collected-assets" className="space-y-5">
          {collectedBuckets.map((bucket) => (
            <section key={bucket.label} data-testid={`assets-group-${bucket.label}`} className="space-y-2.5">
              {showCollectedHeadings ? <SectionHeading title={bucket.label} count={bucket.items.length} /> : null}
              <div data-testid="assets-tile-wall" className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
                {bucket.items.map((record) => {
                  const isPicture = isPassiveRasterImageMime(record.file.mime);
                  const thumbSrc = isPicture
                    ? catalogClient.assetContentUrl(session.id, record.id)
                    : record.preview_file != null && isPassiveRasterImageMime(record.preview_file.mime)
                      ? blobUrl(record.preview_file.hash)
                      : null;
                  // Pixel art keeps its hard pixels; the whole picture shows, never a crop of it.
                  const pixelated = isPicture && isSmallPicture(record.measures);
                  const typeWord = formatAssetTypeWord(record.file.kind, record.file.filename);
                  return (
                    <button
                      {...part('card')}
                      key={record.id}
                      type="button"
                      data-testid={`collected-asset-${record.id}`}
                      onClick={() => { setOpenId(record.id); }}
                      className="flex flex-col overflow-hidden rounded-lg border border-border bg-card text-left text-xs shadow-card transition-colors hover:border-ring/50 hover:bg-muted/30 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                    >
                      <div className="relative flex aspect-16/10 w-full items-center justify-center overflow-hidden bg-muted/60">
                        {thumbSrc !== null ? (
                          <img
                            src={thumbSrc} alt={record.relative_path} loading="lazy" data-testid={`collected-asset-thumb-${record.id}`}
                            data-pixelated={pixelated ? 'true' : undefined}
                            className={`h-full w-full object-contain${pixelated ? ' [image-rendering:pixelated]' : ''}`}
                          />
                        ) : (
                          <span className="flex flex-col items-center gap-1 text-muted-foreground" title={record.file.mime}>
                            {renderKindIcon(record.file.kind)}
                            <span data-testid={`collected-asset-type-${record.id}`} className="text-2xs">{typeWord}</span>
                          </span>
                        )}
                        <div className="absolute right-2 top-2 flex items-center gap-1">
                          {/* Solid, so it reads over any picture. */}
                          {referenceHashes.has(record.file.hash) ? (
                            <span {...part('badge', { tone: 'accent' })} data-testid={`collected-asset-reference-${record.id}`} className="inline-flex items-center rounded-sm border border-status-accent/40 bg-popover px-2 py-0.5 text-2xs font-medium leading-4 whitespace-nowrap text-status-accent shadow-sm">{tr('assets.reference')}</span>
                          ) : null}
                          <Badge tone="neutral">{typeWord}</Badge>
                        </div>
                      </div>
                      <div className="flex flex-1 flex-col gap-1 p-3">
                        <AssetPathTitle path={record.relative_path} testId={`collected-asset-title-${record.id}`} />
                        {(record.description ?? '').length > 0 ? (
                          <span className="line-clamp-2 text-muted-foreground">{record.description}</span>
                        ) : null}
                        <span data-testid={`collected-asset-facts-${record.id}`} className="mt-auto pt-1 text-2xs tabular-nums text-muted-foreground">
                          {assetFacts(record)}
                        </span>
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>
          ))}
        </div>
      ) : null}

      {compareWith !== null && catalogClient !== null ? (
        <AssetComparisonStrip
          left={{ id: session.id, title: session.title.length > 0 ? session.title : tr('assets.thisSession') }}
          right={{ id: compareWith.id, title: compareWith.title.length > 0 ? compareWith.title : compareWith.id }}
          client={catalogClient}
          loadInvocation={sessionClient?.getInvocationDetail}
          blobUrl={blobUrl}
          agents={agents}
        />
      ) : shownCount === 0 && listedArtifacts.length === 0 ? (
        <div
          data-testid="assets-empty-state"
          className="text-mid text-muted-foreground"
        >
          <p>
            {tr('assets.empty')}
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

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
                {bucket.items.map((asset) => {
                  const turnTitle =
                    asset.turn_id !== null && asset.turn_id !== undefined
                      ? (turnTitleById.get(asset.turn_id) ?? asset.turn_id)
                      : null;
                  return (
                    <div
                      {...part('card')}
                      key={asset.id}
                      data-testid={`asset-card-${asset.id}`}
                      className="rounded-lg border border-border bg-card p-4 text-xs shadow-card"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex items-center gap-2.5">
                          <span {...part('well')} className="flex size-8 shrink-0 items-center justify-center rounded-md bg-muted">
                            {renderKindIcon(asset.kind)}
                          </span>
                          <div>
                            <div className="font-medium text-card-foreground">
                              {asset.filename}
                            </div>
                            <div className="mt-0.5 text-2xs tabular-nums text-muted-foreground">
                              {asset.mime} &middot;{' '}
                              {formatByteSize(asset.size_bytes)}
                            </div>
                          </div>
                        </div>
                        <span {...part('badge', { tone: 'neutral' })} className="shrink-0 rounded-sm bg-secondary px-1.5 py-0.5 text-2xs text-secondary-foreground">
                          {formatAssetKindLabel(asset.kind)}
                        </span>
                      </div>

                      <div className="mt-3 flex flex-wrap items-center justify-between gap-2 text-2xs text-muted-foreground">
                        <span>
                          {tr('assets.by', { agent: asset.producer_agent })}
                          {turnTitle !== null ? ` · ${turnTitle}` : ''}
                        </span>
                        {asset.blake3_hash !== null &&
                        asset.blake3_hash !== undefined ? (
                          <span
                            className="font-mono text-2xs text-muted-foreground"
                            title={asset.blake3_hash}
                          >
                            {asset.blake3_hash.slice(0, 16)}
                          </span>
                        ) : null}
                      </div>

                      {asset.preview_url_or_path !== null &&
                      asset.preview_url_or_path !== undefined ? (
                        <div
                          className="mt-1.5 truncate font-mono text-2xs text-muted-foreground"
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
