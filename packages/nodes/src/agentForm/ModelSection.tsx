import { useState } from 'react';
import type { ChangeEvent, Dispatch, ReactElement, ReactNode, SetStateAction } from 'react';
import type {
  AgentConfigFileDocument,
  AgentProfile,
  EffortId,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  PlanQuotaWindow,
  ProjectId,
} from '@prometheon/contracts';
import { FieldErrorText, Icon, NativeSelect, part, useI18n,
  joinClassNames,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import {
  findHarnessOverview,
  formatEffortLabel,
  getCatalogModelsForProvider,
  getSupportedEffortsForModel,
  matchSupportedEffort,
  parseEffortId,
  parseHarnessId,
  pickDefaultHarnessModel,
  resolveCliDefaultModelLabel,
  resolveProviderDisplayName,
} from '../agentHelpers';
import { CUSTOM_MODEL_SENTINEL } from './helpers';
import type { CommandPreviewState } from './helpers';
import { INPUT_BASE_CLASS } from './shared';
import type { AgentFormValues } from './shared';
import { HarnessCommandsPanel } from './HarnessCommandsPanel';

export interface ModelSectionProps {
  readonly harnesses: readonly HarnessOverview[];
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly initialAgent?: AgentProfile | null | undefined;
  readonly effectiveProjectId: ProjectId | null;
  readonly activeProvider: HarnessId | null;
  readonly catalogSupportedEfforts: readonly EffortId[] | null;
  readonly effortNotSupportedByCatalog: boolean;
  readonly customModelEfforts: readonly EffortId[];
  readonly resolvedEffortValue: EffortId | null;
  readonly providerError: string | undefined;
  /** A one-line note under the provider select, e.g. why a new agent does not start from the default CLI. */
  readonly providerNote?: string | undefined;
  readonly modelError: string | undefined;
  readonly effortError: string | undefined;
  /** The "If it runs out" fallback editor, rendered after the plan windows. */
  readonly fallbackSlot: ReactNode;
  readonly configDocument?: AgentConfigFileDocument | null | undefined;
  readonly isCommandPreviewOpen: boolean;
  readonly isConfigJsonOpen: boolean;
  readonly commandPreviewState: CommandPreviewState;
  readonly hasPreviewCallback: boolean;
  readonly hasExecuteCommandCallback: boolean;
  readonly runningHarnessCmd: string | null;
  readonly harnessCommandOutput: HarnessCommandReport | null;
  readonly harnessCommandError: string | null;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly setIsCommandPreviewOpen: Dispatch<SetStateAction<boolean>>;
  readonly setIsConfigJsonOpen: Dispatch<SetStateAction<boolean>>;
  readonly setCommandPreviewState: Dispatch<
    SetStateAction<CommandPreviewState>
  >;
  readonly setHarnessCommandOutput: Dispatch<
    SetStateAction<HarnessCommandReport | null>
  >;
  readonly setHarnessCommandError: Dispatch<SetStateAction<string | null>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
  readonly onRunPersonalizedCommand: (command: string) => Promise<void>;
}

export function ModelSection(props: ModelSectionProps): ReactElement {
  const {
    harnesses,
    values,
    submitting,
    initialAgent,
    effectiveProjectId,
    activeProvider,
    catalogSupportedEfforts,
    effortNotSupportedByCatalog,
    customModelEfforts,
    resolvedEffortValue,
    providerError,
    providerNote,
    modelError,
    effortError,
    fallbackSlot,
    configDocument,
    isCommandPreviewOpen,
    isConfigJsonOpen,
    commandPreviewState,
    hasPreviewCallback,
    hasExecuteCommandCallback,
    runningHarnessCmd,
    harnessCommandOutput,
    harnessCommandError,
    setValues,
    setIsCommandPreviewOpen,
    setIsConfigJsonOpen,
    setCommandPreviewState,
    setHarnessCommandOutput,
    setHarnessCommandError,
    clearLocalErrors,
    onRunPersonalizedCommand,
  } = props;
  // The fallback note speaks of the CLI the form started on; once a person picks one, it is gone.
  const [noteDismissed, setNoteDismissed] = useState(false);
  const { t } = useI18n();
  const showNote = providerNote !== undefined && !noteDismissed;

  const providerOptions: readonly NativeSelectOption[] = harnesses.map(
    (entry) => {
      const name =
        entry.descriptor.display_name.trim().length > 0
          ? entry.descriptor.display_name
          : entry.descriptor.harness_id;
      const version = entry.detection.version?.trim() ?? '';
      return {
        value: entry.descriptor.harness_id,
        label: entry.detection.installed
          ? version.length > 0
            ? `${name} (${version})`
            : name
          : t('agentForm.notInstalled', { name }),
        disabled: !entry.detection.installed,
      };
    },
  );

  const catalogModels =
    values.provider !== ''
      ? getCatalogModelsForProvider(harnesses, values.provider)
      : [];
  const cliDefaultModelLabel =
    values.provider !== ''
      ? resolveCliDefaultModelLabel(harnesses, values.provider)
      : null;
  const cliDefaultOptionLabel =
    cliDefaultModelLabel !== null
      ? t('modelControl.cliDefaultNamed', { model: cliDefaultModelLabel })
      : t('modelControl.cliDefault');

  const modelOptions: readonly NativeSelectOption[] = [
    {
      value: '',
      label: cliDefaultOptionLabel,
    },
    ...catalogModels.map((model) => ({
      value: model.id,
      label:
        model.label.trim() === model.id
          ? model.id
          : `${model.label} (${model.id})`,
    })),
    {
      value: CUSTOM_MODEL_SENTINEL,
      label: t('agentForm.customModelOption'),
    },
  ];

  const modelSelectValue = values.isCustomModel
    ? CUSTOM_MODEL_SENTINEL
    : values.catalogModelId;

  const effortOptions: readonly NativeSelectOption[] =
    effortNotSupportedByCatalog
      ? [{ value: '', label: t('settings.orch.none') }]
      : catalogSupportedEfforts !== null
        ? [
            { value: '', label: t('agentForm.default') },
            ...catalogSupportedEfforts.map((level) => ({
              value: level,
              label: formatEffortLabel(level),
            })),
          ]
        : [
            { value: '', label: t('agentForm.default') },
            ...customModelEfforts.map((level) => ({
              value: level,
              label: formatEffortLabel(level),
            })),
          ];

  const effortHint = effortNotSupportedByCatalog
    ? t('agentForm.effortUnsupported')
    : catalogSupportedEfforts !== null
      ? t('agentForm.effortLevels', { levels: catalogSupportedEfforts.join(', ') })
      : customModelEfforts.length > 0
        ? t('agentForm.customLevels', { levels: customModelEfforts.join(', ') })
        : t('agentForm.customDefaultEffort');

  const providerDisplayName =
    values.provider !== ''
      ? resolveProviderDisplayName(harnesses, values.provider)
      : t('agentForm.selectedProvider');

  const quotaWindowsToRender: readonly PlanQuotaWindow[] = values.quotaWindows;

  function handleProviderChange(raw: string): void {
    setNoteDismissed(true);
    const nextProvider = parseHarnessId(raw);
    const nextHarness =
      nextProvider !== ''
        ? findHarnessOverview(harnesses, nextProvider)
        : undefined;
    const firstModel =
      nextHarness !== undefined
        ? pickDefaultHarnessModel(nextHarness.descriptor)
        : undefined;

    setValues((prev) => {
      let nextEffort = prev.effort;
      if (firstModel !== undefined) {
        nextEffort =
          firstModel.efforts.length === 0
            ? null
            : matchSupportedEffort(firstModel.efforts, nextEffort);
      }

      return {
        ...prev,
        provider: nextProvider,
        isCustomModel: false,
        catalogModelId: firstModel !== undefined ? firstModel.id : '',
        customModel: '',
        effort: nextEffort,
      };
    });
    setHarnessCommandOutput(null);
    setHarnessCommandError(null);
    setCommandPreviewState((prev) =>
      prev.error !== null ? { preview: prev.preview, error: null } : prev,
    );
    clearLocalErrors(['runtime.provider', 'runtime.model', 'runtime.effort']);
  }

  function handleModelSelectChange(raw: string): void {
    if (raw === CUSTOM_MODEL_SENTINEL) {
      setValues((prev) => ({
        ...prev,
        isCustomModel: true,
      }));
      clearLocalErrors(['runtime.model', 'runtime.effort']);
      return;
    }

    setValues((prev) => {
      const supported =
        prev.provider !== ''
          ? getSupportedEffortsForModel(harnesses, prev.provider, raw)
          : null;
      let nextEffort = prev.effort;
      if (supported !== null) {
        nextEffort =
          supported.length === 0
            ? null
            : matchSupportedEffort(supported, nextEffort);
      }
      return {
        ...prev,
        isCustomModel: false,
        catalogModelId: raw,
        effort: nextEffort,
      };
    });
    clearLocalErrors(['runtime.model', 'runtime.effort']);
  }

  function handleCustomModelChange(event: ChangeEvent<HTMLInputElement>): void {
    const nextCustom = event.currentTarget.value;
    setValues((prev) => {
      const supported =
        prev.provider !== ''
          ? getSupportedEffortsForModel(
              harnesses,
              prev.provider,
              nextCustom,
            )
          : null;
      let nextEffort = prev.effort;
      if (supported !== null) {
        nextEffort =
          supported.length === 0
            ? null
            : matchSupportedEffort(supported, nextEffort);
      }
      return {
        ...prev,
        customModel: nextCustom,
        effort: nextEffort,
      };
    });
    clearLocalErrors(['runtime.model', 'runtime.effort']);
  }

  function handleEffortChange(raw: string): void {
    setValues((prev) => ({
      ...prev,
      effort: parseEffortId(raw),
    }));
    clearLocalErrors(['runtime.effort']);
  }

  return (
    <section className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('settings.entry.orchestrator-model')}</h2>
        <span className="inline-flex items-center gap-1 text-2xs text-status-success">
          <Icon name="shield-check"
            className="h-3.5 w-3.5 shrink-0"
            aria-hidden="true"
          />
          <span>{t('agentForm.zeroCredentials')}</span>
        </span>
      </div>

      <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
        <div className="flex flex-col gap-2">
          <NativeSelect
            id="agent-provider"
            name="runtime.provider"
            label={t('agentForm.provider')}
            required
            disabled={submitting}
            value={values.provider}
            placeholder={t('agentForm.providerPlaceholder')}
            options={providerOptions}
            hint={t('agentForm.providerHint')}
            error={providerError}
            onChange={handleProviderChange}
            describedById={showNote ? 'agent-provider-fallback-note' : undefined}
          />
          {showNote ? (
            <p id="agent-provider-fallback-note" data-testid="agent-provider-fallback-note" className="text-2xs leading-snug text-status-warning">
              {providerNote}
            </p>
          ) : null}
        </div>

        <div className="flex flex-col gap-2">
          <NativeSelect
            id="agent-model"
            name="runtime.model"
            label={t('settings.entry.orchestrator-model')}
            disabled={submitting || values.provider === ''}
            value={modelSelectValue}
            options={modelOptions}
            error={values.isCustomModel ? undefined : modelError}
            onChange={handleModelSelectChange}
          />

          {values.isCustomModel ? (
            <div className="flex flex-col gap-1">
              <label
                htmlFor="agent-custom-model"
                className="text-xs font-medium text-foreground"
              >
                {t('agentForm.customModelName')}
              </label>
              <input
                {...part('field', { size: 'md', state: { disabled: submitting, invalid: modelError !== undefined } })}
                id="agent-custom-model"
                name="runtime.custom_model"
                type="text"
                required
                disabled={submitting}
                value={values.customModel}
                placeholder={t('agentForm.customModelPlaceholder')}
                aria-invalid={modelError !== undefined}
                {...(modelError !== undefined
                  ? { 'aria-describedby': 'agent-custom-model-error' }
                  : {})}
                onChange={handleCustomModelChange}
                className={joinClassNames(
                  INPUT_BASE_CLASS,
                  'font-mono text-xs',
                  modelError !== undefined
                    ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                    : 'border-input hover:border-border-strong',
                )}
              />
              <FieldErrorText
                id="agent-custom-model-error"
                message={modelError}
              />
            </div>
          ) : null}
        </div>

        <NativeSelect
          id="agent-effort"
          name="runtime.effort"
          label={t('settings.entry.orchestrator-effort')}
          disabled={submitting || effortNotSupportedByCatalog}
          value={resolvedEffortValue ?? ''}
          options={effortOptions}
          hint={effortHint}
          error={effortError}
          onChange={handleEffortChange}
        />
      </div>

      {/* Plan Quota Window Card */}
      <div
        {...part('well')}
        data-testid="agent-plan-quota-card"
        className={
          quotaWindowsToRender.length > 0
            ? 'space-y-3 rounded-md bg-muted/50 p-3.5'
            : 'space-y-1.5'
        }
      >
        <p className="text-xs font-medium text-foreground">
          {t('agentForm.planOf', { provider: providerDisplayName })}
        </p>
        {quotaWindowsToRender.length === 0 ? (
          <p
            data-testid="agent-plan-quota-empty"
            className="text-xs text-muted-foreground"
          >
            {t('agentForm.noPlanUsage')}
          </p>
        ) : (
          <div className="space-y-2.5">
            {quotaWindowsToRender.map((win, idx) => {
              const clamped = Math.max(0, Math.min(100, win.used_percent));
              const rounded = Math.round(clamped);
              const isCritical = clamped >= 95;
              return (
                <div
                  key={`${win.label}-${String(idx)}`}
                  className="space-y-1"
                >
                  <div className="flex items-center justify-between gap-2 text-xs">
                    <span className="text-muted-foreground">
                      {win.label}
                    </span>
                    <span
                      className={joinClassNames(
                        'inline-flex items-center gap-1 tabular-nums',
                        isCritical
                          ? 'font-medium text-status-error'
                          : 'text-muted-foreground',
                      )}
                    >
                      <span>{`${String(rounded)}%`}</span>
                      {isCritical ? (
                        <Icon name="alert-triangle"
                          className="h-3.5 w-3.5 shrink-0 text-status-error"
                          aria-hidden="true"
                        />
                      ) : null}
                    </span>
                  </div>
                  <div {...part('progress')} className="h-1.5 w-full overflow-hidden rounded-full bg-secondary">
                    <div
                      style={{ width: `${String(clamped)}%` }}
                      className={joinClassNames(
                        'h-full rounded-full transition-[width] duration-200',
                        isCritical ? 'bg-status-error' : 'bg-primary/70',
                      )}
                    />
                  </div>
                  {win.reset_note.trim().length > 0 ? (
                    <p className="text-2xs text-muted-foreground">
                      {win.reset_note}
                    </p>
                  ) : null}
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* If it runs out fallback selector */}
      {fallbackSlot}

      {/* CLI Harness Class & Personalized Commands Panel */}
      <HarnessCommandsPanel
        activeProvider={activeProvider}
        harnesses={harnesses}
        values={values}
        initialAgent={initialAgent}
        effectiveProjectId={effectiveProjectId}
        resolvedEffortValue={resolvedEffortValue}
        configDocument={configDocument}
        isCommandPreviewOpen={isCommandPreviewOpen}
        isConfigJsonOpen={isConfigJsonOpen}
        commandPreviewState={commandPreviewState}
        hasPreviewCallback={hasPreviewCallback}
        hasExecuteCommandCallback={hasExecuteCommandCallback}
        runningHarnessCmd={runningHarnessCmd}
        harnessCommandOutput={harnessCommandOutput}
        harnessCommandError={harnessCommandError}
        setIsCommandPreviewOpen={setIsCommandPreviewOpen}
        setIsConfigJsonOpen={setIsConfigJsonOpen}
        setCommandPreviewState={setCommandPreviewState}
        onRunPersonalizedCommand={onRunPersonalizedCommand}
      />
    </section>
  );
}
