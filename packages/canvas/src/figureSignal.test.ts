import { describe, expect, it } from 'vitest';
import { UNKNOWN_FIGURE, columnsToDraw, countFigure, figureOfParts, figureSignal, figuresToDraw, moneyFigure, ratioFigure } from './figureSignal';
import type { Figure } from './figureSignal';

const tile = (key: string, figure: Figure): { readonly key: string; readonly figure: Figure } => ({ key, figure });
const keys = (tiles: readonly { readonly key: string }[]): readonly string[] => tiles.map((t) => t.key);

describe('quiet numbers: what a figure says', () => {
  it('tells a count, a zero, a share and an unknown apart', () => {
    expect([countFigure(3), countFigure(0), countFigure(null), countFigure(Number.NaN)].map(figureSignal)).toEqual(['signal', 'zero', 'unknown', 'unknown']);
    // "0 of 2" is news; "0 of 0" is a share of nothing.
    expect([ratioFigure(0, 2), ratioFigure(3, 4), ratioFigure(0, 0)].map(figureSignal)).toEqual(['signal', 'signal', 'unknown']);
    expect([
      figureOfParts({ kind: 'value', amount: 0 }), figureOfParts({ kind: 'at_least', amount: 4 }), figureOfParts({ kind: 'at_least', amount: 0 }),
      figureOfParts({ kind: 'not_priced' }), figureOfParts({ kind: 'not_reported' }),
    ].map(figureSignal)).toEqual(['zero', 'signal', 'unknown', 'unknown', 'unknown']);
    // Money with no run counted is no price at all, not $0.
    expect([moneyFigure({ kind: 'value', amount: 0 }, 0), moneyFigure({ kind: 'value', amount: 0 }, 3)].map(figureSignal)).toEqual(['unknown', 'zero']);
  });

  it('draws a zero beside a figure with signal, never an unknown, keeps the order, and says nothing for a silent block', () => {
    const block = [tile('needsYou', countFigure(2)), tile('running', countFigure(0)), tile('billed', UNKNOWN_FIGURE), tile('failed', countFigure(0))];
    expect(keys(figuresToDraw(block))).toEqual(['needsYou', 'running', 'failed']);
    // No figure says anything: the block is one sentence, not a row of zeros.
    expect(figuresToDraw([tile('a', countFigure(0)), tile('b', UNKNOWN_FIGURE), tile('c', ratioFigure(0, 0))])).toEqual([]);
    // Unless the block knows it did something (runs were recorded): then its zeros stand.
    expect(keys(figuresToDraw([tile('a', countFigure(0)), tile('b', UNKNOWN_FIGURE)], true))).toEqual(['a']);
  });

  it('leaves out a table column every cell of which is unknown, and keeps a column of zeros', () => {
    const rows = [{ input: null, output: 3, limits: 0 }, { input: null, output: 0, limits: 0 }] as const;
    const columns = ['input', 'output', 'limits'] as const;
    expect(columnsToDraw(columns, rows, (column, row) => countFigure(row[column]))).toEqual(['output', 'limits']);
  });
});
