import { StrictMode, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { Button } from './Button';
import { DrawerShell } from './DrawerShell';
import { LiveAnnouncer, announce, useAnnounceTransition } from './LiveAnnouncer';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogTitle,
  CommandDialog,
  CommandInput,
  Dialog,
  DialogContent,
  DialogTitle,
} from './ShadcnOverlays';
import { SkipToContentLink } from './SkipToContentLink';
import { focusablesIn } from './focusTrap';

afterEach(() => {
  cleanup();
});

type Surface = (props: { readonly close: () => void; readonly children: ReactNode }) => ReactElement;

const Drawer: Surface = ({ close, children }) => (
  <DrawerShell title="Drawer" testId="surface" onClose={close} resizable={false} overlay>{children}</DrawerShell>
);

const DockedDrawer: Surface = ({ close, children }) => (
  <DrawerShell title="Drawer" testId="surface" onClose={close} resizable={false}>{children}</DrawerShell>
);

const SURFACES: readonly (readonly [string, Surface])[] = [
  ['Dialog', ({ close, children }) => (
    <Dialog open onOpenChange={close}><DialogContent testId="surface"><DialogTitle>T</DialogTitle>{children}</DialogContent></Dialog>
  )],
  ['AlertDialog', ({ close, children }) => (
    <AlertDialog open onOpenChange={close}><AlertDialogContent testId="surface"><AlertDialogTitle>T</AlertDialogTitle>{children}</AlertDialogContent></AlertDialog>
  )],
  ['CommandDialog', ({ close, children }) => (
    <CommandDialog open onOpenChange={close} testId="surface"><CommandInput placeholder="Search" />{children}</CommandDialog>
  )],
  ['DrawerShell', Drawer],
];

function Harness(props: { readonly Surface: Surface; readonly startOnDone?: boolean }): ReactElement {
  const [open, setOpen] = useState(false);
  const { Surface, startOnDone = false } = props;
  return (
    <>
      <Button testId="opener" onClick={(): void => { setOpen(true); }}>Open</Button>
      <Button testId="behind">Behind</Button>
      {open ? (
        <Surface close={(): void => { setOpen(false); }}>
          <Button testId="first">One</Button>
          <Button testId="done" autoFocus={startOnDone} onClick={(): void => { setOpen(false); }}>Done</Button>
        </Surface>
      ) : null}
    </>
  );
}

