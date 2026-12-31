import type { ReactElement, ReactNode } from 'react';
import type {
  AgentLevelTier,
  AgentPerformanceCardPayload,
  AgentProfile,
  AgentRuntimeConfig,
  HarnessOverview,
} from '@prometheon/contracts';
import {
  Badge,
  Button,
  Icon,
  RelativeTime,
  exportAgentPerformanceCardPicture,
  formatNumber,
  formatCurrency,
  joinClassNames,
  part,
  useI18n,
} from '@prometheon/ui';
import { findHarnessOverview } from '../agentHelpers';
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

export interface AgentCardBackProps {
  readonly agent: AgentProfile;
  readonly harnesses: readonly HarnessOverview[];
  /** Its runs and level, when the daemon served them: recent use, the level scale and the picture. */
  readonly performanceCard: AgentPerformanceCardPayload | null;
}

/** The version a CLI printed, without its name (`agy 1.2.0` reads `1.2.0`), as the Host CLIs line says it. */
function versionNumber(printed: string): string {
  const words = printed.trim().split(/\s+/);
  const last = words[words.length - 1];
  return words.length > 1 && last !== undefined && /\d/.test(last) ? last : printed.trim();
}

/** One fact of the back: its word and its value, on one line. */
function BackFact(props: { readonly label: string; readonly children: ReactNode; readonly title?: string | undefined; readonly testId?: string | undefined }): ReactElement {
  return (
    <div className="flex min-w-0 items-baseline justify-between gap-2">
      <span className="shrink-0 text-muted-foreground">{props.label}</span>
      <span data-testid={props.testId} title={props.title} className="min-w-0 truncate text-right font-mono text-card-foreground">{props.children}</span>
    </div>
  );
}

/**
 * The back of an agent card in the Library (UIFIX-FLIPED, decision 8): how it runs, which the flat
 * front no longer says. Its CLI with the version found and the class behind it, its model, tools
 * and context, the CLI's own commands, its prompts, its recent use and level scale, and the
 * picture export. One level inside the card: parts parted by space, not rules (DESIGN.md §2.2).
 */
