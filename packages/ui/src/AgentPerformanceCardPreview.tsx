import { useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentLevelTier,
  AgentPerformanceCardPayload,
} from '@prometheon/contracts';
import { AgentFigureArt } from './AgentFigureArt';
import { Badge } from './Badge';
import { Button } from './Button';
import { cn } from './classNames';
import { formatNumber, useI18n } from './i18n';
import type { UseI18nResult } from './i18n';
import { part } from './theming/part';

export interface AgentPerformanceCardPreviewProps {
  readonly card: AgentPerformanceCardPayload;
  readonly avatarUrl?: string | null | undefined;
  readonly compact?: boolean | undefined;
  readonly systemPromptPreview?: string | undefined;
  readonly mainPromptPreview?: string | undefined;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}

function resolveFigureRuntimeKind(
  card: AgentPerformanceCardPayload,
): 'cli_harness' | 'custom_program' | 'asset_worker' {
  if (card.category === 'Artist') {
    return 'asset_worker';
  }
  if (card.provider_label.toLowerCase().includes('custom')) {
    return 'custom_program';
  }
  return 'cli_harness';
}

function formatTierRange(tier: AgentLevelTier): string {
  if (tier.max_runs !== undefined && tier.max_runs !== null) {
    return `${String(tier.min_runs)}-${String(tier.max_runs)}`;
  }
  return `${String(tier.min_runs)}+`;
}

function formatProviderPill(card: AgentPerformanceCardPayload): string {
  const parts: string[] = [card.provider_label];
  if (
    card.model_label !== undefined &&
    card.model_label !== null &&
    card.model_label.trim().length > 0
  ) {
    parts.push(card.model_label.trim());
  }
  if (
    card.effort_label !== undefined &&
    card.effort_label !== null &&
    card.effort_label.trim().length > 0
  ) {
    parts.push(card.effort_label.trim());
  }
  return parts.join(' · ');
}

function formatPlanHealth(card: AgentPerformanceCardPayload, t: UseI18nResult['t']): string {
  if (
    !card.plan_health.reported ||
    card.plan_health.remaining_percent === undefined ||
    card.plan_health.remaining_percent === null
  ) {
    return t('ui.agentCard.notReported');
  }
  const pct = t('ui.agentCard.percentLeft', { percent: Math.round(card.plan_health.remaining_percent) });
  const win = card.plan_health.window_label?.trim();
  return win !== undefined && win.length > 0 ? `${win} · ${pct}` : pct;
}

