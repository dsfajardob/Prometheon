import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import {
  isPassiveAudioMime, isPassiveMediaMime, isPassiveRasterImageMime, isPassiveVideoMime,
} from '@prometheon/contracts';
import type {
  AssetCatalogId, AssetCatalogRecord, AssetDetailResponse, AssetDiffPair, AssetDiffSide, AssetKind, Blake3Hash,
  CardDiffFile, MediaCommentAnchor, NewReviewComment, ReviewComment, ReviewCommentId, ReviewCommentPatch,
  SelectCandidateRequest, SelectCandidateResponse,
} from '@prometheon/contracts';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Badge, Button, getLocale, translate, useI18n,
} from '@prometheon/ui';
import { AssetMediaViewer, MediaRangePlayer } from '../outputs/AssetOutputRenderer';
import { MediaCompareSlider } from '../outputs/MediaCompareSlider';
import { MediaPinOverlay } from '../outputs/MediaPinOverlay';
import type { MediaCandidateOption, MediaPinItem } from '../outputs/MediaPinOverlay';
import { InlineCommentComposer, InlineCommentThread } from './InlineCommentThread';
import { mediaAnchorChipText, mediaAnchorDetailText } from './mediaAnchorText';

export type MediaDiffSide = 'base' | 'head';

/** Read-only catalog/diff-pair lookups and candidate-swap callback supplied by `canvas`. */
export interface CardDiffMediaSupport {
  readonly assets: readonly AssetCatalogRecord[];
  readonly loadDiffPair?: ((assetId: AssetCatalogId) => Promise<AssetDiffPair>) | undefined;
  readonly loadAssetDetail?: ((assetId: AssetCatalogId) => Promise<AssetDetailResponse>) | undefined;
  readonly assetContentUrl?: ((assetId: AssetCatalogId) => string) | undefined;
  readonly assetSceneUrl?: ((assetId: AssetCatalogId, entry: string) => string) | undefined;
  readonly blobUrl?: ((hash: Blake3Hash) => string) | undefined;
  readonly onSelectCandidate?: ((req: SelectCandidateRequest) => Promise<SelectCandidateResponse>) | undefined;
}

export interface CardMediaDiffBlockProps {
  readonly file: CardDiffFile;
  readonly headSha: string;
  readonly rawUrl: (path: string, side: MediaDiffSide) => string;
  readonly asset?: AssetCatalogRecord | undefined;
  readonly media?: CardDiffMediaSupport | undefined;
  readonly comments: readonly ReviewComment[];
  readonly onCreateComment?: ((comment: NewReviewComment) => Promise<void>) | undefined;
  readonly onUpdateComment?: ((commentId: ReviewCommentId, patch: ReviewCommentPatch) => Promise<void>) | undefined;
  readonly onDeleteComment?: ((commentId: ReviewCommentId) => Promise<void>) | undefined;
}

const EXT_MEDIA: Readonly<Record<string, { readonly kind: AssetKind; readonly mime: string }>> = {
  png: { kind: 'Image', mime: 'image/png' }, jpg: { kind: 'Image', mime: 'image/jpeg' }, jpeg: { kind: 'Image', mime: 'image/jpeg' },
  gif: { kind: 'Image', mime: 'image/gif' }, webp: { kind: 'Image', mime: 'image/webp' }, svg: { kind: 'Image', mime: 'image/svg+xml' },
  wav: { kind: 'Audio', mime: 'audio/wav' }, ogg: { kind: 'Audio', mime: 'audio/ogg' }, mp3: { kind: 'Audio', mime: 'audio/mpeg' },
  flac: { kind: 'Audio', mime: 'audio/flac' }, m4a: { kind: 'Audio', mime: 'audio/mp4' },
  mp4: { kind: 'Video', mime: 'video/mp4' }, mov: { kind: 'Video', mime: 'video/quicktime' }, webm: { kind: 'Video', mime: 'video/webm' },
};
const CATALOG_MEDIA_KINDS: ReadonlySet<AssetKind> = new Set(['Image', 'Audio', 'Video', 'Scene', 'Model3d', 'Binary', 'Font']);
const isSvgMime = (mime: string): boolean => (mime.split(';')[0] ?? '').trim().toLowerCase() === 'image/svg+xml';
const extOf = (path: string): string => { const dot = path.lastIndexOf('.'); return dot >= 0 ? path.slice(dot + 1).toLowerCase() : ''; };
const inferMedia = (file: CardDiffFile): { readonly kind: AssetKind; readonly mime: string } | null =>
  EXT_MEDIA[extOf(file.path)] ?? (file.is_image ? { kind: 'Image', mime: 'image/png' } : null);

