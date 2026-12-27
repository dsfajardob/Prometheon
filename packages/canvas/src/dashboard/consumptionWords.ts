import type { MoneyBreakdown } from '@prometheon/contracts';
import { formatDollars, moneyFigureParts, tokensShownParts } from '@prometheon/domain';
import type { FigureParts, MoneyNoteParts } from '@prometheon/domain';
import { formatNumber, translate } from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';

/** A figure in the screen's language: "not priced" and "not reported" never read as 0. */
export function figureText(figure: FigureParts, locale: Locale, format: (amount: number) => string): string {
  switch (figure.kind) {
    case 'value': return format(figure.amount);
    case 'at_least': return translate(locale, 'consumption.atLeast', { value: format(figure.amount) });
    case 'not_priced': return translate(locale, 'consumption.notPriced');
    case 'not_reported': return translate(locale, 'consumption.notReported');
    default: return figure satisfies never;
  }
}

const NOTE_KEYS: Readonly<Record<MoneyNoteParts['kind'], readonly [MessageKey, MessageKey]>> = {
  billed_not_fully_priced: ['consumption.note.billed.one', 'consumption.note.billed.other'],
  plan_not_fully_priced: ['consumption.note.plan.one', 'consumption.note.plan.other'],
  not_priced: ['consumption.note.notPriced.one', 'consumption.note.notPriced.other'],
};

/** What a money breakdown over `counted` runs reads in `locale`, with its notes on what it leaves out. */
export function moneyFiguresIn(money: MoneyBreakdown | null | undefined, counted: number, locale: Locale): {
  readonly billed: string; readonly apiEquivalent: string; readonly notes: readonly string[]; readonly priced: boolean;
} {
  const parts = moneyFigureParts(money, counted);
  return {
    billed: figureText(parts.billed, locale, formatDollars),
    apiEquivalent: figureText(parts.apiEquivalent, locale, formatDollars),
    notes: parts.notes.map((note) => {
      const [one, other] = NOTE_KEYS[note.kind];
      return translate(locale, note.runs === 1 ? one : other, { n: formatNumber(note.runs, locale) });
    }),
    priced: parts.priced,
  };
}

/** A token count over `counted` runs in `locale`: "not reported" when none reported, "at least" when some did not. */
export function tokensShownIn(tokens: number, counted: number, notReported: number | null | undefined, locale: Locale): string {
  return figureText(tokensShownParts(tokens, counted, notReported), locale, (n) => formatNumber(n, locale));
}
