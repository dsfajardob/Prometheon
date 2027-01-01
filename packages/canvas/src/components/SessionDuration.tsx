import { useState } from 'react';
import type { ReactElement } from 'react';
import type { Session } from '@prometheon/contracts';
import {
  selectLiveUnreachable, selectOfflineReason, sessionClockStoppedAtMs, sessionDurationMs, sessionHasEnded, useConnectionStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import { cn, useI18n } from '@prometheon/ui';
import type { UseI18nResult } from '@prometheon/ui';
import { formatLiveElapsed } from '../session/sessionFormatters';
import { useLiveClock } from '../session/useLiveClock';

type Translate = UseI18nResult['t'];

const DAY_MS = 86_400_000;

/**
 * A session's duration as a clock (`0:40`, `1:02:03`; past a day `2 d 3:04:05`), the one form of
 * every live time in the app, so a count that ticks keeps its width in `tabular-nums`.
 */
export function formatSessionDuration(ms: number, t: Translate): string {
  if (ms < DAY_MS) return formatLiveElapsed(ms);
  const days = Math.floor(ms / DAY_MS);
  return t('sessions.duration.days', { d: days, clock: formatLiveElapsed(ms - days * DAY_MS) });
}

/** A duration in words for a tooltip, in its two largest units: `45 s`, `12 min 3 s`, `3 h 5 min`, `2 d 1 h`. */
export function formatSessionDurationWords(ms: number, t: Translate): string {
  const total = Math.max(0, Math.floor(ms / 1_000));
  const d = Math.floor(total / 86_400), h = Math.floor((total % 86_400) / 3_600), m = Math.floor((total % 3_600) / 60), s = total % 60;
  if (d > 0) return t('sessions.durationWords.d', { d, h });
  if (h > 0) return t('sessions.durationWords.h', { h, m });
  return m > 0 ? t('sessions.durationWords.m', { m, s }) : t('sessions.durationWords.s', { s });
}

export interface SessionDurationProps {
  readonly session: Session;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/**
 * How long a session has gone on, moving each second while its clock runs (on the app's one
 * shared clock, which rests while the tab is hidden). An ended session shows the time it took, a
 * paused one the time it ran up to its pause; neither reads the clock. While the daemon cannot be
 * reached nothing is known to run: the time stays where it was when contact was lost.
 */
export function SessionDuration(props: SessionDurationProps): ReactElement {
  const { session, className, testId } = props;
  const { t } = useI18n();
  const unreachable = useRunTelemetryStore(selectLiveUnreachable(session.id));
  const appOffline = useConnectionStore(selectOfflineReason) !== null;
  const stopped = sessionClockStoppedAtMs(session) !== null;
  const live = !stopped && !unreachable && !appOffline;
  const now = useLiveClock(live);
  // The clock's time when the session last started or stopped counting, read as the render
  // changes: a session that stops counting stays at it, even while other clocks run on.
  const [held, setHeld] = useState<{ readonly live: boolean; readonly at: number }>(() => ({ live, at: now }));
  if (held.live !== live) setHeld({ live, at: now });
  const ms = sessionDurationMs(session, live ? now : held.at);
  const words = formatSessionDurationWords(ms, t);
  const title = sessionHasEnded(session.status)
    ? t('sessions.duration.took', { duration: words })
    : session.status === 'Paused'
      ? t('sessions.duration.paused', { duration: words })
      : live ? t('sessions.duration.going', { duration: words }) : t('sessions.duration.lastHeard', { duration: words });
  return (
    <span data-testid={testId} data-live={live ? 'true' : 'false'} title={title} className={cn('shrink-0 tabular-nums', className)}>
      {formatSessionDuration(ms, t)}
    </span>
  );
}
