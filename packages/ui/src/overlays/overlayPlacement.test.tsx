import { StrictMode, useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fixedPosition } from '../floating';
import { ActionMenu, Dialog, bottomClearance, clearToasts, DialogContent, DialogTitle, DropdownMenuItem, Popover, PopoverContent, PopoverTrigger, toast, Toaster } from '../ShadcnOverlays';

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

describe('Escape and outside clicks belong to the newest overlay', () => {
  afterEach(() => { cleanup(); });

  it('Escape closes a menu open inside a dialog first, then the dialog, and the focus goes back to the menu trigger', () => {
    function Harness(): ReactElement {
      const [open, setOpen] = useState(true);
      return (
        <Dialog open={open} onOpenChange={setOpen}>
          <DialogContent testId="dialog">
            <DialogTitle>Settings</DialogTitle>
            <ActionMenu ariaLabel="More" testId="trigger" contentTestId="menu">
              <DropdownMenuItem>Rename</DropdownMenuItem>
            </ActionMenu>
          </DialogContent>
        </Dialog>
      );
    }
    render(<Harness />);
    fireEvent.click(screen.getByTestId('trigger'));
    expect(screen.getByTestId('menu')).toBeTruthy();
    act(() => { screen.getByRole('menuitem').focus(); });

    fireEvent.keyDown(screen.getByRole('menuitem'), { key: 'Escape' });
    expect(screen.queryByTestId('menu')).toBeNull();
    expect(screen.getByTestId('dialog')).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByTestId('trigger'));

    fireEvent.keyDown(screen.getByTestId('trigger'), { key: 'Escape' });
    expect(screen.queryByTestId('dialog')).toBeNull();
  });

  it('a click inside a dialog opened from a popover is not a click outside the popover', () => {
    function Harness(): ReactElement {
      const [dialogOpen, setDialogOpen] = useState(false);
      return (
        <Popover>
          <PopoverTrigger testId="trigger">Delivery</PopoverTrigger>
          <PopoverContent testId="popover">
            <button type="button" onClick={() => { setDialogOpen(true); }}>Copy to project</button>
            <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
              <DialogContent testId="dialog">
                <DialogTitle>Copy</DialogTitle>
                <input aria-label="Folder" />
              </DialogContent>
            </Dialog>
          </PopoverContent>
        </Popover>
      );
    }
    render(<Harness />);
    fireEvent.click(screen.getByTestId('trigger'));
    fireEvent.click(screen.getByText('Copy to project'));
    fireEvent.mouseDown(screen.getByLabelText('Folder'));
    expect(screen.getByTestId('dialog')).toBeTruthy();
    expect(screen.getByTestId('popover')).toBeTruthy();
    // With the dialog gone, a click elsewhere closes the popover as before.
    fireEvent.keyDown(screen.getByLabelText('Folder'), { key: 'Escape' });
    expect(screen.queryByTestId('dialog')).toBeNull();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByTestId('popover')).toBeNull();
  });
});

describe('boxes fixed to a bottom corner clear the dock', () => {
  it('lifts above the dock and the command line in every corner, and stays put without them', () => {
    expect(bottomClearance('dock', 'palette')).toBe('calc(var(--dock-clearance) + 1rem)');
    expect(bottomClearance('dock', 'line')).toBe('calc(var(--dock-clearance) + var(--command-line-height) + 1rem)');
    expect(bottomClearance('topbar', 'line')).toBe('calc(var(--command-line-height) + 1rem)');
    expect(bottomClearance('sidebar', 'palette')).toBeUndefined();
  });
});

describe('toasts say their tone by shape and keep their own ink', () => {
  afterEach(() => { clearToasts(); });

  it('draws a status glyph per tone and leaves the words the colour of the toast part', () => {
    render(<Toaster />);
    act(() => {
      toast.success('Saved', { durationMs: 0 });
      toast.error('Not saved', { description: 'The folder is gone', durationMs: 0 });
    });
    const glyphs = [...screen.getByTestId('prometheon-toaster').querySelectorAll('[data-part="status-glyph"]')];
    expect(glyphs.map((g) => g.getAttribute('data-status'))).toEqual(['done', 'failed']);
    const title = screen.getByText('Not saved');
    expect(title.className).not.toMatch(/text-(popover-foreground|muted-foreground)/);
    expect(screen.getByText('The folder is gone').className).not.toMatch(/text-(popover-foreground|muted-foreground)/);
  });
});
