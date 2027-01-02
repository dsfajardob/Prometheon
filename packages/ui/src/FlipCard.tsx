import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, MouseEvent, ReactElement, ReactNode } from 'react';
import { cn } from './classNames';
import { useI18n } from './i18n';
import { Tooltip, TooltipContent } from './overlays/Tooltip';
import { Icon } from './theming/Icon';
import { part } from './theming/part';

/** Data attributes both faces' surfaces wear (a theme part, `data-selected`): spread an object literal. */
export type FlipCardFaceAttributes = Readonly<Record<`data-${string}`, string | undefined>>;

export interface FlipCardProps {
  /** The face at rest. It alone sets the card's height, turned or not. */
  readonly front: ReactNode;
  /**
   * The other face. Called only while the card is turned (and while it turns away), so a card
   * never turned builds, reads and polls nothing for it.
   */
  readonly renderBack: () => ReactNode;
  readonly turned: boolean;
  readonly onTurnedChange: (turned: boolean) => void;
  /** What the card is ("Plan"), in the turn button's name: "Turn Plan over". */
  readonly label: string;
  /** The surface both faces wear (the card's border, fill and padding): what turns is the whole card. */
  readonly faceClassName?: string | undefined;
  readonly faceAttributes?: FlipCardFaceAttributes | undefined;
  /** What the back's surface wears instead of `faceAttributes` (its own test id, say); `faceAttributes` when left out. */
  readonly backFaceAttributes?: FlipCardFaceAttributes | undefined;
  /**
   * The least height of the card in px, on both faces: a short front still gives its back room,
   * and the card keeps one height whichever face shows, so nothing around it moves on a turn.
   */
  readonly minHeight?: number | undefined;
  /**
   * Where the turn button sits: the lower right corner over a strip under both faces (default),
   * or the upper right corner with no strip, for a card whose height is laid out in advance (a
   * flow editor node): its header leaves the corner free on both faces.
   */
  readonly corner?: 'bottom' | 'top' | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** The leaving face's half turn (150 ms) and the arriving one's (170 ms), with margin: then the back is unmounted. */
const BACK_UNMOUNT_MS = 400;
/** The room a one-line tip needs above its button. */
const TIP_ROOM = 32;

/**
 * Where the turn button's tip goes: above it while the area that clips the card (a graph canvas, a
 * scroll area) has room there, else below it, so the tip stays inside that area and never sits on
 * what is above it (a tab bar). Pure.
 */
export function flipTipSide(buttonTop: number, clipTop: number): 'top' | 'bottom' {
  return buttonTop - clipTop >= TIP_ROOM ? 'top' : 'bottom';
}

/** The top edge of the nearest ancestor that clips `el`; the window's top when none does. */
function clipTopOf(el: HTMLElement): number {
  for (let node = el.parentElement; node !== null; node = node.parentElement) {
    const { overflowY } = getComputedStyle(node);
    if (overflowY === 'hidden' || overflowY === 'clip' || overflowY === 'auto' || overflowY === 'scroll') return node.getBoundingClientRect().top;
  }
  return 0;
}

/**
 * A card with a front and a back that turns over on its button (`styles.css`, "Flip card").
 *
 * Two half turns as CSS keyframes keyed by `data-turned`: the leaving face turns edge-on, then the
 * arriving one turns in from the other edge. At rest neither face has a transform, so text stays
 * crisp at any zoom and no theme transform is fought; nothing is kept in 3D, so a face is never
 * mirrored. Reduced motion and `data-effects='reduced'` swap the faces at once.
 *
 * The hidden face is `visibility: hidden`, `inert` and `aria-hidden`. The root never changes
 * height: the back takes the front's height (at least `minHeight`) and scrolls inside
 * (`nowheel nodrag`, for a graph).
 * The button sits outside both faces, in a corner (`corner`), so it never moves; it keeps its
 * clicks and keys to itself, so a node or a row around the card does not open or get selected.
 * Esc on a turned card turns it back. Controlled: the parent keeps which cards are turned.
 */
export function FlipCard(props: FlipCardProps): ReactElement {
  const { front, renderBack, turned, onTurnedChange, label, faceClassName, faceAttributes, backFaceAttributes = faceAttributes, minHeight, corner = 'bottom', className, testId = 'flip-card' } = props;
  const { t } = useI18n();
  const buttonRef = useRef<HTMLButtonElement>(null);
  // Turned since this card was drawn: only then do the faces animate (a card drawn turned does not).
  const [seen, setSeen] = useState(turned);
  const [moved, setMoved] = useState(false);
  const [backMounted, setBackMounted] = useState(turned);
  const [tipSide, setTipSide] = useState<'top' | 'bottom'>('top');
  const placeTip = (): void => {
    const button = buttonRef.current;
    if (button !== null) setTipSide(flipTipSide(button.getBoundingClientRect().top, clipTopOf(button)));
  };
  if (seen !== turned) {
    setSeen(turned);
    setMoved(true);
  }
  if (turned && !backMounted) setBackMounted(true);

  // More of the back below its fold: the scroll area fades out at its bottom edge (`data-flip-more`).
  const scrollRef = useRef<HTMLDivElement>(null);
  const [more, setMore] = useState(false);
  useEffect(() => {
    const area = scrollRef.current;
    if (!backMounted || area === null) return undefined;
    const check = (): void => { setMore(area.scrollHeight - area.scrollTop - area.clientHeight > 1); };
    check();
    area.addEventListener('scroll', check, { passive: true });
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(check);
    observer?.observe(area);
    for (const child of area.children) observer?.observe(child);
    return (): void => { area.removeEventListener('scroll', check); observer?.disconnect(); };
  }, [backMounted]);

  useEffect(() => {
    if (turned || !backMounted) return undefined;
    const timer = window.setTimeout(() => { setBackMounted(false); }, BACK_UNMOUNT_MS);
    return (): void => { window.clearTimeout(timer); };
  }, [turned, backMounted]);

  const stop = (event: MouseEvent | KeyboardEvent): void => { event.stopPropagation(); };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (!turned || event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    onTurnedChange(false);
    // The back goes inert: what had focus in it hands it to the button.
    buttonRef.current?.focus();
  };
  const gutter = corner === 'bottom' ? <div aria-hidden="true" data-flip-gutter="" className="h-4 shrink-0" /> : null;

  return (
    <div
      data-testid={testId}
      data-flip-card=""
      data-turned={turned ? 'true' : 'false'}
      data-flip-moved={moved ? 'true' : undefined}
      onKeyDown={onKeyDown}
      className={cn('prometheon-flip-card relative', className)}
    >
      {/* Full height: a card stretched by its row (a grid of cards) keeps its surface to the row's height. */}
      <div data-flip-face="front" data-testid={`${testId}-front`} aria-hidden={turned ? true : undefined} inert={turned} className="h-full">
        <div {...faceAttributes} className={faceClassName} style={minHeight === undefined ? undefined : { minHeight }}>
          {front}
          {gutter}
        </div>
      </div>
      {backMounted ? (
        <div data-flip-face="back" data-testid={`${testId}-back`} aria-hidden={turned ? undefined : true} inert={!turned} className="absolute inset-0">
          <div {...backFaceAttributes} className={cn(faceClassName, 'nowheel nodrag flex h-full flex-col overflow-hidden')}>
            {/* Scrolls inside the surface's padding and above the gutter: nothing passes under the border or the button. */}
            <div ref={scrollRef} data-flip-scroll="" data-flip-more={more ? 'true' : undefined} className="min-h-0 flex-1 overflow-y-auto overscroll-contain">{renderBack()}</div>
            {gutter}
          </div>
        </div>
      ) : null}
      <span className={cn('absolute right-1 z-[1] inline-flex', corner === 'bottom' ? 'bottom-1' : 'top-1')} onPointerEnter={placeTip} onFocus={placeTip}>
        <Tooltip>
          <button
            ref={buttonRef}
            type="button"
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            data-testid={`${testId}-turn`}
            aria-pressed={turned}
            aria-label={t('flip.label', { name: label })}
            onClick={(event): void => { event.stopPropagation(); onTurnedChange(!turned); }}
            onDoubleClick={stop}
            onKeyDown={(event): void => { if (event.key === 'Enter' || event.key === ' ') event.stopPropagation(); }}
            className="nodrag nopan inline-flex size-5 cursor-pointer items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <Icon name="rotate-cw" aria-hidden="true" className="size-3" />
          </button>
          <TooltipContent side={tipSide}>{t(turned ? 'flip.back' : 'flip.over')}</TooltipContent>
        </Tooltip>
      </span>
    </div>
  );
}
