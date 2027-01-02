import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, MouseEvent as ReactMouseEvent, ReactElement, ReactNode } from 'react';
import type { ThemeAnnotationAnchor, ThemePartTone } from '@prometheon/contracts';
import { cn } from './classNames';
import { Annotation } from './effects/Annotation';
import { SlotArt } from './effects/SlotArt';
import { useI18n } from './i18n';
import { part } from './theming/part';
import type { PartStateFacet } from './theming/part';
import { useProtectedLevel } from './theming/Protected';
import { useThemeSlot } from './theming/runtime';

const CardLegendContext = createContext<boolean>(false);

export interface CardProps {
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export interface CardRootProps extends CardProps {
  /**
   * The states of the card that the browser cannot see, written by the host: `first` and `last`
   * of a row of cards laid out side by side, `attention`, `dragging`.
   */
  readonly state?: PartStateFacet<'card'> | undefined;
}

export function Card(props: CardRootProps): ReactElement {
  const isLegend = useThemeSlot('group.header') === 'legend';
  const body = isLegend ? (
    <CardLegendContext.Provider value={true}>{props.children}</CardLegendContext.Provider>
  ) : (
    props.children
  );

  return (
    <div
      {...part('card', { state: props.state })}
      {...(isLegend ? { 'data-group-header': 'legend' } : {})}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn(
        'flex flex-col rounded-lg border border-border bg-card text-card-foreground shadow-card',
        isLegend ? 'relative mt-2' : undefined,
        props.className,
      )}
    >
      {body}
    </div>
  );
}

export function CardHeader(props: CardProps): ReactElement {
  const isLegend = useContext(CardLegendContext);
  return (
    <div
      {...part('card-header')}
      {...(isLegend ? { 'data-group-header': 'legend' } : {})}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn('flex flex-col gap-1 px-4', isLegend ? 'pt-3' : 'pt-4', props.className)}
    >
      {props.children}
    </div>
  );
}

export function CardTitle(props: CardProps): ReactElement {
  const isLegend = useContext(CardLegendContext);
  return (
    <h3
      {...(isLegend ? part('legend') : undefined)}
      {...(isLegend ? { 'data-group-header': 'legend' } : {})}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn(
        'text-sm font-semibold tracking-tight text-card-foreground',
        isLegend
          ? 'absolute top-0 left-3 max-w-[calc(100%-1.5rem)] -translate-y-1/2 truncate bg-card px-1.5'
          : undefined,
        props.className,
      )}
    >
      {props.children}
    </h3>
  );
}

export function CardDescription(props: CardProps): ReactElement {
  return (
    <p
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn('text-xs leading-relaxed text-muted-foreground', props.className)}
    >
      {props.children}
    </p>
  );
}

export function CardContent(props: CardProps): ReactElement {
  return (
    <div
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn('p-4', props.className)}
    >
      {props.children}
    </div>
  );
}

export function CardFooter(props: CardProps): ReactElement {
  return (
    <div
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn('flex items-center gap-2 px-4 pb-4', props.className)}
    >
      {props.children}
    </div>
  );
}

export interface SeparatorProps {
  readonly orientation?: 'horizontal' | 'vertical' | undefined;
  readonly className?: string | undefined;
}

export function Separator(props: SeparatorProps): ReactElement {
  const { orientation = 'horizontal', className } = props;
  return (
    <div
      role="separator"
      aria-orientation={orientation}
      {...part('separator', { variant: orientation })}
      className={cn(
        'shrink-0 bg-border',
        orientation === 'horizontal' ? 'h-px w-full' : 'h-full w-px',
        className,
      )}
    />
  );
}

export interface SkeletonProps {
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

export function Skeleton(props: SkeletonProps): ReactElement {
  return (
    <div
      {...part('skeleton')}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn('animate-pulse rounded-md bg-muted', props.className)}
    />
  );
}