/** Finds the latest matching catalog record for a diff file (exact path or Scene entry file). */
export function matchCatalogAsset(file: CardDiffFile, assets: readonly AssetCatalogRecord[] | undefined): AssetCatalogRecord | undefined {
  if (assets === undefined || assets.length === 0) return undefined;
  const targets = new Set<string>([file.path, ...(file.old_path != null ? [file.old_path] : [])]);
  let best: AssetCatalogRecord | undefined;
  for (const item of assets) {
    if (!targets.has(item.relative_path) && !(item.file.kind === 'Scene' && targets.has(`${item.relative_path}/${item.file.filename}`))) continue;
    if (best === undefined || item.version > best.version) best = item;
  }
  return best;
}

/** True when a diff file should render via `CardMediaDiffBlock` instead of text hunks or a generic binary notice. */
export function isMediaDiffFile(file: CardDiffFile, asset: AssetCatalogRecord | undefined): boolean {
  if (file.is_image) return true;
  if (asset !== undefined) return CATALOG_MEDIA_KINDS.has(asset.file.kind) || isPassiveMediaMime(asset.file.mime) || isSvgMime(asset.file.mime) || file.is_binary;
  return extOf(file.path) === 'svg' || (file.is_binary && inferMedia(file) !== null);
}

function svgTextFromHunks(file: CardDiffFile, side: 'before' | 'after'): string | null {
  if (file.hunks == null || file.hunks.length === 0) return null;
  const skip = side === 'before' ? 'added' : 'removed';
  return file.hunks.flatMap((h) => h.lines.filter((l) => l.kind !== skip).map((l) => l.text)).join('\n');
}

function buildFallbackPair(file: CardDiffFile, asset: AssetCatalogRecord | undefined): AssetDiffPair {
  const inferred = inferMedia(file) ?? { kind: 'Binary' as const, mime: 'application/octet-stream' };
  const kind = asset?.file.kind ?? inferred.kind;
  const mime = asset?.file.mime ?? inferred.mime;
  const side = (which: 'before' | 'after'): AssetDiffSide => ({
    ...(which === 'after' && asset !== undefined ? { asset_id: asset.id, version: asset.version, measures: asset.measures ?? null } : {}),
    relative_path: which === 'before' ? (file.old_path ?? file.path) : file.path, kind, mime,
    size_bytes: which === 'after' ? (asset?.file.size_bytes ?? 0) : 0,
    ...(isSvgMime(mime) ? { svg_text: svgTextFromHunks(file, which) } : {}),
  });
  return file.status === 'added' ? { change: 'added', after: side('after') }
    : file.status === 'deleted' ? { change: 'removed', before: side('before') }
    : { change: 'modified', before: side('before'), after: side('after') };
}

