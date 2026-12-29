import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { ThemePackId } from '@prometheon/contracts';
import { ThemesApiError, useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient, WorkerApiClient } from '@prometheon/domain';
import { Button, Icon, Protected, part, useI18n } from '@prometheon/ui';
import {
  exitSafeTheme, formatThemeRefusal, targetThemePackId, useSafeThemeStore, writeThemePackCopy,
} from './themeRuntimeHost';

type SettingsClient = Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'getEffectivePreferences'>;

export interface SafeThemeBannerProps {
  readonly themesClient?: ThemesApiClient | null | undefined;
  readonly workerClient?: SettingsClient | null | undefined;
}

/**
 * Locked banner shown whenever the safe theme is active (`?theme=safe`, `Mod+Alt+Shift+0`, or
 * the command palette, §4.5). Always wears the built-in look (`<Protected level="locked">`).
 * Offers "Use my theme again", "Use my theme without its raw CSS" when raw CSS is in use, and
 * "Remove the theme" without changing any setting until the user picks an action.
 */
export function SafeThemeBanner(props: SafeThemeBannerProps): ReactElement | null {
  const { themesClient = null, workerClient = null } = props;
  const safeActive = useSafeThemeStore((s) => s.active);
  const settings = useAppSettingsStore((s) => s.settings);
  const effective = useAppSettingsStore((s) => s.effective);
  const activePack = useThemePackStore((s) => s.active);
  const installedList = useThemePackStore((s) => s.list?.installed ?? null);
  const [busyAction, setBusyAction] = useState<'without-raw' | 'remove' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { t } = useI18n();

  useEffect(() => {
    if (safeActive && themesClient !== null && installedList === null) {
      void useThemePackStore.getState().refresh(themesClient);
    }
  }, [safeActive, themesClient, installedList]);

  if (!safeActive) return null;

  const resolvedTarget = targetThemePackId(settings, effective);
  const targetId: ThemePackId | null =
    resolvedTarget !== undefined && resolvedTarget !== null
      ? resolvedTarget
      : activePack !== null && activePack.id !== BUILTIN_THEME_ID
        ? activePack.id
        : null;

  const installedEntry = targetId !== null
    ? installedList?.find((entry) => entry.manifest.id === targetId) ?? null
    : null;
  const hasRawCss =
    targetId !== null &&
    ((activePack !== null && activePack.id === targetId && activePack.raw_css_path != null) ||
      installedEntry?.report.raw_css?.used === true ||
      (settings.appearance?.raw_theme_css === true && installedEntry?.record.confirmed_raw_css_notice_hash != null));
  const targetName = installedEntry?.manifest.name ?? targetId ?? '';

  const handleUseMine = (): void => {
    setError(null);
    exitSafeTheme();
  };

  const handleUseWithoutRawCss = async (): Promise<void> => {
    if (targetId === null || themesClient === null) return;
    setBusyAction('without-raw');
    setError(null);
    try {
      await useThemePackStore.getState().setRawCss(themesClient, targetId, { use: false });
      exitSafeTheme();
    } catch (err: unknown) {
      if (err instanceof ThemesApiError && err.refusal?.code === 'raw_css_off') {
        exitSafeTheme();
        return;
      }
      const reason = err instanceof ThemesApiError && err.refusal !== null
        ? formatThemeRefusal(err.refusal, t)
        : t('themes.refusal.nothing_to_use');
      setError(t('themes.appearance.unusable', { name: targetName, reason }));
    } finally {
      setBusyAction(null);
    }
  };

  const handleRemove = async (): Promise<void> => {
    if (targetId === null || themesClient === null) return;
    setBusyAction('remove');
    setError(null);
    try {
      await useThemePackStore.getState().remove(themesClient, targetId);
      writeThemePackCopy(null);
      if (workerClient !== null && settings.appearance?.theme_pack === targetId) {
        await useAppSettingsStore.getState().patch(workerClient, { appearance: { theme_pack: null } });
      }
      exitSafeTheme();
    } catch (err: unknown) {
      const reason = err instanceof ThemesApiError && err.refusal !== null
        ? formatThemeRefusal(err.refusal, t)
        : t('themes.refusal.nothing_to_use');
      setError(t('themes.remove.failed', { reason }));
    } finally {
      setBusyAction(null);
    }
  };

  return (
    <Protected level="locked">
      <div
        role="region"
        aria-label={t('themes.safe.title')}
        data-testid="safe-theme-banner"
        {...part('alert', { tone: 'warning' })}
        className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-border bg-muted px-4 py-2 text-xs text-foreground"
      >
        <div className="flex min-w-0 items-start gap-2">
          <Icon name="shield-alert" aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-status-warning" />
          <div className="flex min-w-0 flex-col gap-0.5">
            <span className="font-semibold text-foreground">{t('themes.safe.title')}</span>
            <span className="text-muted-foreground">{t('themes.safe.body')}</span>
            {error !== null ? (
              <span role="alert" data-testid="safe-theme-error" className="text-status-error">
                {error}
              </span>
            ) : null}
          </div>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="primary"
            size="xs"
            testId="safe-theme-use-mine"
            disabled={busyAction !== null}
            onClick={handleUseMine}
          >
            {t('themes.safe.useMine')}
          </Button>
          {hasRawCss && themesClient !== null ? (
            <Button
              type="button"
              variant="secondary"
              size="xs"
              testId="safe-theme-without-raw-css"
              disabled={busyAction !== null}
              onClick={(): void => { void handleUseWithoutRawCss(); }}
            >
              {t('themes.safe.useMineWithoutRawCss')}
            </Button>
          ) : null}
          {targetId !== null && themesClient !== null ? (
            <Button
              type="button"
              variant="danger"
              size="xs"
              testId="safe-theme-remove"
              disabled={busyAction !== null}
              onClick={(): void => { void handleRemove(); }}
            >
              {t('themes.safe.remove')}
            </Button>
          ) : null}
        </div>
      </div>
    </Protected>
  );
}
