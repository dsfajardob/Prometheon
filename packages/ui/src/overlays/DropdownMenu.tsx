import { useContext } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { cn } from '../classNames';
import { part } from '../theming/part';
import type { DialogSectionProps } from './Dialog';
import { Popover, PopoverContext, PopoverSurface, PopoverTrigger } from './Popover';
import type { PopoverContentProps, PopoverProps, PopoverTriggerProps } from './Popover';

export const DropdownMenu: (props: PopoverProps) => ReactElement = Popover;
export const DropdownMenuTrigger: (props: PopoverTriggerProps) => ReactElement =
  PopoverTrigger;

/** The part `menu`, open; nothing while closed. */
export function DropdownMenuContent(
  props: PopoverContentProps,
): ReactElement | null {
  return (
    <PopoverSurface
      {...props}
      surface="menu"
      className={cn('p-1', props.className)}
    />
  );
}

export function DropdownMenuGroup(props: DialogSectionProps): ReactElement {
  return (
    <div role="group" className={cn('flex flex-col gap-0.5', props.className)}>
      {props.children}
    </div>
  );
}

export function DropdownMenuLabel(props: DialogSectionProps): ReactElement {
  return (
    <div
      {...part('menu-label')}
      className={cn(
        'px-2 py-1 text-2xs font-semibold text-muted-foreground',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}

export function DropdownMenuSeparator(): ReactElement {
  return (
    <div
      role="separator"
      {...part('separator', { variant: 'horizontal' })}
      className="my-1 h-px bg-border"
    />
  );
}

export interface DropdownMenuItemProps {
  readonly disabled?: boolean | undefined;
  readonly destructive?: boolean | undefined;
  readonly onSelect?: (() => void) | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function DropdownMenuItem(props: DropdownMenuItemProps): ReactElement {
  const {
    disabled = false,
    destructive = false,
    onSelect,
    className,
    testId,
    children,
  } = props;
  const ctx = useContext(PopoverContext);

  return (
    <button
      type="button"
      role="menuitem"
      {...part('menu-item', { tone: destructive ? 'danger' : 'neutral' })}
      disabled={disabled}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      onClick={(): void => {
        if (!disabled) {
          // The menu closes: its trigger takes the focus, so a dialog opened here gives it back there.
          ctx?.containerRef.current?.querySelector<HTMLElement>('[aria-expanded]')?.focus();
          onSelect?.();
          ctx?.setOpen(false);
        }
      }}
      className={cn(
        'flex w-full items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-45 [&_svg]:size-3.5 [&_svg]:shrink-0',
        destructive
          ? 'text-destructive hover:bg-destructive/12'
          : 'text-popover-foreground hover:bg-accent hover:text-accent-foreground',
        className,
      )}
    >
      {children}
    </button>
  );
}

export interface ActionMenuProps {
  /** Accessible name for the trigger, e.g. "More actions for Software Factory". */
  readonly ariaLabel: string;
  readonly align?: 'start' | 'end' | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly contentTestId?: string | undefined;
  /** `DropdownMenuItem` / `DropdownMenuSeparator` / `DropdownMenuLabel` children. */
  readonly children: ReactNode;
}

function ActionMenuTrigger(props: {
  readonly ariaLabel: string;
  readonly testId?: string | undefined;
}): ReactElement {
  const ctx = useContext(PopoverContext);
  const open = ctx?.open ?? false;
  return (
    <button
      type="button"
      {...part('button', { variant: 'ghost', size: 'icon-sm' })}
      aria-haspopup="menu"
      aria-expanded={open}
      aria-label={props.ariaLabel}
      title={props.ariaLabel}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      onClick={(event): void => {
        event.stopPropagation();
        ctx?.setOpen(!open);
      }}
      className={cn(
        'inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
        open
          ? 'bg-accent text-accent-foreground'
          : 'text-muted-foreground hover:bg-accent hover:text-accent-foreground',
      )}
    >
      <svg
        aria-hidden="true"
        viewBox="0 0 16 16"
        fill="currentColor"
        className="size-4"
      >
        <circle cx="3" cy="8" r="1.25" />
        <circle cx="8" cy="8" r="1.25" />
        <circle cx="13" cy="8" r="1.25" />
      </svg>
    </button>
  );
}

/**
 * Quiet "more actions" overflow menu. Keep one primary action visible on a row or
 * card and move the secondary / destructive ones in here.
 */
export function ActionMenu(props: ActionMenuProps): ReactElement {
  const { ariaLabel, align = 'end', className, testId, contentTestId, children } =
    props;
  return (
    <Popover {...(className !== undefined ? { className } : {})}>
      <ActionMenuTrigger
        ariaLabel={ariaLabel}
        {...(testId !== undefined ? { testId } : {})}
      />
      <PopoverSurface
        surface="menu"
        align={align}
        {...(contentTestId !== undefined ? { testId: contentTestId } : {})}
      >
        <div role="menu" className="flex flex-col gap-0.5">
          {children}
        </div>
      </PopoverSurface>
    </Popover>
  );
}
