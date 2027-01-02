import { useContext } from 'react';
import type { ReactElement } from 'react';
import type { HomeStripResponse, RecentConsumptionSummary, UsageTotals } from '@prometheon/contracts';
import { moneyFigureParts, moneyShownParts, tokensShownParts } from '@prometheon/domain';
import type { Last30DaysOverview, Spec002ApiClient } from '@prometheon/domain';
import { SectionHeading, formatNumber, translate, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey, MessageParams } from '@prometheon/ui';
import { DashboardClientContext, OpenDashboardButton, useRecentConsumption } from '../dashboard/dashboardLinks';
import { figureText, moneyFiguresIn, moneyShownIn } from '../dashboard/consumptionWords';
import { UNKNOWN_FIGURE, countFigure, figureOfParts, figuresToDraw, moneyFigure, ratioFigure } from '../figureSignal';
import type { Figure } from '../figureSignal';
import { useHomeStrip } from './HomeStrip';
import { formatCompactTokens } from './homeFormat';

/** One figure of the last 30 days: what it is called, what it says and its words. */
export interface Last30Figure {
  readonly key: string;
  readonly label: string;
  readonly figure: Figure;
  readonly text: string;
  readonly testId?: string | undefined;
}

/** The figures of the last 30 days in their fixed order, and the notes on what the money leaves out. */
export interface Last30Figures {
  readonly figures: readonly Last30Figure[];
  readonly moneyNotes: readonly string[];
}

/**
 * Home's last 30 days as the daemon reads them: its runs (`/api/dashboard/recent`), then the sessions
 * that finished (the strip). The strip's numbers count finished sessions only, so with none finished
 * they are not measured (a card done in a running session is not "0 cards done").
 */
export function daemonLast30Figures(recent: RecentConsumptionSummary, strip: HomeStripResponse | null, locale: Locale): Last30Figures {
  const say = (key: MessageKey, params?: MessageParams): string => translate(locale, key, params);
  const n = (value: number): string => formatNumber(value, locale);
  const finished = strip !== null && strip.sessions > 0 ? strip : null;
  const minutes = finished === null ? 0 : Math.round(finished.duration_ms / 60_000);
  const tokens = tokensShownParts(recent.tokens, recent.runs, recent.tokens_not_reported);
  const money = moneyFigureParts(recent.money, recent.runs);
  const moneyWords = moneyFiguresIn(recent.money, recent.runs, locale);
  return {
    figures: [
      { key: 'sessions', label: say('dashboard.col.sessions'), figure: countFigure(recent.sessions), text: n(recent.sessions), testId: 'recent-sessions' },
      { key: 'runs', label: say('dashboard.col.runs'), figure: countFigure(recent.runs), text: n(recent.runs), testId: 'recent-runs' },
      {
        key: 'succeeded', label: say('home.last30.succeeded'), testId: 'home-strip-sessions',
        figure: finished === null ? UNKNOWN_FIGURE : ratioFigure(finished.succeeded, finished.sessions),
        text: finished === null ? '' : say('usage.of', { n: n(finished.succeeded), total: n(finished.sessions) }),
      },
      {
        key: 'cards', label: say('home.cardsDone'), testId: 'home-strip-cards',
        figure: finished === null ? UNKNOWN_FIGURE : countFigure(finished.cards_done), text: finished === null ? '' : n(finished.cards_done),
      },
      {
        key: 'tokens', label: say('home.tokens'), testId: 'recent-tokens',
        figure: figureOfParts(tokens), text: figureText(tokens, locale, (v) => formatCompactTokens(v, locale)),
      },
      {
        key: 'time', label: say('home.strip.time'), testId: 'home-strip-time',
        figure: finished === null ? UNKNOWN_FIGURE : countFigure(minutes), text: say('home.strip.minutes', { count: n(minutes) }),
      },
      { key: 'billed', label: say('dashboard.col.billed'), figure: moneyFigure(money.billed, recent.runs), text: moneyWords.billed, testId: 'recent-billed' },
      { key: 'apiEquivalent', label: say('dashboard.col.apiEquivalent'), figure: moneyFigure(money.apiEquivalent, recent.runs), text: moneyWords.apiEquivalent, testId: 'recent-api-equivalent' },
    ],
    moneyNotes: moneyWords.notes,
  };
}

