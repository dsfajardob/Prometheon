import { useCallback, useEffect, useRef } from 'react';
import type { ThemeSlotValues } from '@prometheon/contracts';
import { isDialogOpen, isEditableElementFocused } from '../classNames';
import { useThemeSlot } from './runtime';

/** Maximum number of choice rows assigned digit hotkeys (`1`–`9`). */
export const LIST_HOTKEYS_MAX = 9;

export interface UseListHotkeysOptions {
  /** Total number of selectable rows; at most the first 9 receive digit keys. */
  readonly count: number;
  /** Called with the 0-based row index when its digit key (`1`–`9`) is pressed. */
  readonly onSelect: (index: number) => void;
  /** Additional caller guard (e.g. `!busy`). Defaults to `true`. */
  readonly enabled?: boolean | undefined;
  /** Optional dynamic predicate evaluated on each keydown (e.g. single-key shortcut preference). */
  readonly canTrigger?: (() => boolean) | undefined;
  /** Optional explicit override; defaults to `useThemeSlot('list.hotkeys')`. */
  readonly mode?: ThemeSlotValues['list.hotkeys'] | undefined;
}

export interface ListHotkeysState {
  /** True when numbered row hotkeys are active (`list.hotkeys: numbered`). */
  readonly active: boolean;
  /** Number of rows receiving digit keys (`0` when inactive, `<= 9` when active). */
  readonly numberedCount: number;
  /** Returns the 1-based digit label (`1`–`9`) for row `index`, or `null` when inactive or out of range. */
  readonly hotkeyFor: (index: number) => number | null;
}

/**
 * Numbers the first nine rows of a choice list and lets digit keys `1`–`9` select them when
 * `list.hotkeys` is `numbered`. Always guarded by `isEditableElementFocused`, modifier checks,
 * and `isDialogOpen`. Reads `useThemeSlot('list.hotkeys')` so protected subtrees honour
 * `THEME_GUARDED_SLOTS`.
 */
export function useListHotkeys(options: UseListHotkeysOptions): ListHotkeysState {
  const { count, onSelect, enabled = true, canTrigger, mode } = options;
  const slotMode = useThemeSlot('list.hotkeys');
  const active = (mode ?? slotMode) === 'numbered';
  const numberedCount = active ? Math.min(Math.max(0, count), LIST_HOTKEYS_MAX) : 0;

  const countRef = useRef(count);
  const onSelectRef = useRef(onSelect);
  const canTriggerRef = useRef(canTrigger);

  useEffect(() => {
    countRef.current = count;
    onSelectRef.current = onSelect;
    canTriggerRef.current = canTrigger;
  });

  useEffect(() => {
    if (!active || !enabled || numberedCount === 0) {
      return undefined;
    }
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) {
        return;
      }
      if (isEditableElementFocused(event.target) || isDialogOpen()) {
        return;
      }
      if (canTriggerRef.current !== undefined && !canTriggerRef.current()) {
        return;
      }
      if (!/^[1-9]$/.test(event.key)) {
        return;
      }
      const index = Number(event.key) - 1;
      const limit = Math.min(Math.max(0, countRef.current), LIST_HOTKEYS_MAX);
      if (index < 0 || index >= limit) {
        return;
      }
      event.preventDefault();
      onSelectRef.current(index);
    };
    window.addEventListener('keydown', onKeyDown);
    return (): void => {
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [active, enabled, numberedCount]);

  const hotkeyFor = useCallback(
    (index: number): number | null => (active && index >= 0 && index < numberedCount ? index + 1 : null),
    [active, numberedCount],
  );

  return { active, numberedCount, hotkeyFor };
}
