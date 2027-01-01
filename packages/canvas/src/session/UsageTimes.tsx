import type { ReactElement, ReactNode } from 'react';
import type { AgentTime, StepTime, TimeFigures } from '@prometheon/contracts';
import { averageStepMs, timesAt, timesGrow } from '@prometheon/domain';
import {
  SectionHeading, StatTile, Tooltip, TooltipContent, TooltipTrigger, formatNumber, part, translate, useI18n,
} from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { useLiveClock } from './useLiveClock';

/** The words of a work time and the numbers that go in them. */
function workTimeWords(ms: number, locale: Locale): { readonly key: 'usage.time.s' | 'usage.time.min' | 'usage.time.h'; readonly values: Readonly<Record<string, string>> } {
  const seconds = Math.max(0, ms) / 1_000;
  if (seconds < 59.5) return { key: 'usage.time.s', values: { n: formatNumber(Math.round(seconds), locale) } };
  const minutes = Math.round(seconds / 6) / 10;
  if (minutes < 60) return { key: 'usage.time.min', values: { n: formatNumber(minutes, locale, { maximumFractionDigits: 1 }) } };
  const whole = Math.round(seconds / 60);
  return { key: 'usage.time.h', values: { h: formatNumber(Math.floor(whole / 60), locale), m: formatNumber(whole % 60, locale) } };
}

/** A span of work time: "45 s", "8.4 min", "1 h 20 min". Under an hour it moves every six seconds. */
export function formatWorkTime(ms: number, locale: Locale): string {
  const words = workTimeWords(ms, locale);
  return translate(locale, words.key, words.values);
}

/**
 * A work time as a tile's value: its numbers at the tile's size, its units at half of it, in the
 * order the language puts them, so it reads as `formatWorkTime`. It wraps at its spaces rather
 * than be cut.
 */
function WorkTimeValue(props: { readonly ms: number; readonly locale: Locale }): ReactElement {
  const words = workTimeWords(props.ms, props.locale);
  const names = Object.keys(words.values);
  const marked = translate(props.locale, words.key, Object.fromEntries(names.map((name, i) => [name, `\u0000${i}\u0000`])));
  return (
    <span className="block whitespace-normal">
      {marked.split('\u0000').map((piece, i) => {
        if (i % 2 === 1) return <span key={i}>{words.values[names[Number(piece)] ?? ''] ?? ''}</span>;
        return piece === '' ? null : <span key={i} className="text-[0.5em] font-normal text-muted-foreground">{piece}</span>;
      })}
    </span>
  );
}

/** The figures as they stand now, ticking each second while they still grow. */
export function useTimesNow(figures: TimeFigures | null | undefined): TimeFigures | null {
  const live = figures != null && timesGrow(figures);
  const now = useLiveClock(live);
  return figures == null ? null : timesAt(figures, now);
}

/**
 * The theme's display sizes, kept as they are (on the trigger) and then held to the tile's width
 * (inside it): a theme that draws a tile's numerals large keeps "1 h 20 min" whole in a row of
 * five, as the Home hero does with its own line.
 */
const KEEP_DISPLAY_SIZES = '[--time-display-1:var(--text-display-1)] [--time-display-2:var(--text-display-2)] [--time-display-3:var(--text-display-3)]';
const FIT_DISPLAY_SIZES = '@container [--text-display-1:min(var(--time-display-1),18cqi)] [--text-display-2:min(var(--time-display-2),18cqi)] [--text-display-3:min(var(--time-display-3),18cqi)]';

/** A tile explained in one line on hover or focus. */
function TipTile(props: {
  readonly tip: string;
  readonly label: string;
  readonly value: ReactNode;
  readonly hint?: string | undefined;
  readonly valueTestId?: string | undefined;
  readonly testId: string;
}): ReactElement {
  return (
    <Tooltip>
      <TooltipTrigger className={`w-full ${KEEP_DISPLAY_SIZES}`}>
        <div tabIndex={0} data-testid={props.testId} className={`${FIT_DISPLAY_SIZES} w-full min-w-0 rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40`}>
          <StatTile label={props.label} value={props.value} hint={props.hint} valueTestId={props.valueTestId} className="h-full" />
          <span className="sr-only">{props.tip}</span>
        </div>
      </TooltipTrigger>
      <TooltipContent side="bottom">{props.tip}</TooltipContent>
    </Tooltip>
  );
}

