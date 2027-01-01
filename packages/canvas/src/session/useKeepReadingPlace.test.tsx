import { useRef } from 'react';
import type { ReactElement } from 'react';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { useKeepReadingPlace } from './useKeepReadingPlace';

function Feed(props: { readonly rows: readonly string[] }): ReactElement {
  const listRef = useRef<HTMLUListElement>(null);
  useKeepReadingPlace(listRef, `${String(props.rows.length)}|${props.rows[0] ?? ''}`);
  return (
    <div data-testid="scroller" style={{ overflowY: 'auto', overflowAnchor: 'none', height: 300 }}>
      <ul ref={listRef} data-testid="list">{props.rows.map((row) => <li key={row}>{row}</li>)}</ul>
    </div>
  );
}

// jsdom lays nothing out: each row counts 40 px and the list's top is where the test puts it.
function layout(listTop: number): void {
  const list = screen.getByTestId('list');
  Object.defineProperty(list, 'offsetHeight', { configurable: true, get: () => list.children.length * 40 });
  list.getBoundingClientRect = (): DOMRect => DOMRect.fromRect({ x: 0, y: listTop, width: 300, height: list.children.length * 40 });
  screen.getByTestId('scroller').getBoundingClientRect = (): DOMRect => DOMRect.fromRect({ x: 0, y: 0, width: 300, height: 300 });
}

describe('useKeepReadingPlace (newest on top)', () => {
  afterEach(() => { cleanup(); });

  it('keeps the rows under a reader further down where they are when new ones come on top', () => {
    const { rerender } = render(<Feed rows={['b', 'a']} />);
    layout(-200);
    rerender(<Feed rows={['c', 'b', 'a']} />);
    const scroller = screen.getByTestId('scroller');
    scroller.scrollTop = 200;
    rerender(<Feed rows={['e', 'd', 'c', 'b', 'a']} />);
    expect(scroller.scrollTop).toBe(280);
  });

  it('shows the new rows to a reader at the top', () => {
    const { rerender } = render(<Feed rows={['b', 'a']} />);
    layout(0);
    const scroller = screen.getByTestId('scroller');
    scroller.scrollTop = 0;
    rerender(<Feed rows={['c', 'b', 'a']} />);
    expect(scroller.scrollTop).toBe(0);
  });
});
