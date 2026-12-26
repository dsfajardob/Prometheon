import { useState } from 'react';
import type { ReactElement } from 'react';
import { cn } from './classNames';
import { Tooltip, TooltipContent, TooltipTrigger } from './ShadcnOverlays';

export interface RelativeTimeProps {
  /** The moment shown, in UTC milliseconds. */
  readonly utcMs: number;
  /** The moment it is measured from; when it mounted if left out. */
  readonly nowUtcMs?: number | undefined;
  readonly locale?: string | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

const UNITS: readonly (readonly [Intl.RelativeTimeFormatUnit, number])[] = [
  ['year', 365 * 24 * 3_600_000],
  ['month', 30 * 24 * 3_600_000],
  ['week', 7 * 24 * 3_600_000],
  ['day', 24 * 3_600_000],
  ['hour', 3_600_000],
  ['minute', 60_000],
];

/** "5 minutes ago", "in 2 days", "now": the largest whole unit of the gap. */
export function formatRelativeTime(
  utcMs: number,
  nowUtcMs: number,
  locale?: string,
): string {
  const format = new Intl.RelativeTimeFormat(locale, { numeric: 'auto' });
  const gap = utcMs - nowUtcMs;
  for (const [unit, size] of UNITS) {
    if (Math.abs(gap) >= size) {
      return format.format(Math.trunc(gap / size), unit);
    }
  }
  return format.format(0, 'second');
}

/**
 * A relative time inside `<time dateTime>`; the exact moment shows on hover
 * and on keyboard focus. It does not tick, so no timer runs per instance.
 */
export function RelativeTime(props: RelativeTimeProps): ReactElement {
  const { utcMs, nowUtcMs, locale, className, testId } = props;
  // Read once when it mounts: the text is current as of then and does not tick.
  const [mountedAtUtcMs] = useState<number>(() => Date.now());
  const date = new Date(utcMs);
  const exact = new Intl.DateTimeFormat(locale, {
    dateStyle: 'medium',
    timeStyle: 'medium',
  }).format(date);
  return (
    <Tooltip>
      <TooltipTrigger>
        <time
          dateTime={date.toISOString()}
          tabIndex={0}
          {...(testId !== undefined ? { 'data-testid': testId } : {})}
          className={cn('tabular-nums', className)}
        >
          {formatRelativeTime(utcMs, nowUtcMs ?? mountedAtUtcMs, locale)}
        </time>
      </TooltipTrigger>
      <TooltipContent className="tabular-nums">{exact}</TooltipContent>
    </Tooltip>
  );
}
