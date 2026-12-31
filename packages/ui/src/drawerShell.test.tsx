import { StrictMode, useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { DrawerShell } from './DrawerShell';
import { DRAWER_HOST_CLASS, DrawerHostContext, DrawerLayer } from './DrawerLayer';

afterEach(() => {
  cleanup();
});

/** Two drawers that open in `order` and close themselves, each with a new `onClose` on every render. */
function Two(props: { readonly order: readonly ['a' | 'b', 'a' | 'b']; readonly closed: (id: string) => void }): ReactElement {
  const [open, setOpen] = useState<readonly string[]>([]);
  const [, setTick] = useState(0);
  const drawer = (id: string): ReactElement => (
    <DrawerShell key={id} title={id} testId={`drawer-${id}`} onClose={() => { props.closed(id); setOpen((ids) => ids.filter((o) => o !== id)); }}>
      {id}
    </DrawerShell>
  );
  return (
    <StrictMode>
      <button type="button" onClick={() => { setOpen((ids) => [...ids, props.order[ids.length] ?? 'a']); }}>open</button>
      <button type="button" onClick={() => { setTick((t) => t + 1); }}>render</button>
      {/* Rendered in a fixed place whatever the order they opened in. */}
      {open.includes('a') ? drawer('a') : null}
      {open.includes('b') ? drawer('b') : null}
    </StrictMode>
  );
}

const escape = (): void => { fireEvent.keyDown(window, { key: 'Escape' }); };

describe('DrawerShell Escape order', () => {
  it('closes the only drawer, as before', () => {
    const onClose = vi.fn();
    render(<StrictMode><DrawerShell title="One" onClose={onClose}>x</DrawerShell></StrictMode>);
    escape();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it.each([
    { order: ['a', 'b'] as const },
    { order: ['b', 'a'] as const },
  ])('closes the newest drawer first, then the older one ($order)', ({ order }) => {
    const closed = vi.fn<(id: string) => void>();
    render(<Two order={order} closed={closed} />);
    const opener = screen.getByText('open');
    fireEvent.click(opener);
    fireEvent.click(opener);
    // A render gives the drawers new `onClose` functions: the order stays the order they opened in.
    fireEvent.click(screen.getByText('render'));
    escape();
    expect(closed.mock.calls).toEqual([[order[1]]]);
    expect(screen.queryByTestId(`drawer-${order[1]}`)).toBeNull();
    escape();
    expect(closed.mock.calls).toEqual([[order[1]], [order[0]]]);
    escape();
    expect(closed).toHaveBeenCalledTimes(2);
  });
});

describe('DrawerLayer', () => {
  function Hosted(props: { readonly drawers: readonly string[] }): ReactElement {
    const [host, setHost] = useState<HTMLElement | null>(null);
    return (
      <DrawerHostContext value={host}>
        <header data-testid="page-header">header</header>
        <div ref={setHost} data-testid="host" className={DRAWER_HOST_CLASS} />
        {props.drawers.map((id) => (
          <DrawerLayer key={id} testId={`layer-${id}`}>
            <DrawerShell title={id} testId={`drawer-${id}`} onClose={vi.fn()}>{id}</DrawerShell>
          </DrawerLayer>
        ))}
      </DrawerHostContext>
    );
  }

  it('puts a drawer in the place its page keeps for drawers, newest last, and falls back to a fixed edge without one', () => {
    const { rerender } = render(<Hosted drawers={['a']} />);
    const host = screen.getByTestId('host');
    expect(host.contains(screen.getByTestId('drawer-a'))).toBe(true);
    expect(screen.getByTestId('layer-a').getAttribute('data-drawer-layer')).toBe('hosted');
    expect(screen.getByTestId('page-header').contains(screen.getByTestId('drawer-a'))).toBe(false);
    // Only the newest shows; the one under it stays mounted and comes back when the newest closes.
    expect(host.className).toContain('[&>*:not(:last-child)]:hidden');
    rerender(<Hosted drawers={['a', 'b']} />);
    expect([...host.children].map((el) => el.getAttribute('data-testid'))).toEqual(['layer-a', 'layer-b']);
    cleanup();
    render(<DrawerLayer testId="layer-alone"><span>alone</span></DrawerLayer>);
    const alone = screen.getByTestId('layer-alone');
    expect(alone.getAttribute('data-drawer-layer')).toBe('fixed');
    expect(alone.className).toContain('fixed');
  });
});

describe('DrawerShell header and focus', () => {
  it('names itself by its title, shows its facts row, takes focus when asked and gives it back on close', () => {
    function Opener(): ReactElement {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => { setOpen(!open); }}>Inspect</button>
          {open ? (
            <DrawerShell title="Architect" testId="drawer" autoFocus leading={<span data-testid="dot" />} meta={<span>Running · 12 s</span>} onClose={() => { setOpen(false); }}>body</DrawerShell>
          ) : null}
        </>
      );
    }
    render(<Opener />);
    const opener = screen.getByRole('button', { name: 'Inspect' });
    opener.focus();
    fireEvent.click(opener);
    const drawer = screen.getByTestId('drawer');
    expect(document.getElementById(drawer.getAttribute('aria-labelledby') ?? '')?.textContent).toBe('Architect');
    expect(screen.getByTestId('drawer-meta').textContent).toBe('Running · 12 s');
    expect(screen.getByTestId('dot')).toBeTruthy();
    expect(drawer.contains(document.activeElement)).toBe(true);
    escape();
    expect(screen.queryByTestId('drawer')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });
});
