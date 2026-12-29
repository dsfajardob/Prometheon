import type { ReactElement } from 'react';
import type {
  AgentLevelTier,
  AgentPerformanceCardPayload,
  AgentProfile,
  AgentRuntimeConfig,
} from '@prometheon/contracts';
import {
  Badge,
  Button,
  Icon,
  exportAgentPerformanceCardPicture,
  formatNumber,
  joinClassNames,
  part,
  useI18n,
} from '@prometheon/ui';
import type { Locale, UseI18nResult } from '@prometheon/ui';

function formatCardPlanHealth(
  card: AgentPerformanceCardPayload,
  t: UseI18nResult['t'],
  locale: Locale,
): string {
  if (
    !card.plan_health.reported ||
    card.plan_health.remaining_percent === undefined ||
    card.plan_health.remaining_percent === null
  ) {
    return t('agentCard.notReported');
  }
  const pct = t('agentCard.percentLeft', {
    pct: formatNumber(Math.round(card.plan_health.remaining_percent), locale),
  });
  const win = card.plan_health.window_label?.trim();
  return win !== undefined && win.length > 0 ? `${win} · ${pct}` : pct;
}

function formatLevelTierRange(tier: AgentLevelTier): string {
  if (tier.max_runs !== undefined && tier.max_runs !== null) {
    return `${String(tier.min_runs)}–${String(tier.max_runs)}`;
  }
  return `${String(tier.min_runs)}+`;
}

function formatToolsSummary(runtime: AgentRuntimeConfig, t: UseI18nResult['t']): string {
  if (runtime.runtime_kind !== 'cli_harness') {
    return runtime.recognized_framework?.trim() || t('agentCard.customProgram');
  }
  const active: string[] = [];
  if (runtime.tools.read) active.push(t('agentCard.tool.read'));
  if (runtime.tools.edit) active.push(t('agentCard.tool.edit'));
  if (runtime.tools.shell) active.push(t('agentCard.tool.shell'));
  if (runtime.tools.web) active.push(t('agentCard.tool.web'));
  return active.length > 0 ? active.join(', ') : t('agentCard.tool.none');
}

export interface AgentPerformanceBackProps {
  readonly agent: AgentProfile;
  readonly performanceCard: AgentPerformanceCardPayload;
}

export function AgentPerformanceBack(props: AgentPerformanceBackProps): ReactElement {
  const { agent, performanceCard } = props;
  const { locale, t } = useI18n();
  const uiMeta = agent.ui_meta ?? null;
  const systemPromptPreview =
    agent.runtime.runtime_kind === 'cli_harness' ? agent.runtime.system_prompt.trim() : '';
  const mainPromptPreview =
    agent.runtime.runtime_kind === 'cli_harness'
      ? agent.runtime.main_prompt.trim()
      : agent.runtime.source_path;

  return (
    <div
      {...part('well')}
      data-testid={`agent-card-back-${agent.id}`}
      className="space-y-2.5 rounded-md border border-border bg-muted/45 p-2.5 text-xs"
    >
      <div className="space-y-1.5">
        <div>
          <div className="text-2xs font-medium text-muted-foreground">
            {t('promptSources.systemPrompt')}
          </div>
          <p
            {...part('code')}
            data-testid={`agent-card-system-prompt-${agent.id}`}
            className="mt-0.5 line-clamp-3 rounded-sm bg-card/70 px-2 py-1 font-mono text-2xs text-card-foreground"
          >
            {systemPromptPreview.length > 0 ? systemPromptPreview : t('agentCard.none')}
          </p>
        </div>
        <div>
          <div className="text-2xs font-medium text-muted-foreground">
            {t('promptSources.mainPrompt')}
          </div>
          <p
            {...part('code')}
            data-testid={`agent-card-main-prompt-${agent.id}`}
            className="mt-0.5 line-clamp-3 rounded-sm bg-card/70 px-2 py-1 font-mono text-2xs text-card-foreground"
          >
            {mainPromptPreview.length > 0 ? mainPromptPreview : t('agentCard.none')}
          </p>
        </div>
      </div>

      <div
        data-testid={`agent-card-settings-${agent.id}`}
        className="space-y-1 border-t border-border/70 pt-2 text-2xs"
      >
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t('agentCard.tools')}</span>
          <span className="font-mono text-card-foreground">
            {formatToolsSummary(agent.runtime, t)}
          </span>
        </div>
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t('agentCard.context')}</span>
          <span className="font-mono text-card-foreground">
            {uiMeta?.context_mode ?? 'fresh'}
          </span>
        </div>
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t('agentCard.fallbackModels')}</span>
          <span className="truncate font-mono text-card-foreground">
            {performanceCard.fallback_models.length > 0
              ? performanceCard.fallback_models.join(', ')
              : t('agentCard.none')}
          </span>
        </div>
      </div>

      <div className="space-y-1 border-t border-border/70 pt-2 text-2xs">
        <div className="flex items-center justify-between gap-2">
          <span className="font-medium text-card-foreground">
            {t('agentCard.levelScale')}
          </span>
          <span className="tabular-nums text-muted-foreground">
            {`${String(performanceCard.level_info.completed_real_runs)} real runs`}
          </span>
        </div>
        <ul data-testid={`agent-card-scale-tiers-${agent.id}`} className="space-y-0.5">
          {performanceCard.level_info.scale_tiers.map((tier) => {
            const isActive = tier.level === performanceCard.level_info.level;
            return (
              <li
                key={tier.level}
                className={joinClassNames(
                  'flex items-center justify-between rounded-sm px-1.5 py-0.5 tabular-nums',
                  isActive ? 'bg-primary/12 font-medium text-foreground' : 'text-muted-foreground',
                )}
              >
                <span>
                  {t('agentCard.levelTier', {
                    level: formatNumber(tier.level, locale),
                    title: tier.title,
                  })}
                </span>
                <span className="font-mono">{formatLevelTierRange(tier)}</span>
              </li>
            );
          })}
        </ul>
      </div>

      <div className="flex items-center justify-end gap-1.5 border-t border-border/70 pt-2">
        <Button
          variant="outline"
          size="xs"
          testId={`agent-card-export-picture-${agent.id}`}
          onClick={(): void => {
            void exportAgentPerformanceCardPicture(performanceCard, {
              format: 'svg',
              systemPromptPreview,
              mainPromptPreview,
            });
          }}
        >
          <Icon name="download" className="h-3 w-3 shrink-0" aria-hidden="true" />
          <span>{t('agentCard.saveAsPicture')}</span>
        </Button>
        <Button
          variant="ghost"
          size="xs"
          testId={`agent-card-export-png-${agent.id}`}
          onClick={(): void => {
            void exportAgentPerformanceCardPicture(performanceCard, {
              format: 'png',
              systemPromptPreview,
              mainPromptPreview,
            });
          }}
        >
          <span>PNG</span>
        </Button>
      </div>
    </div>
  );
}

