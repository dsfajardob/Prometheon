import { useRef, useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import { formatTimestampMs, isPassiveAudioMime, isPassiveRasterImageMime, isPassiveVideoMime } from '@prometheon/contracts';
import type { AssetHandle, AssetMeasures, MediaCommentAnchor, OutputRendererProps } from '@prometheon/contracts';
import { Badge, Button, part, useI18n } from '@prometheon/ui';
import { buildAssetUrl, formatBytes } from '../AssetAndDiffPanel';
import { MediaPinOverlay } from './MediaPinOverlay';
import type { MediaCandidateOption, MediaPinItem } from './MediaPinOverlay';
import { OutputFrame } from './OutputFrame';
import { renderPlainValue } from './PlainOutputRenderer';

export type TimestampPinAnchor = Extract<MediaCommentAnchor, { readonly kind: 'media_timestamp' }>;

export interface MediaRangePlayerProps {
  readonly kind: 'audio' | 'video';
  readonly src: string;
  readonly label: string;
  readonly durationMs?: number | null | undefined;
  readonly onPinTimestamp?: ((anchor: TimestampPinAnchor) => void) | undefined;
  readonly testId?: string | undefined;
}

export interface AssetMediaViewerProps {
  readonly handle: AssetHandle;
  readonly contentUrl: string;
  readonly relativePath?: string | undefined;
  readonly sourcePath?: string | null | undefined;
  readonly measures?: AssetMeasures | null | undefined;
  readonly previewFile?: AssetHandle | null | undefined;
  readonly previewUrl?: string | null | undefined;
  readonly sceneUrl?: string | null | undefined;
  readonly pins?: readonly MediaPinItem[] | undefined;
  readonly activePinId?: string | null | undefined;
  readonly onSelectPin?: ((pinId: string) => void) | undefined;
  readonly onCreatePin?: ((anchor: MediaCommentAnchor) => void) | undefined;
  readonly candidates?: readonly MediaCandidateOption[] | undefined;
  readonly activeCandidateIndex?: number | undefined;
  readonly onSelectCandidate?: ((candidateIndex: number) => void) | undefined;
  readonly onPinTimestamp?: ((anchor: TimestampPinAnchor) => void) | undefined;
  readonly testId?: string | undefined;
}

/** Inline HTML5 audio/video Range player with current-time readout and "Pin comment". */
export function MediaRangePlayer(props: MediaRangePlayerProps): ReactElement {
  const { kind, src, label, durationMs, onPinTimestamp, testId } = props;
  const { t } = useI18n();
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const [timeMs, setTimeMs] = useState<number>(0);

  const readCurrentMs = (): number => {
    const sec = (kind === 'audio' ? audioRef.current : videoRef.current)?.currentTime ?? 0;
    return Number.isFinite(sec) && sec > 0 ? Math.round(sec * 1000) : 0;
  };
  const syncTime = (): void => { setTimeMs(readCurrentMs()); };

  return (
    <div data-testid={testId ?? `media-${kind}-player-wrap`} className="space-y-2">
      {kind === 'audio' ? (
        <audio ref={audioRef} controls preload="metadata" src={src} aria-label={label} data-testid="media-audio-player" onTimeUpdate={syncTime} onSeeked={syncTime} className="w-full" />
      ) : (
        <video {...part('well')} ref={videoRef} controls preload="metadata" src={src} aria-label={label} data-testid="media-video-player" onTimeUpdate={syncTime} onSeeked={syncTime} className="max-h-96 w-full rounded-md bg-muted" />
      )}
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
        <span data-testid="media-player-time" className="font-mono tabular-nums text-muted-foreground">
          {durationMs != null && durationMs > 0 ? `${formatTimestampMs(timeMs)} / ${formatTimestampMs(durationMs)}` : formatTimestampMs(timeMs)}
        </span>
        {onPinTimestamp !== undefined ? (
          <Button variant="secondary" size="xs" testId="media-pin-timestamp-btn" onClick={(): void => { onPinTimestamp({ kind: 'media_timestamp', start_ms: readCurrentMs() }); }}>
            {t('assetOutput.pin')}
          </Button>
        ) : null}
      </div>
    </div>
  );
}

function formatMeasures(m: AssetMeasures | null | undefined): string | null {
  if (m == null) return null;
  const parts = [
    m.width_px != null && m.height_px != null ? `${String(m.width_px)}×${String(m.height_px)} px` : null,
    m.duration_ms != null && m.duration_ms > 0 ? formatTimestampMs(m.duration_ms) : null,
    m.file_count != null ? `${String(m.file_count)} files` : null,
  ].filter((p): p is string => p !== null);
  return parts.length > 0 ? parts.join(' · ') : null;
}

/** Safe iframe-free viewer for kept assets: raster, Range audio/video, new-tab Scene, or 3D/other preview + actions. */
export function AssetMediaViewer(props: AssetMediaViewerProps): ReactElement {
  const { handle, contentUrl, relativePath, sourcePath, measures, previewFile, previewUrl, sceneUrl, pins, activePinId, onSelectPin, onCreatePin, candidates, activeCandidateIndex, onSelectCandidate, onPinTimestamp, testId = 'asset-media-viewer' } = props;
  const [copied, setCopied] = useState<boolean>(false);
  const { t } = useI18n();
  const displayPath = relativePath ?? handle.filename;
  const pinTime = onPinTimestamp ?? (onCreatePin !== undefined ? (a: TimestampPinAnchor): void => { onCreatePin(a); } : undefined);
  const showPreview = previewUrl != null && previewUrl.length > 0 && (previewFile == null || isPassiveRasterImageMime(previewFile.mime));

  let body: ReactElement | null = null;
  if (isPassiveRasterImageMime(handle.mime)) {
    body = (
      <MediaPinOverlay pins={pins} measures={measures} activePinId={activePinId} onSelectPin={onSelectPin} onCreatePin={onCreatePin} candidates={candidates} activeCandidateIndex={activeCandidateIndex} onSelectCandidate={onSelectCandidate}>
        <img {...part('well')} src={contentUrl} alt={displayPath} loading="lazy" data-testid="asset-media-image" className="block max-h-96 max-w-full rounded-md bg-muted object-contain" />
      </MediaPinOverlay>
    );
  } else if (isPassiveAudioMime(handle.mime)) {
    body = <MediaRangePlayer kind="audio" src={contentUrl} label={displayPath} durationMs={measures?.duration_ms} onPinTimestamp={pinTime} />;
  } else if (isPassiveVideoMime(handle.mime)) {
    body = <MediaRangePlayer kind="video" src={contentUrl} label={displayPath} durationMs={measures?.duration_ms} onPinTimestamp={pinTime} />;
  } else if (handle.kind === 'Scene') {
    body = (
      <div {...part('well')} data-testid="asset-scene-card" className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-muted/40 p-3 text-xs">
        <span className="text-muted-foreground">{t('assetOutput.scene')}</span>
        <a {...part('button', { variant: 'primary', size: 'sm' })} href={sceneUrl ?? contentUrl} target="_blank" rel="noopener noreferrer" data-testid="asset-scene-open-tab" className="inline-flex h-7 items-center rounded-md bg-primary-solid px-2.5 text-xs font-medium text-primary-solid-foreground transition-opacity hover:brightness-110 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
          {t('assetPanel.openTab')}
        </a>
      </div>
    );
  } else if (showPreview) {
    body = <img {...part('well')} src={previewUrl} alt={t('assetOutput.previewOf', { path: displayPath })} loading="lazy" data-testid="asset-preview-image" className="block max-h-72 max-w-full rounded-md bg-muted object-contain" />;
  }

  return (
    <div data-testid={testId} className="space-y-2.5 text-xs">
      {body}
      <div {...part('well')} className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/40 px-2.5 py-2">
        <div className="min-w-0 flex-1 space-y-0.5">
          <div className="flex flex-wrap items-center gap-1.5">
            <Badge tone="neutral">{handle.kind}</Badge>
            <span data-testid="asset-path-label" className="truncate font-mono font-medium text-foreground" title={displayPath}>{displayPath}</span>
          </div>
          <p className="font-mono text-2xs tabular-nums text-muted-foreground">
            {[handle.mime, formatBytes(handle.size_bytes), formatMeasures(measures), sourcePath != null ? t('assetOutput.source', { path: sourcePath }) : null]
              .filter((p): p is string => p !== null)
              .join(' · ')}
          </p>
        </div>
        <div className="flex items-center gap-1.5">
          <Button variant="secondary" size="xs" testId="asset-copy-path-btn" onClick={(): void => { void navigator.clipboard?.writeText(displayPath).then(() => { setCopied(true); }).catch(() => undefined); }}>
            {t(copied ? 'xterm.copied' : 'assetOutput.copyPath')}
          </Button>
          <a {...part('button', { variant: 'secondary', size: 'xs' })} href={contentUrl} download={handle.filename} data-testid="asset-download-link" className="inline-flex h-6 items-center rounded-sm bg-secondary px-2 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
            {t('invocation.download')}
          </a>
        </div>
      </div>
    </div>
  );
}

/** Lazy `OutputRendererPlugin` component for `OutputKind` `'Asset'`. */
export const AssetOutputRenderer: ComponentType<OutputRendererProps> = ({ value, check, apiBaseUrl }: OutputRendererProps): ReactElement => (
  <OutputFrame value={value} check={check} testId="output-renderer-asset">
    {value !== null && value !== 'Skip'
      ? 'Asset' in value ? <AssetMediaViewer handle={value.Asset} contentUrl={buildAssetUrl(apiBaseUrl, value.Asset.hash)} /> : renderPlainValue(value, apiBaseUrl)
      : null}
  </OutputFrame>
);

export default AssetOutputRenderer;
