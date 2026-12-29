import type { Session } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';
import { formatDateTimeStamp, formatSessionStop } from './sessionFormatters';

/**
 * A session list's line for a session that repeats: where and why it stopped, or when its next
 * round starts while it waits between rounds. Null for any other session, whose row stays as it was.
 */
export function describeSessionRounds(session: Session): string | null {
  const stopped = formatSessionStop(session);
  if (stopped !== null) return stopped;
  const nextAt = session.status === 'BetweenRounds' ? session.repeat_state?.next_round_at_utc_ms : null;
  return nextAt == null ? null : translate(getLocale(), 'session.roundStarts', { round: Math.max(1, session.current_round) + 1, at: formatDateTimeStamp(nextAt) });
}
