import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { ThemePackId } from '@prometheon/contracts';
import { ThemesApiError, getLocalStorage, useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient, WorkerApiClient } from '@prometheon/domain';
import { Button, Icon, Protected, announce, part, translate, useI18n } from '@prometheon/ui';
import { RawCssTrialDialog } from './RawCssTrialDialog';
import { formatThemeRefusal, targetThemePackId, useSafeThemeStore } from './themeRuntimeHost';

type SettingsClient = Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'getEffectivePreferences'>;

/** Duration of the first-apply keep-or-revert countdown (§4.5). */
export const KEEP_THEME_TIMEOUT_SECONDS: number = 15;

/** Duration of the raw CSS observation trial before the locked decision dialog opens (§4.6). */
export const RAW_CSS_TRIAL_SECONDS: number = 15;

/** Browser storage key remembering which `<id>@<version>` theme packs the user has already kept. */
export const THEME_KEPT_VERSIONS_STORAGE_KEY: string = 'prometheon.themeKeptVersions.v1';

/** Browser storage key remembering which `<id>@<version>@<rawHash>` raw CSS trials the user has kept. */
export const THEME_KEPT_RAW_CSS_STORAGE_KEY: string = 'prometheon.themeKeptRawCss.v1';

const MAX_KEPT_VERSIONS = 128;

function versionKey(packId: ThemePackId, version: string): string {
  return `${packId}@${version}`;
}

function rawCssTrialKey(packId: ThemePackId, version: string, rawCssNoticeHash: string): string {
  return `${packId}@${version}@${rawCssNoticeHash}`;
}

function readStoredKeyList(storageKey: string): string[] {
  try {
    const raw = getLocalStorage()?.getItem(storageKey);
    if (raw == null || raw.length === 0) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((item): item is string => typeof item === 'string' && item.includes('@'));
  } catch {
    return [];
  }
}

function writeStoredKey(storageKey: string, key: string): void {
  const existing = readStoredKeyList(storageKey);
  if (existing.includes(key)) return;
  const next = [...existing.slice(-(MAX_KEPT_VERSIONS - 1)), key];
  try {
    getLocalStorage()?.setItem(storageKey, JSON.stringify(next));
  } catch {
    // Ignore storage errors; the prompt will simply ask again next session.
  }
}

/** Whether the user has already confirmed keeping this exact pack version. */
export function hasKeptThemeVersion(packId: ThemePackId, version: string): boolean {
  return readStoredKeyList(THEME_KEPT_VERSIONS_STORAGE_KEY).includes(versionKey(packId, version));
}

/** Records that the user confirmed keeping this exact pack version. */
export function markThemeVersionKept(packId: ThemePackId, version: string): void {
  writeStoredKey(THEME_KEPT_VERSIONS_STORAGE_KEY, versionKey(packId, version));
}

/** Clears remembered kept pack versions (used by tests). */
export function clearKeptThemeVersions(): void {
  try {
    getLocalStorage()?.removeItem(THEME_KEPT_VERSIONS_STORAGE_KEY);
  } catch {
    // Ignore storage errors.
  }
}

/** Whether the user has already confirmed keeping this exact pack version's raw CSS trial. */
export function hasKeptRawCssVersion(
  packId: ThemePackId,
  version: string,
  rawCssNoticeHash: string,
): boolean {
  return readStoredKeyList(THEME_KEPT_RAW_CSS_STORAGE_KEY).includes(
    rawCssTrialKey(packId, version, rawCssNoticeHash),
  );
}

/** Records that the user confirmed keeping this exact pack version's raw CSS trial. */
export function markRawCssVersionKept(
  packId: ThemePackId,
  version: string,
  rawCssNoticeHash: string,
): void {
  writeStoredKey(THEME_KEPT_RAW_CSS_STORAGE_KEY, rawCssTrialKey(packId, version, rawCssNoticeHash));
}

