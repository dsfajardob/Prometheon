import { createContext, useContext, useRef, useState } from 'react';
import type { ReactElement, ReactNode, RefObject } from 'react';
import { cn } from '../classNames';
import { useFloating } from '../floating';
import { part } from '../theming/part';
import type { DialogSectionProps } from './Dialog';

export interface TooltipProviderProps {
  readonly children: ReactNode;
}

export function TooltipProvider(props: TooltipProviderProps): ReactElement {
  return <>{props.children}</>;
}

interface TooltipContextValue {
  readonly open: boolean;
  readonly setOpen: (open: boolean) => void;
  readonly anchorRef: RefObject<HTMLSpanElement | null>;
}

const TooltipContext = createContext<TooltipContextValue | null>(null);

export interface TooltipProps {
  readonly children: ReactNode;
}

export function Tooltip(props: TooltipProps): ReactElement {
  const [open, setOpen] = useState<boolean>(false);
  const anchorRef = useRef<HTMLSpanElement>(null);
  return (
    <TooltipContext.Provider value={{ open, setOpen, anchorRef }}>
      <span
        ref={anchorRef}
        className="relative inline-flex"
        onMouseEnter={(): void => {
          setOpen(true);
        }}
        onMouseLeave={(): void => {
          setOpen(false);
        }}
        onFocus={(): void => {
          setOpen(true);
        }}
        onBlur={(): void => {
          setOpen(false);
        }}
      >
        {props.children}
      </span>
    </TooltipContext.Provider>
  );
}

export function TooltipTrigger(props: DialogSectionProps): ReactElement {
  return <span className={cn('inline-flex', props.className)}>{props.children}</span>;
}

export interface TooltipContentProps {
  readonly side?: 'top' | 'bottom' | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function TooltipContent(
  props: TooltipContentProps,
): ReactElement | null {
  const ctx = useContext(TooltipContext);
  const { side = 'bottom', className, children } = props;
  const fallbackAnchor = useRef<HTMLSpanElement>(null);
  const open = ctx?.open ?? false;
  // Fixed and kept in the window: a tooltip by the window's edge is never cut off.
  const { floatingRef, style } = useFloating<HTMLSpanElement>(ctx?.anchorRef ?? fallbackAnchor, open, side === 'top' ? 'above' : 'below', { center: true });
  if (!open) {
    return null;
  }
  return (
    <span
      ref={floatingRef}
      style={style}
      role="tooltip"
      {...part('tooltip')}
      className={cn(
        'pointer-events-none z-50 flex w-max max-w-80 items-center gap-1.5 rounded-md border border-border bg-popover px-2 py-1 text-[11px] font-medium text-popover-foreground shadow-pop',
        className,
      )}
    >
      {children}
    </span>
  );
}
