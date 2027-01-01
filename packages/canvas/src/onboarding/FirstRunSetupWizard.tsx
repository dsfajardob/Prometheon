import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type {
  CoordinatorSettings,
  HarnessOverview,
  InstalledThemePack,
  StartPage,
  ThemePackId,
  ThemePreference,
} from '@prometheon/contracts';
import {
  cliDisplayName,
  compactCoordinatorSettings,
  defaultCliEffortOptions,
  defaultCliModelOptions,
  defaultCliOptions,
  getModelsForProvider,
  startPageToAppPage,
  useAgentRosterStore,
  useAppSettingsStore,
  useLanguagesStore,
  useThemePackStore,
} from '@prometheon/domain';
import type {
  AppSettingsWithSetup,
  DefaultCliOption,
  HarnessConfigApiClient,
  LanguagesApiClient,
  SettingsApiClient,
  ThemesApiClient,
  WorkerApiClient,
} from '@prometheon/domain';
import {
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  ENGLISH,
  FIELD_CLASS,
  Icon,
  Switch,
  announce,
  cn,
  part,
  setLanguagePack,
  setLocale,
  useI18n,
  useTheme,
} from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';
import { defaultCliOptionsIn } from '../settings/defaultCliWords';
import { languageChoices } from '../settings/LanguagePacksPanel';
import { formatThemeModes } from '../settings/ThemeInstallDialog';
import { useThemeKeepStore } from '../settings/ThemeKeepBar';
import { targetThemePackId } from '../settings/themeRuntimeHost';
import {
  classifyWizardHarnessStatus,
  isSettingsSetupCompleted,
  markLocalSetupCompleted,
  sortWizardHarnesses,
  sortWizardThemePacks,
  suggestDefaultHarnessId,
} from './setupWizardStore';
import type { WizardHarnessStatus } from './setupWizardStore';

type WizardStep = 1 | 2 | 3 | 4;
const TOTAL_STEPS = 4;
const DISPLAY_NAME_MAX = 80;
const WIZARD_STEPS: readonly WizardStep[] = [1, 2, 3, 4];
const COLOR_MODES: readonly ThemePreference[] = ['light', 'dark', 'system'];
const WIZARD_START_PAGES: readonly StartPage[] = ['home', 'dashboard', 'flows'];

const STEP_SHORT_KEYS: Readonly<Record<WizardStep, MessageKey>> = {
  1: 'setupWizard.step.1.short',
  2: 'setupWizard.step.2.short',
  3: 'setupWizard.step.3.short',
  4: 'setupWizard.step.4.short',
};

const STEP_TITLE_KEYS: Readonly<Record<WizardStep, MessageKey>> = {
  1: 'setupWizard.step1.title',
  2: 'setupWizard.step2.title',
  3: 'setupWizard.step3.title',
  4: 'setupWizard.step4.title',
};

const STEP_DESCRIPTION_KEYS: Readonly<Record<WizardStep, MessageKey>> = {
  1: 'setupWizard.step1.description',
  2: 'setupWizard.step2.description',
  3: 'setupWizard.step3.description',
  4: 'setupWizard.step4.description',
};

export interface FirstRunSetupWizardProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly workerClient?: WorkerApiClient | null | undefined;
  readonly themesClient?: ThemesApiClient | null | undefined;
  readonly harnessClient?: HarnessConfigApiClient | null | undefined;
  readonly settingsApiClient?: SettingsApiClient | null | undefined;
  readonly languagesClient?: LanguagesApiClient | null | undefined;
}

