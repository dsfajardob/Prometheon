import { describe, expect, it } from 'vitest';
import type { MoneyBreakdown } from '@prometheon/contracts';
import { moneyFiguresIn, tokensShownIn } from './consumptionWords';

const money = (over: Partial<MoneyBreakdown>): MoneyBreakdown => ({ billed_usd: 1.5, plan_api_equivalent_usd: 2, unpriced_runs: 0, ...over });

describe('consumption words', () => {
  it('says the money and token figures in the language asked for', () => {
    const someUnpriced = money({ billed_unpriced_runs: 1, billed_priced_runs: 2, plan_unpriced_runs: 0, plan_priced_runs: 3 });
    expect(moneyFiguresIn(someUnpriced, 3, 'en')).toEqual({ billed: 'at least $1.50', apiEquivalent: '$2.00', notes: ['1 run billed, not fully priced'], priced: true });
    expect(tokensShownIn(1200, 3, 1, 'en')).toBe('at least 1,200');
  });
});
