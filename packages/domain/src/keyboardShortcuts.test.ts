import { describe, expect, it } from 'vitest';
import type { NeedsYouStop, ShortcutKeyInput } from './keyboardShortcuts';
import { KEYBOARD_SHORTCUTS, nextNeedsYouItem, resolveShortcut, shortcutsByScope } from './keyboardShortcuts';

const press = (key: string, extra: Partial<ShortcutKeyInput> = {}): ShortcutKeyInput => ({
  key, metaKey: false, ctrlKey: false, altKey: false, editable: false, dialogOpen: false, ...extra,
});
const after = (key: string, extra: Partial<ShortcutKeyInput> = {}): string | null => {
  const action = resolveShortcut(press(key, extra), true, true).action;
  return action === null ? null : action.kind === 'go' ? `go:${action.page}` : action.kind;
};

describe('the four new chords (R8)', () => {
  it('answers g n, g d, g s and g b, and no digit at all', () => {
    expect(['n', 'd', 's', 'b'].map((key) => after(key))).toEqual(['next-needs-you', 'go:dashboard', 'go:search', 'go:builder']);
    // Digits stay with numbered answer lists, with or without a pending g.
    for (const digit of ['1', '5', '9']) {
      expect(after(digit)).toBeNull();
      expect(resolveShortcut(press(digit), false, true).action).toBeNull();
    }
    // The same guards as every single key: typing, a dialog, a modifier, the setting off.
    expect(after('n', { editable: true })).toBeNull();
    expect(after('n', { dialogOpen: true })).toBeNull();
    expect(after('n', { altKey: true })).toBeNull();
    expect(resolveShortcut(press('n'), true, false).action).toBeNull();
    // Without the g, n is nobody's.
    expect(resolveShortcut(press('n'), false, true).action).toBeNull();
  });

  it('lists each chord once in the Go to group, with a single-key switch', () => {
    const goTo = KEYBOARD_SHORTCUTS.filter((s) => s.scope === 'go-to');
    for (const id of ['go-needs-you', 'go-dashboard', 'go-search', 'go-builder']) {
      expect(goTo.filter((s) => s.id === id).map((s) => s.singleKey)).toEqual([true]);
    }
    const seconds = goTo.map((s) => s.keys[1]);
    expect(new Set(seconds).size).toBe(seconds.length);
  });
});

describe('g n: the next thing that needs you', () => {
  const item = (id: string, since: number, session = `ses_${id}`): NeedsYouStop => ({ id, session_id: session, waiting_since_utc_ms: since });

  it('opens the oldest item of a session first, then each next one, and goes round', () => {
    const items = [item('c', 30), item('a', 10), item('none', 5, ''), item('b', 20)];
    const first = nextNeedsYouItem(items, null);
    const second = nextNeedsYouItem(items, first);
    const third = nextNeedsYouItem(items, second);
    const fourth = nextNeedsYouItem(items, third);
    expect([first, second, third, fourth].map((i) => i?.id)).toEqual(['a', 'b', 'c', 'a']);
  });

  it('goes on after an item that has left the list, and has nothing when no session waits', () => {
    expect(nextNeedsYouItem([item('a', 10), item('c', 30)], item('b', 20))?.id).toBe('c');
    expect(nextNeedsYouItem([item('x', 10, '')], null)).toBeNull();
    expect(nextNeedsYouItem([], item('b', 20))).toBeNull();
    // Two items that waited from the same moment keep one order.
    expect(nextNeedsYouItem([item('q', 10), item('p', 10)], null)?.id).toBe('p');
  });
});

describe('the Board’s keys in the registry (W8-BOARD §5.7)', () => {
  it('lists them in their own scope after the session’s, each id once, answered by the Board itself', () => {
    expect(shortcutsByScope().map((group) => group.scope)).toEqual(['everywhere', 'go-to', 'session', 'board', 'canvas']);
    const board = KEYBOARD_SHORTCUTS.filter((s) => s.scope === 'board');
    expect(board.map((s) => s.keys.join(' '))).toEqual(['J', 'K', 'L', 'H', 'Enter', 'Space', 'X', 'N', 'E', 'D', 'B', 'M', 'F', '⇧ F', '⇧ V']);
    expect(board.every((s) => s.action === undefined)).toBe(true);
    // Letters obey the single-key setting; Enter and Space always work.
    expect(board.filter((s) => !s.singleKey).map((s) => s.id)).toEqual(['board-open', 'board-peek']);
    const ids = KEYBOARD_SHORTCUTS.map((s) => s.id);
    expect(new Set(ids).size).toBe(ids.length);
    // The shell answers none of them, so they reach the Board.
    for (const key of ['j', 'k', 'l', 'h', 'x', 'n', 'e', 'd', 'b', 'm', 'f']) expect(resolveShortcut(press(key), false, true).action).toBeNull();
  });
});
