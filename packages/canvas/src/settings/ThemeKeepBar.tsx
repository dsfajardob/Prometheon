import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { ThemePackId } from '@prometheon/contracts';
import { getLocalStorage, useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient, WorkerApiClient } from '@prometheon/domain';
import { Button, Icon, Protected, announce, part, useI18n } from '@prometheon/ui';
import { targetThemePackId, useSafeThemeStore } from './themeRuntimeHost';

type SettingsClient = Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'getEffectivePreferences'>;

/** Duration of the first-apply keep-or-revert countdown (§4.5). */
export const KEEP_THEME_TIMEOUT_SECONDS: number = 15;

/** Browser storage key remembering which `<id>@<version>` theme packs the user has already kept. */
export const THEME_KEPT_VERSIONS_STORAGE_KEY: string = 'prometheon.themeKeptVersions.v1';

const MAX_KEPT_VERSIONS = 128;

function versionKey(packId: ThemePackId, version: string): string {
  return `${packId}@${version}`;
}

function readKeptVersionKeys(): string[] {
  try {
    const raw = getLocalStorage()?.getItem(THEME_KEPT_VERSIONS_STORAGE_KEY);
    if (raw == null || raw.length === 0) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((item): item is string => typeof item === 'string' && item.includes('@'));
  } catch {
    return [];
  }
}

/** Whether the user has already confirmed keeping this exact pack version. */
export function hasKeptThemeVersion(packId: ThemePackId, version: string): boolean {
  return readKeptVersionKeys().includes(versionKey(packId, version));
}

