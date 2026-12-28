import { useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent, ReactElement } from 'react';
import { SVG_DIFF_TEXT_MAX_BYTES, isPassiveRasterImageMime } from '@prometheon/contracts';
import type { AssetDiffPair, AssetDiffSide, SpecDiffLineKind } from '@prometheon/contracts';
import { Badge, Button, ToggleGroup, ToggleGroupItem, part, useI18n } from '@prometheon/ui';
import { formatBytes } from '../AssetAndDiffPanel';
import { DIFF_LINE_CLASS, DiffLineRow } from './UnifiedDiffViewer';

export type MediaCompareMode = 'slider' | 'side-by-side';

export interface MediaCompareSliderProps {
  readonly pair: AssetDiffPair;
  readonly resolveSideUrl: (side: AssetDiffSide, which: 'before' | 'after') => string;
  readonly initialMode?: MediaCompareMode | undefined;
  readonly renderAfterSurface?: ((image: ReactElement, side: AssetDiffSide) => ReactElement) | undefined;
  readonly testId?: string | undefined;
}

const SIGN: Readonly<Record<SpecDiffLineKind, string>> = { added: '+', removed: '-', context: ' ' };
const clampPct = (n: number): number => Math.min(100, Math.max(0, Math.round(n)));
const isSvgSide = (side: AssetDiffSide | undefined): boolean =>
  side !== undefined && ((side.mime.split(';')[0] ?? '').trim().toLowerCase() === 'image/svg+xml' || side.svg_text != null);

function diffPlainLines(beforeText: string | null | undefined, afterText: string | null | undefined): readonly { readonly kind: SpecDiffLineKind; readonly text: string }[] {
  const split = (s: string | null | undefined): string[] => (s != null ? s.slice(0, SVG_DIFF_TEXT_MAX_BYTES).split(/\r?\n/) : []);
  const oldLines = split(beforeText);
  const newLines = split(afterText);
  let pre = 0;
  while (pre < oldLines.length && pre < newLines.length && oldLines[pre] === newLines[pre]) pre += 1;
  let suf = 0;
  while (suf < oldLines.length - pre && suf < newLines.length - pre && oldLines[oldLines.length - 1 - suf] === newLines[newLines.length - 1 - suf]) suf += 1;
  return [
    ...oldLines.slice(0, pre).map((text): { readonly kind: SpecDiffLineKind; readonly text: string } => ({ kind: 'context', text })),
    ...oldLines.slice(pre, oldLines.length - suf).map((text): { readonly kind: SpecDiffLineKind; readonly text: string } => ({ kind: 'removed', text })),
    ...newLines.slice(pre, newLines.length - suf).map((text): { readonly kind: SpecDiffLineKind; readonly text: string } => ({ kind: 'added', text })),
    ...oldLines.slice(oldLines.length - suf).map((text): { readonly kind: SpecDiffLineKind; readonly text: string } => ({ kind: 'context', text })),
  ];
}

function sideCaption(label: string, side: AssetDiffSide): string {
  const dims = side.measures?.width_px != null && side.measures.height_px != null ? `${String(side.measures.width_px)}×${String(side.measures.height_px)}` : null;
  return [label, side.version != null ? `v${String(side.version)}` : null, dims, formatBytes(side.size_bytes)]
    .filter((p): p is string => p !== null)
    .join(' · ');
}

