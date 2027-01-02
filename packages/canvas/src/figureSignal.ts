import type { FigureParts } from '@prometheon/domain';

/**
 * Quiet numbers: a figure that says nothing is not drawn.
 *
 * - An unknown (not priced, not reported, too few to say, a ratio over nothing) is never drawn.
 * - A zero is drawn when another figure of its block says something, in the block's fixed order,
 *   so the figures keep their places and "Failed 0" still reads as good news.
 * - A block where no figure says anything is one sentence (with its link), not a row of zeros.
 */
export type Figure =
  | { readonly kind: 'count'; readonly value: number }
  | { readonly kind: 'ratio'; readonly part: number; readonly whole: number }
  | { readonly kind: 'unknown' };

/** What a figure says: something, a plain zero, or nothing anyone measured. */
export type FigureSignal = 'signal' | 'zero' | 'unknown';

export const UNKNOWN_FIGURE: Figure = { kind: 'unknown' };

export function countFigure(value: number | null | undefined): Figure {
  return value == null || !Number.isFinite(value) ? UNKNOWN_FIGURE : { kind: 'count', value };
}

export function ratioFigure(part: number, whole: number): Figure {
  return { kind: 'ratio', part, whole };
}

export function figureSignal(figure: Figure): FigureSignal {
  switch (figure.kind) {
    case 'count':
      if (!Number.isFinite(figure.value)) return 'unknown';
      return figure.value === 0 ? 'zero' : 'signal';
    case 'ratio':
      // "3 of 4" says something, "0 of 2" too; "0 of 0" is a share of nothing.
      return figure.whole > 0 && Number.isFinite(figure.part) ? 'signal' : 'unknown';
    case 'unknown':
      return 'unknown';
    default:
      return figure satisfies never;
  }
}

export function hasSignal(figure: Figure): boolean {
  return figureSignal(figure) === 'signal';
}

/** A money or token figure as the domain words it: a floor of nothing ("at least 0") is no figure. */
export function figureOfParts(parts: FigureParts): Figure {
  switch (parts.kind) {
    case 'value':
      return countFigure(parts.amount);
    case 'at_least':
      return parts.amount > 0 ? countFigure(parts.amount) : UNKNOWN_FIGURE;
    case 'not_priced':
    case 'not_reported':
      return UNKNOWN_FIGURE;
    default:
      return parts satisfies never;
  }
}

/** Money is a figure only once a run was counted: with no run there is no price to tell, not $0. */
export function moneyFigure(parts: FigureParts, counted: number): Figure {
  return counted > 0 ? figureOfParts(parts) : UNKNOWN_FIGURE;
}

/**
 * The figures of a block to draw, in the block's order: none at all when no figure says anything.
 * `saysSomething` is for what the block knows beyond its figures (runs were recorded): then its
 * zeros are drawn even when every figure is zero, and the block is never "nothing yet".
 */
export function figuresToDraw<T extends { readonly figure: Figure }>(block: readonly T[], saysSomething = false): readonly T[] {
  if (!saysSomething && !block.some((item) => hasSignal(item.figure))) return [];
  return block.filter((item) => figureSignal(item.figure) !== 'unknown');
}

/**
 * The columns of a table to draw: a column every cell of which is unknown (such as "Input: not
 * reported" or "Billed: not priced" on every row) is left out. A row is a block, so a column of
 * zeros stays beside its row's other figures.
 */
export function columnsToDraw<C, R>(columns: readonly C[], rows: readonly R[], cellOf: (column: C, row: R) => Figure): readonly C[] {
  return columns.filter((column) => rows.some((row) => figureSignal(cellOf(column, row)) !== 'unknown'));
}
