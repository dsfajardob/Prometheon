import type { CardId } from '@prometheon/contracts';

/** The Board's visible cards: one array per shown stage, each in reading order (through its groups). */
export type BoardNavColumns = readonly (readonly CardId[])[];

/** A move of the Board's cursor: `J`/`K` (down, up), `L`/`H` (right, left), `Home`, `End`. */
export type BoardNavMove = 'down' | 'up' | 'right' | 'left' | 'first' | 'last';

/** Where a card stands: the index of its stage among the shown ones, and its row in that stage. */
export interface BoardNavPlace {
  readonly column: number;
  readonly row: number;
}

/** Where `id` is shown; null when it is not. */
export function locateCard(columns: BoardNavColumns, id: CardId | null): BoardNavPlace | null {
  if (id === null) return null;
  for (let column = 0; column < columns.length; column += 1) {
    const row = columns[column]?.indexOf(id) ?? -1;
    if (row >= 0) return { column, row };
  }
  return null;
}

/** The first card of the first stage that has one; null on an empty Board. */
export function firstCard(columns: BoardNavColumns): CardId | null {
  for (const cards of columns) {
    const first = cards[0];
    if (first !== undefined) return first;
  }
  return null;
}

/** The card at `row` of the stage, or its last card when the stage is shorter. */
function atRow(cards: readonly CardId[], row: number): CardId | null {
  return cards[Math.min(row, cards.length - 1)] ?? null;
}

/**
 * The next stage in `step` direction (1 right, -1 left) from `column` that has cards, or null at
 * the end: empty stages are passed over.
 */
function nextStageWithCards(columns: BoardNavColumns, column: number, step: 1 | -1): readonly CardId[] | null {
  for (let at = column + step; at >= 0 && at < columns.length; at += step) {
    const cards = columns[at];
    if (cards !== undefined && cards.length > 0) return cards;
  }
  return null;
}

/**
 * Where the cursor goes from `from` on `move`. Up and down stay inside the stage and stop at its
 * ends; left and right land at the same row of the next stage that has cards (its last card when
 * that stage is shorter) and stop at the outer stages; `Home`/`End` go to the first or last card
 * of the stage. With no card to start from (none, or one no longer shown) it starts at the first
 * card of the Board. Null only on an empty Board.
 */
export function moveCursor(columns: BoardNavColumns, from: CardId | null, move: BoardNavMove): CardId | null {
  const place = locateCard(columns, from);
  if (place === null || from === null) return firstCard(columns);
  const cards = columns[place.column] ?? [];
  switch (move) {
    case 'down': return cards[Math.min(place.row + 1, cards.length - 1)] ?? from;
    case 'up': return cards[Math.max(place.row - 1, 0)] ?? from;
    case 'first': return cards[0] ?? from;
    case 'last': return cards[cards.length - 1] ?? from;
    case 'right':
    case 'left': {
      const next = nextStageWithCards(columns, place.column, move === 'right' ? 1 : -1);
      return next === null ? from : (atRow(next, place.row) ?? from);
    }
    default:
      return move satisfies never;
  }
}

/**
 * Where a cursor goes when its card is no longer shown (filtered out, deleted, hidden with its
 * stage): to the nearest card that stood beside it in its stage and is still shown (the one after
 * it first), else to the same row of the nearest stage that has cards, else nowhere. A cursor that
 * is still shown, none, or one that was not shown before either (the keys pass it over), stays.
 */
export function settleCursor(columns: BoardNavColumns, cursor: CardId | null, before: BoardNavColumns): CardId | null {
  if (cursor === null || locateCard(columns, cursor) !== null) return cursor;
  const was = locateCard(before, cursor);
  if (was === null) return cursor;
  const shown = new Set(columns.flat());
  const neighbours = before[was.column] ?? [];
  for (let distance = 1; distance < neighbours.length; distance += 1) {
    const after = neighbours[was.row + distance];
    if (after !== undefined && shown.has(after)) return after;
    const prior = neighbours[was.row - distance];
    if (prior !== undefined && shown.has(prior)) return prior;
  }
  // Its stage kept nothing: the nearest stage with cards, the one at its place first, then right, then left.
  const column = Math.min(was.column, columns.length - 1);
  for (let distance = 0; distance < columns.length; distance += 1) {
    for (const at of distance === 0 ? [column] : [column + distance, column - distance]) {
      const cards = columns[at];
      if (cards !== undefined && cards.length > 0) return atRow(cards, was.row);
    }
  }
  return null;
}
