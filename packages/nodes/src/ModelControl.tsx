import type { ChangeEvent, ReactElement } from 'react';
import type {
  EffortId, FieldProvenance, HarnessId, HarnessOverview, OverrideLayer,
} from '@prometheon/contracts';
import { Badge, Button, Icon, getLocale, part, translate, useI18n, joinClassNames } from '@prometheon/ui';
import {
  formatEffortLabel, getAvailableEffortsForProvider, getCatalogModelsForProvider,
  getSupportedEffortsForModel, matchSupportedEffort, parseEffortId, pickDefaultHarnessModel,
  resolveCliDefaultModelLabel,
} from './agentHelpers';

export interface ModelControlChange {
  readonly provider: HarnessId;
  readonly model: string | null;
  readonly effort: EffortId | null;
}

export interface ModelControlProps {
  readonly boundLayer: OverrideLayer;
  readonly provider: HarnessId;
  readonly model: string | null;
  readonly effort: EffortId | null;
  readonly modelProvenance?: FieldProvenance | undefined;
  readonly effortProvenance?: FieldProvenance | undefined;
  readonly harnesses: readonly HarnessOverview[];
  readonly allowProviderChange?: boolean | undefined;
  readonly disabled?: boolean | undefined;
  readonly agentLabel?: string | undefined;
  readonly providerTestId?: string | undefined;
  readonly modelTestId?: string | undefined;
  readonly effortTestId?: string | undefined;
  readonly resetTestId?: string | undefined;
  readonly onChange: (next: ModelControlChange) => void;
  readonly onReset?: (() => void) | undefined;
  readonly className?: string | undefined;
}

const SELECT_BASE_CLASS =
  'h-8 min-w-0 rounded-md border border-input bg-field px-2.5 text-xs transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-default disabled:opacity-70';

/** A settings layer's name in the language in force. */
export function formatOverrideLayerLabel(layer: OverrideLayer): string {
  return translate(getLocale(), `modelControl.layer.${layer}`);
}

