import { createContext, useCallback, useContext, useState } from 'react';
import type { KeyboardEvent, ReactElement, ReactNode } from 'react';
import { cn } from '../classNames';
import { useI18n } from '../i18n';
import { part } from '../theming/part';
import { Dialog, DialogContent, DialogTitle } from './Dialog';
import type { DialogSectionProps } from './Dialog';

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
        {...part('command')}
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
  readonly ariaLabel?: string | undefined;
  readonly autoFocus?: boolean | undefined;
  readonly testId?: string | undefined;
  readonly onKeyDown?: ((event: KeyboardEvent<HTMLInputElement>) => void) | undefined;
}

export function CommandInput(props: CommandInputProps): ReactElement {
  const ctx = useContext(CommandContext);
  const { t } = useI18n();
  const [focused, setFocused] = useState<boolean>(false);
  const placeholder = props.placeholder ?? t('ui.command.placeholder');
  return (
    <div
      {...part('command-input', { state: focused ? 'focus' : undefined })}
      className="flex items-center gap-2 border-b border-border px-3 py-2"
    >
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
        autoComplete="off"
        spellCheck={false}
        aria-label={props.ariaLabel ?? placeholder}
        value={ctx?.query ?? ''}
        onFocus={(): void => {
          setFocused(true);
        }}
        onBlur={(): void => {
          setFocused(false);
        }}
        onChange={(event): void => {
          ctx?.setQuery(event.currentTarget.value);
        }}
        {...(props.onKeyDown !== undefined
          ? { onKeyDown: props.onKeyDown }
          : {})}
        placeholder={placeholder}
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
        'prometheon-sidebar-scroll max-h-72 overflow-y-auto overscroll-contain p-1.5',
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
        <div
          {...part('menu-label')}
          className="px-2 py-1 text-2xs font-semibold text-muted-foreground"
        >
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
      {...part('menu-item', { tone: 'neutral' })}
      disabled={disabled}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      onClick={(): void => {
        if (!disabled) {
          onSelect();
        }
      }}
      className={cn(
        'flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45 disabled:cursor-not-allowed disabled:opacity-45 [&_svg]:size-3.5 [&_svg]:shrink-0',
        className,
      )}
    >
      {children}
    </button>
  );
}

export function CommandShortcut(props: DialogSectionProps): ReactElement {
  return (
    <kbd
      {...part('kbd')}
      className={cn(
        'ml-auto font-mono text-3xs text-muted-foreground',
        props.className,
      )}
    >
      {props.children}
    </kbd>
  );
}

export function CommandSeparator(): ReactElement {
  return (
    <div
      role="separator"
      {...part('separator', { variant: 'horizontal' })}
      className="my-1 h-px bg-border"
    />
  );
}
