import type { ReactElement } from 'react';
import type { Session } from '@prometheon/contracts';
import { sessionDurationMs, sessionHasEnded } from '@prometheon/domain';
import { cn, useI18n } from '@prometheon/ui';
import { formatDurationCompact, formatLiveElapsed } from '../session/sessionFormatters';
import { useLiveClock } from '../session/useLiveClock';

const DAY_MS = 86_400_000;

/**
 * A session's duration as a clock (`0:40`, `1:02:03`; past a day `2 d 3:04:05`), the one form of
 * every live time in the app, so a count that ticks keeps its width in `tabular-nums`.
 */
export function formatSessionDuration(ms: number): string {
  if (ms < DAY_MS) return formatLiveElapsed(ms);
  const days = Math.floor(ms / DAY_MS);
  const rest = Math.floor((ms - days * DAY_MS) / 1_000);
  const pad = (n: number): string => String(n).padStart(2, '0');
  return `${String(days)} d ${String(Math.floor(rest / 3_600))}:${pad(Math.floor((rest % 3_600) / 60))}:${pad(rest % 60)}`;
}

export interface SessionDurationProps {
  readonly session: Session;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/**
 * How long a session has gone on, moving each second while it has not ended (on the app's one
 * shared clock, which rests while the tab is hidden); an ended session shows the time it took.
 */
export function SessionDuration(props: SessionDurationProps): ReactElement {
  const { session, className, testId } = props;
  const { t } = useI18n();
  const live = !sessionHasEnded(session.status);
  const now = useLiveClock(live);
  const ms = sessionDurationMs(session, now);
  const words = formatDurationCompact(ms);
  return (
    <span
      data-testid={testId}
      data-live={live ? 'true' : 'false'}
      title={t(live ? 'sessions.duration.going' : 'sessions.duration.took', { duration: words })}
      className={cn('shrink-0 tabular-nums', className)}
    >
      {formatSessionDuration(ms)}
    </span>
  );
}
