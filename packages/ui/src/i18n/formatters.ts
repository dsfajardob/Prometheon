import type { DateStyle, HourCycle } from '@prometheon/contracts';
import { getLocale } from './store';
import type { Locale } from './types';

/** The Personal time and date format; `system` or unset follows the language's own. */
export interface DateTimeOptions {
  readonly hourCycle?: HourCycle | null | undefined;
  readonly dateStyle?: DateStyle | null | undefined;
}

const INTL_HOUR_CYCLE = { h24: 'h23', h12: 'h12' } as const;

const RELATIVE_TIME_UNITS: readonly (readonly [Intl.RelativeTimeFormatUnit, number])[] = [
  ['year', 365 * 24 * 3_600_000],
  ['month', 30 * 24 * 3_600_000],
  ['week', 7 * 24 * 3_600_000],
  ['day', 24 * 3_600_000],
  ['hour', 3_600_000],
  ['minute', 60_000],
];

/** "5 minutes ago", "in 2 days", "now": the largest whole unit of the gap, in the app's language unless `locale` says. */
export function formatRelativeTime(
  utcMs: number,
  nowUtcMs: number,
  locale?: string,
): string {
  const format = new Intl.RelativeTimeFormat(locale ?? getLocale(), { numeric: 'auto' });
  const gap = utcMs - nowUtcMs;
  for (const [unit, size] of RELATIVE_TIME_UNITS) {
    if (Math.abs(gap) >= size) {
      return format.format(Math.trunc(gap / size), unit);
    }
  }
  return format.format(0, 'second');
}

/** A date in local time, with the month named in `locale` and the parts in the Personal order. */
export function formatDate(utcMs: number, locale: Locale, options: DateTimeOptions = {}): string {
  const style = options.dateStyle ?? 'system';
  if (style === 'system') {
    return new Intl.DateTimeFormat(locale, { dateStyle: 'medium' }).format(utcMs);
  }
  const d = new Date(utcMs);
  if (style === 'iso') {
    const pad = (n: number): string => String(n).padStart(2, '0');
    return `${String(d.getFullYear())}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  }
  const month = new Intl.DateTimeFormat(locale, { month: 'short' }).format(d).replace(/\.$/u, '');
  const [day, year] = [String(d.getDate()), String(d.getFullYear())];
  return style === 'day_month_year' ? `${day} ${month} ${year}` : `${month} ${day}, ${year}`;
}

/** A clock time in local time, on the Personal hour cycle. */
export function formatTime(utcMs: number, locale: Locale, options: DateTimeOptions = {}): string {
  const cycle = options.hourCycle ?? 'system';
  return new Intl.DateTimeFormat(locale, {
    hour: '2-digit',
    minute: '2-digit',
    ...(cycle === 'system' ? {} : { hourCycle: INTL_HOUR_CYCLE[cycle] }),
  }).format(utcMs);
}

/** A date and a time, as `formatDate` and `formatTime` write them. */
export function formatDateTime(utcMs: number, locale: Locale, options: DateTimeOptions = {}): string {
  return `${formatDate(utcMs, locale, options)} ${formatTime(utcMs, locale, options)}`;
}

/** "5 minutes ago" or "hace 5 minutos": the largest whole unit of the gap. */
export function formatRelative(utcMs: number, nowUtcMs: number, locale: Locale): string {
  return formatRelativeTime(utcMs, nowUtcMs, locale);
}

export function formatNumber(value: number, locale: Locale, options?: Intl.NumberFormatOptions): string {
  return new Intl.NumberFormat(locale, options).format(value);
}

/** An amount of money; US dollars unless `currency` names another ISO 4217 code. */
export function formatCurrency(amount: number, locale: Locale, currency = 'USD'): string {
  return new Intl.NumberFormat(locale, { style: 'currency', currency }).format(amount);
}
