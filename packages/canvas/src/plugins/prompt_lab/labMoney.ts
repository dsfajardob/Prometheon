import { formatNumber } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';

/** Dollars in `locale` to `places` decimals: the lab's per-run costs read to four. */
export function labDollars(amount: number, locale: Locale, places: 2 | 4 = 4): string {
  return formatNumber(amount, locale, { style: 'currency', currency: 'USD', minimumFractionDigits: places, maximumFractionDigits: places });
}