/** A quiet list of names and times, the running ones marked; not drawn when empty. */
function TimeList(props: {
  readonly title: string;
  readonly testId: string;
  readonly rows: readonly { readonly key: string; readonly name: ReactNode; readonly ms: number; readonly running: boolean }[];
}): ReactElement | null {
  const { locale, t } = useI18n();
  if (props.rows.length === 0) return null;
  return (
    <section className="min-w-0 space-y-1" data-testid={props.testId}>
      <SectionHeading title={props.title} count={props.rows.length} />
      <ol className="text-xs">
        {props.rows.map((row) => (
          <li key={row.key} data-testid={`${props.testId}-${row.key}`} className="flex items-center gap-2 border-t border-border px-3 py-2 first:border-t-0">
            <span className="min-w-0 flex-1 truncate font-medium text-foreground">{row.name}</span>
            {row.running ? (
              <span className="inline-flex items-center gap-1.5 text-2xs text-muted-foreground">
                <span aria-hidden="true" className="size-2 rounded-full bg-status-running motion-safe:animate-pulse" />
                {t('usage.time.running')}
              </span>
            ) : null}
            <span className="tabular-nums text-foreground">{formatWorkTime(row.ms, locale)}</span>
          </li>
        ))}
      </ol>
    </section>
  );
}

/** Whether a session's times say something: the daemon's once anything started, else a wall time of its own. */
export function timesToDraw(figures: TimeFigures | null | undefined, fallbackWallMs: number): boolean {
  return figures != null && (figures.wall_ms != null || figures.agent_ms > 0) ? true : fallbackWallMs > 0;
}

export interface SessionTimesProps {
  /** The daemon's figures; `null` before they are read or from an older daemon. */
  readonly figures: TimeFigures | null | undefined;
  /** The wall time the session itself tells, drawn alone when the daemon's figures are missing. */
  readonly fallbackWallMs: number;
  /** An agent's name, from its id and the daemon's label. */
  readonly agentName: (agent: AgentTime) => string;
}

/**
 * A session's times: the wall time, the worked time, every agent's time added up, the agent that
 * worked the longest and the average turn, each explained in one line, then the agents ranked and
 * the turns in order. It ticks while the session runs.
 */
export function SessionTimes(props: SessionTimesProps): ReactElement | null {
  const { locale, t } = useI18n();
  const times = useTimesNow(props.figures);
  const started = times !== null && (times.wall_ms != null || times.agent_ms > 0);
  if (!started) {
    if (props.fallbackWallMs <= 0) return null;
    return (
      <section className="space-y-3" data-testid="usage-times">
        <SectionHeading title={t('usage.time')} />
        <div className="grid grid-cols-2 gap-3 md:grid-cols-5">
          <TipTile testId="usage-time-wall" tip={t('usage.time.wallTip')} label={t('usage.wallTime')} value={<WorkTimeValue ms={props.fallbackWallMs} locale={locale} />} valueTestId="usage-total-time" />
        </div>
      </section>
    );
  }
  const top = times.agents[0];
  const runs = times.agents.reduce((n, a) => n + a.runs, 0);
  const average = averageStepMs(times.steps);
  const wall = times.wall_ms;
  const share = wall != null && wall > 0 ? Math.min(100, Math.round((times.worked_ms / wall) * 100)) : null;
  return (
    <section className="space-y-4" data-testid="usage-times">
      <SectionHeading title={t('usage.time')} />
      <div className="grid grid-cols-2 gap-3 md:grid-cols-5">
        {wall != null ? (
          <TipTile testId="usage-time-wall" tip={t('usage.time.wallTip')} label={t('usage.wallTime')} value={<WorkTimeValue ms={wall} locale={locale} />} valueTestId="usage-total-time" />
        ) : null}
        <TipTile
          testId="usage-time-worked" tip={t('usage.time.workedTip')} label={t('usage.time.worked')} value={<WorkTimeValue ms={times.worked_ms} locale={locale} />}
          hint={share === null ? undefined : t('usage.time.workedHint', { pct: formatNumber(share, locale) })} valueTestId="usage-worked-time"
        />
        <TipTile
          testId="usage-time-agents" tip={t('usage.time.agentsTip')} label={t('usage.time.agents')} value={<WorkTimeValue ms={times.agent_ms} locale={locale} />}
          hint={t(runs === 1 ? 'usage.time.runs.one' : 'usage.time.runs.other', { n: formatNumber(runs, locale) })} valueTestId="usage-agent-time"
        />
        {top !== undefined ? (
          <TipTile
            testId="usage-time-single" tip={t('usage.time.singleTip')} label={t('usage.time.single')} value={<WorkTimeValue ms={top.ms} locale={locale} />}
            hint={props.agentName(top)} valueTestId="usage-single-agent-time"
          />
        ) : null}
        {average !== null ? (
          <TipTile
            testId="usage-time-turn" tip={t('usage.time.turnTip')} label={t('usage.time.turn')} value={<WorkTimeValue ms={average} locale={locale} />}
            hint={t(times.steps.length === 1 ? 'usage.time.turnHint.one' : 'usage.time.turnHint.other', { n: formatNumber(times.steps.length, locale) })}
            valueTestId="usage-turn-time"
          />
        ) : null}
      </div>
      <div className="grid gap-6 md:grid-cols-2">
        <TimeList
          title={t('usage.time.byAgent')} testId="usage-time-by-agent"
          rows={times.agents.map((a) => ({ key: a.agent_id, name: props.agentName(a), ms: a.ms, running: a.running > 0 }))}
        />
        <TimeList
          title={t('usage.time.byTurn')} testId="usage-time-by-turn"
          rows={times.steps.map((s: StepTime) => ({ key: s.key, name: s.label, ms: s.ms, running: s.running }))}
        />
      </div>
    </section>
  );
}

