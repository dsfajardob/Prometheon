import { StrictMode } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fixedPosition } from '../floating';
import { ActionMenu, DropdownMenuItem } from '../ShadcnOverlays';

// A stand-in for layout: the trigger sits where the session header puts it, and a `fixed` box is
// drawn where its own style says, so a placement that counts an offset twice shows up as a number.
const TRIGGER = { top: 66, left: 1132, width: 28, height: 28 };
const MENU = { width: 192, height: 220 };

function rectOf(el: Element): DOMRect {
  const box = el instanceof HTMLElement && el.style.position === 'fixed'
    ? { top: Number.parseFloat(el.style.top) || 0, left: Number.parseFloat(el.style.left) || 0, ...MENU }
    : el.getAttribute('aria-haspopup') === 'menu' || el.querySelector('[aria-haspopup="menu"]') !== null
      ? TRIGGER
      : { top: 0, left: 0, width: 0, height: 0 };
  return DOMRect.fromRect({ x: box.left, y: box.top, width: box.width, height: box.height });
}

describe('floating overlays land beside their trigger', () => {
  beforeEach(() => {
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return rectOf(this);
    });
    Object.defineProperty(window, 'innerWidth', { configurable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, value: 900 });
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('opens a right-aligned menu under its trigger on the first click, in Strict Mode too', () => {
    render(
      <StrictMode>
        <ActionMenu ariaLabel="Session options" testId="trigger" contentTestId="menu" align="end">
          <DropdownMenuItem>Rename</DropdownMenuItem>
        </ActionMenu>
      </StrictMode>,
    );
    fireEvent.click(screen.getByTestId('trigger'));
    const menu = screen.getByTestId('menu');
    // Its right edge meets the trigger's (1132 + 28 - 192), 6px under it, and it is shown.
    expect(menu.style.left).toBe('968px');
    expect(menu.style.top).toBe('100px');
    expect(menu.style.visibility).toBe('');
  });

  it('takes off only the offset a transformed ancestor really adds', () => {
    // Shown 40px right of where its style says (a filtered ancestor): written 40px less.
    expect(fixedPosition({ top: 100, left: 968 }, { top: 0, left: 40 }, { top: '', left: '' })).toEqual({ top: 100, left: 928 });
    // Measured again where it already is: nothing changes, however often that happens.
    expect(fixedPosition({ top: 100, left: 968 }, { top: 100, left: 968 }, { top: '100px', left: '968px' })).toEqual({ top: 100, left: 968 });
  });
});
