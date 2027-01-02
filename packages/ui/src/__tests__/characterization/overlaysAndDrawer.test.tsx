import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, ThemeSlotValues } from '@prometheon/contracts';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DrawerShell,
  clearActiveThemePack,
  isDialogOpen,
  setActiveThemePack,
  slotFollowsTheme,
} from '../../index';

function packWithSlots(slots: Partial<ThemeSlotValues>): CompiledThemePack {
  return {
    id: 'char-overlays-pack',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_char_overlays',
    stylesheet: '',
    runtime: { slots },
  };
}

beforeEach(() => {
  localStorage.clear();
  clearActiveThemePack();
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  clearActiveThemePack();
  vi.restoreAllMocks();
});

describe('Dialog and AlertDialog behavioral contract (portal-agnostic pre-VP-001)', () => {
  it('exposes accessible dialog role, modal state, labelledby/aria-label naming, and theme markers', () => {
    const onOpenChange = vi.fn<(open: boolean) => void>();

    const { rerender } = render(
      <Dialog open={false} onOpenChange={onOpenChange}>
        <DialogContent testId="char-dialog">
          <DialogHeader>
            <DialogTitle>Edit flow</DialogTitle>
            <DialogDescription>Configure execution details.</DialogDescription>
          </DialogHeader>
        </DialogContent>
      </Dialog>,
    );

    expect(screen.queryByRole('dialog')).toBeNull();
    expect(isDialogOpen()).toBe(false);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onOpenChange).not.toHaveBeenCalled();

    rerender(
      <Dialog open onOpenChange={onOpenChange}>
        <DialogContent testId="char-dialog">
          <DialogHeader>
            <DialogTitle>Edit flow</DialogTitle>
            <DialogDescription>Configure execution details.</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button testId="save-btn">Save</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>,
    );

    const dialog = screen.getByRole('dialog', { name: 'Edit flow' });
    expect(isDialogOpen()).toBe(true);
    expect(dialog.getAttribute('aria-modal')).toBe('true');
    expect(dialog.getAttribute('data-part')).toBe('dialog');
    expect(dialog.getAttribute('data-state')).toBe('open');
    expect(dialog.getAttribute('data-placement')).toBe('center');
    expect(dialog.getAttribute('aria-labelledby')).toBe(
      screen.getByRole('heading', { name: 'Edit flow' }).id,
    );
    expect(screen.getByText('Configure execution details.')).toBeTruthy();

    const scrim = dialog.closest('[data-part="scrim"]');
    expect(scrim).not.toBeNull();
    expect(scrim?.getAttribute('data-placement')).toBe('center');

    // Explicit ariaLabel overrides aria-labelledby.
    rerender(
      <Dialog open onOpenChange={onOpenChange}>
        <DialogContent ariaLabel="Custom dialog label" showCloseButton={false} testId="char-dialog">
          <DialogTitle>Visual heading</DialogTitle>
        </DialogContent>
      </Dialog>,
    );

    const relabeled = screen.getByRole('dialog', { name: 'Custom dialog label' });
    expect(relabeled.getAttribute('aria-label')).toBe('Custom dialog label');
    expect(relabeled.hasAttribute('aria-labelledby')).toBe(false);
    expect(screen.queryByRole('button', { name: 'Close dialog' })).toBeNull();
  });

  it('dismisses Dialog on Escape, close button, and backdrop click — never on inside panel clicks', () => {
    const onOpenChange = vi.fn<(open: boolean) => void>();
    const bubbleEscape = vi.fn<() => void>();
    window.addEventListener('keydown', bubbleEscape);

    try {
      render(
        <Dialog open onOpenChange={onOpenChange}>
          <DialogContent testId="dismiss-dialog">
            <DialogHeader>
              <DialogTitle>Inspect</DialogTitle>
            </DialogHeader>
            <div data-testid="dialog-body">Body content</div>
          </DialogContent>
        </Dialog>,
      );

      // Inside click does not dismiss.
      fireEvent.click(screen.getByTestId('dialog-body'));
      expect(onOpenChange).not.toHaveBeenCalled();

      // Backdrop click (target === currentTarget) dismisses.
      const scrim = screen.getByTestId('dismiss-dialog').closest('[data-part="scrim"]');
      expect(scrim).not.toBeNull();
      if (scrim !== null) {
        fireEvent.click(scrim);
      }
      expect(onOpenChange).toHaveBeenCalledTimes(1);
      expect(onOpenChange).toHaveBeenLastCalledWith(false);

      // Close button dismisses.
      fireEvent.click(screen.getByRole('button', { name: 'Close dialog' }));
      expect(onOpenChange).toHaveBeenCalledTimes(2);
      expect(onOpenChange).toHaveBeenLastCalledWith(false);

      // Capture-phase Escape dismisses and stops propagation so outer listeners do not react.
      fireEvent.keyDown(window, { key: 'Escape' });
      expect(onOpenChange).toHaveBeenCalledTimes(3);
      expect(onOpenChange).toHaveBeenLastCalledWith(false);
      expect(bubbleEscape).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener('keydown', bubbleEscape);
    }
  });

  it('traps Tab/Shift+Tab (including after backdrop click) and restores focus to opener on close', () => {
    function DialogFocusHarness(): ReactElement {
      const [open, setOpen] = useState(false);
      return (
        <div>
          <Button testId="opener" onClick={(): void => setOpen(true)}>
            Open dialog
          </Button>
          <Button testId="outside-btn">Outside</Button>
          <Dialog open={open} onOpenChange={setOpen}>
            <DialogContent testId="focus-dialog">
              <DialogTitle>Settings</DialogTitle>
              <input aria-label="First field" />
              <Button testId="second-control">Apply</Button>
            </DialogContent>
          </Dialog>
        </div>
      );
    }

    render(<DialogFocusHarness />);
    const opener = screen.getByTestId('opener');
    opener.focus();
    fireEvent.click(opener);

    const firstField = screen.getByRole('textbox', { name: 'First field' });
    const closeBtn = screen.getByRole('button', { name: 'Close dialog' });
    expect(document.activeElement).toBe(firstField);

    // Shift+Tab from first wraps to last (close button), Tab from last wraps back to first.
    fireEvent.keyDown(firstField, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(closeBtn);
    fireEvent.keyDown(closeBtn, { key: 'Tab' });
    expect(document.activeElement).toBe(firstField);

    // Focusing scrim and pressing Tab re-enters the panel rather than leaking to Outside button.
    const scrim = screen.getByTestId('focus-dialog').closest('[data-part="scrim"]');
    expect(scrim).toBeInstanceOf(HTMLElement);
    if (scrim instanceof HTMLElement) {
      scrim.focus();
      fireEvent.keyDown(scrim, { key: 'Tab' });
      expect(document.activeElement).toBe(firstField);
    }

    // Escape closes and returns focus to opener.
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it('honors dialog.placement theme slot on Dialog while enforcing guarded protection and backdrop lock on AlertDialog', () => {
    act(() => {
      setActiveThemePack(packWithSlots({ 'dialog.placement': 'top' }));
    });

    const onDialogChange = vi.fn<(open: boolean) => void>();
    const onAlertChange = vi.fn<(open: boolean) => void>();

    const { rerender } = render(
      <Dialog open onOpenChange={onDialogChange}>
        <DialogContent testId="top-dialog">
          <DialogTitle>Top placed</DialogTitle>
        </DialogContent>
      </Dialog>,
    );

    expect(screen.getByTestId('top-dialog').getAttribute('data-placement')).toBe('top');

    rerender(
      <AlertDialog open onOpenChange={onAlertChange}>
        <AlertDialogContent testId="guarded-alert">
          <AlertDialogHeader>
            <AlertDialogTitle>Delete flow?</AlertDialogTitle>
            <AlertDialogDescription>This removes the saved flow.</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" autoFocus testId="alert-cancel">
              Cancel
            </Button>
            <Button variant="danger" testId="alert-confirm">
              Delete
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>,
    );

    const alertDialog = screen.getByRole('alertdialog', { name: 'Delete flow?' });
    expect(isDialogOpen()).toBe(true);
    expect(alertDialog.getAttribute('aria-modal')).toBe('true');
    expect(alertDialog.closest('[data-protected="guarded"]')).not.toBeNull();
    expect(screen.queryByRole('button', { name: 'Close dialog' })).toBeNull();
    expect(alertDialog.getAttribute('data-placement')).toBe(
      slotFollowsTheme('guarded', 'dialog.placement') ? 'top' : 'center',
    );
    expect(document.activeElement).toBe(screen.getByTestId('alert-cancel'));

    // Backdrop click MUST NOT dismiss AlertDialog.
    const scrim = alertDialog.closest('[data-part="scrim"]');
    expect(scrim).not.toBeNull();
    if (scrim !== null) {
      fireEvent.click(scrim);
    }
    expect(onAlertChange).not.toHaveBeenCalled();

    // Escape still dismisses AlertDialog.
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onAlertChange).toHaveBeenCalledTimes(1);
    expect(onAlertChange).toHaveBeenLastCalledWith(false);
  });
});

describe('DrawerShell behavioral contract', () => {
  it('renders landmark semantics, theme parts, inspector.side slot default, and side prop override', () => {
    act(() => {
      setActiveThemePack(packWithSlots({ 'inspector.side': 'left' }));
    });

    const { rerender } = render(
      <DrawerShell
        title="Node Inspector"
        subtitle="node_agent_1"
        onClose={vi.fn()}
        headerActions={<span data-testid="header-extra">v2</span>}
        testId="char-drawer"
      >
        <p>Inspector body</p>
      </DrawerShell>,
    );

    const aside = screen.getByRole('complementary', { name: 'Node Inspector' });
    expect(aside).toBe(screen.getByTestId('char-drawer'));
    expect(aside.getAttribute('data-part')).toBe('drawer');
    expect(aside.getAttribute('data-variant')).toBe('inline');
    expect(aside.getAttribute('data-state')).toBe('open');
    expect(aside.getAttribute('data-side')).toBe('left');
    expect(screen.getByText('node_agent_1')).toBeTruthy();
    expect(screen.getByTestId('header-extra')).toBeTruthy();

    rerender(
      <DrawerShell
        title="Overlay Inspector"
        onClose={vi.fn()}
        side="right"
        overlay
        resizable={false}
        testId="char-drawer"
      >
        <p>Overlay body</p>
      </DrawerShell>,
    );

    expect(aside.getAttribute('data-side')).toBe('right');
    expect(aside.getAttribute('data-variant')).toBe('overlay');
    expect(screen.queryByTestId('drawer-resize-handle')).toBeNull();
  });

  it('suppresses Escape dismissal while typing in editable elements or while a Dialog is open', () => {
    const onDrawerClose = vi.fn<() => void>();
    const onDialogChange = vi.fn<(open: boolean) => void>();

    const { rerender } = render(
      <DrawerShell title="Config" onClose={onDrawerClose} testId="guarded-drawer">
        <input aria-label="Prompt input" />
        <button type="button">Normal button</button>
      </DrawerShell>,
    );

    // Escape dispatched from an editable input must NOT close the drawer.
    const input = screen.getByRole('textbox', { name: 'Prompt input' });
    input.focus();
    fireEvent.keyDown(input, { key: 'Escape' });
    expect(onDrawerClose).not.toHaveBeenCalled();

    // Escape while a Dialog is open must belong to the dialog, never closing the drawer behind it.
    rerender(
      <>
        <DrawerShell title="Config" onClose={onDrawerClose} testId="guarded-drawer">
          <button type="button">Normal button</button>
        </DrawerShell>
        <Dialog open onOpenChange={onDialogChange}>
          <DialogContent testId="over-drawer-dialog">
            <DialogTitle>Confirm</DialogTitle>
          </DialogContent>
        </Dialog>
      </>,
    );

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onDialogChange).toHaveBeenCalledWith(false);
    expect(onDrawerClose).not.toHaveBeenCalled();

    // Once dialog is closed, Escape closes the drawer.
    rerender(
      <DrawerShell title="Config" onClose={onDrawerClose} testId="guarded-drawer">
        <button type="button">Normal button</button>
      </DrawerShell>,
    );
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onDrawerClose).toHaveBeenCalledTimes(1);
  });

  it('persists clamped width via storageKey, resizes cleanly for right/left sides, and cleans up drag listeners on unmount', () => {
    const STORAGE_KEY = 'prometheon.char-test.drawer-width.v1';

    // Corrupt stored value falls back cleanly to defaultWidth.
    localStorage.setItem(STORAGE_KEY, 'not-a-number');
    const first = render(
      <DrawerShell
        title="Stored"
        onClose={vi.fn()}
        storageKey={STORAGE_KEY}
        defaultWidth={400}
        minWidth={320}
        maxWidth={600}
        side="right"
        testId="resize-drawer"
      >
        Body
      </DrawerShell>,
    );
    expect(screen.getByTestId('resize-drawer').style.width).toBe('400px');

    // Dragging handle left widens a right-docked drawer and clamps at maxWidth.
    const handle = screen.getByTestId('drawer-resize-handle');
    fireEvent.mouseDown(handle, { clientX: 1000 });
    fireEvent.mouseMove(window, { clientX: 900 });
    expect(screen.getByTestId('resize-drawer').style.width).toBe('500px');
    fireEvent.mouseMove(window, { clientX: 500 });
    expect(screen.getByTestId('resize-drawer').style.width).toBe('600px');
    fireEvent.mouseUp(window);
    expect(localStorage.getItem(STORAGE_KEY)).toBe('600');
    first.unmount();

    // Stored value exceeding bounds clamps on mount; dragging right widens a left-docked drawer.
    localStorage.setItem(STORAGE_KEY, '150');
    const second = render(
      <DrawerShell
        title="Left Stored"
        onClose={vi.fn()}
        storageKey={STORAGE_KEY}
        defaultWidth={400}
        minWidth={320}
        maxWidth={600}
        side="left"
        testId="left-drawer"
      >
        Body
      </DrawerShell>,
    );
    expect(screen.getByTestId('left-drawer').style.width).toBe('320px');

    const leftHandle = screen.getByTestId('drawer-resize-handle');
    fireEvent.mouseDown(leftHandle, { clientX: 320 });
    fireEvent.mouseMove(window, { clientX: 410 });
    expect(screen.getByTestId('left-drawer').style.width).toBe('410px');

    // Unmounting mid-drag removes listeners without writing stale width on subsequent mouseup.
    second.unmount();
    fireEvent.mouseMove(window, { clientX: 550 });
    fireEvent.mouseUp(window);
    expect(localStorage.getItem(STORAGE_KEY)).toBe('150');
  });

  it('traps focus in overlay mode and returns focus to opener on close', () => {
    function OverlayDrawerHarness(): ReactElement {
      const [open, setOpen] = useState(false);
      return (
        <>
          <Button testId="drawer-opener" onClick={(): void => setOpen(true)}>
            Open drawer
          </Button>
          {open ? (
            <DrawerShell title="Details" overlay onClose={(): void => setOpen(false)} testId="overlay-drawer">
              <Button testId="drawer-action">Action</Button>
            </DrawerShell>
          ) : null}
        </>
      );
    }

    render(<OverlayDrawerHarness />);
    const opener = screen.getByTestId('drawer-opener');
    opener.focus();
    fireEvent.click(opener);

    const drawer = screen.getByTestId('overlay-drawer');
    expect(document.activeElement).toBe(drawer);

    const closeBtn = screen.getByRole('button', { name: 'Close drawer' });
    const actionBtn = screen.getByTestId('drawer-action');
    fireEvent.keyDown(drawer, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(actionBtn);
    fireEvent.keyDown(actionBtn, { key: 'Tab' });
    expect(document.activeElement).toBe(closeBtn);

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('overlay-drawer')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it('dismisses stacked DrawerShell instances in LIFO order on Escape', () => {
    const closed: string[] = [];

    function StackedDrawers(): ReactElement {
      const [openIds, setOpenIds] = useState<readonly string[]>(['first']);
      const close = (id: string): void => {
        closed.push(id);
        setOpenIds((prev) => prev.filter((item) => item !== id));
      };
      return (
        <>
          <Button testId="open-second" onClick={(): void => setOpenIds(['first', 'second'])}>
            Open second
          </Button>
          {openIds.includes('first') ? (
            <DrawerShell title="First" testId="drawer-first" onClose={(): void => close('first')}>
              First body
            </DrawerShell>
          ) : null}
          {openIds.includes('second') ? (
            <DrawerShell title="Second" testId="drawer-second" onClose={(): void => close('second')}>
              Second body
            </DrawerShell>
          ) : null}
        </>
      );
    }

    render(<StackedDrawers />);
    fireEvent.click(screen.getByTestId('open-second'));
    expect(screen.getByTestId('drawer-first')).toBeTruthy();
    expect(screen.getByTestId('drawer-second')).toBeTruthy();

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(closed).toEqual(['second']);
    expect(screen.queryByTestId('drawer-second')).toBeNull();
    expect(screen.getByTestId('drawer-first')).toBeTruthy();

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(closed).toEqual(['second', 'first']);
    expect(screen.queryByTestId('drawer-first')).toBeNull();
  });
});