describe('focus trap and focus return', () => {
  it.each(SURFACES)('%s keeps Tab inside and gives the focus back to its opener', (_name, Surface) => {
    render(<Harness Surface={Surface} />);
    const opener = screen.getByTestId('opener');
    opener.focus();
    fireEvent.click(opener);
    const surface = screen.getByTestId('surface');
    expect(surface.contains(document.activeElement)).toBe(true);
    const controls = focusablesIn(surface);
    const first = controls[0];
    const last = controls[controls.length - 1];
    if (first === undefined || last === undefined) throw new Error('no controls');
    last.focus();
    fireEvent.keyDown(last, { key: 'Tab' });
    expect(document.activeElement).toBe(first);
    fireEvent.keyDown(first, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(last);
    fireEvent.click(screen.getByTestId('done'));
    expect(screen.queryByTestId('surface')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  // StrictMode runs the focus return and the open again right after mount, without replaying `autoFocus`.
  it.each([...SURFACES, ['docked DrawerShell', DockedDrawer] as const])(
    '%s under StrictMode opens on its autoFocus control, not its first, and still gives the focus back',
    (_name, Surface) => {
      render(<StrictMode><Harness Surface={Surface} startOnDone /></StrictMode>);
      const opener = screen.getByTestId('opener');
      opener.focus();
      fireEvent.click(opener);
      expect(document.activeElement).toBe(screen.getByTestId('done'));
      fireEvent.click(screen.getByTestId('done'));
      expect(screen.queryByTestId('surface')).toBeNull();
      expect(document.activeElement).toBe(opener);
    },
  );

  it('a docked drawer leaves the focus where it was, lets Tab out, and gives it back only from inside', () => {
    render(<Harness Surface={DockedDrawer} />);
    const opener = screen.getByTestId('opener');
    opener.focus();
    fireEvent.click(opener);
    expect(document.activeElement).toBe(opener);
    const done = screen.getByTestId('done');
    done.focus();
    // Not prevented: the browser moves on to whatever follows the drawer.
    expect(fireEvent.keyDown(done, { key: 'Tab' })).toBe(true);
    fireEvent.click(done);
    expect(document.activeElement).toBe(opener);

    fireEvent.click(opener);
    const behind = screen.getByTestId('behind');
    behind.focus();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('surface')).toBeNull();
    expect(document.activeElement).toBe(behind);
  });

  it('an overlay drawer moves the focus into itself on open, so Shift+Tab from it lands on its last control', () => {
    render(<Harness Surface={Drawer} />);
    fireEvent.click(screen.getByTestId('opener'));
    const drawer = screen.getByTestId('surface');
    expect(document.activeElement).toBe(drawer);
    fireEvent.keyDown(drawer, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(screen.getByTestId('done'));
  });
});

describe('SkipToContentLink', () => {
  it('is the first focusable element, hidden until focused, and jumps to #main-content', () => {
    render(
      <>
        <SkipToContentLink />
        <nav><Button>Home</Button></nav>
        <main id="main-content"><h1>Page</h1></main>
      </>,
    );
    const link = screen.getByRole('link', { name: 'Skip to content' });
    expect(focusablesIn(document.body)[0]).toBe(link);
    // Focused: a solid row with its own padding and the header's width, never a chip over half the wordmark.
    expect(link.className.split(/\s+/)).toEqual(expect.arrayContaining(['sr-only', 'focus-visible:not-sr-only', 'bg-popover', 'focus-visible:min-w-56', 'focus-visible:px-3!']));
    // Its focus ring is an outline, never a box-shadow ring that the popover shadow would erase.
    expect(link.className.split(/\s+/)).toEqual(expect.arrayContaining(['focus-visible:outline-2', 'focus-visible:outline-ring']));
    expect(link.className).not.toMatch(/focus-visible:(?:ring-|outline-none)/);
    link.focus();
    fireEvent.click(link);
    const main = document.getElementById('main-content');
    expect(document.activeElement).toBe(main);
    expect(main?.getAttribute('tabindex')).toBe('-1');
  });
});

function Run(props: { readonly state: string; readonly seconds: number }): ReactElement {
  useAnnounceTransition(props.state, `${props.state} · 0:${String(props.seconds).padStart(2, '0')}`);
  return <></>;
}

describe('LiveAnnouncer', () => {
  it('is one polite region that says state changes once and stays quiet on timer ticks', () => {
    const { rerender } = render(<><LiveAnnouncer /><Run state="Running" seconds={0} /></>);
    const region = screen.getByRole('status');
    expect(region.getAttribute('aria-live')).toBe('polite');
    expect(region.textContent).toBe('');
    for (const seconds of [1, 2, 3]) rerender(<><LiveAnnouncer /><Run state="Running" seconds={seconds} /></>);
    expect(region.textContent).toBe('');
    rerender(<><LiveAnnouncer /><Run state="Paused" seconds={4} /></>);
    expect(region.textContent).toBe('Paused · 0:04');
    // A tick in the same state: nothing new is said.
    rerender(<><LiveAnnouncer /><Run state="Paused" seconds={5} /></>);
    expect(region.textContent).toBe('Paused · 0:04');
    // The same words said again (a second change) are new text to the region, so they are read.
    act(() => { announce('Paused · 0:04'); });
    expect(region.textContent).toBe('Paused · 0:04\u00a0');
    act(() => { announce('Run finished'); });
    expect(region.textContent).toBe('Run finished');
    expect(screen.getAllByRole('status')).toHaveLength(1);
  });
});
