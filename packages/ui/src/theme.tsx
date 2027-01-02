import { useEffect, useSyncExternalStore } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { cn } from './classNames';
import { useI18n } from './i18n';
import {
  getThemeForcedMode,
  refreshSystemTheme,
  subscribeTheme,
  syncThemeFromStorage,
  useTheme,
} from './themeModeStore';
import type { ThemePreference } from './themeModeStore';
import { Icon } from './theming/Icon';
import { part } from './theming/part';

export {
  THEME_STORAGE_KEY,
  applyThemeToDocument,
  detectSystemTheme,
  getStoredThemePreference,
  getThemeForcedMode,
  resolveThemePreference,
  setThemeForcedMode,
  setThemePreference,
  subscribeTheme,
  syncThemeFromStorage,
  useTheme,
} from './themeModeStore';
export type {
  ResolvedTheme,
  ThemePreference,
  ThemeSnapshot,
  UseThemeResult,
} from './themeModeStore';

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
        refreshSystemTheme();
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
      return <Icon name="sun" aria-hidden="true" className="size-3.5 shrink-0" />;
    case 'dark':
      return <Icon name="moon" aria-hidden="true" className="size-3.5 shrink-0" />;
    case 'system':
      return <Icon name="monitor" aria-hidden="true" className="size-3.5 shrink-0" />;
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
    // Direct toggle between light and dark based on the active resolved appearance so every click
    // visibly changes the theme (3-way Light / Dark / System remains in Settings → Appearance).
    const nextPref: ThemePreference = resolvedTheme === 'dark' ? 'light' : 'dark';
    const lockedByPack = activeForcedMode !== null;
    const shownMode: ThemePreference = activeForcedMode ?? resolvedTheme;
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
          'inline-flex size-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-45',
          className,
        )}
      >
        {renderThemeIcon(shownMode)}
      </button>
    );
  }

  return (
    <div
      {...part('toggle-group')}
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
            {...part('toggle-item', { state: { pressed: active } })}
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
              'inline-flex h-6 items-center gap-1 rounded-sm px-2 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-45',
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