/** Before/after raster comparison (slider and side-by-side), Added/Removed badges, and plain-text SVG diff toggle. */
export function MediaCompareSlider(props: MediaCompareSliderProps): ReactElement {
  const { pair, resolveSideUrl, initialMode = 'slider', renderAfterSurface, testId = 'media-compare' } = props;
  const { t } = useI18n();
  const [mode, setMode] = useState<MediaCompareMode>(initialMode);
  const [percent, setPercent] = useState<number>(50);
  const [dragging, setDragging] = useState<boolean>(false);
  const [showSvgDiff, setShowSvgDiff] = useState<boolean>(false);
  const sliderRef = useRef<HTMLDivElement | null>(null);

  const before = pair.change !== 'added' ? pair.before : undefined;
  const after = pair.change !== 'removed' ? pair.after : undefined;
  const hasSvg = isSvgSide(before) || isSvgSide(after);
  const hasSvgText = before?.svg_text != null || after?.svg_text != null;
  const canCompareRaster = pair.change === 'modified' && isPassiveRasterImageMime(pair.before.mime) && isPassiveRasterImageMime(pair.after.mime);

  const moveTo = (clientX: number): void => {
    const rect = sliderRef.current?.getBoundingClientRect();
    if (rect !== undefined && rect.width > 0) setPercent(clampPct(((clientX - rect.left) / rect.width) * 100));
  };

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>): void => {
    if (e.button !== 0) return;
    e.currentTarget.setPointerCapture?.(e.pointerId);
    setDragging(true);
    moveTo(e.clientX);
  };

  const onHandleKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>): void => {
    const step = e.shiftKey ? 10 : 5;
    const next =
      e.key === 'ArrowLeft' || e.key === 'ArrowDown' ? percent - step
      : e.key === 'ArrowRight' || e.key === 'ArrowUp' ? percent + step
      : e.key === 'PageDown' ? percent - 10 : e.key === 'PageUp' ? percent + 10
      : e.key === 'Home' ? 0 : e.key === 'End' ? 100 : null;
    if (next === null) return;
    e.preventDefault();
    setPercent(clampPct(next));
  };

  const renderSingleSide = (side: AssetDiffSide, which: 'before' | 'after', label: string): ReactElement => {
    if (!isPassiveRasterImageMime(side.mime)) {
      return <p {...part('well')} className="rounded-md bg-muted/50 px-3 py-2 text-xs text-muted-foreground">{isSvgSide(side) ? 'SVG is shown only as plain text for safety.' : `${side.relative_path} (${side.mime})`}</p>;
    }
    // Not draggable: a drag of the picture would cancel the pointer that draws a box comment.
    const img = <img {...part('well')} src={resolveSideUrl(side, which)} alt={`${label}: ${side.relative_path}`} loading="lazy" draggable={false} className="block max-h-96 max-w-full rounded-md bg-muted object-contain" />;
    return (
      <figure className="space-y-1">
        <figcaption className="text-2xs tabular-nums text-muted-foreground">{sideCaption(label, side)}</figcaption>
        {which === 'after' && renderAfterSurface !== undefined ? renderAfterSurface(img, side) : img}
      </figure>
    );
  };

  const svgDiffLines = showSvgDiff && hasSvgText ? diffPlainLines(before?.svg_text, after?.svg_text) : [];

  return (
    <div data-testid={testId} className="space-y-2.5">
      <div className="flex flex-wrap items-center gap-2">
        {pair.change === 'added' ? <Badge tone="success" testId="media-compare-badge">{t('mediaCompare.added')}</Badge> : null}
        {pair.change === 'removed' ? <Badge tone="danger" testId="media-compare-badge">{t('mediaCompare.removed')}</Badge> : null}
        {canCompareRaster ? (
          <ToggleGroup value={mode} onValueChange={(next): void => { setMode(next === 'side-by-side' ? 'side-by-side' : 'slider'); }} ariaLabel={t('mediaCompare.layout')}>
            <ToggleGroupItem value="slider" testId="media-compare-mode-slider">{t('mediaCompare.slider')}</ToggleGroupItem>
            <ToggleGroupItem value="side-by-side" testId="media-compare-mode-side-by-side">{t('mediaCompare.sideBySide')}</ToggleGroupItem>
          </ToggleGroup>
        ) : null}
        {hasSvg && hasSvgText ? (
          <Button variant={showSvgDiff ? 'primary' : 'secondary'} size="xs" ariaPressed={showSvgDiff} testId="media-compare-svg-toggle" onClick={(): void => { setShowSvgDiff((prev) => !prev); }}>
            {t(showSvgDiff ? 'mediaCompare.hideSvg' : 'mediaCompare.showSvg')}
          </Button>
        ) : null}
        {canCompareRaster && mode === 'slider' ? (
          <span data-testid="media-compare-percent" className="ml-auto font-mono text-2xs tabular-nums text-muted-foreground">{`${String(percent)}%`}</span>
        ) : null}
      </div>

      {pair.change === 'added' ? renderSingleSide(pair.after, 'after', t('mediaCompare.after')) : null}
      {pair.change === 'removed' ? renderSingleSide(pair.before, 'before', t('mediaCompare.before')) : null}
      {pair.change === 'modified' && canCompareRaster && mode === 'side-by-side' ? (
        <div data-testid="media-compare-side-by-side" className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          {renderSingleSide(pair.before, 'before', t('mediaCompare.before'))}
          {renderSingleSide(pair.after, 'after', t('mediaCompare.after'))}
        </div>
      ) : null}
      {pair.change === 'modified' && canCompareRaster && mode === 'slider' ? (
        <div
          {...part('well')}
          ref={sliderRef} data-testid="media-compare-slider"
          onPointerDown={onPointerDown}
          onPointerMove={(e): void => { if (dragging) moveTo(e.clientX); }}
          onPointerUp={(): void => { setDragging(false); }}
          onPointerCancel={(): void => { setDragging(false); }}
          className="relative inline-block max-w-full cursor-ew-resize select-none overflow-hidden rounded-md bg-muted"
        >
          <img src={resolveSideUrl(pair.after, 'after')} alt={`After: ${pair.after.relative_path}`} draggable={false} className="block max-h-96 max-w-full object-contain" />
          <img src={resolveSideUrl(pair.before, 'before')} alt={`Before: ${pair.before.relative_path}`} draggable={false} style={{ clipPath: `inset(0 ${String(100 - percent)}% 0 0)` }} className="pointer-events-none absolute inset-0 h-full w-full object-contain" />
          <span {...part('pill', { tone: 'neutral' })} className="pointer-events-none absolute left-2 top-2 rounded-sm bg-popover/90 px-1.5 py-0.5 text-3xs font-medium text-popover-foreground">{t('mediaCompare.before')}</span>
          <span {...part('pill', { tone: 'neutral' })} className="pointer-events-none absolute right-2 top-2 rounded-sm bg-popover/90 px-1.5 py-0.5 text-3xs font-medium text-popover-foreground">{t('mediaCompare.after')}</span>
          <div
            role="slider" tabIndex={0} data-testid="media-compare-handle" aria-label={t('mediaCompare.split')}
            aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent} onKeyDown={onHandleKeyDown}
            style={{ left: `${String(percent)}%` }}
            className="absolute inset-y-0 w-0.5 -translate-x-1/2 bg-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <span {...part('resize-handle', { variant: 'vertical' })} className="absolute left-1/2 top-1/2 flex h-7 w-4 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-sm border border-border bg-popover text-3xs font-semibold text-popover-foreground shadow-sm">⇆</span>
          </div>
        </div>
      ) : null}
      {pair.change === 'modified' && !canCompareRaster && !showSvgDiff ? (
        <p {...part('well')} className="rounded-md bg-muted/50 px-3 py-2 text-xs text-muted-foreground">
          {hasSvg ? 'SVG is not rendered inline for safety. Toggle plain-text SVG diff to inspect changes.' : `${pair.after.relative_path} (${pair.after.mime})`}
        </p>
      ) : null}
      {showSvgDiff && hasSvgText ? (
        <pre {...part('code')} data-testid="media-compare-svg-diff" className="max-h-80 overflow-auto rounded-md bg-muted p-2 font-mono text-2xs leading-5">
          {svgDiffLines.map((line, i) => (
            <DiffLineRow key={i} kind={line.kind} className={DIFF_LINE_CLASS[line.kind]} sign={SIGN[line.kind]}>{line.text.length > 0 ? line.text : ' '}</DiffLineRow>
          ))}
        </pre>
      ) : null}
    </div>
  );
}
