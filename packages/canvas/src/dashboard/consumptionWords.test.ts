import { describe, expect, it } from 'vitest';
import type { MoneyBreakdown } from '@prometheon/contracts';
import { moneyFigures, tokensShown } from '@prometheon/domain';
import { moneyFiguresIn, tokensShownIn } from './consumptionWords';

const money = (over: Partial<MoneyBreakdown>): MoneyBreakdown => ({ billed_usd: 1.5, plan_api_equivalent_usd: 2, unpriced_runs: 0, ...over });

describe('consumption words', () => {
  it('says the English of the domain helpers, and Spanish when asked', () => {
    const someUnpriced = money({ billed_unpriced_runs: 1, billed_priced_runs: 2, plan_unpriced_runs: 0, plan_priced_runs: 3 });
    expect(moneyFiguresIn(someUnpriced, 3, 'en')).toEqual(moneyFigures(someUnpriced, 3));
    expect(tokensShownIn(1200, 3, 1, 'en')).toBe(tokensShown(1200, 3, 1));
    const cases: readonly (readonly [string, string])[] = [
      [moneyFiguresIn(someUnpriced, 3, 'es').billed, `al menos ${new Intl.NumberFormat('es', { style: 'currency', currency: 'USD' }).format(1.5)}`],
      [moneyFiguresIn(someUnpriced, 3, 'es').notes.join(' · '), '1 ejecución facturada, sin precio completo'],
      [moneyFiguresIn(money({ billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 2 }), 2, 'es').billed, 'sin precio'],
      [tokensShownIn(5, 2, 2, 'es'), 'sin informar'],
      [tokensShownIn(1200, 2, 1, 'es'), `al menos ${(1200).toLocaleString('es')}`],
    ];
    for (const [said, expected] of cases) expect(said).toBe(expected);
  });
});
