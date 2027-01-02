import { useSyncExternalStore } from 'react';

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

export function syncThemeColorMeta(): void {
  if (typeof document === 'undefined' || typeof window === 'undefined' || typeof window.getComputedStyle !== 'function') {
    return;
  }
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta === null) {
    return;
  }
  const background = window.getComputedStyle(document.documentElement).getPropertyValue('--background').trim();
  if (background.length > 0) {
    meta.setAttribute('content', background);
  }
}

export function applyThemeToDocument(preference: ThemePreference): ResolvedTheme {
  const resolved = effectiveResolvedTheme(preference);
  if (typeof document !== 'undefined') {
    const root = document.documentElement;
    root.classList.toggle('dark', resolved === 'dark');
    root.dataset['theme'] = resolved;
    root.dataset['themePreference'] = preference;
    root.style.colorScheme = resolved;
    syncThemeColorMeta();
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

/** Re-evaluates and publishes the resolved theme after an OS color-scheme change when in `system` mode. */
export function refreshSystemTheme(): void {
  if (currentPreference === 'system') {
    const resolvedTheme = applyThemeToDocument('system');
    currentSnapshot = {
      preference: 'system',
      resolvedTheme,
    };
    emitThemeChange();
  }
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
