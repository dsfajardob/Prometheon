import { describe, expect, it } from 'vitest';
import type { CardId } from '@prometheon/contracts';
import { firstCard, moveCursor, settleCursor } from './boardNav';
import type { BoardNavColumns } from './boardNav';

const ids = (...names: string[]): readonly CardId[] => names;
// Backlog a1..a4 · In progress (empty) · To test c1..c2 · Human review d1 · Done (empty) · Blocked f1
const BOARD: BoardNavColumns = [ids('a1', 'a2', 'a3', 'a4'), ids(), ids('c1', 'c2'), ids('d1'), ids(), ids('f1')];

describe('the Board cursor (W8-BOARD §5.7)', () => {
  it('moves down and up inside a stage and stops at its ends', () => {
    expect(moveCursor(BOARD, 'a1', 'down')).toBe('a2');
    expect(moveCursor(BOARD, 'a4', 'down')).toBe('a4');
    expect(moveCursor(BOARD, 'a2', 'up')).toBe('a1');
    expect(moveCursor(BOARD, 'a1', 'up')).toBe('a1');
    expect(moveCursor(BOARD, 'a2', 'last')).toBe('a4');
    expect(moveCursor(BOARD, 'a3', 'first')).toBe('a1');
  });

  it('moves sideways to the same row of the next stage that has cards, skipping empty stages', () => {
    // Row 3 of the Backlog lands on the last card of the shorter To test; In progress is empty.
    expect(moveCursor(BOARD, 'a3', 'right')).toBe('c2');
    expect(moveCursor(BOARD, 'a1', 'right')).toBe('c1');
    expect(moveCursor(BOARD, 'c2', 'right')).toBe('d1');
    expect(moveCursor(BOARD, 'd1', 'right')).toBe('f1');
    expect(moveCursor(BOARD, 'f1', 'right')).toBe('f1');
    expect(moveCursor(BOARD, 'c2', 'left')).toBe('a2');
    expect(moveCursor(BOARD, 'a2', 'left')).toBe('a2');
  });

  it('starts at the first card with no cursor (or a cursor no longer shown), and has none on an empty Board', () => {
    expect(moveCursor(BOARD, null, 'down')).toBe('a1');
    expect(moveCursor(BOARD, null, 'right')).toBe('a1');
    expect(moveCursor(BOARD, 'gone', 'up')).toBe('a1');
    expect(moveCursor([ids(), ids('x')], null, 'down')).toBe('x');
    expect(firstCard([ids(), ids()])).toBeNull();
    expect(moveCursor([ids(), ids()], null, 'down')).toBeNull();
  });

  it('settles a cursor whose card vanished on its neighbour', () => {
    // a2 filtered out: the card after it first.
    expect(settleCursor([ids('a1', 'a3', 'a4'), ids('c1')], 'a2', BOARD)).toBe('a3');
    // The last card of its stage deleted: the one before it.
    expect(settleCursor([ids('a1', 'a2', 'a3'), ids('c1')], 'a4', BOARD)).toBe('a3');
    // Its whole stage went (Human review hidden): the same row of the nearest stage with cards.
    expect(settleCursor([ids('a1'), ids(), ids('c1', 'c2'), ids('f1')], 'd1', BOARD)).toBe('f1');
    // Nothing left at all.
    expect(settleCursor([ids(), ids()], 'c1', BOARD)).toBeNull();
    // A cursor still shown, none, or one that was not shown before either, stays.
    expect(settleCursor(BOARD, 'c1', BOARD)).toBe('c1');
    expect(settleCursor(BOARD, null, BOARD)).toBeNull();
    expect(settleCursor(BOARD, 'elsewhere', BOARD)).toBe('elsewhere');
  });
});
