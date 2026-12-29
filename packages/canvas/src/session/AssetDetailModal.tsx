import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ArtDirectionResponse, AssetCatalogId, AssetCatalogRecord, AssetDetailResponse, AssetDiffPair,
  AssetDiffSide, AssetHandle, AssetUsedBy, Blake3Hash, ProjectId, Session,
} from '@prometheon/contracts';
import { isArtReferenceMime, isPassiveAudioMime, isPassiveRasterImageMime, isPassiveVideoMime } from '@prometheon/contracts';
import type { ArtDirectionApiClient, AssetCatalogApiClient } from '@prometheon/domain';
import { Spec002ApiError } from '@prometheon/domain';
import { AssetMediaViewer, MediaCompareSlider, MediaRangePlayer } from '@prometheon/inspectors';
import {
  Badge, Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle,
  ErrorBanner, FieldErrorText, SectionHeading, getLocale, part, translate, useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { assetFacts } from './AssetDetailPanel';
import { formatAssetInProject, formatAssetMeasures, formatAssetSource, formatByteSize, formatDateTimeStamp } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

const DOWNLOAD_CLS =
  'inline-flex h-6 items-center rounded-sm bg-secondary px-2 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

const isReferenceablePicture = (file: AssetHandle): boolean => file.kind === 'Image' && isArtReferenceMime(file.mime);

function referenceErrorMessage(err: unknown): string {
  if (err instanceof Spec002ApiError) {
    const msg = err.fields[0]?.message;
    if (msg !== undefined && msg.length > 0) return msg;
    if (err.detail.length > 0) return err.detail;
  }
  return err instanceof Error && err.message.length > 0 ? err.message : tr('assetDetail.refFailed');
}

function toDiffSide(record: AssetCatalogRecord): AssetDiffSide {
  return {
    asset_id: record.id, folder_id: record.folder_id ?? null, relative_path: record.relative_path,
    kind: record.file.kind, mime: record.file.mime, size_bytes: record.file.size_bytes,
    version: record.version, measures: record.measures ?? null,
  };
}

function usedByInfo(entry: AssetUsedBy, session: Session): { readonly key: string; readonly testId: string; readonly label: string } {
  switch (entry.by) {
    case 'card': {
      const card = session.cards.find((c) => c.id === entry.card_id);
      return { key: `card:${entry.card_id}`, testId: `asset-used-by-card-${entry.card_id}`, label: tr('assetDetail.card', { card: card !== undefined ? `${card.code} · ${card.title}` : entry.card_id }) };
    }
    case 'turn': {
      const turn = session.turns.find((t) => t.id === entry.turn_id);
      return { key: `turn:${entry.turn_id}`, testId: `asset-used-by-turn-${entry.turn_id}`, label: tr('assetDetail.turn', { turn: turn?.title ?? entry.turn_id }) };
    }
    case 'art_direction_reference':
      return { key: `art:${entry.project_id}`, testId: `asset-used-by-art-direction-${entry.project_id}`, label: tr('assetDetail.artRef') };
    default:
      return entry satisfies never;
  }
}

type DetailState =
  | { readonly id: string; readonly kind: 'loaded'; readonly detail: AssetDetailResponse }
  | { readonly id: string; readonly kind: 'error'; readonly message: string };

type RefActionState =
  | { readonly id: string; readonly kind: 'adding' | 'added' }
  | { readonly id: string; readonly kind: 'error'; readonly message: string };

export interface AssetDetailModalProps {
  readonly session: Session;
  readonly asset: AssetCatalogRecord;
  readonly client: AssetCatalogApiClient;
  readonly blobUrl: (hash: Blake3Hash) => string;
  readonly sceneUrl: (assetId: AssetCatalogId, entry: string) => string;
  readonly onClose: () => void;
  readonly projectId?: ProjectId | null | undefined;
  readonly artDirectionClient?: ArtDirectionApiClient | null | undefined;
  readonly inReferences?: boolean | undefined;
  readonly onReferenceAdded?: ((projectId: ProjectId, response: ArtDirectionResponse, addedHash: Blake3Hash) => void) | undefined;
  readonly onNavigateUsedBy?: ((entry: AssetUsedBy) => void) | undefined;
}

/** Modal inspector for one collected asset: iframe-free media viewer, provenance, versions, candidates, usage links, and reference promotion. */
export function AssetDetailModal(props: AssetDetailModalProps): ReactElement {
  const { session, asset, client, blobUrl, sceneUrl, onClose, projectId = null, artDirectionClient = null, inReferences = false, onReferenceAdded, onNavigateUsedBy } = props;
  useI18n();
  const [state, setState] = useState<DetailState | null>(null);
  const [refAction, setRefAction] = useState<RefActionState | null>(null);
  const [comparePick, setComparePick] = useState<{ readonly assetId: string; readonly versionId: string } | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => { mountedRef.current = true; return (): void => { mountedRef.current = false; }; }, []);
  useEffect(() => {
    let cancelled = false;
    client.getSessionAsset(session.id, asset.id).then(
      (detail) => { if (!cancelled) setState({ id: asset.id, kind: 'loaded', detail }); },
      (err: unknown) => { if (!cancelled) setState({ id: asset.id, kind: 'error', message: err instanceof Error ? err.message : tr('assetDetail.unreadFile') }); },
    );
    return (): void => { cancelled = true; };
  }, [client, session.id, asset.id]);

  const current = state !== null && state.id === asset.id ? state : null;
  const detail = current?.kind === 'loaded' ? current.detail : null;
  const active = detail?.asset ?? asset;
  const refState = refAction !== null && refAction.id === asset.id ? refAction : null;
  const contentUrl = client.assetContentUrl(session.id, active.id);
  const previewUrl = active.preview_file != null && isPassiveRasterImageMime(active.preview_file.mime) ? blobUrl(active.preview_file.hash) : null;
  const resolvedSceneUrl = active.file.kind === 'Scene' ? sceneUrl(active.id, detail?.scene?.entry ?? active.file.filename) : null;
  const targetProjectId = projectId !== null && projectId.length > 0 ? projectId : null;
  const canPromote = targetProjectId !== null && artDirectionClient !== null && isReferenceablePicture(active.file);
  const isAdding = refState?.kind === 'adding';
  const folderLine = detail !== null ? formatAssetInProject(detail.in_project) : null;
  const versions = detail !== null ? [...detail.versions].sort((a, b) => b.version - a.version) : [];
  const compared = versions.find((v) => v.id === (comparePick?.assetId === asset.id ? comparePick.versionId : versions[0]?.id)) ?? versions[0] ?? null;
  const canCompare = compared !== null && isPassiveRasterImageMime(active.file.mime) && isPassiveRasterImageMime(compared.file.mime);
  const versionPair: AssetDiffPair | null = canCompare ? { change: 'modified', before: toDiffSide(compared), after: toDiffSide(active) } : null;
  const taken = detail?.made?.taken ?? null;
  const candidates = taken?.candidates ?? [];
  const usedBy = detail?.used_by ?? [];
  const made = detail?.made ?? null;
  const madeSource = made !== null ? formatAssetSource(made.source) : null;
  const madeMeta = made !== null ? [
    tr('assetDetail.try', { n: made.try_number }),
    made.source.from === 'picture' && made.source.size != null ? tr('assetDetail.requested', { size: `${String(made.source.size.width)} × ${String(made.source.size.height)}` }) : null,
    made.source.from === 'picture' && made.source.seed != null && made.source.seed.length > 0 ? tr('assetDetail.seed', { seed: made.source.seed }) : null,
    active.source_path != null && active.source_path.length > 0 ? tr('assetDetail.source', { path: active.source_path }) : null,
  ].filter((p): p is string => p !== null) : [];

  const handleUseAsReference = (): void => {
    if (targetProjectId === null || artDirectionClient === null || inReferences || isAdding) return;
    const [targetId, targetHash] = [active.id, active.file.hash];
    const promote = artDirectionClient.useAssetAsReference.bind(artDirectionClient);
    setRefAction({ id: targetId, kind: 'adding' });
    void promote(targetProjectId, { hash: targetHash, name: active.file.filename }).then(
      (res) => {
        onReferenceAdded?.(targetProjectId, res, targetHash);
        if (mountedRef.current) setRefAction((prev) => (prev?.id === targetId ? { id: targetId, kind: 'added' } : prev));
      },
      (err: unknown) => {
        if (mountedRef.current) setRefAction((prev) => (prev?.id === targetId ? { id: targetId, kind: 'error', message: referenceErrorMessage(err) } : prev));
      },
    );
  };

  return (
    <Dialog open onOpenChange={(open): void => { if (!open) onClose(); }}>
      <DialogContent testId="asset-detail-modal" className="max-w-4xl">
        <DialogHeader>
          <DialogTitle>{active.file.filename}</DialogTitle>
          <DialogDescription className="truncate font-mono">{active.relative_path}</DialogDescription>
        </DialogHeader>

        <div className="flex-1 space-y-5 overflow-y-auto px-5 py-4 text-xs text-foreground">
          <AssetMediaViewer
            key={active.id} handle={active.file} contentUrl={contentUrl} relativePath={active.relative_path}
            sourcePath={active.source_path} measures={active.measures} previewFile={active.preview_file}
            previewUrl={previewUrl} sceneUrl={resolvedSceneUrl} testId="asset-detail-viewer"
          />

          <div className="space-y-1.5">
            <p data-testid="asset-detail-measures" className="tabular-nums text-muted-foreground">
              {assetFacts(active)} · {formatDateTimeStamp(active.collected_at_utc_ms)}
            </p>
            {(active.description ?? '').length > 0 ? <p data-testid="asset-detail-line">{active.description}</p> : null}
            {folderLine !== null ? <p data-testid="asset-detail-folder" className="text-status-warning">{folderLine}</p> : null}
          </div>

          {canPromote ? (
            <div className="space-y-1">
              <div className="flex flex-wrap items-center gap-2">
                <Button variant="secondary" size="sm" disabled={inReferences || isAdding} ariaBusy={isAdding} testId="asset-detail-use-as-reference" onClick={handleUseAsReference}>
                  {tr(inReferences ? 'assetDetail.inRefs' : isAdding ? 'assetDetail.adding' : 'assetDetail.useAsRef')}
                </Button>
                {refState?.kind === 'added' ? (
                  <p role="status" data-testid="asset-detail-reference-added" className="text-xs text-status-success">{tr('assetDetail.refAdded')}</p>
                ) : null}
              </div>
              <FieldErrorText message={refState?.kind === 'error' ? refState.message : null} testId="asset-detail-reference-error" />
            </div>
          ) : null}

          {current === null ? <p className="text-muted-foreground">{tr('assetDetail.loading')}</p> : null}
          {current?.kind === 'error' ? <ErrorBanner title={tr('assetDetail.unreadTitle')} messages={[current.message]} /> : null}
          {detail !== null ? (
            <section className="space-y-1.5">
              <SectionHeading title={tr('assetDetail.howMade')} />
              <p data-testid="asset-detail-made">
                {madeSource === null ? tr('ui.agentCard.notReported') : (
                  <>{madeSource.way}{madeSource.from !== null ? <span className="text-muted-foreground"> · {madeSource.from}</span> : null}</>
                )}
              </p>
              {madeMeta.length > 0 ? <p className="text-2xs tabular-nums text-muted-foreground">{madeMeta.join(' · ')}</p> : null}
            </section>
          ) : null}

          {versions.length > 0 ? (
            <section data-testid="asset-detail-versions" className="space-y-2.5">
              <SectionHeading title={tr('assetDetail.versions')} count={versions.length + 1} />
              {versionPair !== null ? (
                <MediaCompareSlider
                  pair={versionPair} initialMode="side-by-side" testId="asset-version-compare"
                  resolveSideUrl={(side): string => (side.asset_id != null ? client.assetContentUrl(session.id, side.asset_id) : contentUrl)}
                />
              ) : null}
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                {versions.map((v) => {
                  const vm = formatAssetMeasures(v.measures);
                  const activeCmp = canCompare && compared?.id === v.id;
                  return (
                    <div {...part('card')} key={v.id} data-testid={`asset-version-${v.id}`} className="flex items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 tabular-nums text-muted-foreground">
                      <span className="min-w-0 truncate">
                        {tr('assetDetail.version', { n: v.version })} · {formatByteSize(v.file.size_bytes)}{vm !== null ? ` · ${vm}` : ''} · {formatDateTimeStamp(v.collected_at_utc_ms)}
                      </span>
                      <div className="flex shrink-0 items-center gap-1.5">
                        {isPassiveRasterImageMime(active.file.mime) && isPassiveRasterImageMime(v.file.mime) ? (
                          <Button variant={activeCmp ? 'primary' : 'secondary'} size="xs" ariaPressed={activeCmp} testId={`asset-version-compare-btn-${v.id}`} onClick={(): void => { setComparePick({ assetId: asset.id, versionId: v.id }); }}>
                            {tr('assetDetail.compare')}
                          </Button>
                        ) : null}
                        <a {...part('link')} href={client.assetContentUrl(session.id, v.id)} download={v.file.filename} data-testid={`asset-version-download-${v.id}`} className={DOWNLOAD_CLS}>{tr('handover.download')}</a>
                      </div>
                    </div>
                  );
                })}
              </div>
            </section>
          ) : null}

          {candidates.length > 0 ? (
            <section data-testid="asset-detail-candidates" className="space-y-2.5">
              <SectionHeading title={tr('assetDetail.candidates')} count={candidates.length} />
              {taken?.notice != null && taken.notice.length > 0 ? <p className="text-muted-foreground">{taken.notice}</p> : null}
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
                {candidates.map((cand, i) => {
                  const url = blobUrl(cand.hash);
                  return (
                    <div {...part('card')} key={`${cand.hash}-${String(i)}`} data-testid={`asset-candidate-${String(i)}`} className="flex flex-col gap-2 rounded-md border border-border bg-card p-2.5">
                      {isPassiveRasterImageMime(cand.mime) ? (
                        <img {...part('well')} src={url} alt={tr('assetDetail.candidate', { n: i + 1 })} loading="lazy" className="aspect-video w-full rounded-sm bg-muted object-contain" />
                      ) : isPassiveAudioMime(cand.mime) ? (
                        <MediaRangePlayer kind="audio" src={url} label={tr('assetDetail.candidate', { n: i + 1 })} />
                      ) : isPassiveVideoMime(cand.mime) ? (
                        <MediaRangePlayer kind="video" src={url} label={tr('assetDetail.candidate', { n: i + 1 })} />
                      ) : (
                        <div {...part('well')} className="flex aspect-video w-full items-center justify-center rounded-sm bg-muted font-mono text-2xs text-muted-foreground">{cand.mime}</div>
                      )}
                      <div className="flex items-center justify-between gap-2 text-2xs tabular-nums">
                        <div className="flex items-center gap-1.5">
                          <span className="font-medium text-card-foreground">{tr('assetDetail.candidateN', { n: i + 1 })}</span>
                          {i === taken?.taken_index ? <Badge tone="success">{tr('assetDetail.selected')}</Badge> : null}
                        </div>
                        <span className="text-muted-foreground">{formatByteSize(cand.size_bytes)}</span>
                      </div>
                      <a {...part('link')} href={url} download={cand.filename} data-testid={`asset-candidate-download-${String(i)}`} className={`${DOWNLOAD_CLS} w-fit`}>{tr('handover.download')}</a>
                    </div>
                  );
                })}
              </div>
            </section>
          ) : null}

          {usedBy.length > 0 ? (
            <section data-testid="asset-detail-used-by" className="space-y-2">
              <SectionHeading title={tr('assetDetail.usedBy')} count={usedBy.length} />
              <div className="flex flex-wrap gap-2">
                {usedBy.map((entry) => {
                  const info = usedByInfo(entry, session);
                  return (
                    <Button key={info.key} variant="secondary" size="xs" testId={info.testId} onClick={(): void => { onNavigateUsedBy?.(entry); }}>
                      {info.label}
                    </Button>
                  );
                })}
              </div>
            </section>
          ) : null}
        </div>
      </DialogContent>
    </Dialog>
  );
}
