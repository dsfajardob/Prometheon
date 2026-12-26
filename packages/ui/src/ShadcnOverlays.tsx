import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import type { KeyboardEvent, ReactElement, ReactNode, RefObject } from 'react';
import { Button } from './Button';
import { cn } from './classNames';

/* -------------------------------------------------------------------------- */
/* Tabs                                                                       */
/* -------------------------------------------------------------------------- */

interface TabsContextValue {
  readonly baseId: string;
  readonly value: string;
  readonly onValueChange: (next: string) => void;
}

const TabsContext = createContext<TabsContextValue | null>(null);

export interface TabsProps {
  readonly value?: string | undefined;
  readonly defaultValue?: string | undefined;
  readonly onValueChange?: ((next: string) => void) | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function Tabs(props: TabsProps): ReactElement {
  const {
    value: controlledValue,
    defaultValue = '',
    onValueChange,
    className,
    testId,
    children,
  } = props;
  const [uncontrolledValue, setUncontrolledValue] =
    useState<string>(defaultValue);
  const baseId = useId();
  const activeValue = controlledValue ?? uncontrolledValue;

  const handleChange = useCallback(
    (next: string): void => {
      if (controlledValue === undefined) {
        setUncontrolledValue(next);
      }
      onValueChange?.(next);
    },
    [controlledValue, onValueChange],
  );

  return (
    <TabsContext.Provider
      value={{ baseId, value: activeValue, onValueChange: handleChange }}
    >
      <div
        {...(testId !== undefined ? { 'data-testid': testId } : {})}
        className={cn('flex flex-col gap-2', className)}
      >
        {children}
      </div>
    </TabsContext.Provider>
  );
}

export interface TabsListProps {
  readonly ariaLabel?: string | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function TabsList(props: TabsListProps): ReactElement {
  const listRef = useRef<HTMLDivElement>(null);

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') {
      return;
    }
    const container = listRef.current;
    if (container === null) {
      return;
    }
    const tabs = Array.from(
      container.querySelectorAll<HTMLButtonElement>(
        '[role="tab"]:not(:disabled)',
      ),
    );
    if (tabs.length === 0) {
      return;
    }
    const currentIndex = tabs.findIndex(
      (tab) => tab === document.activeElement,
    );
    const step = event.key === 'ArrowRight' ? 1 : -1;
    const nextIndex =
      currentIndex === -1
        ? 0
        : (currentIndex + step + tabs.length) % tabs.length;
    const target = tabs[nextIndex];
    if (target !== undefined) {
      event.preventDefault();
      target.focus();
      target.click();
    }
  }

