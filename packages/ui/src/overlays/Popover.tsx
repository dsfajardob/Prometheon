import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react';
import type { Context, ReactElement, ReactNode, RefObject } from 'react';
import { cn } from '../classNames';
import { part } from '../theming/part';

/** Shared with `DropdownMenu.tsx`; not part of the package API. */
export interface PopoverContextValue {
  readonly open: boolean;
  readonly setOpen: (open: boolean) => void;
  readonly containerRef: RefObject<HTMLDivElement | null>;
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

  const setOpen = useCallback(
    (next: boolean): void => {
      if (controlledOpen === undefined) {
        setUncontrolledOpen(next);
      }
      onOpenChange?.(next);
    },
    [controlledOpen, onOpenChange],
  );

  useEffect(() => {
    if (!open) {
      return undefined;
    }
    function handlePointerDown(event: globalThis.MouseEvent): void {
      const el = containerRef.current;
      if (el !== null && event.target instanceof Node && !el.contains(event.target)) {
        setOpen(false);
      }
    }
    function handleKeyDown(event: globalThis.KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
      }
    }
    window.addEventListener('mousedown', handlePointerDown);
    window.addEventListener('keydown', handleKeyDown, true);
    return (): void => {
      window.removeEventListener('mousedown', handlePointerDown);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [open, setOpen]);

  return (
    <PopoverContext.Provider value={{ open, setOpen, containerRef }}>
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
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      onClick={(): void => {
        ctx?.setOpen(!ctx.open);
      }}
      className={cn(
        'inline-flex items-center gap-1.5 rounded-md border border-transparent text-xs font-medium transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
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
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

/**
 * Shared with `DropdownMenu.tsx`; not part of the package API. The open box of a popover, as the
 * part `popover` or, for a menu, `menu`, open. Nothing is drawn while closed.
 */
export function PopoverSurface(
  props: PopoverContentProps & { readonly surface: 'popover' | 'menu' },
): ReactElement | null {
  const ctx = useContext(PopoverContext);
  if (ctx === null || !ctx.open) {
    return null;
  }
  const { surface, align = 'start', className, testId, children } = props;
  return (
    <div
      {...part(surface, { state: 'open' })}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        'absolute top-full z-40 mt-1.5 min-w-48 rounded-lg border border-border bg-popover p-2 text-popover-foreground shadow-pop',
        align === 'end' ? 'right-0' : 'left-0',
        className,
      )}
    >
      {children}
    </div>
  );
}

export function PopoverContent(
  props: PopoverContentProps,
): ReactElement | null {
  return <PopoverSurface {...props} surface="popover" />;
}
