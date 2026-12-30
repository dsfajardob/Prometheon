import type { ReactElement } from 'react';
import { agentKindOf, getOutputContractKind } from '@prometheon/contracts';
import type {
  AgentPerformanceCardPayload,
  AgentProfile,
  AgentRuntimeConfig,
  HarnessOverview,
  PlanQuotaWindow,
} from '@prometheon/contracts';
import {
  AgentFigureArt,
  Badge,
  Icon,
  IdenticonAvatar,
  formatDataFieldsMark,
  formatNumber,
  joinClassNames,
  part,
  useI18n,
} from '@prometheon/ui';
import type { UseI18nResult } from '@prometheon/ui';
import {
  getAgentIconColorMeta,
  getOutputKindBadgeStyle,
  resolveCliDefaultModelLabel,
  resolveProviderDisplayName,
} from '../agentHelpers';

/** Borderless pill: the helper styles carry a border color we deliberately drop. */
export const QUIET_PILL_CLASS =
  'inline-flex items-center gap-1 rounded-sm px-1.5 py-0.5 text-2xs font-medium leading-4 whitespace-nowrap';

const MAX_CAPABILITY_PILLS = 3;

/** An asset worker's card wears the Asset colour on its frame; every other card keeps the plain one. */
export function cardFrame(isAssetWorker: boolean): { readonly border: string; readonly hover: string } {
  return isAssetWorker
    ? { border: 'border-status-warning/40', hover: 'hover:border-status-warning/65' }
    : { border: 'border-border', hover: 'hover:border-border-strong' };
}

export function formatRuntimePill(
  t: UseI18nResult['t'],
  runtime: AgentRuntimeConfig,
  harnesses: readonly HarnessOverview[],
): string {
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      const providerName = resolveProviderDisplayName(harnesses, runtime.provider);
      const model = runtime.model.trim();
      const parts: string[] = [providerName];
      if (model.length > 0) {
        parts.push(model);
      } else {
        const cliDefault = resolveCliDefaultModelLabel(harnesses, runtime.provider);
        parts.push(cliDefault ?? t('modelControl.cliDefault'));
      }
      if (runtime.effort !== undefined && runtime.effort !== null) parts.push(runtime.effort);
      return parts.join(' · ');
    }
    case 'custom_program': {
      const framework = runtime.recognized_framework?.trim();
      return framework !== undefined && framework.length > 0
        ? t('agentCard.customFramework', { framework })
        : t('agentCard.customProgram');
    }
    default:
      return runtime satisfies never;
  }
}

export function resolveFigureKind(
  agent: AgentProfile,
  card: AgentPerformanceCardPayload,
): 'cli_harness' | 'custom_program' | 'asset_worker' {
  const kind = agentKindOf(agent.runtime);
  return kind === 'cli_harness' && card.category === 'Artist' ? 'asset_worker' : kind;
}

export interface AgentCardAvatarProps {
  readonly agent: AgentProfile;
  readonly resolvedAvatarUrl: string | null;
  readonly compact: boolean;
  readonly showPerformanceCard: boolean;
  readonly performanceCard: AgentPerformanceCardPayload | null;
}

export function AgentCardAvatar(props: AgentCardAvatarProps): ReactElement {
  const { agent, resolvedAvatarUrl, compact, showPerformanceCard, performanceCard } = props;
  if (resolvedAvatarUrl !== null) {
    return (
      <IdenticonAvatar
        seed={agent.id}
        name={agent.name}
        avatarUrl={resolvedAvatarUrl}
        size={compact ? 32 : showPerformanceCard ? 48 : 40}
        testId={`agent-avatar-${agent.id}`}
        className="rounded-lg"
      />
    );
  }
  if (showPerformanceCard && performanceCard !== null) {
    return (
      <AgentFigureArt
        name={agent.name}
        runtimeKind={resolveFigureKind(agent, performanceCard)}
        size={48}
        testId={`agent-card-figure-${agent.id}`}
        className="shrink-0"
      />
    );
  }
  const uiMeta = agent.ui_meta ?? null;
  const iconGlyph = uiMeta?.icon_glyph?.trim() ?? '';
  if (iconGlyph.length > 0) {
    const iconColorMeta = getAgentIconColorMeta(uiMeta?.icon_color);
    return (
      <div
        data-seed={agent.id}
        data-testid={`agent-avatar-${agent.id}`}
        aria-label={agent.name}
        className={joinClassNames(
          'flex shrink-0 items-center justify-center rounded-lg font-mono font-semibold select-none',
          compact ? 'h-8 w-8 text-xs' : 'h-9 w-9 text-xs',
          iconColorMeta.boxClassName,
        )}
      >
        <span>{iconGlyph}</span>
      </div>
    );
  }
  return (
    <IdenticonAvatar
      seed={agent.id}
      name={agent.name}
      size={compact ? 32 : 40}
      testId={`agent-avatar-${agent.id}`}
    />
  );
}

