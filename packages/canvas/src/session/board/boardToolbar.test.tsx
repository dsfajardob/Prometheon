import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { SessionCard } from '@prometheon/contracts';
import { makeCard } from '@prometheon/domain/testing';
import { BoardToolbar, BoardNoMatches, useBoardFilters } from './BoardToolbar';
import { filterCards } from './boardView';
import { NO_BOARD_FACTS } from './FilterMenu';
import { DEFAULT_BOARD_DISPLAY, NO_BOARD_FILTERS } from './types';
import type { BoardDisplay } from './types';

afterEach(cleanup);

const CARDS: readonly SessionCard[] = [
  makeCard({ id: 'crd_1', code: 'K-1', title: 'Download button', assigned_agent_name: 'Coder', tags: ['web'], round: 1 }),
  makeCard({ id: 'crd_2', code: 'K-2', title: 'API endpoint', assigned_agent_name: 'Tester', tags: ['api'], round: 2 }),
  makeCard({ id: 'crd_3', code: 'K-3', title: 'Docs page', assigned_agent_name: null, tags: ['web'], round: 2 }),
];

/** The toolbar over the list of cards its filters let through, as the Board wires it. */
function Harness(props: { readonly sessionId?: string }): ReactElement {
  const [filters, setFilters] = useBoardFilters(props.sessionId ?? 'ses_toolbar');
  const [display, setDisplay] = useState<BoardDisplay>(DEFAULT_BOARD_DISPLAY);
  const [filterOpen, setFilterOpen] = useState(false);
  const [displayOpen, setDisplayOpen] = useState(false);
  const shown = filterCards(CARDS, filters, NO_BOARD_FACTS);
  return (
    <>
      <BoardToolbar
        cards={CARDS}
        severalFolders={false}
        filters={filters}
        onFiltersChange={setFilters}
        display={display}
        onDisplayChange={setDisplay}
        filterOpen={filterOpen}
        onFilterOpenChange={setFilterOpen}
        displayOpen={displayOpen}
        onDisplayOpenChange={setDisplayOpen}
      />
      <p data-testid="shown">{shown.map((c) => c.code).join(' ')}</p>
      {shown.length === 0 ? <BoardNoMatches onClear={() => { setFilters(NO_BOARD_FILTERS); }} /> : null}
    </>
  );
}

const shown = (): string => screen.getByTestId('shown').textContent ?? '';
const pick = (property: string, value: string): void => {
  if (screen.queryByTestId('board-filter-menu') === null) fireEvent.click(screen.getByTestId('board-filter-button'));
  if (screen.queryByTestId('board-filter-back') !== null) fireEvent.click(screen.getByTestId('board-filter-back'));
  fireEvent.click(screen.getByTestId(`board-filter-prop-${property}`));
  fireEvent.click(screen.getByTestId(`board-filter-option-${property}-${value}`));
};

describe('BoardToolbar', () => {
  it('adds a chip for a chosen value and narrows the cards; a second value reads "is any of"', () => {
    render(<Harness sessionId="ses_chips" />);
    expect(shown()).toBe('K-1 K-2 K-3');
    pick('agent', 'Coder');
    const chip = screen.getByTestId('board-filter-chip-agent');
    expect(chip.textContent).toBe('AgentisCoder');
    expect(shown()).toBe('K-1');
    // The menu stays open for the next tick.
    fireEvent.click(screen.getByTestId('board-filter-option-agent-Tester'));
    expect(screen.getByTestId('board-filter-chip-agent').textContent).toContain('is any of');
    expect(screen.getByTestId('board-filter-chip-agent-values').textContent).toBe('Coder, Tester');
    expect(shown()).toBe('K-1 K-2');
  });

  it('reopens the value list from the chip, with the chosen values ticked', () => {
    render(<Harness sessionId="ses_reopen" />);
    pick('tag', 'web');
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('board-filter-menu')).toBeNull();
    fireEvent.click(screen.getByTestId('board-filter-chip-tag-values'));
    const menu = screen.getByTestId('board-filter-chip-tag-menu');
    expect(within(menu).getByTestId('board-filter-option-tag-web').getAttribute('aria-checked')).toBe('true');
    expect(within(menu).getByTestId('board-filter-option-tag-api').getAttribute('aria-checked')).toBe('false');
    // Opened on one property: no list of properties, no way back to it.
    expect(within(menu).queryByTestId('board-filter-back')).toBeNull();
    fireEvent.click(within(menu).getByTestId('board-filter-option-tag-api'));
    expect(shown()).toBe('K-1 K-2 K-3');
    fireEvent.click(within(menu).getByTestId('board-filter-option-tag-web'));
    expect(screen.getByTestId('board-filter-chip-tag-values').textContent).toBe('api');
    expect(shown()).toBe('K-2');
  });

  it('removes one chip with its cross, and all of them with Clear, which keeps the search', () => {
    render(<Harness sessionId="ses_clear" />);
    pick('agent', 'none');
    expect(shown()).toBe('K-3');
    expect(screen.getByTestId('board-filter-chip-agent-values').textContent).toBe('No owner');
    fireEvent.click(screen.getByTestId('board-filter-chip-agent-remove'));
    expect(screen.queryByTestId('board-filter-chip-agent')).toBeNull();
    expect(screen.queryByTestId('board-filter-clear')).toBeNull();

    fireEvent.change(screen.getByTestId('board-search'), { target: { value: 'page' } });
    pick('round', '2');
    expect(shown()).toBe('K-3');
    fireEvent.click(screen.getByTestId('board-filter-clear'));
    expect(screen.queryByTestId('board-filter-chip-round')).toBeNull();
    expect(screen.getByTestId<HTMLInputElement>('board-search').value).toBe('page');
    expect(shown()).toBe('K-3');
  });

  it('treats the search as one of the filters: it narrows, Esc empties it, and no match says so', () => {
    render(<Harness sessionId="ses_search" />);
    const search = screen.getByPlaceholderText('Search by title or ID');
    fireEvent.change(search, { target: { value: 'k-2' } });
    expect(shown()).toBe('K-2');
    fireEvent.change(search, { target: { value: 'nothing like it' } });
    expect(screen.getByTestId('board-filter-none').textContent).toContain('No cards match these filters.');
    fireEvent.click(screen.getByTestId('board-filter-none-clear'));
    expect(shown()).toBe('K-1 K-2 K-3');
    fireEvent.change(search, { target: { value: 'docs' } });
    fireEvent.keyDown(search, { key: 'Escape' });
    expect(screen.getByTestId<HTMLInputElement>('board-search').value).toBe('');
  });

  it('keeps a session filters when the Board is left and opened again', () => {
    const first = render(<Harness sessionId="ses_kept" />);
    pick('agent', 'Tester');
    first.unmount();
    render(<Harness sessionId="ses_kept" />);
    expect(screen.getByTestId('board-filter-chip-agent-values').textContent).toBe('Tester');
    expect(shown()).toBe('K-2');
    cleanup();
    render(<Harness sessionId="ses_other" />);
    expect(screen.queryByTestId('board-filter-chip-agent')).toBeNull();
  });

  it('opens Display from its button and Filter from its button, one at a time', () => {
    render(<Harness sessionId="ses_open" />);
    fireEvent.click(screen.getByTestId('board-display-button'));
    expect(screen.getByTestId('board-display-popover')).toBeTruthy();
    act(() => { fireEvent.mouseDown(document.body); });
    expect(screen.queryByTestId('board-display-popover')).toBeNull();
    fireEvent.click(screen.getByTestId('board-filter-button'));
    expect(screen.getByTestId('board-filter-menu')).toBeTruthy();
  });
});
