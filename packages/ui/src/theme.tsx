import { useEffect, useSyncExternalStore } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { cn } from './classNames';
import { useI18n } from './i18n';

export type ThemePreference = 'light' | 'dark' | 'system';
export type ResolvedTheme = 'light' | 'dark';

export const THEME_STORAGE_KEY: string = 'prometheon.theme.v1';

export interface ThemeSnapshot {
  readonly preference: ThemePreference;
  readonly resolvedTheme: ResolvedTheme;
}

type ThemeListener = () => void;

const listeners = new Set<ThemeListener>();

function isValidThemePreference(value: string | null): value is ThemePreference {
  return value === 'light' || value === 'dark' || value === 'system';
}

export function getStoredThemePreference(): ThemePreference {
  try {
    if (typeof globalThis.localStorage !== 'object' || globalThis.localStorage === null) {
      return 'light';
    }
    const raw = globalThis.localStorage.getItem(THEME_STORAGE_KEY);
    return isValidThemePreference(raw) ? raw : 'light';
  } catch {
    return 'light';
  }
}

export function detectSystemTheme(): ResolvedTheme {
  try {
    if (
      typeof window !== 'undefined' &&
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-color-scheme: dark)').matches
    ) {
      return 'dark';
    }
    return 'light';
  } catch {
    return 'light';
  }
}

export function resolveThemePreference(
  preference: ThemePreference,
): ResolvedTheme {
  if (preference === 'system') {
    return detectSystemTheme();
  }
  return preference;
}

let forcedMode: ResolvedTheme | null = null;

function effectiveResolvedTheme(preference: ThemePreference): ResolvedTheme {
  return forcedMode ?? resolveThemePreference(preference);
}

export function applyThemeToDocument(preference: ThemePreference): ResolvedTheme {
  const resolved = effectiveResolvedTheme(preference);
  if (typeof document !== 'undefined') {
    const root = document.documentElement;
    root.classList.toggle('dark', resolved === 'dark');
    root.dataset['theme'] = resolved;
    root.dataset['themePreference'] = preference;
    root.style.colorScheme = resolved;
  }
  return resolved;
}

let currentPreference: ThemePreference = getStoredThemePreference();
let currentSnapshot: ThemeSnapshot = {
  preference: currentPreference,
  resolvedTheme: effectiveResolvedTheme(currentPreference),
};

function emitThemeChange(): void {
  for (const listener of listeners) {
    listener();
  }
}

/** The color mode forced by an active one-mode theme pack, or `null` when both modes are available. */
export function getThemeForcedMode(): ResolvedTheme | null {
  return forcedMode;
}

/**
 * Applies or clears a one-mode theme pack's mode override. While set, the document and `useTheme()`
 * resolve to `mode` without modifying the saved preference in storage; clearing it restores the
 * saved preference's resolved mode.
 */
export function setThemeForcedMode(mode: ResolvedTheme | null): ResolvedTheme {
  const previous = forcedMode;
  forcedMode = mode;
  const resolvedTheme = applyThemeToDocument(currentPreference);
  if (previous !== mode || currentSnapshot.resolvedTheme !== resolvedTheme) {
    currentSnapshot = {
      preference: currentPreference,
      resolvedTheme,
    };
    emitThemeChange();
  }
  return resolvedTheme;
}

export function setThemePreference(next: ThemePreference): ResolvedTheme {
  currentPreference = next;
  try {
    if (typeof globalThis.localStorage === 'object' && globalThis.localStorage !== null) {
      globalThis.localStorage.setItem(THEME_STORAGE_KEY, next);
    }
  } catch {
    // Ignore storage write errors in restricted environments.
  }
  const resolvedTheme = applyThemeToDocument(next);
  currentSnapshot = {
    preference: next,
    resolvedTheme,
  };
  emitThemeChange();
  return resolvedTheme;
}

export function syncThemeFromStorage(): ThemeSnapshot {
  const stored = getStoredThemePreference();
  currentPreference = stored;
  const resolvedTheme = applyThemeToDocument(stored);
  if (
    currentSnapshot.preference !== stored ||
    currentSnapshot.resolvedTheme !== resolvedTheme
  ) {
    currentSnapshot = {
      preference: stored,
      resolvedTheme,
    };
    emitThemeChange();
  }
  return currentSnapshot;
}

/** Calls `listener` after every theme change, wherever it was made; returns the unsubscribe. */
export function subscribeTheme(listener: ThemeListener): () => void {
  listeners.add(listener);
  return (): void => {
    listeners.delete(listener);
  };
}

function getThemeSnapshot(): ThemeSnapshot {
  return currentSnapshot;
}

export interface UseThemeResult {
  readonly preference: ThemePreference;
  readonly resolvedTheme: ResolvedTheme;
  readonly setPreference: (next: ThemePreference) => void;
}

export function useTheme(): UseThemeResult {
  const snapshot = useSyncExternalStore(
    subscribeTheme,
    getThemeSnapshot,
    getThemeSnapshot,
  );
  return {
    preference: snapshot.preference,
    resolvedTheme: snapshot.resolvedTheme,
    setPreference(next: ThemePreference): void {
      setThemePreference(next);
    },
  };
}

export interface ThemeProviderProps {
  readonly children: ReactNode;
}

