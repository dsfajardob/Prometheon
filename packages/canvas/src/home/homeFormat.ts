import type { Project, Session, SessionStatus, SessionTurn, TurnStatus } from '@prometheon/contracts';
import type { Last30DaysDayBucket } from '@prometheon/domain';
import { formatNumber } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { isTopSession } from './SessionsInside';

/** A token count as one short figure: "1.2M", "3.4k", or the whole number under a thousand. */
export function formatCompactTokens(tokens: number, locale: Locale): string {
  const one = (n: number): string => formatNumber(n, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  if (tokens >= 1_000_000) return `${one(tokens / 1_000_000)}M`;
  if (tokens >= 1_000) return `${one(tokens / 1_000)}k`;
  return formatNumber(tokens, locale);
}

/** The color of a session's status light; it pulses only while the session runs. */
export function getSessionStatusLightClass(status: SessionStatus): string {
  switch (status) {
    case 'NeedsYou':
    case 'BlockedNeedsYou':
      return 'bg-status-warning';
    case 'Running':
      return 'bg-status-success animate-pulse';
    case 'Failed':
      return 'bg-status-error';
    case 'Paused':
    case 'Pausing':
    case 'BetweenRounds':
      return 'bg-status-idle';
    case 'Completed':
      return 'bg-status-success';
    case 'Stopped':
    case 'Cancelled':
      return 'bg-status-idle';
    case 'StoppedAtLimit':
      return 'bg-status-warning';
    default:
      return status satisfies never;
  }
}

/** Whether a turn is the one its session is on: the active turn, or one that runs or waits for you. */
export function isCurrentTurn(session: Session, turn: SessionTurn): boolean {
  return turn.id === session.active_turn_id || turn.status === 'Running' || turn.status === 'WaitingForYou';
}

/** The size and color of a turn's dot; the current turn's is larger and ringed. */
export function getTurnDotClass(
  turn: SessionTurn,
  isCurrent: boolean,
): string {
  if (isCurrent) {
    return 'h-2.5 w-2.5 rounded-full bg-primary ring-2 ring-primary/30';
  }
  const status: TurnStatus = turn.status;
  switch (status) {
    case 'Done':
    case 'Skipped':
      return 'h-2 w-2 rounded-full bg-status-success';
    case 'Running':
    case 'WaitingForYou':
      return 'h-2.5 w-2.5 rounded-full bg-primary ring-2 ring-primary/30';
    case 'Failed':
      return 'h-2 w-2 rounded-full bg-status-error';
    case 'Pending':
      return 'h-2 w-2 rounded-full bg-border-strong';
    default:
      return status satisfies never;
  }
}

/** The project's top session changed last, matched by id or by name; `null` when it has none. */
export function findLatestSessionForProject(
  project: Project,
  sessions: readonly Session[],
): Session | null {
  const matching = sessions.filter(
    (session) =>
      isTopSession(session) &&
      (session.project_id === project.id ||
        session.project_name.trim().toLowerCase() ===
          project.name.trim().toLowerCase()),
  );
  if (matching.length === 0) {
    return null;
  }
  const sorted = [...matching].sort(
    (a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms,
  );
  return sorted[0] ?? null;
}

/** A day's activity: its tokens, or a thousand for each turn finished when it counted none. */
export function bucketActivityScore(bucket: Last30DaysDayBucket): number {
  return bucket.totalTokens > 0
    ? bucket.totalTokens
    : bucket.turnsCompleted * 1000;
}

/** The busiest day's activity score, never below 1, so every day's bar is a share of it. */
export function maxBucketActivity(buckets: readonly Last30DaysDayBucket[]): number {
  let maxVal = 1;
  for (const bucket of buckets) {
    const score = bucketActivityScore(bucket);
    if (score > maxVal) {
      maxVal = score;
    }
  }
  return maxVal;
}
