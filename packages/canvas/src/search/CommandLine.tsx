import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import type { FocusEvent, KeyboardEvent, ReactElement, ReactNode } from 'react';
import { singleKeyShortcutsEnabled } from '@prometheon/domain';
import {
  Icon,
  cn,
  isDialogOpen,
  isEditableElementFocused,
  part,
  useI18n,
} from '@prometheon/ui';
import { modifierKeyLabel } from './KeyboardShortcutsModal';

export interface CommandLineRow {
  readonly id: string;
  readonly testId: string;
  readonly content: ReactNode;
  readonly shortcut?: string | undefined;
  readonly onSelect: () => void;
}

export interface CommandLineGroup {
  readonly id: string;
  readonly heading: string;
  readonly rows: readonly CommandLineRow[];
}

export interface CommandLineProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly query: string;
  readonly onQueryChange: (query: string) => void;
  readonly groups: readonly CommandLineGroup[];
  readonly stale: boolean;
  readonly emptyVisible: boolean;
}

/**
 * Fixed bottom command line (`command.model: line`, e.g. `bitfire`).
 * Shares the exact same command set as `GlobalCommandPalette`, opens via the palette shortcut
 * (`Mod+K`), via `/` (when no editable element or dialog holds focus), or by clicking/focusing
 * the input, and supports full keyboard navigation and execution.
 */
