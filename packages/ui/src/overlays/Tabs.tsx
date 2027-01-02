import { createContext, useCallback, useContext, useId, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement, ReactNode } from 'react';
import { cn } from '../classNames';
import { part } from '../theming/part';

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
      {...part('tabs')}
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
      {...part('tab')}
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
        'inline-flex h-7 items-center justify-center gap-1.5 rounded-sm px-2.5 text-xs font-medium transition-colors select-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-45',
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
