import type { ReactElement, ReactNode } from 'react';
import type { AgentTime, StepState, TimeFigures } from '@prometheon/contracts';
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

/**
 * The figures as they stand now, ticking each second while they still grow: counted on from
 * `readAtMs`, the moment the answer came on this screen's clock.
 */
export function useTimesNow(figures: TimeFigures | null | undefined, readAtMs: number): TimeFigures | null {
  const live = figures != null && timesGrow(figures);
  const now = useLiveClock(live);
  return figures == null ? null : timesAt(figures, now - readAtMs);
}

/** How a figure that grows is marked beside it: an agent at work, a turn going on, waiting or paused. */
export type TimeMark = 'running' | 'waiting' | 'paused';

/** The mark of a step's state; none once done. */
export function stepMark(state: StepState): TimeMark | null {
  switch (state) {
    case 'Running': return 'running';
    case 'WaitingForYou': return 'waiting';
    case 'Paused': return 'paused';
    case 'Done': return null;
    default: return state satisfies never;
  }
}

/** A quiet mark beside a time: a pulsing dot while an agent runs, words for waiting or paused. */
export function TimeMarkText(props: { readonly mark: TimeMark }): ReactElement {
  const { t } = useI18n();
  const words = { running: t('usage.time.running'), waiting: t('usage.time.waiting'), paused: t('usage.time.paused') }[props.mark];
  return (
    <span data-testid="usage-time-mark" className="mr-2 inline-flex items-center gap-1.5 text-2xs text-muted-foreground">
      {props.mark === 'running' ? <span aria-hidden="true" className="size-2 rounded-full bg-status-running motion-safe:animate-pulse" /> : null}
      {words}
    </span>
  );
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

/** Whether a session's times say something: the daemon's once anything started, else a wall time of its own. */
export function timesToDraw(figures: TimeFigures | null | undefined, fallbackWallMs: number): boolean {
  return figures != null && (figures.wall_ms != null || figures.agent_ms > 0) ? true : fallbackWallMs > 0;
}

export interface SessionTimesProps {
  /** The daemon's figures as they stand now (`useTimesNow`); `null` before they are read or from an older daemon. */
  readonly times: TimeFigures | null;
  /** The wall time the session itself tells, drawn alone when the daemon's figures are missing. */
  readonly fallbackWallMs: number;
  /** An agent's name, from its id and the daemon's label. */
  readonly agentName: (agent: AgentTime) => string;
}

/**
 * A session's times in one row: the wall time, the worked time, every agent's time added up,
 * the agent that worked the longest and the average turn, each explained in one line. Each
 * agent's time is in the Agents table, each turn's in the Turns table.
 */
export function SessionTimes(props: SessionTimesProps): ReactElement | null {
  const { locale, t } = useI18n();
  const { times } = props;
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
  const average = averageStepMs(times.steps);
  const wall = times.wall_ms;
  const share = wall != null && wall > 0 ? Math.min(100, Math.round((times.worked_ms / wall) * 100)) : null;
  const turns = times.steps.length;
  const turnHint = times.steps_round == null
    ? t(turns === 1 ? 'usage.time.turnHint.one' : 'usage.time.turnHint.other', { n: formatNumber(turns, locale) })
    : t(turns === 1 ? 'usage.time.turnHint.round.one' : 'usage.time.turnHint.round.other', { n: formatNumber(turns, locale) });
  return (
    <section className="space-y-3" data-testid="usage-times">
      <SectionHeading title={t('usage.time')} />
      <div className="grid grid-cols-2 gap-3 md:grid-cols-5">
        {wall != null ? (
          <TipTile testId="usage-time-wall" tip={t('usage.time.wallTip')} label={t('usage.wallTime')} value={<WorkTimeValue ms={wall} locale={locale} />} valueTestId="usage-total-time" />
        ) : null}
        <TipTile
          testId="usage-time-worked" tip={t('usage.time.workedTipInside')} label={t('usage.time.worked')} value={<WorkTimeValue ms={times.worked_ms} locale={locale} />}
          hint={share === null ? undefined : t('usage.time.workedHint', { pct: formatNumber(share, locale) })} valueTestId="usage-worked-time"
        />
        <TipTile
          testId="usage-time-agents" tip={t('usage.time.agentsTipInside')} label={t('usage.time.agents')} value={<WorkTimeValue ms={times.agent_ms} locale={locale} />}
          hint={t(times.runs === 1 ? 'usage.time.runs.one' : 'usage.time.runs.other', { n: formatNumber(times.runs, locale) })} valueTestId="usage-agent-time"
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
            hint={turnHint} valueTestId="usage-turn-time"
          />
        ) : null}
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
    ...(top === undefined ? [] : [{ key: 'single', label: t('usage.time.single'), tip: t('usage.time.singleTipAcross'), value: `${name(top)} · ${formatWorkTime(top.ms, locale)}` }]),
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
