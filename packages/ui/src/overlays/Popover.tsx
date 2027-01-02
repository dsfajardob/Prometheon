import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { Context, KeyboardEvent, ReactElement, ReactNode, RefObject } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../classNames';
import { useFloating } from '../floating';
import type { FloatingSide } from '../floating';
import { useProtectedLevel } from '../theming/Protected';
import { part } from '../theming/part';
import { useOverlayLayer } from './layers';

/** Shared with `DropdownMenu.tsx`; not part of the package API. */
export interface PopoverContextValue {
  readonly open: boolean;
  readonly setOpen: (open: boolean) => void;
  readonly containerRef: RefObject<HTMLDivElement | null>;
  readonly surfaceRef: RefObject<HTMLDivElement | null>;
  readonly setSurfaceEl: (el: HTMLDivElement | null) => void;
}

export const PopoverContext: Context<PopoverContextValue | null> =
  createContext<PopoverContextValue | null>(null);

export interface PopoverProps {
  readonly open?: boolean | undefined;
  readonly defaultOpen?: boolean | undefined;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function Popover(props: PopoverProps): ReactElement {
  const {
    open: controlledOpen,
    defaultOpen = false,
    onOpenChange,
    className,
    children,
  } = props;
  const [uncontrolledOpen, setUncontrolledOpen] =
    useState<boolean>(defaultOpen);
  const open = controlledOpen ?? uncontrolledOpen;
  const containerRef = useRef<HTMLDivElement>(null);
  const surfaceRef = useRef<HTMLDivElement>(null);
  const setSurfaceEl = useCallback((el: HTMLDivElement | null): void => {
    surfaceRef.current = el;
  }, []);

  const setOpen = useCallback(
    (next: boolean): void => {
      if (controlledOpen === undefined) {
        setUncontrolledOpen(next);
      }
      onOpenChange?.(next);
    },
    [controlledOpen, onOpenChange],
  );
  const layer = useOverlayLayer(open);

  useEffect(() => {
    if (!open) {
      return undefined;
    }
    function handlePointerDown(event: globalThis.MouseEvent): void {
      const target = event.target;
      // A dialog or menu opened over this one takes its own clicks: they are not outside this one.
      if (!(target instanceof Node) || !layer.ownsClicks()) {
        return;
      }
      const insideContainer = containerRef.current?.contains(target) === true;
      const insideSurface = surfaceRef.current?.contains(target) === true;
      if (!insideContainer && !insideSurface) {
        setOpen(false);
      }
    }
    function handleKeyDown(event: globalThis.KeyboardEvent): void {
      if (event.key === 'Escape' && layer.ownsKeys()) {
        event.preventDefault();
        event.stopPropagation();
        const active = document.activeElement;
        const shouldReturnFocus =
          (active instanceof Node &&
            (surfaceRef.current?.contains(active) === true ||
              containerRef.current?.contains(active) === true)) ||
          (event.target instanceof Node &&
            surfaceRef.current?.contains(event.target) === true);
        setOpen(false);
        if (shouldReturnFocus) {
          containerRef.current
            ?.querySelector<HTMLElement>('[aria-expanded], button, [tabindex]')
            ?.focus();
        }
      }
    }
    window.addEventListener('mousedown', handlePointerDown);
    window.addEventListener('keydown', handleKeyDown, true);
    return (): void => {
      window.removeEventListener('mousedown', handlePointerDown);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [open, setOpen, layer]);

  const contextValue = useMemo(
    (): PopoverContextValue => ({ open, setOpen, containerRef, surfaceRef, setSurfaceEl }),
    [open, setOpen, setSurfaceEl],
  );

  return (
    <PopoverContext.Provider value={contextValue}>
      <div ref={containerRef} className={cn('relative inline-block', className)}>
        {children}
      </div>
    </PopoverContext.Provider>
  );
}

export type PopoverTriggerVariant = 'secondary' | 'ghost';

export interface PopoverTriggerProps {
  /** `secondary` is a quiet filled button; `ghost` has no fill until hovered. */
  readonly variant?: PopoverTriggerVariant | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly ariaLabel?: string | undefined;
  readonly title?: string | undefined;
  readonly children: ReactNode;
}

function getPopoverTriggerVariantClass(variant: PopoverTriggerVariant): string {
  switch (variant) {
    case 'secondary':
      return 'h-8 px-2.5 bg-secondary text-secondary-foreground';
    case 'ghost':
      return 'h-7 px-2 text-muted-foreground';
    default:
      return variant satisfies never;
  }
}

/** The button size each trigger variant is drawn at: `secondary` is 32px tall, `ghost` 28px. */
function getPopoverTriggerSize(variant: PopoverTriggerVariant): 'md' | 'sm' {
  switch (variant) {
    case 'secondary':
      return 'md';
    case 'ghost':
      return 'sm';
    default:
      return variant satisfies never;
  }
}

/** A button of its variant; it says whether its popover is open with `aria-expanded`. */
export function PopoverTrigger(props: PopoverTriggerProps): ReactElement {
  const ctx = useContext(PopoverContext);
  const variant = props.variant ?? 'secondary';
  return (
    <button
      type="button"
      {...part('button', { variant, size: getPopoverTriggerSize(variant) })}
      aria-expanded={ctx?.open ?? false}
      {...(props.ariaLabel !== undefined
        ? { 'aria-label': props.ariaLabel }
        : {})}
      {...(props.title !== undefined ? { title: props.title } : {})}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      onClick={(): void => {
        ctx?.setOpen(!ctx.open);
      }}
      className={cn(
        'inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-transparent text-xs font-medium transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
        getPopoverTriggerVariantClass(variant),
        props.className,
      )}
    >
      {props.children}
    </button>
  );
}

export interface PopoverContentProps {
  readonly align?: 'start' | 'end' | undefined;
  readonly side?: FloatingSide | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

/** Callers using explicit Tailwind relative offsets (e.g. dock upward / rail sideward menus). */
const RE_LEGACY_ANCHOR_OVERRIDE = /(?:^|\s)(?:bottom-full|left-full|right-full)!?(?=\s|$)/;

interface PopoverSurfaceInternalProps extends PopoverContentProps {
  readonly surface: 'popover' | 'menu';
  readonly onKeyDown?: ((event: KeyboardEvent<HTMLDivElement>) => void) | undefined;
}

function FloatingPopoverSurface(
  props: PopoverSurfaceInternalProps & { readonly ctx: PopoverContextValue },
): ReactElement {
  const { ctx, surface, align = 'start', side = 'below', className, testId, onKeyDown, children } =
    props;
  const protectedLevel = useProtectedLevel();
  const { floatingRef, style } = useFloating<HTMLDivElement>(ctx.containerRef, true, side, {
    gap: 6,
    align,
  });

  const { setSurfaceEl } = ctx;
  const setRefs = useCallback(
    (node: HTMLDivElement | null): void => {
      floatingRef.current = node;
      setSurfaceEl(node);
    },
    [floatingRef, setSurfaceEl],
  );

  // Portaled to `document.body` so `backdrop-filter` / `border-radius` / `isolate` ancestors
  // (such as Kiln's glass `context-bar` in macOS WKWebView) never trap or clip `position: fixed`
  // popovers, while forwarding `data-protected` and `surfaceRef` for click-outside and Escape.
  const panel = (
    <div
      ref={setRefs}
      style={style}
      {...part(surface, { state: 'open' })}
      {...(protectedLevel !== null ? { 'data-protected': protectedLevel } : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      {...(onKeyDown !== undefined ? { onKeyDown } : {})}
      className={cn(
        'z-50 min-w-48 overflow-y-auto overscroll-contain rounded-lg border border-border bg-popover p-2 text-popover-foreground shadow-pop',
        className?.includes('max-h-') === true ? null : 'max-h-[min(24rem,calc(100dvh-2rem))]',
        className,
      )}
    >
      {children}
    </div>
  );

  return typeof document !== 'undefined' ? createPortal(panel, document.body) : panel;
}

/**
 * Shared with `DropdownMenu.tsx`; not part of the package API. The open box of a popover, as the
 * part `popover` or, for a menu, `menu`, open. Nothing is drawn while closed.
 */
export function PopoverSurface(
  props: PopoverSurfaceInternalProps,
): ReactElement | null {
  const ctx = useContext(PopoverContext);
  if (ctx === null || !ctx.open) {
    return null;
  }
  const { surface, align = 'start', className, testId, onKeyDown, children } = props;
  if (className !== undefined && RE_LEGACY_ANCHOR_OVERRIDE.test(className)) {
    return (
      <div
        ref={ctx.setSurfaceEl}
        {...part(surface, { state: 'open' })}
        {...(testId !== undefined ? { 'data-testid': testId } : {})}
        {...(onKeyDown !== undefined ? { onKeyDown } : {})}
        className={cn(
          'absolute top-full z-40 mt-1.5 min-w-48 overflow-y-auto overscroll-contain rounded-lg border border-border bg-popover p-2 text-popover-foreground shadow-pop',
          className.includes('max-h-') ? null : 'max-h-[min(24rem,calc(100dvh-2rem))]',
          align === 'end' ? 'right-0' : 'left-0',
          className,
        )}
      >
        {children}
      </div>
    );
  }
  return <FloatingPopoverSurface {...props} ctx={ctx} />;
}

export function PopoverContent(
  props: PopoverContentProps,
): ReactElement | null {
  return <PopoverSurface {...props} surface="popover" />;
}