  return (
    <div
      ref={listRef}
      role="tablist"
      onKeyDown={handleKeyDown}
      {...(props.ariaLabel !== undefined
        ? { 'aria-label': props.ariaLabel }
        : {})}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn(
        'inline-flex h-8 items-center gap-0.5 rounded-md bg-muted p-0.5',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}

export interface TabsTriggerProps {
  readonly value: string;
  readonly disabled?: boolean | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function TabsTrigger(props: TabsTriggerProps): ReactElement {
  const { value, disabled = false, className, testId, children } = props;
  const ctx = useContext(TabsContext);
  const selected = ctx?.value === value;
  const tabId = `${ctx?.baseId ?? 'tabs'}-tab-${value}`;
  const panelId = `${ctx?.baseId ?? 'tabs'}-panel-${value}`;

  return (
    <button
      id={tabId}
      type="button"
      role="tab"
      disabled={disabled}
      aria-selected={selected}
      aria-controls={panelId}
      tabIndex={selected ? 0 : -1}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      onClick={(): void => {
        if (!disabled && ctx !== null) {
          ctx.onValueChange(value);
        }
      }}
      className={cn(
        'inline-flex h-7 items-center justify-center gap-1.5 rounded-sm px-2.5 text-xs font-medium transition-colors select-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45 disabled:cursor-not-allowed disabled:opacity-45',
        selected
          ? 'bg-card text-card-foreground shadow-card'
          : 'text-muted-foreground hover:text-foreground',
        className,
      )}
    >
      {children}
    </button>
  );
}

export interface TabsContentProps {
  readonly value: string;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function TabsContent(props: TabsContentProps): ReactElement | null {
  const ctx = useContext(TabsContext);
  if (ctx?.value !== props.value) {
    return null;
  }
  const tabId = `${ctx.baseId}-tab-${props.value}`;
  const panelId = `${ctx.baseId}-panel-${props.value}`;

  return (
    <div
      id={panelId}
      role="tabpanel"
      aria-labelledby={tabId}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn('focus-visible:outline-none', props.className)}
    >
      {props.children}
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/* Dialog & AlertDialog                                                       */
/* -------------------------------------------------------------------------- */

interface DialogContextValue {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly titleId: string;
  readonly descriptionId: string;
}

const DialogContext = createContext<DialogContextValue | null>(null);

export interface DialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly children: ReactNode;
}

export function Dialog(props: DialogProps): ReactElement | null {
  const titleId = useId();
  const descriptionId = useId();
  const { open, onOpenChange, children } = props;

  useEffect(() => {
    if (!open) {
      return undefined;
    }
    function handleKeyDown(event: globalThis.KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onOpenChange(false);
      }
    }
    window.addEventListener('keydown', handleKeyDown, true);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [onOpenChange, open]);

  if (!open) {
    return null;
  }

  return (
    <DialogContext.Provider
      value={{ open, onOpenChange, titleId, descriptionId }}
    >
      {children}
    </DialogContext.Provider>
  );
}

export interface DialogContentProps {
  readonly role?: 'dialog' | 'alertdialog' | undefined;
  readonly ariaLabel?: string | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly showCloseButton?: boolean | undefined;
  readonly children: ReactNode;
}

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

function focusablesIn(panel: HTMLElement): readonly HTMLElement[] {
  return Array.from(panel.querySelectorAll<HTMLElement>(FOCUSABLE));
}

/**
 * The open dialog keeps the focus: it starts where the caller put it (`autoFocus`) or on the
 * first control, Tab and Shift+Tab go round inside, and on close it goes back to the control
 * that had it before the dialog opened, while that control is still in the document.
 */
export function DialogContent(props: DialogContentProps): ReactElement {
  const {
    role = 'dialog',
    ariaLabel,
    className,
    testId,
    showCloseButton = true,
    children,
  } = props;
  const ctx = useContext(DialogContext);
  const panelRef = useRef<HTMLDivElement>(null);
  // Read while the dialog first renders, before any control of it takes the focus.
  const [opener] = useState<Element | null>(() => document.activeElement);

  useLayoutEffect(() => {
    const panel = panelRef.current;
    if (panel !== null && !panel.contains(document.activeElement)) (focusablesIn(panel)[0] ?? panel.parentElement)?.focus();
    return (): void => {
      const active = document.activeElement;
      const lost = active === null || active === document.body || (panel?.contains(active) ?? false);
      if (lost && opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, [opener]);

  const keepFocusInside = (event: KeyboardEvent<HTMLDivElement>): void => {
    const panel = panelRef.current;
    if (event.key !== 'Tab' || panel === null) return;
    // A dialog opened inside this one keeps its own Tab.
    event.stopPropagation();
    const controls = focusablesIn(panel);
    const first = controls[0];
    const last = controls[controls.length - 1];
    if (first === undefined || last === undefined) {
      event.preventDefault();
      return;
    }
    const active = document.activeElement;
    if (event.shiftKey ? active === first || !panel.contains(active) : active === last || !panel.contains(active)) {
      event.preventDefault();
      (event.shiftKey ? last : first).focus();
    }
  };

  return (
    // The backdrop takes the keys too, so a click on it does not let Tab reach the page behind.
    // `m-0`: a dialog rendered inside a `space-y-*` list would take its margin and stop short of the edge.
    <div
      className="fixed inset-0 z-50 m-0 flex items-center justify-center bg-scrim p-4 outline-none backdrop-blur-xs"
      tabIndex={-1}
      onKeyDown={keepFocusInside}
      onClick={(event): void => {
        if (event.target === event.currentTarget && role !== 'alertdialog') {
          ctx?.onOpenChange(false);
        }
      }}
    >
      <div
        ref={panelRef}
        role={role}
        aria-modal="true"
        {...(ariaLabel !== undefined
          ? { 'aria-label': ariaLabel }
          : ctx !== null
            ? { 'aria-labelledby': ctx.titleId }
            : {})}
        {...(testId !== undefined ? { 'data-testid': testId } : {})}
        className={cn(
          'relative flex max-h-[88vh] w-full flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-pop',
          // `cn` joins without merging, so a caller's own width must replace the default, not compete with it.
          className?.includes('max-w-') === true ? null : 'max-w-lg',
          className,
        )}
      >
        {children}
        {showCloseButton && role !== 'alertdialog' ? (
          <Button
            variant="ghost"
            size="icon-sm"
            ariaLabel="Close dialog"
            onClick={(): void => {
              ctx?.onOpenChange(false);
            }}
            className="absolute right-3 top-3"
          >
            <svg
              aria-hidden="true"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.75}
              strokeLinecap="round"
            >
              <path d="M4 4l8 8M12 4l-8 8" />
            </svg>
          </Button>
        ) : null}
      </div>
    </div>
  );
}

export interface DialogSectionProps {
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function DialogHeader(props: DialogSectionProps): ReactElement {
  return (
    <div
      className={cn(
        'flex flex-col gap-1 border-b border-border px-5 py-4 pr-10',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}

export function DialogTitle(props: DialogSectionProps): ReactElement {
  const ctx = useContext(DialogContext);
  return (
    <h2
      {...(ctx !== null ? { id: ctx.titleId } : {})}
      className={cn(
        'text-sm font-semibold tracking-tight text-card-foreground',
        props.className,
      )}
    >
      {props.children}
    </h2>
  );
}

export function DialogDescription(props: DialogSectionProps): ReactElement {
  const ctx = useContext(DialogContext);
  return (
    <p
      {...(ctx !== null ? { id: ctx.descriptionId } : {})}
      className={cn('text-xs leading-relaxed text-muted-foreground', props.className)}
    >
      {props.children}
    </p>
  );
}

export function DialogFooter(props: DialogSectionProps): ReactElement {
  return (
    <div
      className={cn(
        'flex items-center justify-end gap-2 border-t border-border px-5 py-3',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}

export function AlertDialog(props: DialogProps): ReactElement | null {
  return <Dialog {...props} />;
}

export function AlertDialogContent(
  props: Omit<DialogContentProps, 'role' | 'showCloseButton'>,
): ReactElement {
  return <DialogContent {...props} role="alertdialog" showCloseButton={false} />;
}

export const AlertDialogHeader: (props: DialogSectionProps) => ReactElement =
  DialogHeader;
export const AlertDialogTitle: (props: DialogSectionProps) => ReactElement =
  DialogTitle;
export const AlertDialogDescription: (
  props: DialogSectionProps,
) => ReactElement = DialogDescription;
export const AlertDialogFooter: (props: DialogSectionProps) => ReactElement =
  DialogFooter;

/* -------------------------------------------------------------------------- */
/* Popover & DropdownMenu                                                     */
/* -------------------------------------------------------------------------- */

interface PopoverContextValue {
  readonly open: boolean;
  readonly setOpen: (open: boolean) => void;
  readonly containerRef: RefObject<HTMLDivElement | null>;
}

const PopoverContext = createContext<PopoverContextValue | null>(null);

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

export function PopoverTrigger(props: PopoverTriggerProps): ReactElement {
  const ctx = useContext(PopoverContext);
  return (
    <button
      type="button"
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
        getPopoverTriggerVariantClass(props.variant ?? 'secondary'),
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

export function PopoverContent(
  props: PopoverContentProps,
): ReactElement | null {
  const ctx = useContext(PopoverContext);
  if (ctx === null || !ctx.open) {
    return null;
  }
  const { align = 'start', className, testId, children } = props;
  return (
    <div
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

export const DropdownMenu: (props: PopoverProps) => ReactElement = Popover;
export const DropdownMenuTrigger: (props: PopoverTriggerProps) => ReactElement =
  PopoverTrigger;

export function DropdownMenuContent(
  props: PopoverContentProps,
): ReactElement | null {
  return (
    <PopoverContent
      {...props}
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
      className={cn(
        'px-2 py-1 text-[11px] font-semibold text-muted-foreground',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}

export function DropdownMenuSeparator(): ReactElement {
  return <div role="separator" className="my-1 h-px bg-border" />;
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
      <PopoverContent
        align={align}
        {...(contentTestId !== undefined ? { testId: contentTestId } : {})}
      >
        <div role="menu" className="flex flex-col gap-0.5">
          {children}
        </div>
      </PopoverContent>
    </Popover>
  );
}

/* -------------------------------------------------------------------------- */
/* Command Palette                                                            */
/* -------------------------------------------------------------------------- */

interface CommandContextValue {
  readonly query: string;
  readonly setQuery: (query: string) => void;
}

const CommandContext = createContext<CommandContextValue | null>(null);

export interface CommandProps {
  readonly query?: string | undefined;
  readonly onQueryChange?: ((query: string) => void) | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function Command(props: CommandProps): ReactElement {
  const [internalQuery, setInternalQuery] = useState<string>('');
  const query = props.query ?? internalQuery;
  const setQuery = useCallback(
    (next: string): void => {
      if (props.query === undefined) {
        setInternalQuery(next);
      }
      props.onQueryChange?.(next);
    },
    [props],
  );

  return (
    <CommandContext.Provider value={{ query, setQuery }}>
      <div
        {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
        className={cn(
          'flex w-full flex-col overflow-hidden rounded-lg bg-popover text-popover-foreground',
          props.className,
        )}
      >
        {props.children}
      </div>
    </CommandContext.Provider>
  );
}

export interface CommandDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly title?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function CommandDialog(props: CommandDialogProps): ReactElement | null {
  const {
    open,
    onOpenChange,
    title = 'Quick Command Menu',
    testId,
    children,
  } = props;
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        ariaLabel={title}
        showCloseButton={false}
        {...(testId !== undefined ? { testId } : {})}
        className="max-w-md p-0"
      >
        <DialogTitle className="sr-only">{title}</DialogTitle>
        <Command>{children}</Command>
      </DialogContent>
    </Dialog>
  );
}

export interface CommandInputProps {
  readonly placeholder?: string | undefined;
  readonly autoFocus?: boolean | undefined;
  readonly testId?: string | undefined;
  readonly onKeyDown?: ((event: KeyboardEvent<HTMLInputElement>) => void) | undefined;
}

export function CommandInput(props: CommandInputProps): ReactElement {
  const ctx = useContext(CommandContext);
  return (
    <div className="flex items-center gap-2 border-b border-border px-3 py-2">
      <svg
        aria-hidden="true"
        viewBox="0 0 16 16"
        fill="none"
        stroke="currentColor"
        strokeWidth={1.6}
        strokeLinecap="round"
        strokeLinejoin="round"
        className="size-3.5 shrink-0 text-muted-foreground"
      >
        <circle cx={7} cy={7} r={4.5} />
        <path d="M10.5 10.5L14 14" />
      </svg>
      <input
        type="text"
        autoFocus={props.autoFocus ?? true}
        value={ctx?.query ?? ''}
        onChange={(event): void => {
          ctx?.setQuery(event.currentTarget.value);
        }}
        {...(props.onKeyDown !== undefined
          ? { onKeyDown: props.onKeyDown }
          : {})}
        placeholder={props.placeholder ?? 'Search commands or agents...'}
        {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
        className="h-7 w-full bg-transparent text-xs text-popover-foreground placeholder:text-muted-foreground focus:outline-none"
      />
    </div>
  );
}

export function CommandList(props: DialogSectionProps): ReactElement {
  return (
    <div
      role="listbox"
      className={cn(
        'prometheon-sidebar-scroll max-h-72 overflow-y-auto p-1.5',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}

export function CommandEmpty(props: DialogSectionProps): ReactElement {
  return (
    <div
      className={cn(
        'py-6 text-center text-xs text-muted-foreground',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}

export interface CommandGroupProps {
  readonly heading?: string | undefined;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function CommandGroup(props: CommandGroupProps): ReactElement {
  return (
    <div role="group" className={cn('flex flex-col gap-0.5 py-1', props.className)}>
      {props.heading !== undefined && props.heading.length > 0 ? (
        <div className="px-2 py-1 text-[11px] font-semibold text-muted-foreground">
          {props.heading}
        </div>
      ) : null}
      {props.children}
    </div>
  );
}

export interface CommandItemProps {
  readonly keywords?: readonly string[] | undefined;
  readonly disabled?: boolean | undefined;
  readonly onSelect: () => void;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

export function CommandItem(props: CommandItemProps): ReactElement | null {
  const {
    keywords = [],
    disabled = false,
    onSelect,
    className,
    testId,
    children,
  } = props;
  const ctx = useContext(CommandContext);
  const normalizedQuery = (ctx?.query ?? '').trim().toLowerCase();

  if (normalizedQuery.length > 0 && keywords.length > 0) {
    const matches = keywords.some((kw) =>
      kw.toLowerCase().includes(normalizedQuery),
    );
    if (!matches) {
      return null;
    }
  }

  return (
    <button
      type="button"
      role="option"
      disabled={disabled}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      onClick={(): void => {
        if (!disabled) {
          onSelect();
        }
      }}
      className={cn(
        'flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-45 [&_svg]:size-3.5 [&_svg]:shrink-0',
        className,
      )}
    >
      {children}
    </button>
  );
}

export function CommandShortcut(props: DialogSectionProps): ReactElement {
  return (
    <span
      className={cn(
        'ml-auto font-mono text-[10px] text-muted-foreground',
        props.className,
      )}
    >
      {props.children}
    </span>
  );
}

export function CommandSeparator(): ReactElement {
  return <div role="separator" className="my-1 h-px bg-border" />;
}

/* -------------------------------------------------------------------------- */
/* Tooltip                                                                    */
/* -------------------------------------------------------------------------- */

export interface TooltipProviderProps {
  readonly children: ReactNode;
}

export function TooltipProvider(props: TooltipProviderProps): ReactElement {
  return <>{props.children}</>;
}

interface TooltipContextValue {
  readonly open: boolean;
  readonly setOpen: (open: boolean) => void;
}

const TooltipContext = createContext<TooltipContextValue | null>(null);

export interface TooltipProps {
  readonly children: ReactNode;
}

export function Tooltip(props: TooltipProps): ReactElement {
  const [open, setOpen] = useState<boolean>(false);
  return (
    <TooltipContext.Provider value={{ open, setOpen }}>
      <span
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
  if (ctx === null || !ctx.open) {
    return null;
  }
  const { side = 'bottom', className, children } = props;
  return (
    <span
      role="tooltip"
      className={cn(
        'pointer-events-none absolute left-1/2 z-50 flex -translate-x-1/2 items-center gap-1.5 rounded-md border border-border bg-popover px-2 py-1 text-[11px] font-medium whitespace-nowrap text-popover-foreground shadow-pop',
        side === 'top' ? 'bottom-full mb-1.5' : 'top-full mt-1.5',
        className,
      )}
    >
      {children}
    </span>
  );
}

/* -------------------------------------------------------------------------- */
/* Toast / Sonner-compatible Notification Queue                               */
/* -------------------------------------------------------------------------- */

export type ToastTone = 'info' | 'success' | 'warning' | 'error';

export interface ToastAction {
  readonly label: string;
  readonly onClick: () => void;
}

export interface ToastEntry {
  readonly id: string;
  readonly title: string;
  readonly description?: string | undefined;
  readonly tone: ToastTone;
  readonly action?: ToastAction | undefined;
}

export interface ToastOptions {
  readonly description?: string | undefined;
  readonly tone?: ToastTone | undefined;
  readonly durationMs?: number | undefined;
  readonly action?: ToastAction | undefined;
}

type ToastListener = () => void;

const toastListeners = new Set<ToastListener>();
let toastQueue: readonly ToastEntry[] = [];
let toastCounter = 0;

function emitToastChange(): void {
  for (const listener of toastListeners) {
    listener();
  }
}

export function dismissToast(id: string): void {
  const next = toastQueue.filter((entry) => entry.id !== id);
  if (next.length !== toastQueue.length) {
    toastQueue = next;
    emitToastChange();
  }
}

export function clearToasts(): void {
  if (toastQueue.length > 0) {
    toastQueue = [];
    emitToastChange();
  }
}

function pushToast(title: string, options?: ToastOptions): string {
  toastCounter += 1;
  const id = `toast-${String(toastCounter)}`;
  const entry: ToastEntry = {
    id,
    title,
    description: options?.description,
    tone: options?.tone ?? 'info',
    action: options?.action,
  };
  toastQueue = [...toastQueue.slice(-3), entry];
  emitToastChange();

  const durationMs = options?.durationMs ?? 4500;
  if (durationMs > 0 && typeof setTimeout === 'function') {
    setTimeout(() => {
      dismissToast(id);
    }, durationMs);
  }
  return id;
}

export interface ToastApi {
  (title: string, options?: ToastOptions): string;
  readonly success: (title: string, options?: Omit<ToastOptions, 'tone'>) => string;
  readonly error: (title: string, options?: Omit<ToastOptions, 'tone'>) => string;
  readonly warning: (title: string, options?: Omit<ToastOptions, 'tone'>) => string;
  readonly info: (title: string, options?: Omit<ToastOptions, 'tone'>) => string;
  readonly dismiss: (id: string) => void;
  readonly clear: () => void;
}

function toastCallable(title: string, options?: ToastOptions): string {
  return pushToast(title, options);
}

toastCallable.success = function toastSuccess(
  title: string,
  options?: Omit<ToastOptions, 'tone'>,
): string {
  return pushToast(title, { ...options, tone: 'success' });
};

toastCallable.error = function toastError(
  title: string,
  options?: Omit<ToastOptions, 'tone'>,
): string {
  return pushToast(title, { ...options, tone: 'error' });
};

toastCallable.warning = function toastWarning(
  title: string,
  options?: Omit<ToastOptions, 'tone'>,
): string {
  return pushToast(title, { ...options, tone: 'warning' });
};

toastCallable.info = function toastInfo(
  title: string,
  options?: Omit<ToastOptions, 'tone'>,
): string {
  return pushToast(title, { ...options, tone: 'info' });
};

toastCallable.dismiss = dismissToast;
toastCallable.clear = clearToasts;

export const toast: ToastApi = toastCallable;

function subscribeToasts(listener: ToastListener): () => void {
  toastListeners.add(listener);
  return (): void => {
    toastListeners.delete(listener);
  };
}

function getToastsSnapshot(): readonly ToastEntry[] {
  return toastQueue;
}

export function Toaster(): ReactElement | null {
  const entries = useSyncExternalStore(
    subscribeToasts,
    getToastsSnapshot,
    getToastsSnapshot,
  );

  if (entries.length === 0) {
    return null;
  }

  return (
    <div
      aria-live="polite"
      data-testid="prometheon-toaster"
      className="pointer-events-none fixed bottom-4 right-4 z-50 flex max-w-sm flex-col gap-2"
    >
      {entries.map((entry) => {
        const dotClass =
          entry.tone === 'success'
            ? 'bg-status-success'
            : entry.tone === 'warning'
              ? 'bg-status-warning'
              : entry.tone === 'error'
                ? 'bg-status-error'
                : 'bg-status-running';
        return (
          <div
            key={entry.id}
            role="status"
            data-testid={`toast-item-${entry.id}`}
            className="pointer-events-auto flex items-start justify-between gap-3 rounded-lg border border-border bg-popover/95 px-3.5 py-2.5 text-popover-foreground shadow-pop backdrop-blur-md"
          >
            <div className="flex min-w-0 flex-1 items-start gap-2">
              <span
                aria-hidden="true"
                className={cn('mt-1.5 size-2 shrink-0 rounded-full', dotClass)}
              />
              <div className="min-w-0 flex-1">
                <p className="text-xs font-medium text-popover-foreground">
                  {entry.title}
                </p>
                {entry.description !== undefined &&
                entry.description.length > 0 ? (
                  <p className="mt-0.5 text-[11px] leading-4 text-muted-foreground">
                    {entry.description}
                  </p>
                ) : null}
              </div>
            </div>
            <div className="flex shrink-0 items-center gap-1">
              {entry.action !== undefined ? (
                <Button
                  variant="secondary"
                  size="xs"
                  testId={`toast-action-${entry.id}`}
                  onClick={(): void => {
                    entry.action?.onClick();
                    dismissToast(entry.id);
                  }}
                >
                  {entry.action.label}
                </Button>
              ) : null}
              <Button
                variant="ghost"
                size="icon-sm"
                ariaLabel="Dismiss notification"
                onClick={(): void => {
                  dismissToast(entry.id);
                }}
                className="size-6"
              >
                <svg
                  aria-hidden="true"
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth={1.75}
                  strokeLinecap="round"
                >
                  <path d="M4 4l8 8M12 4l-8 8" />
                </svg>
              </Button>
            </div>
          </div>
        );
      })}
    </div>
  );
}