function renderColorModeIcon(mode: ThemePreference): ReactElement {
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

function SelectField(props: {
  readonly id: string;
  readonly label: string;
  readonly value: string;
  readonly options: readonly { readonly value: string; readonly label: string }[];
  readonly onChange: (value: string) => void;
  readonly disabled?: boolean | undefined;
  readonly testId: string;
}): ReactElement {
  const { id, label, value, options, onChange, disabled = false, testId } = props;
  return (
    <div className="flex flex-col gap-1">
      <label htmlFor={id} className="text-xs font-medium text-foreground">
        {label}
      </label>
      <select
        id={id}
        {...part('field', { size: 'sm' })}
        data-testid={testId}
        disabled={disabled || options.length === 0}
        value={value}
        onChange={(e): void => { onChange(e.currentTarget.value); }}
        className={`${FIELD_CLASS} w-full`}
      >
        {options.map((opt) => (
          <option key={opt.value} value={opt.value}>
            {opt.label}
          </option>
        ))}
      </select>
    </div>
  );
}

interface WizardThemeStepProps {
  readonly selectedThemeId: ThemePackId;
  readonly colorMode: ThemePreference;
  readonly forcedMode: 'light' | 'dark' | null;
  readonly themesClient: ThemesApiClient | null;
  readonly installedThemes: readonly InstalledThemePack[];
  readonly defaultPackId: ThemePackId | null;
  readonly loadingThemes: boolean;
  readonly applyingThemeId: ThemePackId | null;
  readonly onSelectColorMode: (mode: ThemePreference) => void;
  readonly onSelectTheme: (id: ThemePackId) => void;
}

function WizardThemeStep(props: WizardThemeStepProps): ReactElement {
  const {
    selectedThemeId,
    colorMode,
    forcedMode,
    themesClient,
    installedThemes,
    defaultPackId,
    loadingThemes,
    applyingThemeId,
    onSelectColorMode,
    onSelectTheme,
  } = props;
  const { t } = useI18n();
  const sortedPacks = useMemo(() => sortWizardThemePacks(installedThemes), [installedThemes]);

  const renderCard = (card: {
    readonly id: ThemePackId;
    readonly name: string;
    readonly description: string;
    readonly modesLabel: string;
    readonly thumbnailUrl: string | null;
    readonly badgeLabel: string | null;
  }): ReactElement => {
    const active = selectedThemeId === card.id;
    const busy = applyingThemeId === card.id;
    return (
      <button
        key={card.id}
        type="button"
        {...part('card', { state: { selected: active } })}
        aria-pressed={active}
        disabled={busy}
        data-testid={`setup-wizard-theme-${card.id}`}
        onClick={(): void => { onSelectTheme(card.id); }}
        className={cn(
          'flex items-start gap-3 rounded-lg border p-3 text-left transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring',
          active
            ? 'border-primary bg-card shadow-card'
            : 'border-border bg-card/60 hover:border-border-strong hover:bg-card',
        )}
      >
        {card.thumbnailUrl !== null ? (
          <img
            src={card.thumbnailUrl}
            alt=""
            className="size-11 shrink-0 rounded-md border border-border object-cover"
          />
        ) : (
          <span
            {...part('well')}
            aria-hidden="true"
            className="flex size-11 shrink-0 items-center justify-center rounded-md border border-border bg-muted text-muted-foreground"
          >
            <Icon name="flame" className="size-5" />
          </span>
        )}
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex items-center justify-between gap-2">
            <div className="flex min-w-0 flex-wrap items-center gap-1.5">
              <span className="truncate text-sm font-medium text-foreground">{card.name}</span>
              {card.badgeLabel !== null ? (
                <Badge tone="accent" testId={`setup-wizard-theme-badge-${card.id}`}>
                  {card.badgeLabel}
                </Badge>
              ) : null}
            </div>
            {active ? (
              <Icon
                name="check-circle-2"
                aria-label={t('setupWizard.step1.activeTheme')}
                className="size-4 shrink-0 text-primary"
              />
            ) : null}
          </div>
          <p className="line-clamp-2 text-xs text-muted-foreground">{card.description}</p>
          <p className="text-2xs text-muted-foreground">{card.modesLabel}</p>
        </div>
      </button>
    );
  };

  return (
    <div className="space-y-4" data-testid="setup-wizard-step-1">
      <div
        {...part('well')}
        className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border bg-muted/40 px-3.5 py-2.5"
      >
        <span className="text-xs font-medium text-foreground">{t('setupWizard.step1.colorModeLabel')}</span>
        <div
          {...part('toggle-group')}
          role="group"
          aria-label={t('setupWizard.step1.colorModeLabel')}
          data-testid="setup-wizard-color-mode"
          className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
        >
          {COLOR_MODES.map((mode) => {
            const unavailable = forcedMode !== null && mode !== forcedMode;
            const active = forcedMode !== null ? mode === forcedMode : colorMode === mode;
            return (
              <button
                key={mode}
                type="button"
                {...part('toggle-item', { state: { pressed: active } })}
                disabled={unavailable}
                aria-pressed={active}
                data-testid={`setup-wizard-mode-${mode}`}
                onClick={(): void => {
                  if (!unavailable) onSelectColorMode(mode);
                }}
                className={cn(
                  'inline-flex h-7 items-center gap-1.5 rounded-sm px-2.5 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-45',
                  active
                    ? 'bg-card text-card-foreground shadow-card'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {renderColorModeIcon(mode)}
                <span>{t(`ui.theme.${mode}`)}</span>
              </button>
            );
          })}
        </div>
      </div>

      {forcedMode !== null ? (
        <p className="text-xs text-muted-foreground" data-testid="setup-wizard-forced-mode-note">
          {t(forcedMode === 'light' ? 'themes.appearance.modeFixed.light' : 'themes.appearance.modeFixed.dark')}
        </p>
      ) : null}

      {loadingThemes && sortedPacks.length === 0 ? (
        <p role="status" className="text-xs text-muted-foreground" data-testid="setup-wizard-themes-loading">
          {t('setupWizard.step1.loadingThemes')}
        </p>
      ) : null}

      <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2" data-testid="setup-wizard-theme-grid">
        {sortedPacks.map((entry) => {
          const id = entry.manifest.id;
          const thumbPath = entry.app_icon_path ?? entry.preview_path ?? null;
          const thumbnailUrl = thumbPath !== null && themesClient !== null ? themesClient.address(thumbPath) : null;
          const badgeLabel =
            id === 'kiln'
              ? t('setupWizard.step1.recommended')
              : defaultPackId === id
                ? t('setupWizard.step1.defaultBadge')
                : null;
          return renderCard({
            id,
            name: entry.manifest.name,
            description: entry.manifest.description ?? t('themes.list.by', { author: entry.manifest.author }),
            modesLabel: formatThemeModes(entry.manifest.modes, t),
            thumbnailUrl,
            badgeLabel,
          });
        })}
        {renderCard({
          id: BUILTIN_THEME_ID,
          name: t('themes.builtin.name'),
          description: t('themes.builtin.description'),
          modesLabel: t('themes.modes.both'),
          thumbnailUrl: '/apple-touch-icon.png',
          badgeLabel: defaultPackId === null || defaultPackId === BUILTIN_THEME_ID
            ? t('setupWizard.step1.defaultBadge')
            : null,
        })}
      </div>
    </div>
  );
}

interface WizardHarnessesStepProps {
  readonly harnesses: readonly HarnessOverview[];
  readonly scanning: boolean;
  readonly canRecheck: boolean;
  readonly onRecheck: () => void;
}

function harnessStatusBadge(status: WizardHarnessStatus, t: (key: MessageKey) => string): ReactElement {
  switch (status) {
    case 'ready':
      return <Badge tone="success">{t('setupWizard.step2.status.ready')}</Badge>;
    case 'needs_signin':
      return <Badge tone="warning">{t('setupWizard.step2.status.needsSignIn')}</Badge>;
    case 'not_installed':
      return <Badge tone="neutral">{t('setupWizard.step2.status.notInstalled')}</Badge>;
    default:
      return status satisfies never;
  }
}

function WizardHarnessesStep(props: WizardHarnessesStepProps): ReactElement {
  const { harnesses, scanning, canRecheck, onRecheck } = props;
  const { t } = useI18n();
  const ordered = useMemo(() => sortWizardHarnesses(harnesses), [harnesses]);
  const readyCount = useMemo(
    () => ordered.filter((h) => classifyWizardHarnessStatus(h) === 'ready').length,
    [ordered],
  );

  return (
    <div className="space-y-3" data-testid="setup-wizard-step-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-xs font-medium tabular-nums text-muted-foreground" data-testid="setup-wizard-harnesses-summary">
          {t('setupWizard.step2.summary', { ready: readyCount, total: ordered.length })}
        </p>
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={!canRecheck || scanning}
          testId="setup-wizard-recheck-harnesses"
          onClick={onRecheck}
        >
          <Icon name="refresh-cw" aria-hidden="true" className={cn('size-3.5 shrink-0', scanning && 'animate-spin')} />
          <span>{t(scanning ? 'setupWizard.step2.rechecking' : 'setupWizard.step2.recheck')}</span>
        </Button>
      </div>

      {scanning && ordered.length === 0 ? (
        <p role="status" className="text-xs text-muted-foreground" data-testid="setup-wizard-harnesses-scanning">
          {t('setupWizard.step2.scanning')}
        </p>
      ) : ordered.length === 0 ? (
        <div
          {...part('well')}
          className="rounded-lg border border-border bg-muted/40 px-4 py-3 text-xs text-muted-foreground"
          data-testid="setup-wizard-harnesses-empty"
        >
          {t('setupWizard.step2.empty')}
        </div>
      ) : (
        <>
          {readyCount === 0 ? (
            <div
              {...part('alert', { tone: 'neutral' })}
              className="flex items-start gap-2 rounded-lg border border-border bg-muted/40 px-3.5 py-2.5 text-xs text-muted-foreground"
              data-testid="setup-wizard-harnesses-none-ready"
            >
              <Icon name="info" aria-hidden="true" className="mt-0.5 size-3.5 shrink-0 text-primary" />
              <span>{t('setupWizard.step2.noneReady')}</span>
            </div>
          ) : null}

          <ul className="space-y-2" data-testid="setup-wizard-harness-list">
            {ordered.map((harness) => {
              const { descriptor, detection } = harness;
              const status = classifyWizardHarnessStatus(harness);
              const installHint = descriptor.install_hint?.trim() ?? '';
              return (
                <li
                  key={descriptor.harness_id}
                  {...part('row', { state: { disabled: status === 'not_installed' } })}
                  data-testid={`setup-wizard-harness-${descriptor.harness_id}`}
                  data-status={status}
                  className={cn(
                    'flex flex-wrap items-start justify-between gap-3 rounded-lg border px-3.5 py-2.5',
                    status === 'not_installed'
                      ? 'border-border bg-muted/30 opacity-80'
                      : 'border-border bg-card',
                  )}
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <Icon name="terminal" aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="text-sm font-medium text-foreground">{descriptor.display_name}</span>
                      {detection.version != null && detection.version.trim().length > 0 ? (
                        <span className="font-mono text-2xs tabular-nums text-muted-foreground">
                          {detection.version}
                        </span>
                      ) : null}
                    </div>
                    {status === 'ready' ? (
                      <p className="text-xs text-muted-foreground">
                        {detection.login === 'signed_in'
                          ? `${descriptor.binary_name} · ${t('setupWizard.step2.signedIn')}`
                          : descriptor.binary_name}
                      </p>
                    ) : status === 'needs_signin' ? (
                      <p className="text-xs text-status-warning">
                        {t('setupWizard.step2.signInHint', { binary: descriptor.binary_name })}
                      </p>
                    ) : installHint.length > 0 ? (
                      <p className="text-xs text-muted-foreground">
                        <code
                          {...part('code')}
                          className="rounded-xs border border-border bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground"
                        >
                          {installHint}
                        </code>
                      </p>
                    ) : (
                      <p className="text-xs text-muted-foreground">
                        {t('setupWizard.step2.installHintFallback', { binary: descriptor.binary_name })}
                      </p>
                    )}
                  </div>
                  <div className="shrink-0 pt-0.5">{harnessStatusBadge(status, t)}</div>
                </li>
              );
            })}
          </ul>
        </>
      )}
    </div>
  );
}

interface WizardDefaultsStepProps {
  readonly harnesses: readonly HarnessOverview[];
  readonly chatHarnessId: string;
  readonly chatModel: string;
  readonly chatEffort: string;
  readonly chatSuggested: boolean;
  readonly orchestratorHarnessId: string;
  readonly orchestratorModel: string;
  readonly orchestratorEffort: string;
  readonly orchestratorAvailable: boolean;
  readonly onChangeChatHarness: (id: string) => void;
  readonly onChangeChatModel: (model: string) => void;
  readonly onChangeChatEffort: (effort: string) => void;
  readonly onChangeOrchestratorHarness: (id: string) => void;
  readonly onChangeOrchestratorModel: (model: string) => void;
  readonly onChangeOrchestratorEffort: (effort: string) => void;
}

function WizardDefaultsStep(props: WizardDefaultsStepProps): ReactElement {
  const {
    harnesses,
    chatHarnessId,
    chatModel,
    chatEffort,
    chatSuggested,
    orchestratorHarnessId,
    orchestratorModel,
    orchestratorEffort,
    orchestratorAvailable,
    onChangeChatHarness,
    onChangeChatModel,
    onChangeChatEffort,
    onChangeOrchestratorHarness,
    onChangeOrchestratorModel,
    onChangeOrchestratorEffort,
  } = props;
  const { locale, t } = useI18n();
  const baseId = useId();
  const installedCount = harnesses.filter((h) => h.detection.installed).length;

  const chatHarnessOptions = useMemo(
    () => defaultCliOptionsIn(defaultCliOptions(harnesses, chatHarnessId.length > 0 ? chatHarnessId : null), locale),
    [harnesses, chatHarnessId, locale],
  );
  const chatModelOptions = useMemo(
    () =>
      chatHarnessId.length > 0
        ? defaultCliOptionsIn(
            defaultCliModelOptions(harnesses, { harness_id: chatHarnessId, model: chatModel.length > 0 ? chatModel : null }),
            locale,
          )
        : [],
    [harnesses, chatHarnessId, chatModel, locale],
  );
  const chatEffortOptions = useMemo(
    () =>
      chatHarnessId.length > 0
        ? defaultCliOptionsIn(
            defaultCliEffortOptions(harnesses, { harness_id: chatHarnessId, model: chatModel.length > 0 ? chatModel : null }),
            locale,
          )
        : [],
    [harnesses, chatHarnessId, chatModel, locale],
  );

  const orchestratorHarnessOptions = useMemo(() => {
    const raw: readonly DefaultCliOption[] = defaultCliOptions(
      harnesses,
      orchestratorHarnessId.length > 0 ? orchestratorHarnessId : null,
    ).filter((opt) => opt.value !== '');
    return [
      { value: '', label: t('setupWizard.step3.orchestrator.sameAsDefault') },
      ...defaultCliOptionsIn(raw, locale),
    ];
  }, [harnesses, orchestratorHarnessId, locale, t]);

  const orchestratorModelOptions = useMemo(
    () =>
      orchestratorHarnessId.length > 0
        ? defaultCliOptionsIn(
            defaultCliModelOptions(harnesses, {
              harness_id: orchestratorHarnessId,
              model: orchestratorModel.length > 0 ? orchestratorModel : null,
            }),
            locale,
          )
        : [],
    [harnesses, orchestratorHarnessId, orchestratorModel, locale],
  );

  const orchestratorEffortOptions = useMemo(
    () =>
      orchestratorHarnessId.length > 0
        ? defaultCliOptionsIn(
            defaultCliEffortOptions(harnesses, {
              harness_id: orchestratorHarnessId,
              model: orchestratorModel.length > 0 ? orchestratorModel : null,
            }),
            locale,
          )
        : [],
    [harnesses, orchestratorHarnessId, orchestratorModel, locale],
  );

  return (
    <div className="space-y-3" data-testid="setup-wizard-step-3">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <section
          {...part('card')}
          data-testid="setup-wizard-chat-card"
          className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4"
        >
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <Icon name="message-square" aria-hidden="true" className="size-4 shrink-0 text-primary" />
              <h3 className="text-sm font-medium text-foreground">{t('setupWizard.step3.chat.title')}</h3>
            </div>
            <p className="text-xs leading-relaxed text-muted-foreground">
              {t('setupWizard.step3.chat.description')}
            </p>
          </div>

          <SelectField
            id={`${baseId}-chat-harness`}
            label={t('setupWizard.step3.chat.harnessLabel')}
            value={chatHarnessId}
            options={chatHarnessOptions}
            testId="setup-wizard-chat-harness"
            onChange={onChangeChatHarness}
          />
          {chatSuggested && chatHarnessId.length > 0 ? (
            <p className="text-2xs text-muted-foreground" data-testid="setup-wizard-chat-suggested">
              {t('setupWizard.step3.chat.suggested')}
            </p>
          ) : null}

          {chatHarnessId.length > 0 ? (
            <SelectField
              id={`${baseId}-chat-model`}
              label={t('setupWizard.step3.chat.modelLabel')}
              value={chatModel}
              options={chatModelOptions}
              testId="setup-wizard-chat-model"
              onChange={onChangeChatModel}
            />
          ) : null}

          {chatHarnessId.length > 0 && chatEffortOptions.length > 0 ? (
            <SelectField
              id={`${baseId}-chat-effort`}
              label={t('setupWizard.step3.chat.effortLabel')}
              value={chatEffort}
              options={chatEffortOptions}
              testId="setup-wizard-chat-effort"
              onChange={onChangeChatEffort}
            />
          ) : null}
        </section>

        <section
          {...part('card')}
          data-testid="setup-wizard-orchestrator-card"
          className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4"
        >
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <Icon name="workflow" aria-hidden="true" className="size-4 shrink-0 text-primary" />
              <h3 className="text-sm font-medium text-foreground">{t('setupWizard.step3.orchestrator.title')}</h3>
            </div>
            <p className="text-xs leading-relaxed text-muted-foreground">
              {t('setupWizard.step3.orchestrator.description')}
            </p>
          </div>

          <SelectField
            id={`${baseId}-orch-harness`}
            label={t('setupWizard.step3.orchestrator.harnessLabel')}
            value={orchestratorHarnessId}
            options={orchestratorHarnessOptions}
            disabled={!orchestratorAvailable}
            testId="setup-wizard-orchestrator-harness"
            onChange={onChangeOrchestratorHarness}
          />

          {orchestratorHarnessId.length > 0 ? (
            <SelectField
              id={`${baseId}-orch-model`}
              label={t('setupWizard.step3.orchestrator.modelLabel')}
              value={orchestratorModel}
              options={orchestratorModelOptions}
              disabled={!orchestratorAvailable}
              testId="setup-wizard-orchestrator-model"
              onChange={onChangeOrchestratorModel}
            />
          ) : null}

          {orchestratorHarnessId.length > 0 && orchestratorEffortOptions.length > 0 ? (
            <SelectField
              id={`${baseId}-orch-effort`}
              label={t('setupWizard.step3.orchestrator.effortLabel')}
              value={orchestratorEffort}
              options={orchestratorEffortOptions}
              disabled={!orchestratorAvailable}
              testId="setup-wizard-orchestrator-effort"
              onChange={onChangeOrchestratorEffort}
            />
          ) : null}
        </section>
      </div>

      {installedCount === 0 ? (
        <p className="text-xs text-muted-foreground" data-testid="setup-wizard-no-harnesses-note">
          {t('setupWizard.step3.noHarnessesNote')}
        </p>
      ) : null}
    </div>
  );
}

interface WizardFinishStepProps {
  readonly displayName: string;
  readonly selectedLanguage: Locale;
  readonly languageOptions: readonly { readonly tag: Locale; readonly name: string; readonly usable: boolean }[];
  readonly startPage: StartPage;
  readonly keepAwake: boolean;
  readonly notificationsEnabled: boolean;
  readonly summaryThemeName: string;
  readonly summaryColorModeLabel: string;
  readonly summaryChatLabel: string;
  readonly summaryOrchestratorLabel: string;
  readonly onChangeDisplayName: (value: string) => void;
  readonly onChangeLanguage: (tag: Locale) => void;
  readonly onChangeStartPage: (page: StartPage) => void;
  readonly onChangeKeepAwake: (checked: boolean) => void;
  readonly onChangeNotifications: (checked: boolean) => void;
}

function WizardFinishStep(props: WizardFinishStepProps): ReactElement {
  const {
    displayName,
    selectedLanguage,
    languageOptions,
    startPage,
    keepAwake,
    notificationsEnabled,
    summaryThemeName,
    summaryColorModeLabel,
    summaryChatLabel,
    summaryOrchestratorLabel,
    onChangeDisplayName,
    onChangeLanguage,
    onChangeStartPage,
    onChangeKeepAwake,
    onChangeNotifications,
  } = props;
  const { t } = useI18n();
  const baseId = useId();

  const startPageOptions: readonly StartPage[] = WIZARD_START_PAGES.includes(startPage)
    ? WIZARD_START_PAGES
    : [...WIZARD_START_PAGES, startPage];

  return (
    <div className="space-y-4" data-testid="setup-wizard-step-4">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div className="flex flex-col gap-1">
          <label htmlFor={`${baseId}-name`} className="text-xs font-medium text-foreground">
            {t('setupWizard.step4.nameLabel')}
          </label>
          <input
            id={`${baseId}-name`}
            {...part('field', { size: 'sm' })}
            type="text"
            value={displayName}
            maxLength={DISPLAY_NAME_MAX}
            placeholder={t('setupWizard.step4.namePlaceholder')}
            data-testid="setup-wizard-display-name"
            onChange={(e): void => { onChangeDisplayName(e.currentTarget.value); }}
            className={`${FIELD_CLASS} w-full`}
          />
        </div>

        <div className="flex flex-col gap-1">
          <label htmlFor={`${baseId}-language`} className="text-xs font-medium text-foreground">
            {t('setupWizard.step4.languageLabel')}
          </label>
          <select
            id={`${baseId}-language`}
            {...part('field', { size: 'sm' })}
            data-testid="setup-wizard-language"
            value={selectedLanguage}
            onChange={(e): void => { onChangeLanguage(e.currentTarget.value); }}
            className={`${FIELD_CLASS} w-full`}
          >
            {languageOptions.map((choice) => (
              <option key={choice.tag} value={choice.tag} disabled={!choice.usable}>
                {choice.name}
              </option>
            ))}
          </select>
        </div>
      </div>

      <div className="flex flex-col gap-1.5">
        <span className="text-xs font-medium text-foreground">{t('setupWizard.step4.startPageLabel')}</span>
        <div
          {...part('toggle-group')}
          role="group"
          aria-label={t('setupWizard.step4.startPageLabel')}
          data-testid="setup-wizard-start-page"
          className="inline-flex w-fit flex-wrap items-center gap-0.5 rounded-md bg-muted p-0.5"
        >
          {startPageOptions.map((page) => {
            const active = startPage === page;
            return (
              <button
                key={page}
                type="button"
                {...part('toggle-item', { state: { pressed: active } })}
                aria-pressed={active}
                data-testid={`setup-wizard-start-page-${page}`}
                onClick={(): void => { onChangeStartPage(page); }}
                className={cn(
                  'inline-flex h-7 items-center rounded-sm px-3 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                  active
                    ? 'bg-card text-card-foreground shadow-card'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {t(`shell.page.${startPageToAppPage(page)}`)}
              </button>
            );
          })}
        </div>
      </div>

      <div className="space-y-2">
        <div
          {...part('row')}
          className="flex items-center justify-between gap-4 rounded-lg border border-border bg-card px-3.5 py-2.5"
        >
          <div className="min-w-0">
            <label htmlFor={`${baseId}-keep-awake`} className="block text-xs font-medium text-foreground">
              {t('setupWizard.step4.keepAwakeLabel')}
            </label>
            <p className="text-2xs text-muted-foreground">{t('setupWizard.step4.keepAwakeHint')}</p>
          </div>
          <Switch
            id={`${baseId}-keep-awake`}
            checked={keepAwake}
            onCheckedChange={onChangeKeepAwake}
            testId="setup-wizard-keep-awake"
          />
        </div>

        <div
          {...part('row')}
          className="flex items-center justify-between gap-4 rounded-lg border border-border bg-card px-3.5 py-2.5"
        >
          <div className="min-w-0">
            <label htmlFor={`${baseId}-notifications`} className="block text-xs font-medium text-foreground">
              {t('setupWizard.step4.notificationsLabel')}
            </label>
            <p className="text-2xs text-muted-foreground">{t('setupWizard.step4.notificationsHint')}</p>
          </div>
          <Switch
            id={`${baseId}-notifications`}
            checked={notificationsEnabled}
            onCheckedChange={onChangeNotifications}
            testId="setup-wizard-notifications"
          />
        </div>
      </div>

      <section
        {...part('well')}
        data-testid="setup-wizard-summary"
        aria-label={t('setupWizard.step4.summaryTitle')}
        className="space-y-2.5 rounded-lg border border-border bg-muted/40 p-3.5"
      >
        <div className="flex items-center gap-1.5">
          <Icon name="sparkles" aria-hidden="true" className="size-3.5 text-primary" />
          <h3 className="text-xs font-semibold text-foreground">{t('setupWizard.step4.summaryTitle')}</h3>
        </div>
        <dl className="grid grid-cols-1 gap-x-4 gap-y-2 text-xs sm:grid-cols-2">
          <div>
            <dt className="text-2xs text-muted-foreground">{t('setupWizard.step4.summary.theme')}</dt>
            <dd className="font-medium text-foreground" data-testid="setup-wizard-summary-theme">
              {summaryThemeName}
            </dd>
          </div>
          <div>
            <dt className="text-2xs text-muted-foreground">{t('setupWizard.step4.summary.mode')}</dt>
            <dd className="font-medium text-foreground" data-testid="setup-wizard-summary-mode">
              {summaryColorModeLabel}
            </dd>
          </div>
          <div>
            <dt className="text-2xs text-muted-foreground">{t('setupWizard.step4.summary.chat')}</dt>
            <dd className="font-medium text-foreground" data-testid="setup-wizard-summary-chat">
              {summaryChatLabel}
            </dd>
          </div>
          <div>
            <dt className="text-2xs text-muted-foreground">{t('setupWizard.step4.summary.orchestrator')}</dt>
            <dd className="font-medium text-foreground" data-testid="setup-wizard-summary-orchestrator">
              {summaryOrchestratorLabel}
            </dd>
          </div>
        </dl>
      </section>
    </div>
  );
}

interface FirstRunSetupWizardBodyProps {
  readonly onClose: () => void;
  readonly workerClient: WorkerApiClient | null;
  readonly themesClient: ThemesApiClient | null;
  readonly harnessClient: HarnessConfigApiClient | null;
  readonly settingsApiClient: SettingsApiClient | null;
  readonly languagesClient: LanguagesApiClient | null;
}

function FirstRunSetupWizardBody(props: FirstRunSetupWizardBodyProps): ReactElement {
  const { onClose, workerClient, themesClient, harnessClient, settingsApiClient, languagesClient } = props;
  const { locale, t } = useI18n();
  const { preference: currentThemePref, setPreference: setThemePreferenceUi } = useTheme();

  const settings = useAppSettingsStore((s) => s.settings);
  const effective = useAppSettingsStore((s) => s.effective);
  const themeList = useThemePackStore((s) => s.list);
  const activePack = useThemePackStore((s) => s.active);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const loadingHarnesses = useAgentRosterStore((s) => s.loadingHarnesses);
  const languagesList = useLanguagesStore((s) => s.list);

  const initialThemeId: ThemePackId =
    activePack?.id ??
    targetThemePackId(settings, effective) ??
    themeList?.default_pack ??
    BUILTIN_THEME_ID;
  const initialColorMode: ThemePreference = settings.appearance?.theme ?? currentThemePref;
  const initialChatHarnessId = settings.default_cli?.harness_id ?? '';
  const initialChatModel = settings.default_cli?.model ?? '';
  const initialChatEffort = settings.default_cli?.effort ?? '';
  const initialDisplayName = settings.profile?.display_name ?? '';
  const initialLanguage: Locale = settings.locale?.language ?? locale;
  const initialStartPage: StartPage = settings.start_page ?? 'home';
  const initialKeepAwake = settings.keep_awake_while_running === true;
  const initialNotificationsEnabled = settings.notifications?.enabled === true;

  const [step, setStep] = useState<WizardStep>(1);
  const [selectedThemeId, setSelectedThemeId] = useState<ThemePackId>(initialThemeId);
  const [themeTouched, setThemeTouched] = useState<boolean>(false);
  const [colorMode, setColorMode] = useState<ThemePreference>(initialColorMode);
  const [applyingThemeId, setApplyingThemeId] = useState<ThemePackId | null>(null);
  const [loadingThemes, setLoadingThemes] = useState<boolean>(themesClient !== null && themeList === null);

  const [scanningHarnesses, setScanningHarnesses] = useState<boolean>(harnessClient !== null);
  const [chatHarnessId, setChatHarnessId] = useState<string>(initialChatHarnessId);
  const [chatModel, setChatModel] = useState<string>(initialChatModel);
  const [chatEffort, setChatEffort] = useState<string>(initialChatEffort);
  const [chatTouched, setChatTouched] = useState<boolean>(initialChatHarnessId.length > 0);

  const [initialCoordinator, setInitialCoordinator] = useState<CoordinatorSettings | null>(null);
  const [orchestratorHarnessId, setOrchestratorHarnessId] = useState<string>('');
  const [orchestratorModel, setOrchestratorModel] = useState<string>('');
  const [orchestratorEffort, setOrchestratorEffort] = useState<string>('');
  const [orchestratorTouched, setOrchestratorTouched] = useState<boolean>(false);

  const [displayName, setDisplayName] = useState<string>(initialDisplayName);
  const [selectedLanguage, setSelectedLanguage] = useState<Locale>(initialLanguage);
  const [languageTouched, setLanguageTouched] = useState<boolean>(false);
  const [startPage, setStartPage] = useState<StartPage>(initialStartPage);
  const [keepAwake, setKeepAwake] = useState<boolean>(initialKeepAwake);
  const [notificationsEnabled, setNotificationsEnabled] = useState<boolean>(initialNotificationsEnabled);

  const [saving, setSaving] = useState<boolean>(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const languageTicketRef = useRef<number>(0);

  // Sync theme list, installed harnesses, coordinator settings, and languages in parallel on mount.
  useEffect(() => {
    let live = true;
    const tasks: Promise<unknown>[] = [];

    if (themesClient !== null) {
      tasks.push(
        useThemePackStore
          .getState()
          .refresh(themesClient)
          .finally(() => {
            if (live) setLoadingThemes(false);
          }),
      );
    }

    if (harnessClient !== null) {
      tasks.push(
        useAgentRosterStore
          .getState()
          .loadHarnesses(harnessClient, false)
          .finally(() => {
            if (live) setScanningHarnesses(false);
          }),
      );
    }

    if (settingsApiClient !== null) {
      tasks.push(
        settingsApiClient
          .getCoordinatorSettings()
          .then((res) => {
            if (!live) return;
            setInitialCoordinator(res.settings);
            setOrchestratorHarnessId(res.settings.default_harness_id ?? '');
            setOrchestratorModel(res.settings.model_override ?? '');
            setOrchestratorEffort(res.settings.effort_override ?? '');
          })
          .catch(() => undefined),
      );
    }

    if (languagesClient !== null) {
      tasks.push(useLanguagesStore.getState().refresh(languagesClient).catch(() => undefined));
    }

    void Promise.allSettled(tasks);
    return (): void => {
      live = false;
    };
  }, [themesClient, harnessClient, settingsApiClient, languagesClient]);

  // Once the theme list arrives on a fresh install, align the highlight with the daemon's default pack.
  const effectiveThemeId: ThemePackId =
    !themeTouched &&
    selectedThemeId === BUILTIN_THEME_ID &&
    settings.appearance?.theme_pack == null &&
    themeList?.default_pack != null
      ? themeList.default_pack
      : selectedThemeId;

  // Auto-suggest the first ready harness for Step 3 whenever unset and untouched by the user.
  const suggestedHarnessId = useMemo(() => suggestDefaultHarnessId(harnesses), [harnesses]);
  const effectiveChatHarnessId = !chatTouched && chatHarnessId.length === 0 ? suggestedHarnessId : chatHarnessId;
  const isChatAutoSuggested = !chatTouched && chatHarnessId.length === 0 && suggestedHarnessId.length > 0;

  const installedThemes = themeList?.installed ?? [];
  const defaultPackId = themeList?.default_pack ?? null;
  const forcedMode =
    activePack !== null && activePack.modes.length === 1 ? (activePack.modes[0] ?? null) : null;

  const handleSelectColorMode = (mode: ThemePreference): void => {
    setColorMode(mode);
    setThemePreferenceUi(mode);
    if (workerClient !== null) {
      void useAppSettingsStore.getState().patch(workerClient, { appearance: { theme: mode } });
    }
  };

  const handleSelectTheme = (id: ThemePackId): void => {
    setSelectedThemeId(id);
    setThemeTouched(true);
    setApplyingThemeId(id);
    useThemeKeepStore.getState().cancel();

    const targetSyncId = id === BUILTIN_THEME_ID ? null : id;
    const ops: Promise<unknown>[] = [];
    if (workerClient !== null) {
      ops.push(useAppSettingsStore.getState().patch(workerClient, { appearance: { theme_pack: id } }));
    }
    if (themesClient !== null) {
      ops.push(useThemePackStore.getState().syncActive(themesClient, targetSyncId));
    } else if (targetSyncId === null) {
      useThemePackStore.setState({ active: null, activeFailure: null });
    }
    void Promise.allSettled(ops).finally(() => {
      setApplyingThemeId((current) => (current === id ? null : current));
    });
  };

  const handleRecheckHarnesses = async (): Promise<void> => {
    if (harnessClient === null || scanningHarnesses) return;
    setScanningHarnesses(true);
    try {
      await useAgentRosterStore.getState().loadHarnesses(harnessClient, true);
      if (workerClient !== null) {
        await useAppSettingsStore.getState().load(workerClient).catch(() => undefined);
      }
    } finally {
      setScanningHarnesses(false);
    }
  };

  const handleChangeLanguage = async (tag: Locale): Promise<void> => {
    setSelectedLanguage(tag);
    setLanguageTouched(true);
    languageTicketRef.current += 1;
    const ticket = languageTicketRef.current;
    if (tag === ENGLISH) {
      setLanguagePack(null);
      setLocale(ENGLISH);
      return;
    }
    if (languagesClient !== null) {
      try {
        const catalog = await languagesClient.catalog(tag);
        if (ticket !== languageTicketRef.current) return;
        setLanguagePack(catalog);
      } catch {
        return;
      }
    }
    setLocale(tag);
  };

  const handleSkip = async (): Promise<void> => {
    if (saving) return;
    markLocalSetupCompleted();
    if (workerClient !== null && !isSettingsSetupCompleted(settings, effective)) {
      setSaving(true);
      try {
        await useAppSettingsStore.getState().patch(workerClient, { setup_completed: true });
      } catch {
        // Local fallback flag already recorded; allow skip to close smoothly.
      }
      setSaving(false);
    }
    onClose();
  };

  const handleFinish = async (): Promise<void> => {
    if (saving) return;
    setSaving(true);
    setSaveError(null);

    const trimmedName = displayName.trim();
    const patch: AppSettingsWithSetup = {
      setup_completed: true,
      appearance: {
        theme: colorMode,
        theme_pack: effectiveThemeId,
      },
      start_page: startPage,
    };

    if (effectiveChatHarnessId.length > 0) {
      patch.default_cli = {
        harness_id: effectiveChatHarnessId,
        ...(chatModel.length > 0 ? { model: chatModel } : {}),
        ...(chatEffort.length > 0 ? { effort: chatEffort } : {}),
      };
    } else if (chatTouched && settings.default_cli != null) {
      patch.default_cli = null;
    }

    if (trimmedName.length > 0) {
      patch.profile = { display_name: trimmedName };
    } else if (settings.profile?.display_name != null) {
      patch.profile = null;
    }

    if (languageTouched) {
      patch.locale = { language: selectedLanguage };
    }

    if (keepAwake || settings.keep_awake_while_running != null) {
      patch.keep_awake_while_running = keepAwake;
    }

    if (notificationsEnabled || settings.notifications?.enabled != null) {
      patch.notifications = { enabled: notificationsEnabled };
    }

    try {
      if (workerClient !== null) {
        const saved = await useAppSettingsStore.getState().patch(workerClient, patch);
        if (!saved) {
          setSaveError(t('setupWizard.saveError'));
          setSaving(false);
          return;
        }
      }

      if (settingsApiClient !== null && orchestratorTouched) {
        const nextCoordinator = compactCoordinatorSettings({
          ...(initialCoordinator ?? {}),
          default_harness_id: orchestratorHarnessId.length > 0 ? orchestratorHarnessId : null,
          model_override:
            orchestratorHarnessId.length > 0 && orchestratorModel.length > 0 ? orchestratorModel : null,
          effort_override:
            orchestratorHarnessId.length > 0 && orchestratorEffort.length > 0 ? orchestratorEffort : null,
        });
        await settingsApiClient.updateCoordinatorSettings(nextCoordinator);
      }

      markLocalSetupCompleted();
      announce(t('setupWizard.announced.finished'));
      setSaving(false);
      onClose();
    } catch {
      setSaveError(t('setupWizard.saveError'));
      setSaving(false);
    }
  };

  const languageOptions = useMemo(
    () => languageChoices(languagesList, languageTouched ? selectedLanguage : settings.locale?.language ?? null, t),
    [languagesList, languageTouched, selectedLanguage, settings.locale?.language, t],
  );

  const summaryThemeName =
    effectiveThemeId === BUILTIN_THEME_ID
      ? t('themes.builtin.name')
      : installedThemes.find((entry) => entry.manifest.id === effectiveThemeId)?.manifest.name ?? effectiveThemeId;

  const formatHarnessSummary = (harnessId: string, modelId: string, emptyLabel: string): string => {
    if (harnessId.length === 0) return emptyLabel;
    const name = cliDisplayName(harnesses, harnessId);
    if (modelId.length === 0) return name;
    const modelLabel = getModelsForProvider(harnesses, harnessId).find((m) => m.id === modelId)?.label ?? modelId;
    return `${name} · ${modelLabel}`;
  };

  const summaryChatLabel = formatHarnessSummary(
    effectiveChatHarnessId,
    chatModel,
    t('setupWizard.step4.summary.automatic'),
  );
  const summaryOrchestratorLabel = formatHarnessSummary(
    orchestratorHarnessId,
    orchestratorModel,
    t('setupWizard.step3.orchestrator.sameAsDefault'),
  );

  return (
    <>
      <DialogHeader className="gap-3">
        <div className="flex items-center justify-between gap-3">
          <div className="min-w-0">
            <p className="text-2xs font-medium text-primary">{t('setupWizard.title')}</p>
            <DialogTitle>{t(STEP_TITLE_KEYS[step])}</DialogTitle>
          </div>
          <Badge variant="outline" testId="setup-wizard-step-counter" className="shrink-0 tabular-nums">
            {t('setupWizard.stepCounter', { step, total: TOTAL_STEPS })}
          </Badge>
        </div>
        <DialogDescription>{t(STEP_DESCRIPTION_KEYS[step])}</DialogDescription>

        <div className="space-y-1.5">
          <div
            {...part('progress')}
            role="progressbar"
            aria-label={t('setupWizard.progressLabel')}
            aria-valuemin={1}
            aria-valuemax={TOTAL_STEPS}
            aria-valuenow={step}
            data-testid="setup-wizard-progress"
            className="h-1.5 w-full overflow-hidden rounded-pill bg-muted"
          >
            <div
              className="h-full rounded-pill bg-primary transition-transform"
              style={{ width: `${String((step / TOTAL_STEPS) * 100)}%` }}
            />
          </div>
          <nav
            {...part('segments')}
            aria-label={t('setupWizard.progressLabel')}
            className="grid grid-cols-4 gap-1.5"
          >
            {WIZARD_STEPS.map((s) => {
              const current = s === step;
              const completed = s < step;
              return (
                <button
                  key={s}
                  type="button"
                  {...part('segment', { state: { current, ran: completed } })}
                  aria-current={current ? 'step' : undefined}
                  data-testid={`setup-wizard-step-tab-${String(s)}`}
                  onClick={(): void => { setStep(s); }}
                  className={cn(
                    'truncate rounded-sm px-1 py-0.5 text-left text-2xs font-medium tabular-nums outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring',
                    current ? 'text-foreground' : completed ? 'text-primary' : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  {`${String(s)}. ${t(STEP_SHORT_KEYS[s])}`}
                </button>
              );
            })}
          </nav>
        </div>
      </DialogHeader>

      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
        {step === 1 ? (
          <WizardThemeStep
            selectedThemeId={effectiveThemeId}
            colorMode={colorMode}
            forcedMode={forcedMode}
            themesClient={themesClient}
            installedThemes={installedThemes}
            defaultPackId={defaultPackId}
            loadingThemes={loadingThemes}
            applyingThemeId={applyingThemeId}
            onSelectColorMode={handleSelectColorMode}
            onSelectTheme={handleSelectTheme}
          />
        ) : step === 2 ? (
          <WizardHarnessesStep
            harnesses={harnesses}
            scanning={scanningHarnesses || loadingHarnesses}
            canRecheck={harnessClient !== null}
            onRecheck={(): void => { void handleRecheckHarnesses(); }}
          />
        ) : step === 3 ? (
          <WizardDefaultsStep
            harnesses={harnesses}
            chatHarnessId={effectiveChatHarnessId}
            chatModel={chatModel}
            chatEffort={chatEffort}
            chatSuggested={isChatAutoSuggested}
            orchestratorHarnessId={orchestratorHarnessId}
            orchestratorModel={orchestratorModel}
            orchestratorEffort={orchestratorEffort}
            orchestratorAvailable={settingsApiClient !== null}
            onChangeChatHarness={(next): void => {
              setChatTouched(true);
              setChatHarnessId(next);
              setChatModel('');
              setChatEffort('');
            }}
            onChangeChatModel={(next): void => {
              setChatTouched(true);
              if (chatHarnessId.length === 0 && effectiveChatHarnessId.length > 0) {
                setChatHarnessId(effectiveChatHarnessId);
              }
              setChatModel(next);
              setChatEffort('');
            }}
            onChangeChatEffort={(next): void => {
              setChatTouched(true);
              if (chatHarnessId.length === 0 && effectiveChatHarnessId.length > 0) {
                setChatHarnessId(effectiveChatHarnessId);
              }
              setChatEffort(next);
            }}
            onChangeOrchestratorHarness={(next): void => {
              setOrchestratorTouched(true);
              setOrchestratorHarnessId(next);
              setOrchestratorModel('');
              setOrchestratorEffort('');
            }}
            onChangeOrchestratorModel={(next): void => {
              setOrchestratorTouched(true);
              setOrchestratorModel(next);
              setOrchestratorEffort('');
            }}
            onChangeOrchestratorEffort={(next): void => {
              setOrchestratorTouched(true);
              setOrchestratorEffort(next);
            }}
          />
        ) : (
          <WizardFinishStep
            displayName={displayName}
            selectedLanguage={selectedLanguage}
            languageOptions={languageOptions}
            startPage={startPage}
            keepAwake={keepAwake}
            notificationsEnabled={notificationsEnabled}
            summaryThemeName={summaryThemeName}
            summaryColorModeLabel={t(`ui.theme.${colorMode}`)}
            summaryChatLabel={summaryChatLabel}
            summaryOrchestratorLabel={summaryOrchestratorLabel}
            onChangeDisplayName={setDisplayName}
            onChangeLanguage={(tag): void => { void handleChangeLanguage(tag); }}
            onChangeStartPage={setStartPage}
            onChangeKeepAwake={setKeepAwake}
            onChangeNotifications={setNotificationsEnabled}
          />
        )}

        {saveError !== null ? (
          <div
            role="alert"
            data-testid="setup-wizard-error"
            {...part('alert', { tone: 'danger' })}
            className="mt-4 flex items-start gap-2 rounded-md border border-status-error/40 bg-status-error/10 px-3 py-2 text-xs text-status-error"
          >
            <Icon name="alert-triangle" aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" />
            <span>{saveError}</span>
          </div>
        ) : null}
      </div>

      <DialogFooter className="flex-wrap">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={saving}
          testId="setup-wizard-skip"
          className="mr-auto"
          onClick={(): void => { void handleSkip(); }}
        >
          {t('setupWizard.skip')}
        </Button>

        <div className="flex items-center gap-2">
          {step > 1 ? (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              disabled={saving}
              testId="setup-wizard-back"
              onClick={(): void => {
                setStep((prev) => (prev === 4 ? 3 : prev === 3 ? 2 : 1));
              }}
            >
              <Icon name="arrow-left" aria-hidden="true" className="size-3.5 shrink-0" />
              <span>{t('setupWizard.back')}</span>
            </Button>
          ) : null}

          {step < TOTAL_STEPS ? (
            <Button
              type="button"
              variant="primary"
              size="sm"
              disabled={saving}
              testId="setup-wizard-next"
              onClick={(): void => {
                setStep((prev) => (prev === 1 ? 2 : prev === 2 ? 3 : 4));
              }}
            >
              <span>{t('setupWizard.next')}</span>
              <Icon name="arrow-right" aria-hidden="true" className="size-3.5 shrink-0" />
            </Button>
          ) : (
            <Button
              type="button"
              variant="primary"
              size="sm"
              disabled={saving}
              testId="setup-wizard-finish"
              onClick={(): void => { void handleFinish(); }}
            >
              <Icon name="check" aria-hidden="true" className="size-3.5 shrink-0" />
              <span>{t(saving ? 'setupWizard.finishing' : 'setupWizard.finish')}</span>
            </Button>
          )}
        </div>
      </DialogFooter>
    </>
  );
}

/**
 * Guided 4-step first-run onboarding wizard:
 * 1. Live theme & color mode picker
 * 2. Detected CLI harnesses scanner with Re-check
 * 3. Default chat/agent harness & Session orchestrator harness
 * 4. Quick preferences & summary with Finish setup
 */
export function FirstRunSetupWizard(props: FirstRunSetupWizardProps): ReactElement {
  const {
    open,
    onClose,
    workerClient = null,
    themesClient = null,
    harnessClient = null,
    settingsApiClient = null,
    languagesClient = null,
  } = props;

  const handleOpenChange = (nextOpen: boolean): void => {
    if (nextOpen) return;
    const { settings, effective } = useAppSettingsStore.getState();
    markLocalSetupCompleted();
    if (workerClient !== null && !isSettingsSetupCompleted(settings, effective)) {
      void useAppSettingsStore.getState().patch(workerClient, { setup_completed: true }).catch(() => undefined);
    }
    onClose();
  };

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent testId="first-run-setup-wizard" className="max-w-2xl">
        <FirstRunSetupWizardBody
          onClose={onClose}
          workerClient={workerClient}
          themesClient={themesClient}
          harnessClient={harnessClient}
          settingsApiClient={settingsApiClient}
          languagesClient={languagesClient}
        />
      </DialogContent>
    </Dialog>
  );
}