export interface KbdProps {
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function Kbd(props: KbdProps): ReactElement {
  return (
    <kbd
      {...part('kbd')}
      className={cn(
        'inline-flex h-5 min-w-5 items-center justify-center rounded-sm border border-border bg-secondary px-1.5 font-mono text-3xs font-medium text-secondary-foreground select-none',
        props.className,
      )}
    >
      {props.children}
    </kbd>
  );
}

export interface ScrollAreaProps {
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function ScrollArea(props: ScrollAreaProps): ReactElement {
  return (
    <div
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn('prometheon-sidebar-scroll overflow-auto', props.className)}
    >
      {props.children}
    </div>
  );
}

export interface EmptyProps {
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export type EmptyArtSlot = 'empty.default' | 'empty.sessions';

export interface EmptyRootProps extends EmptyProps {
  /** Theme art slot rendered above the empty state; defaults to `'empty.default'`. */
  readonly artSlot?: EmptyArtSlot | undefined;
  /** Optional margin-note anchor; defaults to `'empty.sessions'` when `artSlot` is `'empty.sessions'`. */
  readonly annotationAnchor?: ThemeAnnotationAnchor | undefined;
}

const EMPTY_ART_CLASS = 'pointer-events-none max-h-32 max-w-48 shrink-0';

export function Empty(props: EmptyRootProps): ReactElement {
  const protectedLevel = useProtectedLevel();
  const artSlot: EmptyArtSlot = props.artSlot ?? 'empty.default';
  const annotationAnchor: ThemeAnnotationAnchor | null =
    props.annotationAnchor ?? (artSlot === 'empty.sessions' ? 'empty.sessions' : null);

  return (
    <div
      {...part('empty')}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn(
        'flex flex-col items-center justify-center gap-3 rounded-lg border border-dashed border-border-strong/70 px-6 py-10 text-center',
        props.className,
      )}
    >
      {/* Skip theme art inside guarded/locked surfaces (e.g. ErrorState) so crash screens stay plain. */}
      {protectedLevel === null ? (
        <SlotArt
          slot={artSlot}
          className={EMPTY_ART_CLASS}
          fallback={
            artSlot === 'empty.sessions' ? (
              <SlotArt slot="empty.default" className={EMPTY_ART_CLASS} />
            ) : null
          }
        />
      ) : null}
      {props.children}
      {protectedLevel === null && annotationAnchor !== null ? (
        <Annotation anchor={annotationAnchor} arrow="up" repeatsVisibleText />
      ) : null}
    </div>
  );
}

export function EmptyHeader(props: EmptyProps): ReactElement {
  return (
    <div className={cn('flex flex-col items-center gap-1.5', props.className)}>
      {props.children}
    </div>
  );
}

export interface EmptyMediaProps {
  readonly variant?: 'default' | 'icon' | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function EmptyMedia(props: EmptyMediaProps): ReactElement {
  const { variant = 'icon', className, children } = props;
  return (
    <div
      {...part('well')}
      className={cn(
        variant === 'icon'
          ? 'flex size-10 items-center justify-center rounded-lg bg-secondary text-muted-foreground [&_svg]:size-5'
          : 'flex items-center justify-center',
        className,
      )}
    >
      {children}
    </div>
  );
}

export function EmptyTitle(props: EmptyProps): ReactElement {
  return (
    <h3 className={cn('text-sm font-semibold tracking-tight text-foreground', props.className)}>
      {props.children}
    </h3>
  );
}

export function EmptyDescription(props: EmptyProps): ReactElement {
  return (
    <p className={cn('max-w-md text-xs leading-relaxed text-muted-foreground', props.className)}>
      {props.children}
    </p>
  );
}

export function EmptyContent(props: EmptyProps): ReactElement {
  return (
    <div className={cn('flex flex-wrap items-center justify-center gap-2', props.className)}>
      {props.children}
    </div>
  );
}

export interface AlertProps {
  readonly variant?: 'default' | 'destructive' | 'warning' | 'success' | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

type AlertVariant = NonNullable<AlertProps['variant']>;

function getAlertTone(variant: AlertVariant): ThemePartTone<'alert'> {
  switch (variant) {
    case 'default':
      return 'neutral';
    case 'destructive':
      return 'danger';
    case 'warning':
      return 'warning';
    case 'success':
      return 'success';
    default:
      return variant satisfies never;
  }
}

export function Alert(props: AlertProps): ReactElement {
  const { variant = 'default', className, testId, children } = props;
  const variantClass =
    variant === 'destructive'
      ? 'border-destructive/40 bg-destructive/10 text-destructive'
      : variant === 'warning'
        ? 'border-status-warning/40 bg-status-warning/10 text-status-warning'
        : variant === 'success'
          ? 'border-status-success/40 bg-status-success/10 text-status-success'
          : 'border-border bg-card text-card-foreground';

  return (
    <div
      role="alert"
      {...part('alert', { tone: getAlertTone(variant) })}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn('flex flex-col gap-1 rounded-lg border px-3.5 py-2.5 text-xs', variantClass, className)}
    >
      {children}
    </div>
  );
}

export function AlertTitle(props: CardProps): ReactElement {
  return (
    <h4 className={cn('text-xs font-semibold tracking-tight', props.className)}>
      {props.children}
    </h4>
  );
}

export function AlertDescription(props: CardProps): ReactElement {
  return (
    <div className={cn('text-xs leading-relaxed text-foreground/90', props.className)}>
      {props.children}
    </div>
  );
}

export interface ResizablePanelGroupProps {
  readonly orientation?: 'horizontal' | 'vertical' | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function ResizablePanelGroup(
  props: ResizablePanelGroupProps,
): ReactElement {
  const { orientation = 'horizontal', className, children } = props;
  return (
    <div
      data-orientation={orientation}
      className={cn(
        'flex min-h-0 min-w-0 flex-1 overflow-hidden',
        orientation === 'vertical' ? 'flex-col' : 'flex-row',
        className,
      )}
    >
      {children}
    </div>
  );
}

export interface ResizablePanelProps {
  readonly defaultSizePx?: number | undefined;
  readonly minSizePx?: number | undefined;
  readonly maxSizePx?: number | undefined;
  readonly flex?: boolean | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function ResizablePanel(props: ResizablePanelProps): ReactElement {
  const { defaultSizePx, flex = true, className, children } = props;
  return (
    <div
      style={
        defaultSizePx !== undefined
          ? { width: `${String(defaultSizePx)}px` }
          : undefined
      }
      className={cn(
        'min-h-0 min-w-0 overflow-hidden',
        flex && defaultSizePx === undefined ? 'flex-1' : 'shrink-0',
        className,
      )}
    >
      {children}
    </div>
  );
}

const RESIZE_KEYBOARD_STEP_PX = 16;

export interface ResizableHandleProps {
  readonly orientation?: 'horizontal' | 'vertical' | undefined;
  readonly onDelta?: ((deltaPx: number) => void) | undefined;
  readonly ariaLabel?: string | undefined;
  readonly valueNow?: number | undefined;
  readonly valueMin?: number | undefined;
  readonly valueMax?: number | undefined;
  readonly className?: string | undefined;
}

export function ResizableHandle(props: ResizableHandleProps): ReactElement {
  const {
    orientation = 'vertical',
    onDelta,
    ariaLabel,
    valueNow,
    valueMin,
    valueMax,
    className,
  } = props;
  const { t } = useI18n();
  const [dragging, setDragging] = useState<boolean>(false);
  const lastPosRef = useRef<number>(0);
  const dragCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => (): void => {
    dragCleanupRef.current?.();
    dragCleanupRef.current = null;
  }, []);

