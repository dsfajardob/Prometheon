import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { SessionId, UsageTotals } from '@prometheon/contracts';
import type { Last30DaysDayBucket, Last30DaysOverview, RecentActivityEntry, Spec002ApiClient } from '@prometheon/domain';
import { SectionHeading, StatTile, formatNumber, part, useI18n } from '@prometheon/ui';
import { HomeRecentConsumption, OpenDashboardButton } from '../dashboard/dashboardLinks';
import { RecentMoneyTile } from '../session/RecentMoneyTile';
import { ActivityCalendarSection } from './ActivityCalendarSection';
import type { ActivityCalendarClient } from './ActivityCalendarSection';
import { HomeStrip } from './HomeStrip';
import { bucketActivityScore, formatCompactTokens, maxBucketActivity } from './homeFormat';

export interface Last30DaysTilesProps {
  readonly overview: Last30DaysOverview;
  readonly recentTotals: UsageTotals | null;
  /** Kept in the page but hidden, as while the daemon's strip stands in for these tiles. */
  readonly hidden: boolean;
}

/** The 30 days counted from the sessions at hand: sessions, turns, cards, tokens and cost. */
export function Last30DaysTiles(props: Last30DaysTilesProps): ReactElement {
  const { overview, recentTotals, hidden } = props;
  const { locale, t } = useI18n();
  return (
    <div hidden={hidden} className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
      <StatTile
        label={t('home.last30.sessions')}
        value={`${String(overview.completedSessions)} / ${String(overview.totalSessions)}`}
        hint={`${String(overview.activeSessions)} active`}
      />
      <StatTile
        label={t('home.last30.turns')}
        value={String(overview.turnsCompleted)}
      />
      <StatTile
        label={t('home.cardsDone')}
        value={`${String(overview.cardsDone)} / ${String(overview.cardsTotal)}`}
      />
      <StatTile
        label={t('home.tokens')}
        value={formatCompactTokens(
          overview.totalInputTokens + overview.totalOutputTokens, locale,
        )}
        hint={t('home.last30.tokensHint', { input: formatCompactTokens(overview.totalInputTokens, locale), output: formatCompactTokens(overview.totalOutputTokens, locale) })}
      />
      <RecentMoneyTile totals={recentTotals} />
    </div>
  );
}

/** One bar a day, each a share of the busiest day; a day with nothing keeps a stub. */
export function DailyActivityCard(props: { readonly buckets: readonly Last30DaysDayBucket[] }): ReactElement {
  const { buckets } = props;
  const { locale, t } = useI18n();
  const maxActivity = useMemo<number>(() => maxBucketActivity(buckets), [buckets]);
  return (
    <div {...part('card')} className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4 shadow-card lg:col-span-2">
      <h3 className="text-xs font-medium text-muted-foreground">
        {t('home.last30.daily')}
      </h3>
      <div
        aria-label={t('home.last30.sparkline')}
        className="flex h-16 items-end gap-1"
      >
        {buckets.map((bucket) => {
          const score = bucketActivityScore(bucket);
          const heightPercent =
            score === 0
              ? 6
              : Math.max(
                  18,
                  Math.round((score / maxActivity) * 100),
                );
          const hasActivity =
            bucket.totalTokens > 0 || bucket.turnsCompleted > 0;
          return (
            <div
              {...part('meter-fill', { variant: 'bar' })}
              key={bucket.dayIso}
              title={t('home.last30.day', { day: bucket.dayIso, turns: formatNumber(bucket.turnsCompleted, locale), tokens: formatCompactTokens(bucket.totalTokens, locale) })}
              style={{ height: `${String(heightPercent)}%` }}
              className={
                hasActivity
                  ? 'flex-1 rounded-xs bg-primary/85 transition-colors hover:bg-primary'
                  : 'flex-1 rounded-xs bg-accent'
              }
            />
          );
        })}
      </div>
    </div>
  );
}

export interface RecentTurnsCardProps {
  readonly entries: readonly RecentActivityEntry[];
  readonly onOpenSession: (sessionId: SessionId) => void;
}

/** The last five things that happened in the sessions at hand, each opening its session. */
export function RecentTurnsCard(props: RecentTurnsCardProps): ReactElement {
  const { entries, onOpenSession } = props;
  const { t } = useI18n();
  return (
    <div {...part('card')} className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4 shadow-card lg:col-span-3">
      <h3 className="text-xs font-medium text-muted-foreground">
        {t('home.last30.whatHappened')}
      </h3>
      {entries.length === 0 ? (
        <p className="text-mid text-muted-foreground">
          {t('home.last30.noTurns')}
        </p>
      ) : (
        <ul className="space-y-1.5">
          {entries.slice(0, 5).map((entry) => (
            <li
              key={entry.id}
              className="flex items-center justify-between gap-3 text-xs"
            >
              <div className="flex min-w-0 flex-1 items-center gap-2">
                <span
                  aria-hidden="true"
                  className="size-1.5 shrink-0 rounded-full bg-status-idle"
                />
                <span className="truncate text-card-foreground">
                  {entry.text}
                </span>
              </div>
              <button
                {...part('link')}
                type="button"
                onClick={(): void => {
                  onOpenSession(entry.sessionId);
                }}
                className="max-w-[40%] shrink-0 cursor-pointer truncate text-2xs text-muted-foreground transition-colors hover:text-foreground"
              >
                {entry.sessionTitle}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export interface Last30DaysSectionProps {
  /** The 30 days counted from the sessions at hand (`useHomeOverview().overview`). */
  readonly overview: Last30DaysOverview;
  readonly recentTotals: UsageTotals | null;
  /** The daemon's 30-day strip; while it can be read it stands in for the tiles counted here. */
  readonly dashboardClient?: Pick<Spec002ApiClient, 'getHomeStrip'> | undefined;
  /** The activity calendar's client; without one no calendar is shown. */
  readonly activityClient?: ActivityCalendarClient | undefined;
  /** Changes when the sessions change, so the recent consumption is read again. */
  readonly changedAt: number;
  readonly onOpenSession: (sessionId: SessionId) => void;
}

/** "The last 30 days": the strip or the tiles, the daily bars, what happened and the calendar. */
export function Last30DaysSection(props: Last30DaysSectionProps): ReactElement {
  const { overview, recentTotals, dashboardClient, activityClient, changedAt, onOpenSession } = props;
  const { t } = useI18n();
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

      {dashboardClient?.getHomeStrip !== undefined ? <HomeStrip client={dashboardClient} /> : null}
      <HomeRecentConsumption changedAt={changedAt} />
      {overview.totalSessions === 0 ? (
        <p
          data-testid="home-last-30-days-empty"
          className="text-mid text-muted-foreground"
        >
          {t('home.last30.empty')}
        </p>
      ) : (
        <>
          <Last30DaysTiles overview={overview} recentTotals={recentTotals} hidden={dashboardClient?.getHomeStrip !== undefined} />

          <div className="grid grid-cols-1 gap-3 lg:grid-cols-5">
            <DailyActivityCard buckets={overview.dailyBuckets} />
            <RecentTurnsCard entries={overview.recentActivity} onOpenSession={onOpenSession} />
          </div>
        </>
      )}
      {activityClient?.getActivityCalendar !== undefined ? (
        <ActivityCalendarSection client={activityClient} onOpenSession={(id) => { onOpenSession(id); }} />
      ) : null}
    </section>
  );
}
