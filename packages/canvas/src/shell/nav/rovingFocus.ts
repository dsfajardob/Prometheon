import type { KeyboardEvent } from 'react';

export function moveRovingFocus(
  event: KeyboardEvent<HTMLElement>,
  items: readonly HTMLButtonElement[],
  nextKey: string,
  prevKey: string,
  requireFocusedMember: boolean,
): void {
  if (event.key !== nextKey && event.key !== prevKey && event.key !== 'Home' && event.key !== 'End') return;
  if (items.length === 0) return;
  const idx = items.findIndex((el) => el === document.activeElement);
  if (requireFocusedMember && idx < 0) return;
  event.preventDefault();
  const next =
    event.key === 'Home' ? 0
      : event.key === 'End' ? items.length - 1
        : event.key === nextKey ? (idx < 0 ? 0 : (idx + 1) % items.length)
          : idx < 0 ? items.length - 1 : (idx - 1 + items.length) % items.length;
  items[next]?.focus();
}
