import { useRef, useState } from 'react';
import type { PointerEvent as ReactPointerEvent, ReactElement, ReactNode } from 'react';
import { validateMediaAnchor } from '@prometheon/contracts';
import type { AssetMeasures, MediaCommentAnchor } from '@prometheon/contracts';
import { Button, part, useI18n } from '@prometheon/ui';
import { mediaAnchorDetailText } from '../diff/mediaAnchorText';

export interface MediaPinItem {
  readonly id: string;
  readonly anchor: MediaCommentAnchor;
  readonly label?: string | undefined;
}

export interface MediaCandidateOption {
  readonly index: number;
  readonly label?: string | undefined;
  readonly previewUrl?: string | undefined;
  readonly selected?: boolean | undefined;
}

export interface MediaPinOverlayProps {
  readonly children: ReactNode;
  readonly pins?: readonly MediaPinItem[] | undefined;
  readonly measures?: AssetMeasures | null | undefined;
  readonly activePinId?: string | null | undefined;
  readonly onSelectPin?: ((pinId: string) => void) | undefined;
  readonly onCreatePin?: ((anchor: MediaCommentAnchor) => void) | undefined;
  readonly candidates?: readonly MediaCandidateOption[] | undefined;
  readonly activeCandidateIndex?: number | undefined;
  readonly onSelectCandidate?: ((candidateIndex: number) => void) | undefined;
  readonly testId?: string | undefined;
}

interface BoxDraft { readonly startX: number; readonly startY: number; readonly curX: number; readonly curY: number }

const DRAG_MIN = 0.015;
const clamp01 = (n: number): number => Math.min(1, Math.max(0, Number(n.toFixed(4))));
const pct = (n: number): string => `${String(n * 100)}%`;

function normPoint(el: HTMLDivElement, cx: number, cy: number): { readonly x: number; readonly y: number } | null {
  const rect = el.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0 ? { x: clamp01((cx - rect.left) / rect.width), y: clamp01((cy - rect.top) / rect.height) } : null;
}

function draftToAnchor(d: BoxDraft): MediaCommentAnchor {
  const dx = Math.abs(d.curX - d.startX);
  const dy = Math.abs(d.curY - d.startY);
  if (dx >= DRAG_MIN || dy >= DRAG_MIN) {
    const x = Math.min(d.startX, d.curX);
    const y = Math.min(d.startY, d.curY);
    return { kind: 'image_box', x_norm: x, y_norm: y, width_norm: clamp01(Math.min(1 - x, Math.max(0.01, dx))), height_norm: clamp01(Math.min(1 - y, Math.max(0.01, dy))) };
  }
  return { kind: 'image_point', x_norm: d.startX, y_norm: d.startY };
}

