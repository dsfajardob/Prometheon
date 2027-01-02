import { useContext, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type {
  AppearancePreferences,
  DensityPreference,
  EffectsPreference,
  InstalledThemePack,
  MotionPreference,
  SettingsSectionProps,
  ThemePackId,
} from '@prometheon/contracts';
import { ThemesApiError, useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  FIELD_CLASS,
  Icon,
  SettingRow,
  ThemeToggle,
  announce,
  cn,
  part,
  useEffectsLevel,
  useI18n,
} from '@prometheon/ui';
import { RawCssUseDialog } from './RawCssUseDialog';
import { RawCssWarningDialog } from './RawCssWarningDialog';
import { SettingsClientsContext } from './settingsClientsContext';
import { ThemeInstallDialog, formatThemeModes } from './ThemeInstallDialog';
import { hasKeptRawCssVersion, hasKeptThemeVersion, useThemeKeepStore } from './ThemeKeepBar';
import { useThemesClient } from './ThemePackProvider';
import {
  formatThemeActiveFailure,
  formatThemeRefusal,
  targetThemePackId,
  writeThemePackCopy,
} from './themeRuntimeHost';

const DENSITY_OPTIONS: readonly { readonly value: DensityPreference }[] = [{ value: 'comfortable' }, { value: 'compact' }];
const MOTION_OPTIONS: readonly { readonly value: MotionPreference }[] = [{ value: 'system' }, { value: 'reduced' }];
const EFFECTS_OPTIONS: readonly { readonly value: EffectsPreference }[] = [{ value: 'auto' }, { value: 'full' }, { value: 'reduced' }];

/**
 * Settings → Appearance (§4.5, §6.4, APPEARANCE-02):
 * theme pack list (base + installed, bundled/default marks, install with locked preview, first-apply
 * keep-or-revert, remove confirmation), Mode toggle, Effects level, Density, and Motion.
 */
export default function AppearanceSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient, onBrowseDirectory } = useContext(SettingsClientsContext);
  const themesClient = useThemesClient();
  const settings = useAppSettingsStore((s) => s.settings);
  const effective = useAppSettingsStore((s) => s.effective);
  const appearance = settings.appearance ?? null;
  const list = useThemePackStore((s) => s.list);
  const listError = useThemePackStore((s) => s.listError);
  const activePack = useThemePackStore((s) => s.active);
  const activeFailure = useThemePackStore((s) => s.activeFailure);
  const resolvedEffects = useEffectsLevel();
  const { t } = useI18n();

  const [installOpen, setInstallOpen] = useState<boolean>(false);
  const [rawWarningOpen, setRawWarningOpen] = useState<boolean>(false);
  const [rawCssTarget, setRawCssTarget] = useState<InstalledThemePack | null>(null);
  const [rawCssBusyId, setRawCssBusyId] = useState<ThemePackId | null>(null);
  const [applyingId, setApplyingId] = useState<ThemePackId | null>(null);
  const [removeTarget, setRemoveTarget] = useState<InstalledThemePack | null>(null);
  const [removingId, setRemovingId] = useState<ThemePackId | null>(null);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const themeSectionRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (themesClient !== null) {
      void useThemePackStore.getState().refresh(themesClient);
    }
  }, [themesClient]);

  useEffect(() => {
    if (focusedEntryId === 'theme') {
      const node = themeSectionRef.current;
      node?.scrollIntoView?.({ block: 'center' });
      node?.focus({ preventScroll: true });
    }
  }, [focusedEntryId]);

  const disabled = workerClient == null;
  // The daemon merges the group key by key, so one key is sent and `null` removes only it.
  const save = (changes: AppearancePreferences): void => {
    if (workerClient != null) void useAppSettingsStore.getState().patch(workerClient, { appearance: changes });
  };

  const density = appearance?.density ?? null;
  const motion = appearance?.motion ?? null;
  const effects = appearance?.effects ?? null;
  const rawCssEnabled = appearance?.raw_theme_css === true;

  const targetPack = targetThemePackId(settings, effective);
  const activePackId: ThemePackId =
    activePack !== null
      ? activePack.id
      : activeFailure !== null
        ? BUILTIN_THEME_ID
        : targetPack ?? BUILTIN_THEME_ID;
  const defaultPackId = list?.default_pack ?? null;
  const installed = list?.installed ?? [];

  const forcedMode = activePack !== null && activePack.modes.length === 1 ? (activePack.modes[0] ?? null) : null;
  const modeDescription =
    forcedMode === 'light'
      ? t('themes.appearance.modeFixed.light')
      : forcedMode === 'dark'
        ? t('themes.appearance.modeFixed.dark')
        : t('settings.appearance.modeHint');

  const effectsDescription =
    (effects ?? 'auto') === 'auto'
      ? `${t('settings.appearance.effectsHint')} ${t('settings.appearance.effectsAuto', { level: t(`settings.appearance.effects.${resolvedEffects}`) })}`
      : t('settings.appearance.effectsHint');

  const failedPackId = appearance?.theme_pack ?? defaultPackId ?? '';
  const failedPackName =
    installed.find((entry) => entry.manifest.id === failedPackId)?.manifest.name ?? failedPackId;

  const handleApplyBase = async (): Promise<void> => {
    if (workerClient == null || applyingId !== null) return;
    setApplyingId(BUILTIN_THEME_ID);
    useThemeKeepStore.getState().cancel();
    try {
      await useAppSettingsStore.getState().patch(workerClient, {
        appearance: { theme_pack: BUILTIN_THEME_ID },
      });
      if (themesClient !== null) {
        await useThemePackStore.getState().syncActive(themesClient, null);
      } else {
        useThemePackStore.setState({ active: null, activeFailure: null });
      }
    } finally {
      setApplyingId(null);
    }
  };

  const handleApplyPack = async (entry: InstalledThemePack): Promise<void> => {
    if (workerClient == null || applyingId !== null) return;
    const id = entry.manifest.id;
    const previousPackId = appearance?.theme_pack ?? null;
    const previousActive = useThemePackStore.getState().active;
    const previousFailure = useThemePackStore.getState().activeFailure;
    setApplyingId(id);
    try {
      // `syncActive` reads `/api/themes/{id}` + `/api/themes/{id}/compiled` independently of the
      // settings PATCH, so both run in parallel (eliminating the sequential 2-RTT waterfall).
      const [patchOutcome] = await Promise.allSettled([
        useAppSettingsStore.getState().patch(workerClient, {
          appearance: { theme_pack: id },
        }),
        themesClient !== null
          ? useThemePackStore.getState().syncActive(themesClient, id)
          : Promise.resolve(),
      ]);
      const saved = patchOutcome.status === 'fulfilled' && patchOutcome.value;
      if (!saved) {
        if (themesClient !== null) {
          useThemePackStore.setState({
            active: previousActive,
            activeFailure: previousFailure,
          });
        }
        return;
      }
      if (
        themesClient !== null &&
        useThemePackStore.getState().active?.id !== id &&
        useThemePackStore.getState().activeFailure === null
      ) {
        await useThemePackStore.getState().syncActive(themesClient, id);
      }
      const activeAfter = useThemePackStore.getState().active;
      if (useThemePackStore.getState().activeFailure === null) {
        const rawNoticeHash = entry.raw_css?.notice_hash ?? entry.record.confirmed_raw_css_notice_hash ?? null;
        if (activeAfter?.raw_css_path != null && rawNoticeHash !== null) {
          if (!hasKeptRawCssVersion(id, entry.manifest.version, rawNoticeHash)) {
            useThemeKeepStore.getState().startRawCssTrial({
              packId: id,
              packName: entry.manifest.name,
              version: entry.manifest.version,
              rawCssNoticeHash: rawNoticeHash,
              previousPackId,
              withdrawConsentOnRevert: false,
            });
          }
        } else if (!hasKeptThemeVersion(id, entry.manifest.version)) {
          useThemeKeepStore.getState().start({
            packId: id,
            packName: entry.manifest.name,
            version: entry.manifest.version,
            previousPackId,
          });
        }
      }
    } finally {
      setApplyingId(null);
    }
  };

  const handleResetThemePack = (): void => {
    useThemeKeepStore.getState().cancel();
    save({ theme_pack: null });
  };

  const handleRawCssSwitchChange = (next: boolean): void => {
    if (workerClient == null) return;
    if (next) {
      setRawWarningOpen(true);
      return;
    }
    useThemeKeepStore.getState().cancel();
    void (async (): Promise<void> => {
      await useAppSettingsStore.getState().patch(workerClient, {
        appearance: { raw_theme_css: false },
      });
      if (themesClient !== null) {
        await useThemePackStore.getState().refresh(themesClient);
        const wornId = useThemePackStore.getState().active?.id ?? null;
        if (wornId !== null) {
          await useThemePackStore.getState().syncActive(themesClient, wornId);
        }
      }
    })();
  };

  const handleConfirmRawCssSwitch = async (): Promise<void> => {
    if (workerClient == null) return;
    setRawWarningOpen(false);
    await useAppSettingsStore.getState().patch(workerClient, {
      appearance: { raw_theme_css: true },
    });
    if (themesClient !== null) {
      await useThemePackStore.getState().refresh(themesClient);
    }
  };

  const handleResetRawCssSwitch = (): void => {
    if (workerClient == null) return;
    useThemeKeepStore.getState().cancel();
    void (async (): Promise<void> => {
      await useAppSettingsStore.getState().patch(workerClient, {
        appearance: { raw_theme_css: null },
      });
      if (themesClient !== null) {
        await useThemePackStore.getState().refresh(themesClient);
        const wornId = useThemePackStore.getState().active?.id ?? null;
        if (wornId !== null) {
          await useThemePackStore.getState().syncActive(themesClient, wornId);
        }
      }
    })();
  };

  const handleStopRawCss = async (entry: InstalledThemePack): Promise<void> => {
    if (themesClient === null || rawCssBusyId !== null) return;
    const id = entry.manifest.id;
    setRawCssBusyId(id);
    try {
      await useThemePackStore.getState().setRawCss(themesClient, id, { use: false });
      if (useThemeKeepStore.getState().rawCssTrial?.packId === id) {
        useThemeKeepStore.getState().cancel();
      }
    } catch (err: unknown) {
      if (err instanceof ThemesApiError && err.refusal?.code === 'raw_css_off') {
        await useThemePackStore.getState().refresh(themesClient);
        const wornId = useThemePackStore.getState().active?.id ?? null;
        if (wornId !== null) {
          await useThemePackStore.getState().syncActive(themesClient, wornId);
        }
      }
    } finally {
      setRawCssBusyId(null);
    }
  };

  const handleRawCssConfirmed = async (updated: InstalledThemePack): Promise<void> => {
    const id = updated.manifest.id;
    const previousPackId = activePackId === id ? id : (appearance?.theme_pack ?? null);
    setRawCssTarget(null);
    if (workerClient != null && activePackId !== id) {
      await useAppSettingsStore.getState().patch(workerClient, {
        appearance: { theme_pack: id },
      });
    }
    if (themesClient !== null) {
      await useThemePackStore.getState().syncActive(themesClient, id);
    }
    const rawNoticeHash = updated.raw_css?.notice_hash ?? updated.record.confirmed_raw_css_notice_hash;
    if (rawNoticeHash != null && useThemePackStore.getState().activeFailure === null) {
      useThemeKeepStore.getState().startRawCssTrial({
        packId: id,
        packName: updated.manifest.name,
        version: updated.manifest.version,
        rawCssNoticeHash: rawNoticeHash,
        previousPackId,
        withdrawConsentOnRevert: true,
      });
    }
  };

  const handleConfirmRemove = async (): Promise<void> => {
    if (removeTarget === null || themesClient === null || removingId !== null) return;
    const id = removeTarget.manifest.id;
    const name = removeTarget.manifest.name;
    const wasActive = activePackId === id || appearance?.theme_pack === id;
    setRemovingId(id);
    setRemoveError(null);
    try {
      await useThemePackStore.getState().remove(themesClient, id);
      if (
        useThemeKeepStore.getState().pending?.packId === id ||
        useThemeKeepStore.getState().rawCssTrial?.packId === id
      ) {
        useThemeKeepStore.getState().cancel();
      }
      if (wasActive) {
        writeThemePackCopy(null);
        if (workerClient != null) {
          if (appearance?.theme_pack === id) {
            await useAppSettingsStore.getState().patch(workerClient, {
              appearance: { theme_pack: null },
            });
          } else if (effective?.settings.appearance?.theme_pack === id) {
            await useAppSettingsStore.getState().load(workerClient);
          }
        }
      }
      announce(t('themes.remove.removed', { name }));
      setRemoveTarget(null);
    } catch (err: unknown) {
      const reason =
        err instanceof ThemesApiError && err.refusal !== null
          ? formatThemeRefusal(err.refusal, t)
          : t('themes.refusal.nothing_to_use');
      setRemoveError(t('themes.remove.failed', { reason }));
    } finally {
      setRemovingId(null);
    }
  };

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-appearance">
      <div
        ref={themeSectionRef}
        tabIndex={-1}
        role="group"
        aria-label={t('settings.entry.theme')}
        data-testid="settings-theme"
        data-source={appearance?.theme_pack != null ? 'user' : 'app_default'}
        className="flex flex-col gap-3 rounded-md py-3 outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <div className="flex items-start justify-between gap-6">
          <div className="min-w-0 flex-1">
            <h3 className="text-sm font-medium text-foreground">{t('settings.entry.theme')}</h3>
            <p className="mt-0.5 text-xs text-muted-foreground">{t('themes.appearance.hint')}</p>
            <p className="mt-1 text-xs text-muted-foreground" data-testid="settings-theme-bundled-note">
              {t('themes.appearance.bundledNote')}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {appearance?.theme_pack != null ? (
              <Button
                type="button"
                variant="ghost"
                size="xs"
                testId="settings-theme-reset"
                disabled={disabled}
                ariaLabel={t('ui.setting.resetLabel', { label: t('settings.entry.theme') })}
                onClick={handleResetThemePack}
              >
                {t('ui.setting.reset')}
              </Button>
            ) : null}
            <Button
              type="button"
              variant="secondary"
              size="sm"
              testId="settings-theme-install"
              disabled={disabled || themesClient === null}
              onClick={(): void => { setInstallOpen(true); }}
            >
              <Icon name="plus" aria-hidden="true" className="size-3.5 shrink-0" />
              <span>{t('themes.appearance.install')}</span>
            </Button>
          </div>
        </div>

        {activeFailure !== null ? (
          <div
            role="alert"
            data-testid="settings-theme-active-failure"
            {...part('alert', { tone: 'warning' })}
            className="flex items-start gap-2 rounded-md border border-status-warning/40 bg-status-warning/10 px-3 py-2 text-xs text-foreground"
          >
            <Icon name="alert-triangle" aria-hidden="true" className="mt-0.5 size-3.5 shrink-0 text-status-warning" />
            <span>{formatThemeActiveFailure(failedPackName, activeFailure, t)}</span>
          </div>
        ) : null}

        {listError !== null ? (
          <p role="alert" data-testid="settings-theme-list-error" className="text-xs text-status-error">
            {t('themes.list.readFailed')}
          </p>
        ) : themesClient !== null && list === null ? (
          <p role="status" data-testid="settings-theme-list-reading" className="text-xs text-muted-foreground">
            {t('themes.list.reading')}
          </p>
        ) : null}

        <ul className="flex flex-col gap-1.5" data-testid="settings-theme-list">
          <li
            data-testid={`theme-pack-row-${BUILTIN_THEME_ID}`}
            {...part('row', { state: { current: activePackId === BUILTIN_THEME_ID } })}
            className={cn(
              'flex items-start justify-between gap-4 rounded-lg border px-3 py-2.5',
              activePackId === BUILTIN_THEME_ID ? 'border-primary/40 bg-card' : 'border-border bg-card/50',
            )}
          >
            <div className="flex min-w-0 flex-1 items-start gap-3">
              <img
                src="/apple-touch-icon.png"
                alt=""
                className="mt-0.5 size-10 shrink-0 rounded-sm border border-border object-cover"
              />
              <div className="min-w-0 flex-1 space-y-0.5">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-sm font-medium text-foreground">{t('themes.builtin.name')}</span>
                  {activePackId === BUILTIN_THEME_ID ? (
                    <Badge tone="accent" testId={`theme-pack-in-use-${BUILTIN_THEME_ID}`}>
                      {t('themes.list.inUse')}
                    </Badge>
                  ) : null}
                  {defaultPackId === null || defaultPackId === BUILTIN_THEME_ID ? (
                    <Badge variant="outline" testId={`theme-pack-default-${BUILTIN_THEME_ID}`}>
                      {t('themes.list.default')}
                    </Badge>
                  ) : null}
                </div>
                <p className="text-xs text-muted-foreground">{t('themes.builtin.description')}</p>
                <p className="text-2xs text-muted-foreground">{t('themes.modes.both')}</p>
              </div>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              {activePackId !== BUILTIN_THEME_ID ? (
                <Button
                  type="button"
                  variant="secondary"
                  size="xs"
                  testId={`theme-pack-use-${BUILTIN_THEME_ID}`}
                  disabled={disabled || applyingId !== null}
                  onClick={(): void => { void handleApplyBase(); }}
                >
                  {t('themes.list.use')}
                </Button>
              ) : null}
            </div>
          </li>

          {installed.map((entry) => {
            const id = entry.manifest.id;
            const isActive = activePackId === id;
            const isDefault = defaultPackId === id;
            const usable = entry.unusable == null && entry.compiled_hash != null;
            const hasRawCss = entry.report.raw_css != null || entry.raw_css != null;
            const rawCssInUse = rawCssEnabled && entry.report.raw_css?.used === true;
            const thumbnailPath = entry.app_icon_path ?? entry.preview_path ?? null;
            const previewUrl =
              thumbnailPath !== null && themesClient !== null
                ? themesClient.address(thumbnailPath)
                : null;
            return (
              <li
                key={id}
                data-testid={`theme-pack-row-${id}`}
                {...part('row', { state: { current: isActive, disabled: !usable } })}
                className={cn(
                  'flex items-start justify-between gap-4 rounded-lg border px-3 py-2.5',
                  isActive ? 'border-primary/40 bg-card' : 'border-border bg-card/50',
                )}
              >
                <div className="flex min-w-0 flex-1 items-start gap-3">
                  {previewUrl !== null ? (
                    <img
                      src={previewUrl}
                      alt=""
                      className="mt-0.5 size-10 shrink-0 rounded-sm border border-border object-cover"
                    />
                  ) : null}
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-sm font-medium text-foreground">{entry.manifest.name}</span>
                      <span className="text-xs tabular-nums text-muted-foreground">
                        {t('themes.list.version', { version: entry.manifest.version })}
                      </span>
                      {isActive ? (
                        <Badge tone="accent" testId={`theme-pack-in-use-${id}`}>
                          {t('themes.list.inUse')}
                        </Badge>
                      ) : null}
                      {isDefault ? (
                        <Badge variant="outline" testId={`theme-pack-default-${id}`}>
                          {t('themes.list.default')}
                        </Badge>
                      ) : null}
                      {entry.record.origin === 'bundled' ? (
                        <Badge variant="outline" testId={`theme-pack-origin-${id}`}>
                          {t('themes.origin.bundled')}
                        </Badge>
                      ) : entry.record.origin === 'dev' ? (
                        <Badge tone="info" testId={`theme-pack-origin-${id}`}>
                          {t('themes.origin.dev')}
                        </Badge>
                      ) : null}
                      {hasRawCss ? (
                        <Badge
                          tone={rawCssInUse ? 'warning' : undefined}
                          variant={rawCssInUse ? undefined : 'outline'}
                          testId={`theme-pack-raw-css-badge-${id}`}
                        >
                          {t(rawCssInUse ? 'themes.rawCss.inUse' : 'themes.rawCss.unused')}
                        </Badge>
                      ) : null}
                    </div>
                    <p className="text-xs text-muted-foreground">
                      {t('themes.list.by', { author: entry.manifest.author })} · {formatThemeModes(entry.manifest.modes, t)}
                      {entry.record.origin === 'user' ? (
                        <> · <span data-testid={`theme-pack-origin-${id}`}>{t('themes.origin.user')}</span></>
                      ) : null}
                    </p>
                    {entry.manifest.description != null && entry.manifest.description.length > 0 ? (
                      <p className="text-xs text-muted-foreground">{entry.manifest.description}</p>
                    ) : null}
                    {entry.compatibility.status === 'outdated' ? (
                      <p className="text-2xs text-status-warning" data-testid={`theme-pack-outdated-${id}`}>
                        {t('themes.compat.outdated', { max: entry.compatibility.max, core: entry.compatibility.core })}
                      </p>
                    ) : null}
                    {entry.unusable != null ? (
                      <p className="text-xs text-status-error" data-testid={`theme-pack-unusable-${id}`}>
                        {t('themes.list.unusable', { reason: formatThemeRefusal(entry.unusable, t) })}
                      </p>
                    ) : null}
                  </div>
                </div>
                <div className="flex shrink-0 flex-wrap items-center justify-end gap-1.5">
                  {hasRawCss && rawCssEnabled && usable && themesClient !== null ? (
                    rawCssInUse ? (
                      <Button
                        type="button"
                        variant="ghost"
                        size="xs"
                        testId={`theme-pack-raw-css-stop-${id}`}
                        disabled={disabled || rawCssBusyId !== null}
                        onClick={(): void => { void handleStopRawCss(entry); }}
                      >
                        {t('themes.rawCss.stop')}
                      </Button>
                    ) : (
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        testId={`theme-pack-raw-css-use-${id}`}
                        disabled={disabled || rawCssBusyId !== null}
                        onClick={(): void => { setRawCssTarget(entry); }}
                      >
                        {t('themes.rawCss.use')}
                      </Button>
                    )
                  ) : null}
                  {usable && !isActive ? (
                    <Button
                      type="button"
                      variant="secondary"
                      size="xs"
                      testId={`theme-pack-use-${id}`}
                      disabled={disabled || applyingId !== null}
                      onClick={(): void => { void handleApplyPack(entry); }}
                    >
                      {t('themes.list.use')}
                    </Button>
                  ) : null}
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    testId={`theme-pack-remove-${id}`}
                    disabled={disabled || removingId !== null}
                    onClick={(): void => {
                      setRemoveError(null);
                      setRemoveTarget(entry);
                    }}
                  >
                    {t('themes.list.remove')}
                  </Button>
                </div>
              </li>
            );
          })}
        </ul>
      </div>

      {/* Mode stays a separate control from Theme; a picked mode is saved by applySettings. */}
      <SettingRow
        label={t('settings.entry.mode')}
        description={modeDescription}
        source={appearance?.theme != null ? 'user' : 'app_default'}
        testId="settings-mode"
        focused={focusedEntryId === 'mode'}
      >
        <ThemeToggle testId="settings-theme-toggle" />
      </SettingRow>

      <SettingRow
        label={t('settings.entry.effects')}
        description={effectsDescription}
        source={effects !== null ? 'user' : 'app_default'}
        onReset={(): void => { save({ effects: null }); }}
        testId="settings-effects"
        focused={focusedEntryId === 'effects'}
      >
        {(control) => (
          <select
            {...control}
            {...part('field', { size: 'sm' })}
            data-testid="settings-effects-select"
            disabled={disabled}
            value={effects ?? 'auto'}
            onChange={(e): void => {
              const next = EFFECTS_OPTIONS.find((o) => o.value === e.currentTarget.value);
              if (next !== undefined) save({ effects: next.value });
            }}
            className={`${FIELD_CLASS} max-w-48`}
          >
            {EFFECTS_OPTIONS.map((o) => (
              <option key={o.value} value={o.value}>
                {t(`settings.appearance.effects.${o.value}`)}
              </option>
            ))}
          </select>
        )}
      </SettingRow>

      <SettingRow
        label={t('settings.entry.density')}
        description={t('settings.appearance.densityHint')}
        source={density !== null ? 'user' : 'app_default'}
        onReset={(): void => { save({ density: null }); }}
        testId="settings-density"
        focused={focusedEntryId === 'density'}
      >
        {(control) => (
          <select
            {...control}
            {...part('field', { size: 'sm' })}
            data-testid="settings-density-select"
            disabled={disabled}
            value={density ?? 'comfortable'}
            onChange={(e): void => {
              const next = DENSITY_OPTIONS.find((o) => o.value === e.currentTarget.value);
              if (next !== undefined) save({ density: next.value });
            }}
            className={`${FIELD_CLASS} max-w-48`}
          >
            {DENSITY_OPTIONS.map((o) => (
              <option key={o.value} value={o.value}>
                {t(`settings.appearance.density.${o.value}`)}
              </option>
            ))}
          </select>
        )}
      </SettingRow>

      <SettingRow
        label={t('settings.entry.motion')}
        description={t('settings.appearance.motionHint')}
        source={motion !== null ? 'user' : 'app_default'}
        onReset={(): void => { save({ motion: null }); }}
        testId="settings-motion"
        focused={focusedEntryId === 'motion'}
      >
        {(control) => (
          <select
            {...control}
            {...part('field', { size: 'sm' })}
            data-testid="settings-motion-select"
            disabled={disabled}
            value={motion ?? 'system'}
            onChange={(e): void => {
              const next = MOTION_OPTIONS.find((o) => o.value === e.currentTarget.value);
              if (next !== undefined) save({ motion: next.value });
            }}
            className={`${FIELD_CLASS} max-w-48`}
          >
            {MOTION_OPTIONS.map((o) => (
              <option key={o.value} value={o.value}>
                {t(`settings.appearance.motion.${o.value}`)}
              </option>
            ))}
          </select>
        )}
      </SettingRow>

      <SettingRow
        label={t('settings.entry.raw-theme-css')}
        description={t('themes.rawCss.settingHint')}
        source={appearance?.raw_theme_css != null ? 'user' : 'app_default'}
        onReset={handleResetRawCssSwitch}
        testId="settings-raw-theme-css"
        focused={focusedEntryId === 'raw-theme-css'}
      >
        {(control) => (
          <input
            {...control}
            {...part('switch', { state: { checked: rawCssEnabled } })}
            type="checkbox"
            role="switch"
            aria-checked={rawCssEnabled}
            data-testid="settings-raw-theme-css-switch"
            disabled={disabled}
            checked={rawCssEnabled}
            onChange={(e): void => { handleRawCssSwitchChange(e.currentTarget.checked); }}
            className="size-4 shrink-0 cursor-pointer accent-primary"
          />
        )}
      </SettingRow>

      <RawCssWarningDialog
        open={rawWarningOpen}
        onCancel={(): void => { setRawWarningOpen(false); }}
        onConfirm={(): void => { void handleConfirmRawCssSwitch(); }}
      />

      {themesClient !== null ? (
        <>
          <ThemeInstallDialog
            open={installOpen}
            client={themesClient}
            onOpenChange={setInstallOpen}
            onInstalled={(): void => { setInstallOpen(false); }}
            onBrowseDirectory={onBrowseDirectory}
          />
          <RawCssUseDialog
            pack={rawCssTarget}
            client={themesClient}
            onCancel={(): void => { setRawCssTarget(null); }}
            onConfirmed={(updated): void => { void handleRawCssConfirmed(updated); }}
          />
        </>
      ) : null}

      <AlertDialog
        open={removeTarget !== null}
        onOpenChange={(isOpen): void => {
          if (!isOpen && removingId === null) {
            setRemoveTarget(null);
            setRemoveError(null);
          }
        }}
      >
        <AlertDialogContent testId="theme-remove-dialog">
          {removeTarget !== null ? (
            <>
              <AlertDialogHeader>
                <AlertDialogTitle>
                  {t('themes.remove.title', { name: removeTarget.manifest.name })}
                </AlertDialogTitle>
                <AlertDialogDescription>
                  {t('themes.remove.body')}
                </AlertDialogDescription>
              </AlertDialogHeader>
              <div className="space-y-2 px-5 py-3 text-xs">
                {activePackId === removeTarget.manifest.id || appearance?.theme_pack === removeTarget.manifest.id ? (
                  <p data-testid="theme-remove-in-use-note" className="text-muted-foreground">
                    {t('themes.remove.bodyInUse')}
                  </p>
                ) : null}
                {removeError !== null ? (
                  <p role="alert" data-testid="theme-remove-error" className="text-status-error">
                    {removeError}
                  </p>
                ) : null}
              </div>
              <AlertDialogFooter>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  testId="theme-remove-cancel"
                  disabled={removingId !== null}
                  onClick={(): void => {
                    setRemoveTarget(null);
                    setRemoveError(null);
                  }}
                >
                  {t('themes.remove.cancel')}
                </Button>
                <Button
                  type="button"
                  variant="danger"
                  size="sm"
                  testId="theme-remove-confirm"
                  disabled={removingId !== null}
                  onClick={(): void => { void handleConfirmRemove(); }}
                >
                  {t('themes.remove.confirm')}
                </Button>
              </AlertDialogFooter>
            </>
          ) : null}
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
