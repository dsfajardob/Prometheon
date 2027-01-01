import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useKeepReadingPlace } from './useKeepReadingPlace';

// jsdom lays nothing out: the scroller is said to hold more than it shows.
const holdsMore = (el: HTMLElement | null): void => {
  if (el === null) return;
  Object.defineProperty(el, 'scrollHeight', { configurable: true, value: 2_000 });
  Object.defineProperty(el, 'clientHeight', { configurable: true, value: 300 });
};

function Feed(props: { readonly rows: readonly string[] }): ReactElement {
  const listRef = useKeepReadingPlace(`${String(props.rows.length)}|${props.rows[0] ?? ''}`);
  return (
    <div ref={holdsMore} data-testid="scroller" style={{ overflowY: 'auto', overflowAnchor: 'none', height: 300 }}>
      <ul ref={listRef} data-testid="list">{props.rows.map((row) => <li key={row}>{row}</li>)}</ul>
    </div>
  );
}

// jsdom lays nothing out: each row is 40 px tall, the scroller's top at 0, moved by its scrollTop.
const ROW = 40;
beforeEach(() => {
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function rect(this: Element): DOMRect {
    const scroller = document.querySelector('[data-testid="scroller"]');
    const scrolled = scroller instanceof HTMLElement ? scroller.scrollTop : 0;
    if (this === scroller) return DOMRect.fromRect({ x: 0, y: 0, width: 300, height: 300 });
    const list = this.parentElement?.dataset['testid'] === 'list' ? this.parentElement : null;
    if (this instanceof HTMLElement && this.dataset['testid'] === 'list') return DOMRect.fromRect({ x: 0, y: -scrolled, width: 300, height: this.children.length * ROW });
    const index = list === null ? 0 : Array.from(list.children).indexOf(this);
    return DOMRect.fromRect({ x: 0, y: index * ROW - scrolled, width: 300, height: ROW });
  });
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const readTo = (top: number): HTMLElement => {
  const scroller = screen.getByTestId('scroller');
  scroller.scrollTop = top;
  fireEvent.scroll(scroller);
  return scroller;
};

describe('useKeepReadingPlace (newest on top)', () => {
  it('keeps the row under a reader further down where it is when new ones come on top', () => {
    const { rerender } = render(<Feed rows={['c', 'b', 'a']} />);
    const scroller = readTo(80);
    rerender(<Feed rows={['e', 'd', 'c', 'b', 'a']} />);
    expect(scroller.scrollTop).toBe(160);
  });

  it('keeps it too when rows above it go (a block that leaves, a capped feed)', () => {
    const { rerender } = render(<Feed rows={['x', 'c', 'b', 'a']} />);
    const scroller = readTo(120);
    rerender(<Feed rows={['c', 'b', 'a']} />);
    expect(scroller.scrollTop).toBe(80);
  });

  it('leaves the newest in sight when the list was moved to its top just before a row came (a send)', () => {
    const { rerender } = render(<Feed rows={['c', 'b', 'a']} />);
    const scroller = readTo(80);
    scroller.scrollTop = 0;
    rerender(<Feed rows={['d', 'c', 'b', 'a']} />);
    expect(scroller.scrollTop).toBe(0);
  });

  it('shows the new rows to a reader at the top', () => {
    const { rerender } = render(<Feed rows={['b', 'a']} />);
    const scroller = readTo(0);
    rerender(<Feed rows={['c', 'b', 'a']} />);
    expect(scroller.scrollTop).toBe(0);
  });
});