export interface AgentPerformanceFrontProps {
  readonly agentId: string;
  readonly performanceCard: AgentPerformanceCardPayload;
}

export function AgentPerformanceFront(props: AgentPerformanceFrontProps): ReactElement {
  const { agentId, performanceCard } = props;
  const { locale, t } = useI18n();
  const { record } = performanceCard;

  return (
    <div data-testid={`agent-card-performance-${agentId}`} className="space-y-2">
      <div
        {...part('well')}
        className="space-y-1.5 rounded-md border border-border bg-muted/45 px-2.5 py-2 text-2xs"
      >
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t('agentCard.planHealth')}</span>
          <span
            data-testid={`agent-card-plan-health-${agentId}`}
            className="font-medium tabular-nums text-card-foreground"
          >
            {formatCardPlanHealth(performanceCard, t, locale)}
          </span>
        </div>
        <div
          data-testid={`agent-card-metrics-${agentId}`}
          className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-border/70 pt-1.5"
        >
          {record.threshold_met ? (
            <>
              {record.success_rate_pct !== undefined && record.success_rate_pct !== null ? (
                <span className="font-medium tabular-nums text-card-foreground">
                  {t('agentCard.success', {
                    pct: formatNumber(Math.round(record.success_rate_pct.value), locale),
                    n: formatNumber(record.success_rate_pct.sample_count, locale),
                  })}
                </span>
              ) : null}
              {record.median_duration_ms !== undefined && record.median_duration_ms !== null ? (
                <span className="tabular-nums text-muted-foreground">
                  {`${formatNumber(record.median_duration_ms.value / 1000, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}s (n=${formatNumber(record.median_duration_ms.sample_count, locale)})`}
                </span>
              ) : null}
              {record.median_total_tokens !== undefined && record.median_total_tokens !== null ? (
                <span className="tabular-nums text-muted-foreground">
                  {`${formatNumber(Math.round(record.median_total_tokens.value), locale)} tok (n=${formatNumber(record.median_total_tokens.sample_count, locale)})`}
                </span>
              ) : null}
            </>
          ) : (
            <span className="tabular-nums text-muted-foreground">
              {`${String(record.total_real_runs)}/${String(record.min_runs_threshold)} runs to unlock stats`}
            </span>
          )}
        </div>
      </div>

      {performanceCard.moves.length > 0 ? (
        <div
          data-testid={`agent-card-moves-${agentId}`}
          className="flex flex-wrap items-center gap-1"
        >
          {performanceCard.moves.slice(0, 5).map((move) => (
            <Badge
              key={move.id}
              variant="outline"
              testId={`agent-card-move-${agentId}-${move.id}`}
            >
              {move.label}
            </Badge>
          ))}
        </div>
      ) : null}

      {performanceCard.fallback_models.length > 0 ? (
        <div
          data-testid={`agent-card-fallbacks-${agentId}`}
          className="flex flex-wrap items-center gap-1"
        >
          <span className="text-2xs text-muted-foreground">Fallbacks</span>
          {performanceCard.fallback_models.map((fallbackModel) => (
            <Badge
              key={fallbackModel}
              tone="neutral"
              testId={`agent-card-fallback-${agentId}-${fallbackModel}`}
            >
              {fallbackModel}
            </Badge>
          ))}
        </div>
      ) : null}
    </div>
  );
}