const TOP_AGENTS = 5;

/**
 * The Dashboard's times across sessions: the worked time, every agent's time added up and the
 * agent that worked the longest, in one quiet row, then the agents that worked the most.
 */
export function DashboardTimes(props: { readonly figures: TimeFigures | null | undefined }): ReactElement | null {
  const { locale, t } = useI18n();
  const times = props.figures;
  if (times == null || times.agent_ms <= 0) return null;
  const top = times.agents[0];
  const name = (a: AgentTime): string => a.label ?? a.agent_id;
  const items: readonly { readonly key: string; readonly label: string; readonly tip: string; readonly value: string }[] = [
    { key: 'worked', label: t('usage.time.worked'), tip: t('usage.time.workedTip'), value: formatWorkTime(times.worked_ms, locale) },
    { key: 'agents', label: t('usage.time.agents'), tip: t('usage.time.agentsTip'), value: formatWorkTime(times.agent_ms, locale) },
    ...(top === undefined ? [] : [{ key: 'single', label: t('usage.time.single'), tip: t('usage.time.singleTip'), value: `${name(top)} · ${formatWorkTime(top.ms, locale)}` }]),
  ];
  const listed = times.agents.slice(0, TOP_AGENTS);
  return (
    <section {...part('card')} aria-label={t('usage.time')} data-testid="dashboard-times" className="space-y-3 rounded-lg border border-border bg-card p-4">
      <h3 className="text-sm font-medium text-foreground">{t('usage.time')}</h3>
      <div className="flex flex-wrap items-start gap-x-10 gap-y-4">
        <ul className="flex flex-wrap gap-x-8 gap-y-2">
          {items.map((item) => (
            <li key={item.key}>
              <Tooltip>
                <TooltipTrigger>
                  <span tabIndex={0} data-testid={`dashboard-time-${item.key}`} className="flex flex-col rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40">
                    <span className="text-xs text-muted-foreground">{item.label}</span>
                    <span className="text-sm font-medium tabular-nums text-foreground">{item.value}</span>
                    <span className="sr-only">{item.tip}</span>
                  </span>
                </TooltipTrigger>
                <TooltipContent side="bottom">{item.tip}</TooltipContent>
              </Tooltip>
            </li>
          ))}
        </ul>
        {listed.length > 1 ? (
          <ol aria-label={t('usage.time.byAgent')} data-testid="dashboard-time-by-agent" className="w-full max-w-72 space-y-0.5 text-xs">
            {listed.map((a) => (
              <li key={a.agent_id} className="flex items-center gap-3">
                <span className="min-w-0 flex-1 truncate text-muted-foreground">{name(a)}</span>
                <span className="tabular-nums text-foreground">{formatWorkTime(a.ms, locale)}</span>
              </li>
            ))}
          </ol>
        ) : null}
      </div>
    </section>
  );
}