export function CommandLine(props: CommandLineProps): ReactElement {
  const { open, onOpenChange, query, onQueryChange, groups, stale, emptyVisible } = props;
  const { t } = useI18n();
  const mod = modifierKeyLabel();
  const listboxId = useId();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const optionRefs = useRef(new Map<string, HTMLButtonElement>());
  const [focused, setFocused] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);

  const indexedGroups = useMemo((): readonly {
    readonly id: string;
    readonly heading: string;
    readonly rows: readonly { readonly row: CommandLineRow; readonly index: number }[];
  }[] => {
    let next = 0;
    return groups.map((group) => ({
      id: group.id,
      heading: group.heading,
      rows: group.rows.map((row) => ({ row, index: next++ })),
    }));
  }, [groups]);

  const flatRows = useMemo(
    (): readonly CommandLineRow[] => groups.flatMap((group) => group.rows),
    [groups],
  );

  const safeActiveIndex = flatRows.length === 0 ? -1 : Math.min(activeIndex, flatRows.length - 1);
  const activeRow = safeActiveIndex >= 0 ? flatRows[safeActiveIndex] : undefined;
  const activeOptionId = open && activeRow !== undefined ? `${listboxId}-opt-${activeRow.id}` : undefined;

  const openRef = useRef(open);
  const onOpenChangeRef = useRef(onOpenChange);
  useEffect(() => {
    openRef.current = open;
    onOpenChangeRef.current = onOpenChange;
  });

  const rememberAndFocus = useCallback((): void => {
    const active = document.activeElement;
    if (active instanceof HTMLElement && containerRef.current?.contains(active) !== true) {
      previousFocusRef.current = active;
    }
    inputRef.current?.focus();
  }, []);

  // Sync focus when `open` is toggled externally (e.g. Mod+K).
  useEffect(() => {
    if (open) {
      rememberAndFocus();
    } else if (containerRef.current?.contains(document.activeElement) === true) {
      inputRef.current?.blur();
    }
  }, [open, rememberAndFocus]);

  // Capture `/` to open the command line before screen listeners (e.g. canvas quick-add).
  useEffect(() => {
    const onWindowKeyDown = (event: globalThis.KeyboardEvent): void => {
      if (event.key !== '/' || event.metaKey || event.ctrlKey || event.altKey) {
        return;
      }
      if (isEditableElementFocused(event.target) || isDialogOpen() || !singleKeyShortcutsEnabled()) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      rememberAndFocus();
      if (!openRef.current) {
        onOpenChangeRef.current(true);
      }
    };
    window.addEventListener('keydown', onWindowKeyDown, true);
    return (): void => {
      window.removeEventListener('keydown', onWindowKeyDown, true);
    };
  }, [rememberAndFocus]);

  // Keep the highlighted option scrolled into view.
  useEffect(() => {
    if (!open || activeRow === undefined) {
      return;
    }
    const el = optionRefs.current.get(activeRow.id);
    if (el !== undefined && typeof el.scrollIntoView === 'function') {
      el.scrollIntoView({ block: 'nearest' });
    }
  }, [open, activeRow]);

  const closeLine = useCallback(
    (restoreFocus: boolean): void => {
      onQueryChange('');
      setActiveIndex(0);
      onOpenChange(false);
      if (restoreFocus) {
        const previous = previousFocusRef.current;
        previousFocusRef.current = null;
        if (previous !== null && previous.isConnected) {
          previous.focus();
          return;
        }
      }
      inputRef.current?.blur();
    },
    [onOpenChange, onQueryChange],
  );

  const runRow = useCallback(
    (row: CommandLineRow): void => {
      onQueryChange('');
      setActiveIndex(0);
      onOpenChange(false);
      inputRef.current?.blur();
      row.onSelect();
    },
    [onOpenChange, onQueryChange],
  );

  const handleInputKeyDown = (event: KeyboardEvent<HTMLInputElement>): void => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeLine(true);
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (!open) {
        onOpenChange(true);
      }
      if (flatRows.length > 0) {
        setActiveIndex((prev) => (prev + 1) % flatRows.length);
      }
      return;
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (!open) {
        onOpenChange(true);
      }
      if (flatRows.length > 0) {
        setActiveIndex((prev) => (prev - 1 + flatRows.length) % flatRows.length);
      }
      return;
    }
    if (event.key === 'Home' && open && flatRows.length > 0) {
      event.preventDefault();
      setActiveIndex(0);
      return;
    }
    if (event.key === 'End' && open && flatRows.length > 0) {
      event.preventDefault();
      setActiveIndex(flatRows.length - 1);
      return;
    }
    if (event.key === 'Enter') {
      if (activeRow !== undefined) {
        event.preventDefault();
        runRow(activeRow);
      }
    }
  };

  const handleContainerBlur = (event: FocusEvent<HTMLDivElement>): void => {
    const next = event.relatedTarget;
    if (next instanceof Node && containerRef.current?.contains(next) === true) {
      return;
    }
    setFocused(false);
    if (open) {
      onQueryChange('');
      setActiveIndex(0);
      onOpenChange(false);
    }
  };

  const state: { readonly focus?: boolean; readonly open?: boolean } = {
    focus: focused,
    open,
  };

  const resultsLabel = t(
    flatRows.length === 1 ? 'commandLine.results.one' : 'commandLine.results.other',
    { n: flatRows.length },
  );

  return (
    <div
      ref={containerRef}
      {...part('command-line', { state })}
      data-testid="command-line"
      onBlur={handleContainerBlur}
      className="relative flex w-full shrink-0 flex-col border-t border-border bg-background text-foreground"
    >
      {open ? (
        <div
          id={listboxId}
          role="listbox"
          aria-label={t('commandLine.label')}
          {...part('menu', { state: 'open' })}
          data-testid="command-line-results"
          className="prometheon-sidebar-scroll absolute inset-x-0 bottom-full z-40 max-h-80 overflow-y-auto border-x border-t border-border bg-popover p-1.5 text-popover-foreground shadow-lg"
        >
          {indexedGroups.map((group) => (
            <div key={group.id} role="group" aria-label={group.heading} className="flex flex-col gap-0.5 py-1">
              <div
                {...part('menu-label')}
                className="px-2 py-1 text-2xs font-semibold text-muted-foreground"
              >
                {group.heading}
              </div>
              {group.rows.map(({ row, index: rowIndex }) => {
                const isActive = rowIndex === safeActiveIndex;
                return (
                  <button
                    key={row.id}
                    ref={(el): void => {
                      if (el === null) {
                        optionRefs.current.delete(row.id);
                      } else {
                        optionRefs.current.set(row.id, el);
                      }
                    }}
                    id={`${listboxId}-opt-${row.id}`}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    {...part('menu-item', { tone: 'neutral', state: isActive ? 'focus' : undefined })}
                    data-testid={row.testId}
                    onMouseDown={(event): void => {
                      // Prevent input blur from closing the list before click completes.
                      event.preventDefault();
                    }}
                    onMouseEnter={(): void => {
                      setActiveIndex(rowIndex);
                    }}
                    onClick={(): void => {
                      runRow(row);
                    }}
                    className={cn(
                      'flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:outline-none',
                      isActive ? 'bg-accent text-accent-foreground' : '',
                    )}
                  >
                    <span className="flex min-w-0 flex-1 items-center gap-2">{row.content}</span>
                    {row.shortcut !== undefined ? (
                      <kbd {...part('kbd')} className="ml-auto shrink-0 font-mono text-3xs text-muted-foreground">
                        {row.shortcut}
                      </kbd>
                    ) : null}
                  </button>
                );
              })}
            </div>
          ))}
          {emptyVisible ? (
            <div data-testid="command-line-empty" className="py-4 text-center text-xs text-muted-foreground">
              {t('commandLine.noMatch', { query: query.trim() })}
            </div>
          ) : null}
          {stale ? (
            <p className="px-2 py-1 text-2xs text-muted-foreground" data-testid="palette-index-stale">
              {t('palette.stale')}
            </p>
          ) : null}
        </div>
      ) : null}

      <div className="flex min-h-[var(--command-line-height)] w-full items-center gap-2 px-3">
        <Icon name="chevron-right" className="size-3.5 shrink-0 text-primary" aria-hidden="true" />
        <input
          ref={inputRef}
          type="text"
          role="combobox"
          aria-label={t('commandLine.label')}
          aria-expanded={open}
          aria-controls={listboxId}
          aria-autocomplete="list"
          {...(activeOptionId !== undefined ? { 'aria-activedescendant': activeOptionId } : {})}
          {...part('command-input', { state: focused ? 'focus' : undefined })}
          value={query}
          placeholder={t('commandLine.placeholder')}
          data-testid="global-command-input"
          onFocus={(): void => {
            setFocused(true);
            if (!open) {
              const active = document.activeElement;
              if (active instanceof HTMLElement && containerRef.current?.contains(active) !== true) {
                previousFocusRef.current = active;
              }
              onOpenChange(true);
            }
          }}
          onChange={(event): void => {
            const next = event.currentTarget.value;
            onQueryChange(next);
            setActiveIndex(0);
            if (!open) {
              onOpenChange(true);
            }
          }}
          onKeyDown={handleInputKeyDown}
          className="h-7 min-w-0 flex-1 bg-transparent font-mono text-xs text-foreground placeholder:text-muted-foreground focus:outline-none"
        />
        <div className="flex shrink-0 items-center gap-2 text-3xs text-muted-foreground">
          {open ? (
            <>
              <span className="tabular-nums" data-testid="command-line-count">
                {resultsLabel}
              </span>
              <span className="inline-flex items-center gap-1">
                <kbd {...part('kbd')} className="rounded-sm border border-border bg-muted px-1 py-0.5 font-mono text-4xs text-muted-foreground">
                  ↑↓
                </kbd>
                <span>{t('commandLine.move')}</span>
              </span>
              <span className="inline-flex items-center gap-1">
                <kbd {...part('kbd')} className="rounded-sm border border-border bg-muted px-1 py-0.5 font-mono text-4xs text-muted-foreground">
                  Enter
                </kbd>
                <span>{t('commandLine.run')}</span>
              </span>
              <span className="inline-flex items-center gap-1">
                <kbd {...part('kbd')} className="rounded-sm border border-border bg-muted px-1 py-0.5 font-mono text-4xs text-muted-foreground">
                  Esc
                </kbd>
                <span>{t('commandLine.close')}</span>
              </span>
            </>
          ) : (
            <span data-testid="command-line-hint">
              {t('commandLine.hint', { keys: `${mod}K` })}
            </span>
          )}
        </div>
      </div>
    </div>
  );
}