export function AgentCardBack(props: AgentCardBackProps): ReactElement {
  const { agent, harnesses, performanceCard } = props;
  const { locale, t } = useI18n();
  const uiMeta = agent.ui_meta ?? null;
  const cli = agent.runtime.runtime_kind === 'cli_harness' ? agent.runtime : null;
  const overview = cli === null ? undefined : findHarnessOverview(harnesses, cli.provider);
  const systemPromptPreview = cli !== null ? cli.system_prompt.trim() : '';
  const mainPromptPreview = agent.runtime.runtime_kind === 'cli_harness'
    ? agent.runtime.main_prompt.trim()
    : agent.runtime.source_path;
  const harnessClass = overview?.descriptor.harness_class ?? uiMeta?.harness_class ?? null;
  const cliText = cli === null
    ? null
    : overview === undefined
      ? cli.provider
      : overview.detection.installed
        ? [overview.descriptor.display_name, versionNumber(overview.detection.version ?? '')].filter((word) => word.trim().length > 0).join(' ')
        : `${overview.descriptor.display_name} · ${t('agentCard.notInstalled')}`;
  const modelText = cli === null
    ? null
    : [cli.model.trim().length > 0 ? cli.model : t('modelControl.cliDefault'), cli.effort ?? ''].filter((word) => word.trim().length > 0).join(' · ');
  const items = cli?.tools.library_item_ids.length ?? 0;
  const commands = overview?.descriptor.commands ?? [];
  const fallbacks = performanceCard?.fallback_models ?? uiMeta?.fallback_models ?? [];
  const level = performanceCard?.level_info ?? null;
  const record = performanceCard?.record ?? null;
  const cost = record?.threshold_met === true ? (record.median_cost_usd ?? null) : null;

  return (
    <div
      data-testid={`agent-card-back-${agent.id}`}
      aria-label={t('agentCard.back.label', { name: agent.name })}
      className="space-y-3 text-xs"
    >
      <div className="flex min-w-0 items-baseline gap-1.5">
        <span className="min-w-0 truncate text-sm font-semibold tracking-tight text-card-foreground">{agent.name}</span>
        <span className="shrink-0 text-2xs text-muted-foreground">{t('agentCard.back.howItRuns')}</span>
      </div>

      <div data-testid={`agent-card-settings-${agent.id}`} className="space-y-1 text-2xs">
        {cliText !== null ? (
          <BackFact label={t('agentCard.back.cli')} title={overview?.detection.resolved_path ?? undefined} testId={`agent-card-back-cli-${agent.id}`}>{cliText}</BackFact>
        ) : null}
        {harnessClass !== null && harnessClass.length > 0 ? (
          <BackFact label={t('agentCard.back.class')} testId={`agent-card-back-class-${agent.id}`}>{harnessClass}</BackFact>
        ) : null}
        {modelText !== null ? (
          <BackFact label={t('agentCard.back.model')} testId={`agent-card-back-model-${agent.id}`}>{modelText}</BackFact>
        ) : null}
        <BackFact label={t('agentCard.fallbackModels')} title={fallbacks.join(', ')}>
          {fallbacks.length > 0 ? fallbacks.join(', ') : t('agentCard.none')}
        </BackFact>
        <BackFact label={t('agentCard.tools')}>
          {[formatToolsSummary(agent.runtime, t), ...(items > 0 ? [t(items === 1 ? 'agentCard.back.items.one' : 'agentCard.back.items.other', { count: items })] : [])].join(' · ')}
        </BackFact>
        <BackFact label={t('agentCard.context')}>{uiMeta?.context_mode ?? 'fresh'}</BackFact>
      </div>

      {commands.length > 0 ? (
        <div className="space-y-1 text-2xs">
          <div className="text-muted-foreground">{t('agentCard.back.commands')}</div>
          <ul data-testid={`agent-card-back-commands-${agent.id}`} className="flex flex-wrap gap-1">
            {commands.map((command) => (
              <li
                {...part('chip', { tone: 'neutral' })}
                key={command.command}
                title={`${command.label}: ${command.description}`}
                className="rounded-sm bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground"
              >
                {command.command}
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      <div className="space-y-1.5">
        <div>
          <div className="text-2xs font-medium text-muted-foreground">
            {t('promptSources.systemPrompt')}
          </div>
          <p
            {...part('code')}
            data-testid={`agent-card-system-prompt-${agent.id}`}
            className="mt-0.5 line-clamp-3 rounded-sm bg-muted/60 px-2 py-1 font-mono text-2xs text-card-foreground"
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
            className="mt-0.5 line-clamp-3 rounded-sm bg-muted/60 px-2 py-1 font-mono text-2xs text-card-foreground"
          >
            {mainPromptPreview.length > 0 ? mainPromptPreview : t('agentCard.none')}
          </p>
        </div>
      </div>

      <div data-testid={`agent-card-back-recent-${agent.id}`} className="space-y-1 text-2xs">
        <div className="flex items-center justify-between gap-2">
          <span className="font-medium text-card-foreground">{t('agentCard.back.recentUse')}</span>
          <span className="tabular-nums text-muted-foreground">
            {t('agentCard.back.changed')} <RelativeTime utcMs={agent.updated_at_utc_ms} />
          </span>
        </div>
        {level !== null && record !== null ? (
          <p className="tabular-nums text-muted-foreground">
            {[
              t(record.total_real_runs === 1 ? 'agentCard.back.runs.one' : 'agentCard.back.runs.other', { count: formatNumber(record.total_real_runs, locale) }),
              t('agentCard.levelTier', { level: formatNumber(level.level, locale), title: level.title }),
              ...(cost !== null ? [t('agentCard.back.cost', { cost: formatCurrency(cost.value, locale) })] : []),
            ].join(' · ')}
          </p>
        ) : (
          <p className="text-muted-foreground">{t('agentCard.back.noRuns')}</p>
        )}
        {level !== null ? (
          <ul data-testid={`agent-card-scale-tiers-${agent.id}`} className="space-y-0.5">
            {level.scale_tiers.map((tier) => {
              const isActive = tier.level === level.level;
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
        ) : null}
      </div>

      {performanceCard !== null ? (
        <div className="flex items-center gap-1.5">
          <Button
            variant="secondary"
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
      ) : null}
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
      {/* Plain lines on the card itself: no box in the card, no rule between them (DESIGN.md §2.2). */}
      <div className="space-y-1 text-2xs">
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
          className="flex flex-wrap items-center gap-x-3 gap-y-1"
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
              tone="neutral"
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
