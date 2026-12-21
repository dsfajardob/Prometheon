import { StrictMode, useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { DrawerShell } from './DrawerShell';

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