export interface AgentCapabilityPillsProps {
  readonly agent: AgentProfile;
  readonly cliMissing: boolean;
  readonly fileMissing: boolean;
  readonly customCodeStatus: 'ok' | 'missing' | undefined;
  readonly canGenerateAssets: boolean;
  readonly isAssetWorker: boolean;
  readonly hasShell: boolean;
  readonly showPerformanceCard: boolean;
  readonly performanceCard: AgentPerformanceCardPayload | null;
}

export function AgentCapabilityPills(props: AgentCapabilityPillsProps): ReactElement {
  const {
    agent,
    cliMissing,
    fileMissing,
    customCodeStatus,
    canGenerateAssets,
    isAssetWorker,
    hasShell,
    showPerformanceCard,
    performanceCard,
  } = props;
  const { locale, t } = useI18n();
  const outputKind = getOutputContractKind(agent.output_contract);
  const outputBadge = getOutputKindBadgeStyle(outputKind);

  // At most three quiet capability pills, most important first.
  const pills: ReactElement[] = [];
  if (cliMissing) {
    pills.push(
      <Badge key="cli-missing" tone="warning" testId="cli-missing-badge">
        <Icon name="alert-triangle" className="h-3 w-3 shrink-0" aria-hidden="true" />
        <span>{t('agentCard.notInstalled')}</span>
      </Badge>,
    );
  }
  if (agent.runtime.runtime_kind === 'custom_program') {
    const isFileMissing = fileMissing || customCodeStatus === 'missing';
    const needsReview = !agent.runtime.enabled || !agent.runtime.approved_hash;
    const rawFramework = agent.runtime.recognized_framework?.trim() ?? '';
    const frameworkLabel = rawFramework.length > 0 ? rawFramework : 'Python';
    if (isFileMissing) {
      pills.push(
        <Badge
          key="custom-file-missing"
          tone="danger"
          testId={`agent-custom-file-missing-badge-${agent.id}`}
        >
          <span>{t('agentCard.fileMissing')}</span>
        </Badge>,
      );
    } else if (needsReview) {
      pills.push(
        <Badge
          key="custom-review-required"
          tone="warning"
          testId={`agent-custom-review-badge-${agent.id}`}
        >
          <span>{t('agentCard.reviewRequired')}</span>
        </Badge>,
      );
    }
    pills.push(
      <Badge
        key="custom-framework"
        tone="accent"
        testId={`agent-custom-framework-badge-${agent.id}`}
      >
        <span>{frameworkLabel}</span>
      </Badge>,
    );
  }

  const dataFieldsMark =
    agent.output_contract.kind === 'data'
      ? formatDataFieldsMark(agent.output_contract.fields)
      : null;
  pills.push(
    <span key="output" className="inline-flex items-center gap-1">
      <span
        data-testid={`agent-output-badge-${agent.id}`}
        title={
          outputKind === 'Cards'
            ? t('agentCard.cardsOutput')
            : t('agentCard.output', { kind: outputBadge.label })
        }
        className={joinClassNames(QUIET_PILL_CLASS, outputBadge.className)}
      >
        {outputBadge.label}
      </span>
      {dataFieldsMark !== null ? (
        <span
          data-testid={`agent-data-fields-mark-${agent.id}`}
          {...(dataFieldsMark.title !== undefined ? { title: dataFieldsMark.title } : {})}
          className="text-2xs leading-4 tabular-nums text-muted-foreground whitespace-nowrap"
        >
          {dataFieldsMark.label}
        </span>
      ) : null}
    </span>,
  );

  // An asset worker's way badges already say how it makes assets.
  if (canGenerateAssets && !isAssetWorker) {
    pills.push(
      <span
        key="asset-generation"
        data-testid={`agent-asset-generation-badge-${agent.id}`}
        className={joinClassNames(QUIET_PILL_CLASS, 'bg-status-warning/14 text-status-warning')}
      >
        {t('agentCard.generatesAssets')}
      </span>,
    );
  }
  if (hasShell) {
    pills.push(
      <span
        key="shell"
        data-testid={`agent-shell-badge-${agent.id}`}
        title={t('agentCard.canRunShell')}
        className={joinClassNames(QUIET_PILL_CLASS, 'bg-secondary text-muted-foreground')}
      >
        <span>shell</span>
      </span>,
    );
  }

  return (
    <span className="ml-1 inline-flex flex-wrap items-center gap-1">
      {pills.slice(0, MAX_CAPABILITY_PILLS)}
      {showPerformanceCard && performanceCard !== null ? (
        <Badge
          tone="accent"
          className="tabular-nums"
          testId={`agent-card-level-${agent.id}`}
        >
          {t('agentCard.levelTitle', {
            level: formatNumber(performanceCard.level_info.level, locale),
            title: performanceCard.level_info.title,
          })}
        </Badge>
      ) : null}
    </span>
  );
}