/** Home's last 30 days counted from the sessions at hand, when no daemon reads them (tests, offline). */
export function localLast30Figures(overview: Last30DaysOverview, recentTotals: UsageTotals | null, locale: Locale): Last30Figures {
  const say = (key: MessageKey, params?: MessageParams): string => translate(locale, key, params);
  const n = (value: number): string => formatNumber(value, locale);
  const money = moneyShownParts(recentTotals).figures;
  const moneyWords = moneyShownIn(recentTotals, locale);
  const counted = recentTotals?.invocations ?? 0;
  return {
    figures: [
      {
        key: 'completed', label: say('home.last30.sessions'),
        figure: ratioFigure(overview.completedSessions, overview.totalSessions),
        text: say('usage.of', { n: n(overview.completedSessions), total: n(overview.totalSessions) }),
      },
      { key: 'turns', label: say('home.last30.turns'), figure: countFigure(overview.turnsCompleted), text: n(overview.turnsCompleted) },
      {
        key: 'cards', label: say('home.cardsDone'),
        figure: ratioFigure(overview.cardsDone, overview.cardsTotal),
        text: say('usage.of', { n: n(overview.cardsDone), total: n(overview.cardsTotal) }),
      },
      {
        key: 'tokens', label: say('home.tokens'), testId: 'recent-tokens',
        figure: countFigure(overview.totalInputTokens + overview.totalOutputTokens),
        text: formatCompactTokens(overview.totalInputTokens + overview.totalOutputTokens, locale),
      },
      { key: 'billed', label: say('dashboard.col.billed'), figure: moneyFigure(money.billed, counted), text: moneyWords.billed, testId: 'recent-billed' },
      { key: 'apiEquivalent', label: say('dashboard.col.apiEquivalent'), figure: moneyFigure(money.apiEquivalent, counted), text: moneyWords.apiEquivalent, testId: 'recent-api-equivalent' },
    ],
    moneyNotes: moneyWords.notes,
  };
}

/** A quiet line of figures: a small label over each number, no box around any of them. */
function FigureLine(props: { readonly figures: readonly Last30Figure[]; readonly notes: readonly string[] }): ReactElement {
  return (
    <div data-testid="home-recent-consumption" className="space-y-1">
      <dl className="flex flex-wrap gap-x-8 gap-y-2">
        {props.figures.map((f) => (
          <div key={f.key} className="min-w-0">
            <dt className="text-xs text-muted-foreground">{f.label}</dt>
            <dd {...(f.testId !== undefined ? { 'data-testid': f.testId } : {})} className="text-lg leading-7 font-semibold tracking-tight tabular-nums text-foreground">
              {f.text}
            </dd>
          </div>
        ))}
      </dl>
      {props.notes.length > 0 ? <p className="text-2xs tabular-nums text-muted-foreground">{props.notes.join(' · ')}</p> : null}
    </div>
  );
}

export interface Last30DaysSectionProps {
  /** The 30 days counted from the sessions at hand (`useHomeOverview().overview`): read only without a daemon. */
  readonly overview: Last30DaysOverview;
  readonly recentTotals: UsageTotals | null;
  /** The daemon's 30-day strip of the sessions that finished. */
  readonly dashboardClient?: Pick<Spec002ApiClient, 'getHomeStrip'> | undefined;
  /** Changes when the sessions change, so the figures are read again. */
  readonly changedAt: number;
}

/**
 * "The last 30 days": one quiet line of figures, or one sentence when nothing was measured. A figure
 * nobody measured is never drawn; a zero is drawn beside a figure that says something, in a fixed
 * order. Everything else (daily bars, the calendar, every money split) is on the Dashboard.
 */
export function Last30DaysSection(props: Last30DaysSectionProps): ReactElement {
  const { overview, recentTotals, dashboardClient, changedAt } = props;
  const { locale, t } = useI18n();
  const daemon = useContext(DashboardClientContext) !== null;
  const recent = useRecentConsumption({}, changedAt);
  const strip = useHomeStrip(dashboardClient, changedAt);
  // With a daemon, nothing is said until its figures are read: "no activity" would be a guess.
  const read = daemon
    ? (recent === null ? null : daemonLast30Figures(recent, strip, locale))
    : localLast30Figures(overview, recentTotals, locale);
  const drawn = read === null ? null : figuresToDraw(read.figures);
  const moneyDrawn = drawn?.some((f) => f.key === 'billed' || f.key === 'apiEquivalent') === true;
  return (
    <section
      data-testid="home-section-last-30-days"
      aria-label={t('home.last30')}
      className="space-y-2"
    >
      <SectionHeading
        title={t('home.last30')}
        actions={<OpenDashboardButton params={{ level: 'all' }} testId="home-open-dashboard" />}
      />
      {drawn === null ? null : drawn.length === 0 ? (
        <p data-testid="home-last-30-days-empty" className="text-mid text-muted-foreground">
          {t('home.last30.empty')}
        </p>
      ) : (
        <FigureLine figures={drawn} notes={moneyDrawn && read !== null ? read.moneyNotes : []} />
      )}
    </section>
  );
}
