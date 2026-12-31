import { createContext, useContext, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { ThemeAnnotationAnchor } from '@prometheon/contracts';
import { cn } from '../classNames';
import { translate, useI18n } from '../i18n';
import type { Locale, MessageKey } from '../i18n';
import { part } from '../theming/part';
import { anchorFollowsTheme, useProtectedLevel } from '../theming/Protected';
import { useThemeRuntime, useThemeSlot } from '../theming/runtime';

/** Direction the drawn arrow points from the margin note toward its target. */
export type AnnotationArrowDirection = 'left' | 'right' | 'up' | 'down' | 'none';

/** Turn header progress anchors in chronological order. */
export type TurnProgressAnchor = 'turns.started' | 'turns.halfway' | 'turns.nearly-done';

/**
 * Typed catalog keys for all 15 contract annotation anchors (matching `THEME_ANNOTATION_KEYS`).
 * Plural anchors (`home.live`, `flow.loop`) map to their `.none` key here and resolve via
 * `PLURAL_ANNOTATION_KEYS` in `resolveAnnotationText`.
 */
export const ANNOTATION_MESSAGE_KEYS: Readonly<Record<ThemeAnnotationAnchor, MessageKey>> = {
  'home.live': 'note.home.live.none',
  'quota.lowest': 'note.quota.lowest',
  'quota.halfway': 'note.quota.halfway',
  'question.recommended': 'note.question.recommended',
  'live.streaming': 'note.live.streaming',
  'turns.started': 'note.turns.started',
  'turns.halfway': 'note.turns.halfway',
  'turns.nearly-done': 'note.turns.nearlyDone',
  'flow.loop': 'note.flow.loop.none',
  'empty.needs-you': 'note.empty.needsYou',
  'empty.sessions': 'note.empty.sessions',
  'empty.flows': 'note.empty.flows',
  'empty.agents': 'note.empty.agents',
  'empty.board': 'note.empty.board',
  'empty.outputs': 'note.empty.outputs',
};

interface PluralKeys {
  readonly none: MessageKey;
  readonly one: MessageKey;
  readonly other: MessageKey;
}

const PLURAL_ANNOTATION_KEYS: Readonly<Partial<Record<ThemeAnnotationAnchor, PluralKeys>>> = {
  'home.live': {
    none: 'note.home.live.none',
    one: 'note.home.live.one',
    other: 'note.home.live.other',
  },
  'flow.loop': {
    none: 'note.flow.loop.none',
    one: 'note.flow.loop.one',
    other: 'note.flow.loop.other',
  },
};

/** Resolves the host catalog text for an annotation anchor in `locale`, pluralizing when supported. */
export function resolveAnnotationText(
  anchor: ThemeAnnotationAnchor,
  locale: Locale,
  count?: number,
): string {
  const plural = PLURAL_ANNOTATION_KEYS[anchor];
  if (plural !== undefined) {
    const safe = count === undefined || !Number.isFinite(count) ? 0 : Math.max(0, Math.floor(count));
    if (safe === 0) return translate(locale, plural.none);
    if (safe === 1) return translate(locale, plural.one, { n: safe });
    return translate(locale, plural.other, { n: safe });
  }
  return translate(locale, ANNOTATION_MESSAGE_KEYS[anchor]);
}

/**
 * Picks the turn-header progress annotation anchor from how far the session got: `finishedTurns`
 * of its `totalTurns` are done, in thirds. None once every turn is finished, or for no turns.
 */
export function turnProgressAnchor(
  finishedTurns: number,
  totalTurns: number,
): TurnProgressAnchor | null {
  if (!Number.isFinite(finishedTurns) || !Number.isFinite(totalTurns) || totalTurns <= 0) return null;
  if (finishedTurns < 0 || finishedTurns >= totalTurns) return null;
  if (finishedTurns * 3 < totalTurns) return 'turns.started';
  if (finishedTurns * 3 < totalTurns * 2) return 'turns.halfway';
  return 'turns.nearly-done';
}

const FIT_TOLERANCE_PX = 1;
const CONTROL_SELECTOR = 'button, a[href], input, select, textarea, [role="button"], [role="radio"], [role="checkbox"], [role="link"]';

function isZeroRect(rect: DOMRectReadOnly): boolean {
  return rect.width === 0 && rect.height === 0;
}

function rectsOverlap(a: DOMRectReadOnly, b: DOMRectReadOnly): boolean {
  if (isZeroRect(a) || isZeroRect(b)) return false;
  return (
    a.left < b.right - FIT_TOLERANCE_PX
    && a.right > b.left + FIT_TOLERANCE_PX
    && a.top < b.bottom - FIT_TOLERANCE_PX
    && a.bottom > b.top + FIT_TOLERANCE_PX
  );
}

/**
 * Checks whether an annotation box stays inside `boundsRect` without overlapping any interactive
 * control in `controlRects`. Zero-sized rects (e.g. jsdom without a layout engine) count as fitting.
 */
export function annotationFitsLayout(
  noteRect: DOMRectReadOnly,
  boundsRect: DOMRectReadOnly | null,
  controlRects: readonly DOMRectReadOnly[],
): boolean {
  if (isZeroRect(noteRect)) return true;
  if (boundsRect !== null && !isZeroRect(boundsRect)) {
    if (
      noteRect.left < boundsRect.left - FIT_TOLERANCE_PX
      || noteRect.right > boundsRect.right + FIT_TOLERANCE_PX
      || noteRect.top < boundsRect.top - FIT_TOLERANCE_PX
      || noteRect.bottom > boundsRect.bottom + FIT_TOLERANCE_PX
    ) {
      return false;
    }
  }
  return !controlRects.some((controlRect) => rectsOverlap(noteRect, controlRect));
}

interface AnnotationRegistry {
  readonly register: (token: symbol) => void;
  readonly unregister: (token: symbol) => void;
  readonly rankOf: (token: symbol) => number;
  readonly subscribe: (listener: () => void) => () => void;
}

function createAnnotationRegistry(): AnnotationRegistry {
  const entries: symbol[] = [];
  const listeners = new Set<() => void>();

  const notify = (): void => {
    for (const listener of listeners) listener();
  };

  return {
    register: (token: symbol): void => {
      if (entries.includes(token)) return;
      entries.push(token);
      notify();
    },
    unregister: (token: symbol): void => {
      const index = entries.indexOf(token);
      if (index === -1) return;
      entries.splice(index, 1);
      notify();
    },
    rankOf: (token: symbol): number => entries.indexOf(token),
    subscribe: (listener: () => void): (() => void) => {
      listeners.add(listener);
      return (): void => {
        listeners.delete(listener);
      };
    },
  };
}

const defaultRegistry: AnnotationRegistry = createAnnotationRegistry();
const AnnotationBudgetContext = createContext<AnnotationRegistry>(defaultRegistry);

export interface AnnotationBudgetProviderProps {
  readonly children: ReactNode;
}

/** Isolates the `annotations.max-per-view` claim registry to a subtree (e.g. a screen or test). */
export function AnnotationBudgetProvider(props: AnnotationBudgetProviderProps): ReactElement {
  const registry = useMemo((): AnnotationRegistry => createAnnotationRegistry(), []);
  return (
    <AnnotationBudgetContext.Provider value={registry}>
      {props.children}
    </AnnotationBudgetContext.Provider>
  );
}

const ARROW_PATHS: Readonly<Record<Exclude<AnnotationArrowDirection, 'none'>, string>> = {
  left: 'M15 4.5C11.5 5 6.5 6.5 2 8.5M2 8.5L5.2 5.2M2 8.5L5.8 10.6',
  right: 'M1 4.5C4.5 5 9.5 6.5 14 8.5M14 8.5L10.8 5.2M14 8.5L10.2 10.6',
  up: 'M8 12C7.8 8.5 8 5 8 2M8 2L5 5M8 2L11 5',
  down: 'M8 1C8.2 4.5 8 8 8 11M8 11L5 8M8 11L11 8',
};

function AnnotationArrow(props: { readonly direction: Exclude<AnnotationArrowDirection, 'none'> }): ReactElement {
  return (
    <svg
      viewBox="0 0 16 12"
      width="16"
      height="12"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      data-annotation-arrow={props.direction}
      className="h-3 w-4 shrink-0"
    >
      <path d={ARROW_PATHS[props.direction]} />
    </svg>
  );
}

export interface AnnotationProps {
  /** One of the 15 fixed contract annotation anchors. */
  readonly anchor: ThemeAnnotationAnchor;
  /** Item count for plural anchors (`home.live`, `flow.loop`). */
  readonly count?: number | undefined;
  /** Direction the drawn arrow points from the note. Defaults to `'left'`. */
  readonly arrow?: AnnotationArrowDirection | undefined;
  /** Set to `true` when the note repeats text already visible beside it so it stays `aria-hidden`. */
  readonly repeatsVisibleText?: boolean | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

function measureFit(noteEl: HTMLElement): boolean {
  const noteRect = noteEl.getBoundingClientRect();
  if (isZeroRect(noteRect)) return true;
  const container = noteEl.offsetParent instanceof HTMLElement ? noteEl.offsetParent : noteEl.parentElement;
  const boundsRect = container !== null ? container.getBoundingClientRect() : null;
  const controlRects: DOMRectReadOnly[] = [];
  if (container !== null) {
    for (const control of container.querySelectorAll(CONTROL_SELECTOR)) {
      if (control === noteEl || noteEl.contains(control) || control.contains(noteEl)) continue;
      controlRects.push(control.getBoundingClientRect());
    }
  }
  return annotationFitsLayout(noteRect, boundsRect, controlRects);
}

/**
 * Host-owned margin note (`annotations: on`, D-111).
 * Renders catalog wording in `font-note` with a drawn arrow when the active theme enables
 * `annotations`, selects `anchor`, allows it at the current `<Protected>` level, has budget left
 * under `annotations.max-per-view`, and the note fits without overlapping a control.
 */
export function Annotation(props: AnnotationProps): ReactElement | null {
  const {
    anchor,
    count,
    arrow = 'left',
    repeatsVisibleText = false,
    className,
    testId,
  } = props;
  const { locale } = useI18n();
  const runtime = useThemeRuntime();
  const protectedLevel = useProtectedLevel();
  const slotOn = useThemeSlot('annotations') === 'on';
  const maxPerView = useThemeSlot('annotations.max-per-view');
  const registry = useContext(AnnotationBudgetContext);
  const [token] = useState<symbol>(() => Symbol('annotation'));
  const noteRef = useRef<HTMLSpanElement | null>(null);
  const [fits, setFits] = useState<boolean>(true);

  const allowed =
    slotOn
    && anchorFollowsTheme(protectedLevel, anchor)
    && runtime.annotations.includes(anchor);

  useLayoutEffect(() => {
    if (!allowed) return undefined;
    registry.register(token);
    return (): void => {
      registry.unregister(token);
    };
  }, [registry, allowed, token]);

  const rank = useSyncExternalStore(
    registry.subscribe,
    (): number => registry.rankOf(token),
    (): number => -1,
  );

  const withinBudget = allowed && rank !== -1 && rank < maxPerView;
  const text = resolveAnnotationText(anchor, locale, count);

  useLayoutEffect(() => {
    if (!withinBudget) return undefined;
    const noteEl = noteRef.current;
    if (noteEl === null) return undefined;
    const update = (): void => {
      setFits(measureFit(noteEl));
    };
    update();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const container = noteEl.offsetParent instanceof HTMLElement ? noteEl.offsetParent : noteEl.parentElement;
    const observer = new ResizeObserver(update);
    observer.observe(noteEl);
    if (container !== null) observer.observe(container);
    return (): void => {
      observer.disconnect();
    };
  }, [withinBudget]);

  if (!withinBudget) return null;

  const arrowBefore = arrow === 'left' || arrow === 'up';
  const arrowAfter = arrow === 'right' || arrow === 'down';
  const hiddenForFit = !fits;

  return (
    <span
      ref={noteRef}
      {...part('annotation')}
      data-annotation-anchor={anchor}
      data-annotation-fit={hiddenForFit ? 'overflow' : 'ok'}
      data-testid={testId}
      aria-hidden={repeatsVisibleText || hiddenForFit ? true : undefined}
      className={cn(
        'pointer-events-none inline-flex shrink-0 select-none items-center gap-1 whitespace-nowrap font-note text-note leading-tight text-primary',
        hiddenForFit ? 'invisible' : undefined,
        className,
      )}
    >
      {arrowBefore ? <AnnotationArrow direction={arrow} /> : null}
      <span>{text}</span>
      {arrowAfter ? <AnnotationArrow direction={arrow} /> : null}
    </span>
  );
}