/** Draws point/box pins over a media surface, creates pins by click/drag, and renders candidate switchers. */
export function MediaPinOverlay(props: MediaPinOverlayProps): ReactElement {
  const { children, pins = [], measures, activePinId, onSelectPin, onCreatePin, candidates, activeCandidateIndex, onSelectCandidate, testId = 'media-pin-overlay' } = props;
  const surfaceRef = useRef<HTMLDivElement | null>(null);
  const { t } = useI18n();
  const [draft, setDraft] = useState<BoxDraft | null>(null);

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>): void => {
    if (onCreatePin === undefined || e.button !== 0 || surfaceRef.current === null) return;
    if (e.target instanceof Element && e.target.closest('[data-media-pin]') !== null) return;
    const pt = normPoint(surfaceRef.current, e.clientX, e.clientY);
    if (pt === null) return;
    e.currentTarget.setPointerCapture?.(e.pointerId);
    setDraft({ startX: pt.x, startY: pt.y, curX: pt.x, curY: pt.y });
  };

  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>): void => {
    if (draft === null || surfaceRef.current === null) return;
    const pt = normPoint(surfaceRef.current, e.clientX, e.clientY);
    if (pt !== null) setDraft((prev) => (prev === null ? null : { ...prev, curX: pt.x, curY: pt.y }));
  };

  const onPointerUp = (e: ReactPointerEvent<HTMLDivElement>): void => {
    if (draft === null) return;
    const end = surfaceRef.current !== null ? normPoint(surfaceRef.current, e.clientX, e.clientY) : null;
    const finalDraft: BoxDraft = end !== null ? { ...draft, curX: end.x, curY: end.y } : draft;
    setDraft(null);
    const anchor = draftToAnchor(finalDraft);
    if (validateMediaAnchor(anchor) === null) onCreatePin?.(anchor);
  };

  const spatial = pins.filter((p) => p.anchor.kind === 'image_point' || p.anchor.kind === 'image_box');
  const showDraft = draft !== null && (Math.abs(draft.curX - draft.startX) >= DRAG_MIN || Math.abs(draft.curY - draft.startY) >= DRAG_MIN);

  return (
    <div data-testid={testId} className="flex flex-col gap-2">
      <div
        ref={surfaceRef}
        data-testid={`${testId}-surface`}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={(): void => { setDraft(null); }}
        // The browser's own drag of a picture (or a link) inside would cancel the pointer mid-box.
        onDragStart={(e): void => { e.preventDefault(); }}
        className={`relative inline-block max-w-full overflow-hidden rounded-md ${onCreatePin !== undefined ? 'cursor-crosshair select-none' : ''}`}
      >
        {children}
        {spatial.map((pin, idx) => {
          const active = activePinId === pin.id ? 'ring-2 ring-ring' : '';
          const desc = pin.label ?? mediaAnchorDetailText(pin.anchor, measures);
          if (pin.anchor.kind === 'image_point') {
            return (
              <button
                {...part('button', { variant: 'primary', size: 'icon-sm' })}
                key={pin.id} type="button" data-media-pin={pin.id} data-testid={`media-pin-${pin.id}`}
                aria-label={t('mediaPin.pin', { n: idx + 1, desc })} title={desc}
                onClick={(): void => { onSelectPin?.(pin.id); }}
                style={{ left: pct(pin.anchor.x_norm), top: pct(pin.anchor.y_norm) }}
                className={`absolute flex h-5 w-5 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border border-background bg-primary-solid text-3xs font-semibold tabular-nums text-primary-solid-foreground shadow-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ${active}`}
              >
                {String(idx + 1)}
              </button>
            );
          }
          if (pin.anchor.kind === 'image_box') {
            return (
              <button
                {...part('button', { variant: 'outline' })}
                key={pin.id} type="button" data-media-pin={pin.id} data-testid={`media-pin-${pin.id}`}
                aria-label={t('mediaPin.box', { n: idx + 1, desc })} title={desc}
                onClick={(): void => { onSelectPin?.(pin.id); }}
                style={{ left: pct(pin.anchor.x_norm), top: pct(pin.anchor.y_norm), width: pct(pin.anchor.width_norm), height: pct(pin.anchor.height_norm) }}
                className={`absolute rounded-sm border-2 border-primary bg-primary/15 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ${active}`}
              >
                <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-br-sm bg-primary-solid px-1 text-3xs font-semibold tabular-nums text-primary-solid-foreground">
                  {String(idx + 1)}
                </span>
              </button>
            );
          }
          return null;
        })}
        {showDraft && draft !== null ? (
          <div
            data-testid="media-pin-draft-box" aria-hidden="true"
            style={{ left: pct(Math.min(draft.startX, draft.curX)), top: pct(Math.min(draft.startY, draft.curY)), width: pct(Math.abs(draft.curX - draft.startX)), height: pct(Math.abs(draft.curY - draft.startY)) }}
            className="pointer-events-none absolute rounded-sm border-2 border-dashed border-primary bg-primary/10"
          />
        ) : null}
      </div>
      {candidates !== undefined && candidates.length > 0 ? (
        <div data-testid="media-candidate-switcher" className="flex flex-wrap items-center gap-1.5">
          {candidates.map((c) => {
            const isActive = activeCandidateIndex !== undefined ? activeCandidateIndex === c.index : c.selected === true;
            return (
              <Button key={c.index} variant={isActive ? 'primary' : 'secondary'} size="xs" ariaPressed={isActive} testId={`media-candidate-${String(c.index)}`} onClick={(): void => { onSelectCandidate?.(c.index); }} className="tabular-nums">
                {c.previewUrl !== undefined ? <img src={c.previewUrl} alt="" className="h-4 w-4 rounded-xs object-cover" /> : null}
                <span>{c.label ?? t('mediaDiff.candidate', { n: c.index + 1 })}</span>
                {c.selected === true ? <span className="text-3xs opacity-80">{t('mediaDiff.taken')}</span> : null}
              </Button>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}