export function ThemeProvider(props: ThemeProviderProps): ReactElement {
  useEffect(() => {
    syncThemeFromStorage();

    if (
      typeof window !== 'undefined' &&
      typeof window.matchMedia === 'function'
    ) {
      const mediaQuery = window.matchMedia('(prefers-color-scheme: dark)');
      function handleSystemChange(): void {
        if (currentPreference === 'system') {
          const resolvedTheme = applyThemeToDocument('system');
          currentSnapshot = {
            preference: 'system',
            resolvedTheme,
          };
          emitThemeChange();
        }
      }

      mediaQuery.addEventListener('change', handleSystemChange);
      return (): void => {
        mediaQuery.removeEventListener('change', handleSystemChange);
      };
    }
    return undefined;
  }, []);

  return <>{props.children}</>;
}

export interface ThemeToggleProps {
  readonly compact?: boolean | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

const THEME_OPTIONS: readonly ThemePreference[] = ['light', 'dark', 'system'];

function renderThemeIcon(mode: ThemePreference): ReactElement {
  switch (mode) {
    case 'light':
      return (
        <svg
          aria-hidden="true"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          strokeWidth={1.6}
          strokeLinecap="round"
          strokeLinejoin="round"
          className="size-3.5 shrink-0"
        >
          <circle cx={8} cy={8} r={3} />
          <path d="M8 1.75v1.5M8 12.75v1.5M1.75 8h1.5M12.75 8h1.5M3.58 3.58l1.06 1.06M11.36 11.36l1.06 1.06M12.42 3.58l-1.06 1.06M4.64 11.36l-1.06 1.06" />
        </svg>
      );
    case 'dark':
      return (
        <svg
          aria-hidden="true"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          strokeWidth={1.6}
          strokeLinecap="round"
          strokeLinejoin="round"
          className="size-3.5 shrink-0"
        >
          <path d="M13.25 9.85A5.5 5.5 0 0 1 6.15 2.75a5.5 5.5 0 1 0 7.1 7.1Z" />
        </svg>
      );
    case 'system':
      return (
        <svg
          aria-hidden="true"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          strokeWidth={1.6}
          strokeLinecap="round"
          strokeLinejoin="round"
          className="size-3.5 shrink-0"
        >
          <rect x={2} y={2.75} width={12} height={8} rx={1.25} />
          <path d="M5.5 13.25h5M8 10.75v2.5" />
        </svg>
      );
    default:
      return mode satisfies never;
  }
}

export function ThemeToggle(props: ThemeToggleProps): ReactElement {
  const { compact = false, className, testId = 'theme-toggle' } = props;
  const { preference, resolvedTheme, setPreference } = useTheme();
  const activeForcedMode = useSyncExternalStore(
    subscribeTheme,
    getThemeForcedMode,
    getThemeForcedMode,
  );
  const { locale, t } = useI18n();
  const name = (mode: ThemePreference): string => t(`ui.theme.${mode}`);
  const lower = (mode: ThemePreference): string => name(mode).toLocaleLowerCase(locale);

  if (compact) {
    const nextOrder: Record<ThemePreference, ThemePreference> = {
      light: 'dark',
      dark: 'system',
      system: 'light',
    };
    const nextPref = nextOrder[preference];
    const lockedByPack = activeForcedMode !== null;
    const shownMode: ThemePreference = activeForcedMode ?? preference;
    return (
      <button
        type="button"
        data-testid={testId}
        data-theme-preference={preference}
        data-resolved-theme={resolvedTheme}
        disabled={lockedByPack}
        aria-label={t('ui.theme.compactLabel', { current: lower(shownMode), next: lower(nextPref) })}
        title={t('ui.theme.compactTitle', { current: lower(shownMode), resolved: lower(resolvedTheme), next: lower(nextPref) })}
        onClick={(): void => {
          if (!lockedByPack) {
            setPreference(nextPref);
          }
        }}
        className={cn(
          'inline-flex size-8 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-45',
          className,
        )}
      >
        {renderThemeIcon(shownMode)}
      </button>
    );
  }

  return (
    <div
      role="group"
      aria-label={t('ui.theme.group')}
      data-testid={testId}
      data-theme-preference={preference}
      data-resolved-theme={resolvedTheme}
      className={cn(
        'inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5',
        className,
      )}
    >
      {THEME_OPTIONS.map((value) => {
        const option = { value, label: name(value) };
        const unavailable = activeForcedMode !== null && option.value !== activeForcedMode;
        const active =
          activeForcedMode !== null
            ? option.value === activeForcedMode
            : preference === option.value;
        return (
          <button
            key={option.value}
            type="button"
            data-testid={`theme-option-${option.value}`}
            disabled={unavailable}
            aria-pressed={active}
            title={t('ui.theme.option', { theme: option.label })}
            onClick={(): void => {
              if (activeForcedMode === null) {
                setPreference(option.value);
              }
            }}
            className={cn(
              'inline-flex h-6 items-center gap-1 rounded-sm px-2 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-not-allowed disabled:opacity-45',
              active
                ? 'bg-card text-card-foreground shadow-card'
                : 'text-muted-foreground hover:text-foreground',
            )}
          >
            {renderThemeIcon(option.value)}
            <span>{option.label}</span>
          </button>
        );
      })}
    </div>
  );
}
