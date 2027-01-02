import { useState } from 'react';
import type { ReactElement } from 'react';
import { cn } from './classNames';
import { formatDateTime, formatRelativeTime } from './i18n/formatters';
import type { DateTimeOptions } from './i18n/formatters';
import { useI18n } from './i18n/store';
import type { Locale } from './i18n/types';
import { Tooltip, TooltipContent, TooltipTrigger } from './overlays/Tooltip';

export { formatRelativeTime } from './i18n/formatters';

export interface RelativeTimeProps {
  /** The moment shown, in UTC milliseconds. */
  readonly utcMs: number;
  /** The moment it is measured from; when it mounted if left out. */
  readonly nowUtcMs?: number | undefined;
  /** The app's language when left out. */
  readonly locale?: Locale | undefined;
  /** The Personal time and date format of the exact moment. */
  readonly dateTime?: DateTimeOptions | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/**
 * A relative time inside `<time dateTime>`; the exact moment shows on hover
 * and on keyboard focus. It does not tick, so no timer runs per instance.
 */
export function RelativeTime(props: RelativeTimeProps): ReactElement {
  const { utcMs, nowUtcMs, className, testId } = props;
  const appLocale = useI18n().locale;
  const locale = props.locale ?? appLocale;
  // Read once when it mounts: the text is current as of then and does not tick.
  const [mountedAtUtcMs] = useState<number>(() => Date.now());
  const date = new Date(utcMs);
  const exact = formatDateTime(utcMs, locale, props.dateTime);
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