export interface AgentQuotaWindowsProps {
  readonly agentId: string;
  readonly quotaWindows: readonly PlanQuotaWindow[];
  readonly isListLayout: boolean;
}

export function AgentQuotaWindows(props: AgentQuotaWindowsProps): ReactElement | null {
  const { agentId, quotaWindows, isListLayout } = props;
  if (quotaWindows.length === 0) return null;
  const gridClass = isListLayout
    ? 'w-full grid-cols-2 lg:w-56 lg:shrink-0'
    : quotaWindows.length > 1
      ? 'grid-cols-2'
      : 'grid-cols-1';
  return (
    <div
      data-testid={`agent-quota-windows-${agentId}`}
      className={joinClassNames('grid gap-3', gridClass)}
    >
      {quotaWindows.map((window, index) => {
        const clampedPercent = Math.max(0, Math.min(100, window.used_percent));
        const roundedPercent = Math.round(clampedPercent);
        const isCritical = clampedPercent >= 95;
        const trimmedReset = window.reset_note.trim();
        return (
          <div
            key={`${window.label}-${String(index)}`}
            title={trimmedReset.length > 0 ? trimmedReset : undefined}
            className="flex min-w-0 flex-col gap-1"
          >
            <div className="flex items-center justify-between gap-2 text-2xs leading-4">
              <span className="truncate text-muted-foreground">{window.label}</span>
              <span
                className={joinClassNames(
                  'inline-flex shrink-0 items-center gap-1 tabular-nums',
                  isCritical ? 'font-medium text-status-error' : 'text-muted-foreground',
                )}
              >
                {trimmedReset.length > 0 && clampedPercent === 0 ? (
                  <span className="text-muted-foreground">{trimmedReset}</span>
                ) : null}
                <span>{`${String(roundedPercent)}%`}</span>
                {isCritical ? (
                  <Icon
                    name="alert-triangle"
                    className="h-3 w-3 shrink-0 text-status-error"
                    aria-hidden="true"
                  />
                ) : null}
              </span>
            </div>
            <div {...part('progress')} className="h-1 w-full overflow-hidden rounded-full bg-secondary">
              <div
                style={{ width: `${String(clampedPercent)}%` }}
                className={joinClassNames(
                  'h-full rounded-full transition-[width] duration-200',
                  isCritical ? 'bg-status-error' : 'bg-primary/70',
                )}
              />
            </div>
          </div>
        );
      })}
    </div>
  );
}