/** Records that the user confirmed keeping this exact pack version. */
export function markThemeVersionKept(packId: ThemePackId, version: string): void {
  const key = versionKey(packId, version);
  const existing = readKeptVersionKeys();
  if (existing.includes(key)) return;
  const next = [...existing.slice(-(MAX_KEPT_VERSIONS - 1)), key];
  try {
    getLocalStorage()?.setItem(THEME_KEPT_VERSIONS_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Ignore storage errors; the prompt will simply ask again next session.
  }
}

/** Clears remembered kept pack versions (used by tests). */
export function clearKeptThemeVersions(): void {
  try {
    getLocalStorage()?.removeItem(THEME_KEPT_VERSIONS_STORAGE_KEY);
  } catch {
    // Ignore storage errors.
  }
}

export interface PendingThemeKeep {
  readonly packId: ThemePackId;
  readonly packName: string;
  readonly version: string;
  /** The `appearance.theme_pack` setting value to restore on revert (`null` clears the setting). */
  readonly previousPackId: ThemePackId | null;
}

export interface ThemeKeepState {
  readonly pending: PendingThemeKeep | null;
  /** Starts (or replaces) the 15-second keep-or-revert prompt for a newly applied pack version. */
  readonly start: (next: PendingThemeKeep) => void;
  /** Cancels any active keep-or-revert prompt without changing settings. */
  readonly cancel: () => void;
}

export const useThemeKeepStore: UseBoundStore<StoreApi<ThemeKeepState>> = create<ThemeKeepState>((set, get) => ({
  pending: null,
  start: (next): void => {
    const current = get().pending;
    // Switching directly from an unkept pack to another unkept pack preserves the last kept fallback.
    const previousPackId = current !== null ? current.previousPackId : next.previousPackId;
    set({ pending: { ...next, previousPackId } });
  },
  cancel: (): void => {
    set({ pending: null });
  },
}));

export interface ThemeKeepBarProps {
  readonly workerClient?: SettingsClient | null | undefined;
  readonly themesClient?: ThemesApiClient | null | undefined;
  /** Optional hook called when reverting (in addition to patching `workerClient` if present). */
  readonly onRevert?: ((previousPackId: ThemePackId | null) => Promise<void> | void) | undefined;
}

interface ActiveThemeKeepBarProps extends ThemeKeepBarProps {
  readonly pending: PendingThemeKeep;
}

function ActiveThemeKeepBar(props: ActiveThemeKeepBarProps): ReactElement {
  const { pending, workerClient = null, themesClient = null, onRevert } = props;
  const { t } = useI18n();
  const [remaining, setRemaining] = useState<number>(KEEP_THEME_TIMEOUT_SECONDS);
  const [reverting, setReverting] = useState<boolean>(false);
  const settledRef = useRef<boolean>(false);

  const handleKeep = useCallback((): void => {
    if (settledRef.current) return;
    settledRef.current = true;
    markThemeVersionKept(pending.packId, pending.version);
    useThemeKeepStore.getState().cancel();
    announce(t('themes.keep.kept', { name: pending.packName }));
  }, [pending.packId, pending.version, pending.packName, t]);

  const handleRevert = useCallback(async (): Promise<void> => {
    if (settledRef.current) return;
    settledRef.current = true;
    setReverting(true);
    useThemeKeepStore.getState().cancel();
    try {
      if (workerClient !== null) {
        await useAppSettingsStore.getState().patch(workerClient, {
          appearance: { theme_pack: pending.previousPackId },
        });
      }
      if (themesClient !== null) {
        const s = useAppSettingsStore.getState();
        const target =
          workerClient !== null
            ? (targetThemePackId(s.settings, s.effective) ?? null)
            : (pending.previousPackId === BUILTIN_THEME_ID ? null : pending.previousPackId);
        await useThemePackStore.getState().syncActive(themesClient, target);
      }
      if (onRevert !== undefined) {
        await onRevert(pending.previousPackId);
      }
      announce(t('themes.keep.reverted'));
    } finally {
      setReverting(false);
    }
  }, [pending.previousPackId, workerClient, themesClient, onRevert, t]);

  useEffect(() => {
    settledRef.current = false;
    let left = KEEP_THEME_TIMEOUT_SECONDS;
    const interval = window.setInterval(() => {
      left -= 1;
      if (left <= 0) {
        window.clearInterval(interval);
        setRemaining(0);
        void handleRevert();
        return;
      }
      setRemaining(left);
    }, 1000);
    return (): void => {
      window.clearInterval(interval);
    };
  }, [handleRevert]);

  return (
    <Protected level="locked">
      <div
        role="region"
        aria-label={t('themes.keep.title')}
        data-testid="theme-keep-bar"
        {...part('alert', { tone: 'warning' })}
        className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-border bg-muted px-4 py-2 text-xs text-foreground"
      >
        <div className="flex min-w-0 items-start gap-2">
          <Icon name="palette" aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-primary" />
          <div className="flex min-w-0 flex-col gap-0.5">
            <span className="font-semibold text-foreground">{t('themes.keep.title')}</span>
            <span className="tabular-nums text-muted-foreground" data-testid="theme-keep-countdown">
              {t(remaining === 1 ? 'themes.keep.countdown.one' : 'themes.keep.countdown.other', { n: remaining })}
            </span>
          </div>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="primary"
            size="xs"
            testId="theme-keep-confirm"
            disabled={reverting}
            onClick={handleKeep}
          >
            {t('themes.keep.keep')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="xs"
            testId="theme-keep-revert"
            disabled={reverting}
            onClick={(): void => { void handleRevert(); }}
          >
            {t('themes.keep.revert')}
          </Button>
        </div>
      </div>
    </Protected>
  );
}

/**
 * Locked keep-or-revert bar shown on the first apply of a theme pack version (§4.5, KIT-01).
 * Always wears the built-in look (`<Protected level="locked">`), counts down 15 seconds, and
 * restores the previous theme when the user clicks "Go back" or lets the countdown finish.
 */
export function ThemeKeepBar(props: ThemeKeepBarProps): ReactElement | null {
  const pending = useThemeKeepStore((s) => s.pending);
  const safeThemeActive = useSafeThemeStore((s) => s.active);

  useEffect(() => {
    if (safeThemeActive && pending !== null) {
      useThemeKeepStore.getState().cancel();
    }
  }, [safeThemeActive, pending]);

  if (pending === null || safeThemeActive) return null;

  return (
    <ActiveThemeKeepBar
      key={`${pending.packId}@${pending.version}`}
      pending={pending}
      {...props}
    />
  );
}