/** Clears remembered kept raw CSS trials (used by tests). */
export function clearKeptRawCssVersions(): void {
  try {
    getLocalStorage()?.removeItem(THEME_KEPT_RAW_CSS_STORAGE_KEY);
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

export interface PendingRawCssTrial {
  readonly packId: ThemePackId;
  readonly packName: string;
  readonly version: string;
  readonly rawCssNoticeHash: string;
  /** The `appearance.theme_pack` setting value to restore on "Go back" (`null` clears the setting). */
  readonly previousPackId: ThemePackId | null;
  /** Whether "Go back" should also withdraw this pack version's raw CSS consent. */
  readonly withdrawConsentOnRevert: boolean;
  /** `observing`: 15s with raw CSS active and no host bar; `deciding`: locked dialog with raw CSS suspended. */
  readonly phase: 'observing' | 'deciding';
}

export interface StartRawCssTrialInput {
  readonly packId: ThemePackId;
  readonly packName: string;
  readonly version: string;
  readonly rawCssNoticeHash: string;
  readonly previousPackId: ThemePackId | null;
  readonly withdrawConsentOnRevert: boolean;
}

export interface ThemeKeepState {
  readonly pending: PendingThemeKeep | null;
  readonly rawCssTrial: PendingRawCssTrial | null;
  /** Starts (or replaces) the 15-second keep-or-revert prompt for a newly applied pack version. */
  readonly start: (next: PendingThemeKeep) => void;
  /** Starts the 15-second raw CSS observation trial with no host bar (§4.6). */
  readonly startRawCssTrial: (next: StartRawCssTrialInput) => void;
  /** Advances the active raw CSS trial to its suspended locked decision dialog. */
  readonly openRawCssTrialDialog: () => void;
  /** Cancels any active keep-or-revert prompt or raw CSS trial without changing settings. */
  readonly cancel: () => void;
}

export const useThemeKeepStore: UseBoundStore<StoreApi<ThemeKeepState>> = create<ThemeKeepState>((set, get) => ({
  pending: null,
  rawCssTrial: null,
  start: (next): void => {
    const current = get().pending;
    const currentTrial = get().rawCssTrial;
    // Switching directly from an unkept pack to another unkept pack preserves the last kept fallback.
    const previousPackId = current !== null
      ? current.previousPackId
      : currentTrial !== null
        ? currentTrial.previousPackId
        : next.previousPackId;
    set({ pending: { ...next, previousPackId }, rawCssTrial: null });
  },
  startRawCssTrial: (next): void => {
    const current = get().pending;
    const currentTrial = get().rawCssTrial;
    const previousPackId = current !== null
      ? current.previousPackId
      : currentTrial !== null
        ? currentTrial.previousPackId
        : next.previousPackId;
    set({
      pending: null,
      rawCssTrial: { ...next, previousPackId, phase: 'observing' },
    });
  },
  openRawCssTrialDialog: (): void => {
    const trial = get().rawCssTrial;
    if (trial === null || trial.phase === 'deciding') return;
    set({ rawCssTrial: { ...trial, phase: 'deciding' } });
  },
  cancel: (): void => {
    set({ pending: null, rawCssTrial: null });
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

interface ActiveRawCssTrialProps extends ThemeKeepBarProps {
  readonly trial: PendingRawCssTrial;
}

function ActiveRawCssTrial(props: ActiveRawCssTrialProps): ReactElement | null {
  const { trial, workerClient = null, themesClient = null, onRevert } = props;
  const { locale } = useI18n();
  const [busy, setBusy] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const settledRef = useRef<boolean>(false);

  // During the 15-second observation period no host bar renders so raw CSS stays active on screen (§4.6).
  useEffect(() => {
    if (trial.phase !== 'observing') return undefined;
    announce(translate(locale, 'themes.trial.started', { name: trial.packName, seconds: RAW_CSS_TRIAL_SECONDS }));
    const timer = window.setTimeout(() => {
      useThemeKeepStore.getState().openRawCssTrialDialog();
    }, RAW_CSS_TRIAL_SECONDS * 1000);
    return (): void => {
      window.clearTimeout(timer);
    };
  }, [trial.phase, trial.packName, locale]);

  const handleKeep = useCallback((): void => {
    if (settledRef.current) return;
    settledRef.current = true;
    markThemeVersionKept(trial.packId, trial.version);
    markRawCssVersionKept(trial.packId, trial.version, trial.rawCssNoticeHash);
    useThemeKeepStore.getState().cancel();
    announce(translate(locale, 'themes.keep.kept', { name: trial.packName }));
  }, [trial.packId, trial.packName, trial.version, trial.rawCssNoticeHash, locale]);

  const handleWithoutRawCss = useCallback(async (): Promise<void> => {
    if (settledRef.current) return;
    settledRef.current = true;
    setBusy(true);
    setError(null);
    try {
      if (themesClient !== null) {
        try {
          await useThemePackStore.getState().setRawCss(themesClient, trial.packId, { use: false });
        } catch (err: unknown) {
          if (err instanceof ThemesApiError && err.refusal?.code === 'raw_css_off') {
            await useThemePackStore.getState().refresh(themesClient);
            await useThemePackStore.getState().syncActive(themesClient, trial.packId);
          } else {
            settledRef.current = false;
            const tr = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]): string =>
              translate(locale, key, params);
            const reason = err instanceof ThemesApiError && err.refusal !== null
              ? formatThemeRefusal(err.refusal, tr)
              : tr('themes.refusal.nothing_to_use');
            setError(reason);
            return;
          }
        }
      }
      markThemeVersionKept(trial.packId, trial.version);
      useThemeKeepStore.getState().cancel();
      announce(translate(locale, 'themes.keep.kept', { name: trial.packName }));
    } finally {
      setBusy(false);
    }
  }, [themesClient, trial.packId, trial.packName, trial.version, locale]);

  const handleGoBack = useCallback(async (): Promise<void> => {
    if (settledRef.current) return;
    settledRef.current = true;
    setBusy(true);
    useThemeKeepStore.getState().cancel();
    try {
      if (trial.withdrawConsentOnRevert && themesClient !== null) {
        try {
          await useThemePackStore.getState().setRawCss(themesClient, trial.packId, { use: false });
        } catch {
          // If the switch is already off or pack is gone, continue restoring the previous theme.
        }
      }
      if (workerClient !== null && trial.previousPackId !== trial.packId) {
        await useAppSettingsStore.getState().patch(workerClient, {
          appearance: { theme_pack: trial.previousPackId },
        });
      }
      if (themesClient !== null) {
        const s = useAppSettingsStore.getState();
        const target =
          workerClient !== null
            ? (targetThemePackId(s.settings, s.effective) ?? null)
            : (trial.previousPackId === BUILTIN_THEME_ID ? null : trial.previousPackId);
        await useThemePackStore.getState().syncActive(themesClient, target);
      }
      if (onRevert !== undefined) {
        await onRevert(trial.previousPackId);
      }
      announce(translate(locale, 'themes.keep.reverted'));
    } finally {
      setBusy(false);
    }
  }, [
    trial.packId,
    trial.previousPackId,
    trial.withdrawConsentOnRevert,
    workerClient,
    themesClient,
    onRevert,
    locale,
  ]);

  if (trial.phase !== 'deciding') return null;

  return (
    <RawCssTrialDialog
      open
      packName={trial.packName}
      armKey={`${trial.packId}@${trial.version}:${trial.rawCssNoticeHash}`}
      busy={busy}
      error={error}
      onKeep={handleKeep}
      onWithoutRawCss={(): void => { void handleWithoutRawCss(); }}
      onGoBack={(): void => { void handleGoBack(); }}
    />
  );
}

/**
 * Locked keep-or-revert bar shown on the first apply of a theme pack version (§4.5, KIT-01),
 * and coordinator for the 15-second raw CSS trial + suspended locked decision dialog (§4.6).
 * Always wears the built-in look (`<Protected level="locked">`).
 */
export function ThemeKeepBar(props: ThemeKeepBarProps): ReactElement | null {
  const pending = useThemeKeepStore((s) => s.pending);
  const rawCssTrial = useThemeKeepStore((s) => s.rawCssTrial);
  const safeThemeActive = useSafeThemeStore((s) => s.active);

  useEffect(() => {
    if (safeThemeActive && (pending !== null || rawCssTrial !== null)) {
      useThemeKeepStore.getState().cancel();
    }
  }, [safeThemeActive, pending, rawCssTrial]);

  if (safeThemeActive) return null;

  if (rawCssTrial !== null) {
    return (
      <ActiveRawCssTrial
        key={`raw:${rawCssTrial.packId}@${rawCssTrial.version}:${rawCssTrial.rawCssNoticeHash}`}
        trial={rawCssTrial}
        {...props}
      />
    );
  }

  if (pending === null) return null;

  return (
    <ActiveThemeKeepBar
      key={`${pending.packId}@${pending.version}`}
      pending={pending}
      {...props}
    />
  );
}