export function ModelControl(props: ModelControlProps): ReactElement {
  const {
    boundLayer, provider, model, effort, modelProvenance, effortProvenance,
    harnesses, allowProviderChange = false, disabled = false, agentLabel,
    providerTestId, modelTestId, effortTestId, resetTestId,
    onChange, onReset, className,
  } = props;
  const { t } = useI18n();

  const currentModel = model ?? '';
  const catalogModels = getCatalogModelsForProvider(harnesses, provider);
  const cliDefaultModelLabel = resolveCliDefaultModelLabel(harnesses, provider);
  const cliDefaultOptionLabel =
    cliDefaultModelLabel !== null
      ? t('modelControl.cliDefaultNamed', { model: cliDefaultModelLabel })
      : t('modelControl.cliDefault');
  const currentModelInCatalog =
    currentModel.trim().length > 0 && catalogModels.some((item) => item.id === currentModel);
  const supportedEfforts = getSupportedEffortsForModel(harnesses, provider, currentModel);
  const modelHasZeroEfforts = supportedEfforts !== null && supportedEfforts.length === 0;
  const effortUnsupported = effortProvenance?.supported === false;
  const effortDisabled = disabled || modelHasZeroEfforts || effortUnsupported;
  const availableEfforts: readonly EffortId[] =
    supportedEfforts !== null
      ? supportedEfforts
      : getAvailableEffortsForProvider(harnesses, provider, effort);
  const selectedEffortValue: EffortId | null = !modelHasZeroEfforts
    ? matchSupportedEffort(availableEfforts, effort)
    : null;

  const modelInherited = modelProvenance !== undefined && modelProvenance.layer !== boundLayer;
  const effortInherited = effortProvenance !== undefined && effortProvenance.layer !== boundLayer;
  const isOverriddenAtLayer =
    modelProvenance?.layer === boundLayer || effortProvenance?.layer === boundLayer;
  const inheritedProvenance = modelInherited
    ? modelProvenance
    : effortInherited
      ? effortProvenance
      : undefined;

  const effortTitle = effortUnsupported
    ? (effortProvenance?.unsupported_reason ?? t('modelControl.effortUnsupported'))
    : modelHasZeroEfforts
      ? t('modelControl.noEfforts')
      : undefined;
  const targetName = agentLabel !== undefined && agentLabel.trim().length > 0 ? agentLabel : t('modelControl.agent');
  const hasProviderInCatalog = harnesses.some((item) => item.descriptor.harness_id === provider);

  function handleProviderChange(event: ChangeEvent<HTMLSelectElement>): void {
    const nextProvider = event.currentTarget.value;
    const matched = harnesses.find((item) => item.descriptor.harness_id === nextProvider);
    const picked = matched !== undefined ? pickDefaultHarnessModel(matched.descriptor) : undefined;
    const nextEffort =
      picked !== undefined
        ? (matchSupportedEffort(picked.efforts, effort) ?? picked.default_effort ?? null)
        : null;
    onChange({ provider: nextProvider, model: picked?.id ?? null, effort: nextEffort });
  }

  function handleModelChange(event: ChangeEvent<HTMLSelectElement>): void {
    const rawModel = event.currentTarget.value;
    const nextSupported = getSupportedEffortsForModel(harnesses, provider, rawModel);
    const nextEffort =
      nextSupported !== null ? matchSupportedEffort(nextSupported, effort) : effort;
    onChange({ provider, model: rawModel.trim().length > 0 ? rawModel : null, effort: nextEffort });
  }

  function handleEffortChange(event: ChangeEvent<HTMLSelectElement>): void {
    onChange({
      provider,
      model: currentModel.trim().length > 0 ? currentModel : null,
      effort: parseEffortId(event.currentTarget.value),
    });
  }

  return (
    <div className={joinClassNames('flex flex-col gap-1.5', className)}>
      <div className="flex items-center gap-2">
        {allowProviderChange ? (
          <select
            {...part('field', { size: 'md', state: { disabled } })}
            {...(providerTestId !== undefined ? { 'data-testid': providerTestId } : {})}
            aria-label={t('modelControl.providerFor', { name: targetName })}
            value={provider}
            disabled={disabled}
            onChange={handleProviderChange}
            className={joinClassNames(SELECT_BASE_CLASS, 'w-28 shrink-0 text-foreground')}
          >
            {harnesses.map((item) => (
              <option key={item.descriptor.harness_id} value={item.descriptor.harness_id}>
                {item.descriptor.display_name.trim().length > 0
                  ? item.descriptor.display_name
                  : item.descriptor.harness_id}
              </option>
            ))}
            {!hasProviderInCatalog && provider.trim().length > 0 ? (
              <option value={provider}>{provider}</option>
            ) : null}
          </select>
        ) : null}

        <select
          {...part('field', { size: 'md', state: { disabled } })}
          {...(modelTestId !== undefined ? { 'data-testid': modelTestId } : {})}
          aria-label={t('modelControl.modelFor', { name: targetName })}
          value={currentModel}
          disabled={disabled}
          onChange={handleModelChange}
          className={joinClassNames(
            SELECT_BASE_CLASS,
            'flex-1',
            modelInherited ? 'text-muted-foreground' : 'text-foreground',
          )}
        >
          <option value="">{cliDefaultOptionLabel}</option>
          {catalogModels.map((entry) => (
            <option key={entry.id} value={entry.id}>{entry.label}</option>
          ))}
          {!currentModelInCatalog && currentModel.trim().length > 0 ? (
            <option value={currentModel}>{currentModel}</option>
          ) : null}
        </select>

        <select
          {...part('field', { size: 'md', state: { disabled: effortDisabled } })}
          {...(effortTestId !== undefined ? { 'data-testid': effortTestId } : {})}
          aria-label={t('modelControl.effortFor', { name: targetName })}
          value={selectedEffortValue ?? ''}
          disabled={effortDisabled}
          title={effortTitle}
          onChange={handleEffortChange}
          className={joinClassNames(
            SELECT_BASE_CLASS,
            'w-24 shrink-0',
            effortInherited ? 'text-muted-foreground' : 'text-foreground',
          )}
        >
          <option value="">{t('modelControl.default')}</option>
          {availableEfforts.map((level) => (
            <option key={level} value={level}>{formatEffortLabel(level)}</option>
          ))}
        </select>
      </div>

      {inheritedProvenance !== undefined || (isOverriddenAtLayer && onReset !== undefined) ? (
        <div className="flex items-center justify-between gap-2 text-2xs leading-4">
          <div className="flex items-center gap-1.5">
            {inheritedProvenance !== undefined ? (
              <Badge
                variant="outline"
                testId={modelTestId !== undefined ? `${modelTestId}-provenance` : undefined}
                title={t('modelControl.inheritedFrom', { layer: formatOverrideLayerLabel(inheritedProvenance.layer) })}
              >
                {formatOverrideLayerLabel(inheritedProvenance.layer)}
              </Badge>
            ) : null}
          </div>
          {isOverriddenAtLayer && onReset !== undefined ? (
            <Button
              variant="link"
              size="xs"
              testId={resetTestId}
              onClick={onReset}
              className="h-auto px-0 py-0 text-2xs"
            >
              <Icon name="rotate-ccw" className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span>{t('ui.setting.reset')}</span>
            </Button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
