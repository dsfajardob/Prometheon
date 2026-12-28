import { createContext, useContext, useEffect } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { EffectsPreference } from '@prometheon/contracts';
import { useAppSettingsStore } from '@prometheon/domain';
import type { ThemesApiClient } from '@prometheon/domain';
import { GlassBudget, ensureEffectsLevel, useAutoEffectsProbe } from '@prometheon/ui';
import { readPrefsCopy } from './applySettings';
import { useSafeThemeStore } from './themeRuntimeHost';

const ThemesClientContext = createContext<ThemesApiClient | null>(null);

/** Reads the root `ThemesApiClient` supplied by `ThemePackProvider`, or `null` when mounted without one. */
export function useThemesClient(): ThemesApiClient | null {
  return useContext(ThemesClientContext);
}

export interface ThemePackProviderProps {
  readonly themesClient?: ThemesApiClient | null | undefined;
  readonly children: ReactNode;
}

/**
 * Root theme-pack host provider (APPEARANCE-01):
 * - Keeps `html[data-effects]` in sync via `useAutoEffectsProbe` (honouring `appearance.effects`,
 *   safe theme mode, OS reduced-motion / reduced-transparency preferences, and the one-time frame probe).
 * - Exposes the daemon `ThemesApiClient` via context.
 * - Wraps the app tree in `<GlassBudget>` so blurred glass panels never exceed the active theme's `glass.max`.
 */
export function ThemePackProvider(props: ThemePackProviderProps): ReactElement {
  const { themesClient = null, children } = props;
  const safeTheme = useSafeThemeStore((s) => s.active);
  const effectsPref: EffectsPreference = useAppSettingsStore(
    (s) => s.settings.appearance?.effects ?? s.effective?.settings.appearance?.effects ?? readPrefsCopy().effects ?? 'auto',
  );
  const activePreference: EffectsPreference = safeTheme ? 'reduced' : effectsPref;

  useAutoEffectsProbe(activePreference);

  useEffect(() => {
    if (activePreference !== 'auto' || typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      return undefined;
    }
    const motionQuery = window.matchMedia('(prefers-reduced-motion: reduce)');
    const transparencyQuery = window.matchMedia('(prefers-reduced-transparency: reduce)');
    const onChange = (): void => {
      void ensureEffectsLevel('auto');
    };
    motionQuery.addEventListener?.('change', onChange);
    transparencyQuery.addEventListener?.('change', onChange);
    return (): void => {
      motionQuery.removeEventListener?.('change', onChange);
      transparencyQuery.removeEventListener?.('change', onChange);
    };
  }, [activePreference]);

  return (
    <ThemesClientContext value={themesClient}>
      <GlassBudget>{children}</GlassBudget>
    </ThemesClientContext>
  );
}
