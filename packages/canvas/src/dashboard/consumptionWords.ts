import type { MoneyBreakdown, UsageTotals } from '@prometheon/contracts';
import { moneyFigureParts, moneyShownParts, tokensShownParts } from '@prometheon/domain';
import type { FigureParts, MoneyFigureParts, MoneyNoteParts, MoneyShown } from '@prometheon/domain';
import { formatNumber, translate } from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';

/** Dollars in the screen's language: cents, or four places under a cent ("1,50 US$" in Spanish). */
export function dollarsIn(amount: number, locale: Locale): string {
  const digits = amount > 0 && amount < 0.01 ? 4 : 2;
  return formatNumber(amount, locale, { style: 'currency', currency: 'USD', minimumFractionDigits: digits, maximumFractionDigits: digits });
}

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
  return figuresIn(moneyFigureParts(money, counted), locale);
}

function figuresIn(parts: MoneyFigureParts, locale: Locale): {
  readonly billed: string; readonly apiEquivalent: string; readonly notes: readonly string[]; readonly priced: boolean;
} {
  return {
    billed: figureText(parts.billed, locale, (n) => dollarsIn(n, locale)),
    apiEquivalent: figureText(parts.apiEquivalent, locale, (n) => dollarsIn(n, locale)),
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

const runsIn = (locale: Locale, n: number, one: MessageKey, other: MessageKey): string =>
  translate(locale, n === 1 ? one : other, { n: formatNumber(n, locale) });

/** A usage total's money in `locale`, with every note on what it leaves out and the day of its prices. */
export function moneyShownIn(totals: UsageTotals | null | undefined, locale: Locale): MoneyShown {
  const parts = moneyShownParts(totals);
  const figures = figuresIn(parts.figures, locale);
  const notes = [
    ...figures.notes,
    parts.unknownBilling > 0 ? runsIn(locale, parts.unknownBilling, 'consumption.note.unknownBilling.one', 'consumption.note.unknownBilling.other') : null,
    parts.libraryRuns > 0 ? runsIn(locale, parts.libraryRuns, 'consumption.note.library.one', 'consumption.note.library.other') : null,
  ].filter((n): n is string => n !== null);
  return {
    billed: figures.billed,
    apiEquivalent: figures.apiEquivalent,
    notes,
    pricedAsOf: parts.pricedAsOf == null ? null : translate(locale, 'consumption.pricedAsOf', { day: parts.pricedAsOf }),
  };
}