export function AgentPerformanceCardPreview(
  props: AgentPerformanceCardPreviewProps,
): ReactElement {
  const {
    card,
    avatarUrl,
    compact = false,
    systemPromptPreview,
    mainPromptPreview,
    testId,
    className,
  } = props;
  const [flipped, setFlipped] = useState<boolean>(false);
  const { locale, t } = useI18n();
  const rootTestId = testId ?? 'agent-performance-card';
  const hasAvatar =
    avatarUrl !== undefined && avatarUrl !== null && avatarUrl.trim().length > 0;
  const maxMoves = compact ? 3 : 5;
  const visibleMoves = card.moves.slice(0, maxMoves);
  const hiddenMoveCount = Math.max(0, card.moves.length - visibleMoves.length);
  const sysPreview = systemPromptPreview?.trim() ?? '';
  const mainPreview = mainPromptPreview?.trim() ?? '';

  return (
    <div
      {...part('card')}
      data-testid={rootTestId}
      className={cn(
        'rounded-lg border border-border bg-card text-card-foreground',
        compact ? 'space-y-2 p-2.5' : 'space-y-2.5 p-3',
        className,
      )}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2.5">
          {hasAvatar ? (
            <img
              src={avatarUrl ?? undefined}
              alt={t('ui.agentCard.avatar', { name: card.name })}
              data-testid={`${rootTestId}-avatar`}
              className={cn(
                'shrink-0 rounded-md border border-border object-cover',
                compact ? 'h-10 w-10' : 'h-12 w-12',
              )}
            />
          ) : (
            <AgentFigureArt
              name={card.name}
              runtimeKind={resolveFigureRuntimeKind(card)}
              size={compact ? 40 : 48}
              testId={`${rootTestId}-figure`}
              className="shrink-0"
            />
          )}
          <div className="min-w-0">
            <div className="truncate text-xs font-semibold text-card-foreground">
              {card.name}
            </div>
            <div className="truncate text-2xs text-muted-foreground">
              {card.role}
            </div>
          </div>
        </div>

        <Button
          type="button"
          variant="ghost"
          size="xs"
          ariaPressed={flipped}
          ariaLabel={t(flipped ? 'ui.agentCard.showFront' : 'ui.agentCard.showBack')}
          testId={`${rootTestId}-flip`}
          onClick={(): void => {
            setFlipped((prev) => !prev);
          }}
        >
          {t(flipped ? 'ui.agentCard.front' : 'ui.agentCard.details')}
        </Button>
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        <Badge tone="neutral" testId={`${rootTestId}-output-kind`}>
          {card.output_kind}
        </Badge>
        <Badge
          variant="outline"
          className="max-w-full truncate"
          testId={`${rootTestId}-provider`}
        >
          {formatProviderPill(card)}
        </Badge>
        <Badge
          tone="accent"
          className="tabular-nums"
          testId={`${rootTestId}-level`}
        >
          {`${t('ui.agentCard.level', { level: card.level_info.level })} · ${card.level_info.title}`}
        </Badge>
      </div>

      {!flipped ? (
        <div data-testid={`${rootTestId}-front`} className="space-y-2">
          <div {...part('well')} className="space-y-1 rounded-md border border-border bg-muted/45 px-2.5 py-2 text-2xs">
            <div className="flex items-center justify-between gap-2">
              <span className="text-muted-foreground">{t('ui.agentCard.planHealth')}</span>
              <span
                data-testid={`${rootTestId}-plan-health`}
                className="font-medium tabular-nums text-card-foreground"
              >
                {formatPlanHealth(card, t)}
              </span>
            </div>

            <div
              data-testid={`${rootTestId}-metrics`}
              className="flex flex-wrap items-center justify-between gap-2 border-t border-border/70 pt-1"
            >
              {card.record.threshold_met ? (
                <>
                  <span className="font-medium tabular-nums text-card-foreground">
                    {card.record.success_rate_pct !== undefined &&
                    card.record.success_rate_pct !== null
                      ? t('ui.agentCard.success', { percent: Math.round(card.record.success_rate_pct.value), n: card.record.success_rate_pct.sample_count })
                      : t('ui.agentCard.realRuns', { count: card.record.total_real_runs })}
                  </span>
                  {!compact &&
                  card.record.median_duration_ms !== undefined &&
                  card.record.median_duration_ms !== null ? (
                    <span className="tabular-nums text-muted-foreground">
                      {`${formatNumber(card.record.median_duration_ms.value / 1000, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}s (n=${String(card.record.median_duration_ms.sample_count)})`}
                    </span>
                  ) : null}
                </>
              ) : (
                <span className="tabular-nums text-muted-foreground">
                  {t('ui.agentCard.unlockStats', { done: card.record.total_real_runs, needed: card.record.min_runs_threshold })}
                </span>
              )}
            </div>
          </div>

          {visibleMoves.length > 0 ? (
            <div
              data-testid={`${rootTestId}-moves`}
              className="flex flex-wrap items-center gap-1"
            >
              {visibleMoves.map((move) => (
                <Badge
                  key={move.id}
                  variant="outline"
                  testId={`${rootTestId}-move-${move.id}`}
                >
                  {move.label}
                </Badge>
              ))}
              {hiddenMoveCount > 0 ? (
                <Badge tone="neutral" className="tabular-nums">
                  {`+${String(hiddenMoveCount)}`}
                </Badge>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : (
        <div
          {...part('well')}
          data-testid={`${rootTestId}-back`}
          className="space-y-2 rounded-md border border-border bg-muted/45 px-2.5 py-2 text-2xs"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium text-card-foreground">{t('ui.agentCard.levelScale')}</span>
            <span className="tabular-nums text-muted-foreground">
              {t('ui.agentCard.realRuns', { count: card.level_info.completed_real_runs })}
            </span>
          </div>

          <ul
            data-testid={`${rootTestId}-scale-tiers`}
            className="space-y-0.5"
          >
            {card.level_info.scale_tiers.map((tier) => {
              const isActive = tier.level === card.level_info.level;
              return (
                <li
                  key={tier.level}
                  className={cn(
                    'flex items-center justify-between rounded-sm px-1.5 py-0.5 tabular-nums',
                    isActive
                      ? 'bg-primary/12 font-medium text-foreground'
                      : 'text-muted-foreground',
                  )}
                >
                  <span>{`${t('ui.agentCard.level', { level: tier.level })} ${tier.title}`}</span>
                  <span className="font-mono">{formatTierRange(tier)}</span>
                </li>
              );
            })}
          </ul>

          <div className="border-t border-border/70 pt-1.5">
            <span className="text-muted-foreground">{`${t('ui.agentCard.fallbackModels')}: `}</span>
            <span
              data-testid={`${rootTestId}-fallbacks`}
              className="font-mono text-card-foreground"
            >
              {card.fallback_models.length > 0
                ? card.fallback_models.join(', ')
                : t('ui.agentCard.none')}
            </span>
          </div>

          {sysPreview.length > 0 ? (
            <div className="border-t border-border/70 pt-1.5">
              <div className="text-muted-foreground">{t('ui.agentCard.systemPrompt')}</div>
              <p
                data-testid={`${rootTestId}-system-prompt`}
                className="mt-0.5 line-clamp-2 font-mono text-3xs text-card-foreground"
              >
                {sysPreview}
              </p>
            </div>
          ) : null}

          {mainPreview.length > 0 ? (
            <div className="border-t border-border/70 pt-1.5">
              <div className="text-muted-foreground">{t('ui.agentCard.mainPrompt')}</div>
              <p
                data-testid={`${rootTestId}-main-prompt`}
                className="mt-0.5 line-clamp-2 font-mono text-3xs text-card-foreground"
              >
                {mainPreview}
              </p>
            </div>
          ) : null}
        </div>
      )}
    </div>
  );
}