/** Media diff block for card review: image compare + pins, SVG text diff, Range audio/video, new-tab scenes, 3D/binary viewers, and candidate switching. */
export function CardMediaDiffBlock(props: CardMediaDiffBlockProps): ReactElement {
  const { file, headSha, rawUrl, asset, media, comments, onCreateComment, onUpdateComment, onDeleteComment } = props;
  const { t } = useI18n();
  const [loaded, setLoaded] = useState<{ readonly id: string; readonly pair?: AssetDiffPair; readonly detail?: AssetDetailResponse } | null>(null);
  const [activePinId, setActivePinId] = useState<string | null>(null);
  const [pendingAnchor, setPendingAnchor] = useState<MediaCommentAnchor | null>(null);
  const [chosen, setChosen] = useState<{ readonly id: string; readonly index: number } | null>(null);
  const [swapBusy, setSwapBusy] = useState<boolean>(false);
  // The candidate asked about: a swap is asked once, in words, before it changes the card.
  const [confirmIndex, setConfirmIndex] = useState<number | null>(null);
  const [swapError, setSwapError] = useState<string | null>(null);

  const assetId = asset?.id;
  const loadDiffPair = media?.loadDiffPair;
  const loadAssetDetail = media?.loadAssetDetail;

  useEffect(() => {
    if (assetId === undefined) return undefined;
    let cancelled = false;
    void loadDiffPair?.(assetId).then((pair) => { if (!cancelled) setLoaded((p) => (p?.id === assetId ? { ...p, pair } : { id: assetId, pair })); }, () => undefined);
    void loadAssetDetail?.(assetId).then((detail) => { if (!cancelled) setLoaded((p) => (p?.id === assetId ? { ...p, detail } : { id: assetId, detail })); }, () => undefined);
    return (): void => { cancelled = true; };
  }, [assetId, loadDiffPair, loadAssetDetail]);

  const currentLoaded = assetId !== undefined && loaded?.id === assetId ? loaded : null;
  const pair = useMemo<AssetDiffPair>(() => currentLoaded?.pair ?? buildFallbackPair(file, asset), [currentLoaded, file, asset]);
  const detail = currentLoaded?.detail ?? null;
  const afterSide = pair.change !== 'removed' ? pair.after : undefined;
  const beforeSide = pair.change !== 'added' ? pair.before : undefined;
  const primarySide = afterSide ?? beforeSide;
  const measures = afterSide?.measures ?? asset?.measures ?? beforeSide?.measures ?? null;
  const effectiveMime = primarySide?.mime ?? asset?.file.mime ?? 'application/octet-stream';
  const effectiveKind = primarySide?.kind ?? asset?.file.kind ?? 'Binary';

  const resolveSideUrl = (side: AssetDiffSide, which: 'before' | 'after'): string =>
    side.asset_id != null && media?.assetContentUrl !== undefined ? media.assetContentUrl(side.asset_id) : rawUrl(side.relative_path, which === 'before' ? 'base' : 'head');

  const pins = useMemo<readonly MediaPinItem[]>(() => [
    ...comments.flatMap((c): MediaPinItem[] =>
      c.media_anchor != null && (c.media_anchor.kind === 'image_point' || c.media_anchor.kind === 'image_box') ? [{ id: c.id, anchor: c.media_anchor, label: c.body }] : []),
    ...(pendingAnchor !== null && (pendingAnchor.kind === 'image_point' || pendingAnchor.kind === 'image_box') ? [{ id: 'pending', anchor: pendingAnchor, label: translate(getLocale(), 'mediaDiff.newComment') }] : []),
  ], [comments, pendingAnchor]);

  const taken = detail?.made?.taken ?? null;
  const activeCandidateIndex = assetId !== undefined && chosen?.id === assetId ? chosen.index : taken?.taken_index;
  const candidates = useMemo<readonly MediaCandidateOption[] | undefined>(() => (
    taken === null || taken.candidates.length < 2 ? undefined : taken.candidates.map((h, index) => ({
      index, selected: index === taken.taken_index,
      ...(isPassiveRasterImageMime(h.mime) && media?.blobUrl !== undefined ? { previewUrl: media.blobUrl(h.hash) } : {}),
    }))
  ), [taken, media]);

  const handleSelectCandidate = (candidateIndex: number): void => {
    if (asset === undefined || media?.onSelectCandidate === undefined || swapBusy || candidateIndex === activeCandidateIndex) return;
    setConfirmIndex(candidateIndex);
  };

  const confirmSwap = (): void => {
    const onSelect = media?.onSelectCandidate;
    const candidateIndex = confirmIndex;
    setConfirmIndex(null);
    if (asset === undefined || onSelect === undefined || candidateIndex === null) return;
    setSwapBusy(true);
    setSwapError(null);
    void onSelect({ asset_id: asset.id, candidate_index: candidateIndex })
      .then((res) => { setChosen({ id: asset.id, index: res.swap.candidate_index }); })
      .catch((err: unknown) => { setSwapError(err instanceof Error ? err.message : translate(getLocale(), 'mediaDiff.swapFailed')); })
      .finally(() => { setSwapBusy(false); });
  };

  const canPin = onCreateComment !== undefined && pair.change !== 'removed';
  const startPin = (anchor: MediaCommentAnchor): void => { setPendingAnchor(anchor); setActivePinId('pending'); };
  const isRasterOrSvg = isPassiveRasterImageMime(effectiveMime) || isSvgMime(effectiveMime)
    || (beforeSide !== undefined && (isPassiveRasterImageMime(beforeSide.mime) || isSvgMime(beforeSide.mime)));
  const rangeKind = effectiveKind === 'Audio' || isPassiveAudioMime(effectiveMime) ? 'audio'
    : effectiveKind === 'Video' || isPassiveVideoMime(effectiveMime) ? 'video' : null;

  let viewer: ReactElement;
  if (isRasterOrSvg) {
    viewer = (
      <MediaCompareSlider
        pair={pair} resolveSideUrl={resolveSideUrl} initialMode="side-by-side"
        renderAfterSurface={(image, side): ReactElement => (
          <MediaPinOverlay
            pins={pins} measures={side.measures ?? measures} activePinId={pendingAnchor !== null ? 'pending' : activePinId}
            onSelectPin={setActivePinId} onCreatePin={canPin ? startPin : undefined}
            candidates={candidates} activeCandidateIndex={activeCandidateIndex}
            onSelectCandidate={media?.onSelectCandidate !== undefined ? handleSelectCandidate : undefined}
          >
            {image}
          </MediaPinOverlay>
        )}
      />
    );
  } else if (rangeKind !== null) {
    viewer = (
      <div className="space-y-2.5">
        {pair.change === 'added' ? <Badge tone="success" testId="media-compare-badge">{t('mediaCompare.added')}</Badge> : null}
        {pair.change === 'removed' ? <Badge tone="danger" testId="media-compare-badge">{t('mediaCompare.removed')}</Badge> : null}
        <div className={pair.change === 'modified' ? 'grid grid-cols-1 gap-3 sm:grid-cols-2' : undefined}>
          {beforeSide !== undefined ? (
            <div className="space-y-1">
              <p className="text-[11px] text-muted-foreground">{t('mediaCompare.before')}</p>
              <MediaRangePlayer kind={rangeKind} src={resolveSideUrl(beforeSide, 'before')} label={t('mediaDiff.beforePath', { path: beforeSide.relative_path })} durationMs={beforeSide.measures?.duration_ms} testId={`media-${rangeKind}-before`} />
            </div>
          ) : null}
          {afterSide !== undefined ? (
            <div className="space-y-1">
              {pair.change === 'modified' ? <p className="text-[11px] text-muted-foreground">{t('mediaCompare.after')}</p> : null}
              <MediaRangePlayer kind={rangeKind} src={resolveSideUrl(afterSide, 'after')} label={t('mediaDiff.afterPath', { path: afterSide.relative_path })} durationMs={afterSide.measures?.duration_ms ?? asset?.measures?.duration_ms} onPinTimestamp={canPin ? startPin : undefined} testId={`media-${rangeKind}-after`} />
            </div>
          ) : null}
        </div>
      </div>
    );
  } else {
    const contentUrl = asset !== undefined && media?.assetContentUrl !== undefined ? media.assetContentUrl(asset.id) : rawUrl(file.path, pair.change === 'removed' ? 'base' : 'head');
    const handle = asset?.file ?? { hash: file.patch_hash, kind: effectiveKind, mime: effectiveMime, size_bytes: primarySide?.size_bytes ?? 0, filename: file.path.slice(file.path.lastIndexOf('/') + 1), producer_node: '' };
    const sceneUrl = asset !== undefined && handle.kind === 'Scene' && media?.assetSceneUrl !== undefined ? media.assetSceneUrl(asset.id, detail?.scene?.entry ?? handle.filename) : undefined;
    const previewFile = asset?.preview_file ?? detail?.asset.preview_file ?? null;
    viewer = (
      <AssetMediaViewer
        handle={handle} contentUrl={contentUrl} relativePath={asset?.relative_path ?? file.path}
        sourcePath={asset?.source_path ?? detail?.asset.source_path} measures={measures}
        previewFile={previewFile} previewUrl={previewFile !== null && media?.blobUrl !== undefined ? media.blobUrl(previewFile.hash) : null} sceneUrl={sceneUrl}
      />
    );
  }

  return (
    <div data-testid={`card-media-diff-${file.path}`} className="space-y-2.5 p-3">
      {viewer}
      {!isRasterOrSvg && candidates !== undefined ? (
        <div data-testid="media-candidate-switcher" className="flex flex-wrap items-center gap-1.5">
          {candidates.map((c) => {
            const isActive = activeCandidateIndex !== undefined ? activeCandidateIndex === c.index : c.selected === true;
            return (
              <Button key={c.index} variant={isActive ? 'primary' : 'secondary'} size="xs" ariaPressed={isActive} disabled={swapBusy} testId={`media-candidate-${String(c.index)}`} onClick={(): void => { handleSelectCandidate(c.index); }} className="tabular-nums">
                <span>{c.label ?? t('mediaDiff.candidate', { n: c.index + 1 })}</span>
                {c.selected === true ? <span className="text-[10px] opacity-80">{t('mediaDiff.taken')}</span> : null}
              </Button>
            );
          })}
        </div>
      ) : null}
      {swapError !== null ? <p role="alert" data-testid="media-candidate-error" className="text-xs text-status-error">{swapError}</p> : null}
      <AlertDialog open={confirmIndex !== null} onOpenChange={(open): void => { if (!open) setConfirmIndex(null); }}>
        <AlertDialogContent testId="media-candidate-confirm">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('mediaDiff.useQuestion', { n: (confirmIndex ?? 0) + 1 })}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('mediaDiff.useBody', { n: (confirmIndex ?? 0) + 1, path: file.path })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" testId="media-candidate-confirm-cancel" onClick={(): void => { setConfirmIndex(null); }}>{t('ui.common.cancel')}</Button>
            <Button variant="primary" size="sm" testId="media-candidate-confirm-use" onClick={confirmSwap}>{t('mediaDiff.use', { n: (confirmIndex ?? 0) + 1 })}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      {pendingAnchor !== null && onCreateComment !== undefined ? (
        <InlineCommentComposer
          label={mediaAnchorChipText(pendingAnchor, measures).label} submitLabel={t('cardDiff.comment')}
          ariaLabel={t('cardDiff.commentOn', { path: file.path, lines: mediaAnchorDetailText(pendingAnchor, measures) })}
          onSubmit={async (body): Promise<void> => {
            await onCreateComment({
              commit_sha: headSha, path: file.path, side: 'New', start_line: 0, end_line: 0, line_text: '', body,
              ...(asset !== undefined ? { asset_id: asset.id } : {}), media_anchor: pendingAnchor,
            });
            setPendingAnchor(null);
            setActivePinId(null);
          }}
          onCancel={(): void => { setPendingAnchor(null); setActivePinId(null); }}
        />
      ) : null}
      {comments.length > 0 ? (
        <div data-testid={`media-comments-${file.path}`} className="space-y-1.5">
          {comments.map((c) => (
            <InlineCommentThread key={c.id} comment={c} measures={measures} highlighted={activePinId === c.id} onUpdate={onUpdateComment} onDelete={onDeleteComment} />
          ))}
        </div>
      ) : null}
    </div>
  );
}