  const handleMouseDown = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>): void => {
      if (onDelta === undefined) {
        return;
      }
      event.preventDefault();
      dragCleanupRef.current?.();
      setDragging(true);
      lastPosRef.current =
        orientation === 'vertical' ? event.clientX : event.clientY;

      function onMove(moveEvent: globalThis.MouseEvent): void {
        const current =
          orientation === 'vertical' ? moveEvent.clientX : moveEvent.clientY;
        const delta = current - lastPosRef.current;
        lastPosRef.current = current;
        if (delta !== 0 && onDelta !== undefined) {
          onDelta(delta);
        }
      }

      const stopDrag = (): void => {
        window.removeEventListener('mousemove', onMove);
        window.removeEventListener('mouseup', onUp);
        if (dragCleanupRef.current === stopDrag) {
          dragCleanupRef.current = null;
        }
      };

      function onUp(): void {
        setDragging(false);
        stopDrag();
      }

      dragCleanupRef.current = stopDrag;
      window.addEventListener('mousemove', onMove);
      window.addEventListener('mouseup', onUp);
    },
    [onDelta, orientation],
  );

  const handleKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>): void => {
      if (onDelta === undefined) {
        return;
      }
      const step = event.shiftKey ? RESIZE_KEYBOARD_STEP_PX * 3 : RESIZE_KEYBOARD_STEP_PX;
      let delta = 0;
      if (orientation === 'vertical') {
        if (event.key === 'ArrowLeft') delta = -step;
        else if (event.key === 'ArrowRight') delta = step;
      } else {
        if (event.key === 'ArrowUp') delta = -step;
        else if (event.key === 'ArrowDown') delta = step;
      }
      if (delta === 0) {
        return;
      }
      event.preventDefault();
      onDelta(delta);
    },
    [onDelta, orientation],
  );

  return (
    <div
      role="separator"
      aria-orientation={orientation}
      aria-label={ariaLabel ?? t('ui.drawer.resize')}
      {...(onDelta !== undefined ? { tabIndex: 0 } : {})}
      {...(valueMin !== undefined ? { 'aria-valuemin': valueMin } : {})}
      {...(valueMax !== undefined ? { 'aria-valuemax': valueMax } : {})}
      {...(valueNow !== undefined ? { 'aria-valuenow': valueNow } : {})}
      {...part('resize-handle', {
        variant: orientation,
        state: dragging ? 'dragging' : undefined,
      })}
      onMouseDown={handleMouseDown}
      onKeyDown={handleKeyDown}
      className={cn(
        'shrink-0 bg-border transition-colors hover:bg-primary/45 focus-visible:bg-primary/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
        orientation === 'vertical'
          ? 'w-1 cursor-col-resize'
          : 'h-1 cursor-row-resize',
        dragging ? 'bg-primary' : undefined,
        className,
      )}
    />
  );
}
