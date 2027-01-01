import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { CardId, SessionCard } from '@prometheon/contracts';
import { makeCard } from '@prometheon/domain/testing';
import { FilterMenu, NO_BOARD_FACTS } from './FilterMenu';
import { NO_BOARD_FILTERS } from './types';
import type { BoardFactsContext, BoardFilters } from './types';

afterEach(cleanup);

function Menu(props: { readonly cards: readonly SessionCard[]; readonly facts?: BoardFactsContext }): ReactElement {
  const [filters, setFilters] = useState<BoardFilters>(NO_BOARD_FILTERS);
  const [open, setOpen] = useState(true);
  return (
    <>
      <FilterMenu cards={props.cards} filters={filters} onFiltersChange={setFilters} facts={props.facts ?? NO_BOARD_FACTS} open={open} onOpenChange={setOpen} />
      <output data-testid="filters">{JSON.stringify(filters)}</output>
    </>
  );
}

const CARDS: readonly SessionCard[] = [
  makeCard({ id: 'crd_1', code: 'K-1', assigned_agent_name: 'Coder', tags: ['web'], round: 1 }),
  makeCard({ id: 'crd_2', code: 'K-2', assigned_agent_name: 'Tester', tags: ['api'], round: 2, column: 'InProgress' }),
];
const menu = (): HTMLElement => screen.getByTestId('board-filter-menu');
const query = (): HTMLElement => screen.getByTestId('board-filter-query');
const listed = (): string[] => Array.from(menu().querySelectorAll('[role="menuitem"],[role="menuitemcheckbox"]')).map((item) => item.getAttribute('data-testid') ?? '');

describe('FilterMenu', () => {
  it('lists the properties that have something to choose between', () => {
    render(<Menu cards={CARDS} />);
    expect(listed()).toEqual(['board-filter-prop-agent', 'board-filter-prop-tag', 'board-filter-prop-round', 'board-filter-prop-state']);
    cleanup();
    // One round, one tag and one owner: only the State is left to filter by.
    render(<Menu cards={[makeCard({ code: 'K-1', tags: ['web'] }), makeCard({ code: 'K-2', tags: ['web'] })]} />);
    expect(listed()).toEqual(['board-filter-prop-state']);
  });

  it('narrows what is listed as the person types, finding values across the properties', () => {
    render(<Menu cards={CARDS} />);
    fireEvent.change(query(), { target: { value: 'te' } });
    // "State" by its name, "Tester" by its value.
    expect(listed()).toEqual(['board-filter-prop-state', 'board-filter-option-agent-Tester']);
    fireEvent.change(query(), { target: { value: 'zzz' } });
    expect(listed()).toEqual([]);
    expect(menu().textContent).toContain('Nothing matches these words.');
    fireEvent.change(query(), { target: { value: '' } });
    fireEvent.click(screen.getByTestId('board-filter-prop-agent'));
    expect(listed()).toEqual(['board-filter-back', 'board-filter-option-agent-Coder', 'board-filter-option-agent-Tester']);
    fireEvent.change(query(), { target: { value: 'cod' } });
    expect(listed()).toEqual(['board-filter-back', 'board-filter-option-agent-Coder']);
  });

  it('ticks a value at once and keeps the menu open; Backspace on an empty field goes back', () => {
    render(<Menu cards={CARDS} />);
    fireEvent.click(screen.getByTestId('board-filter-prop-round'));
    fireEvent.click(screen.getByTestId('board-filter-option-round-2'));
    expect(screen.getByTestId('filters').textContent).toContain('"rounds":[2]');
    expect(screen.getByTestId('board-filter-option-round-2').getAttribute('aria-checked')).toBe('true');
    fireEvent.keyDown(query(), { key: 'Backspace' });
    expect(listed()[0]).toBe('board-filter-prop-agent');
    // The property says how many of its values are chosen.
    expect(screen.getByTestId('board-filter-prop-round').textContent).toContain('1');
  });

  it('walks the items with the arrow keys from the field, and Enter picks the first item', () => {
    render(<Menu cards={CARDS} />);
    expect(document.activeElement).toBe(query());
    fireEvent.keyDown(query(), { key: 'ArrowDown' });
    expect(document.activeElement).toBe(screen.getByTestId('board-filter-prop-agent'));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(screen.getByTestId('board-filter-prop-tag'));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'ArrowUp' });
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(query());
    fireEvent.change(query(), { target: { value: 'tag' } });
    fireEvent.keyDown(query(), { key: 'Enter' });
    expect(listed()).toEqual(['board-filter-back', 'board-filter-option-tag-api', 'board-filter-option-tag-web']);
  });

  it('counts the State values with the Board facts, and offers Taken back only with such a card', () => {
    const facts: BoardFactsContext = { ...NO_BOARD_FACTS, sessionStatus: 'Running', workedNow: new Set<CardId>(['crd_2']), pendingQuestions: { crd_1: 1 } };
    render(<Menu cards={CARDS} facts={facts} />);
    fireEvent.click(screen.getByTestId('board-filter-prop-state'));
    expect(screen.getByTestId('board-filter-option-state-needs_you').textContent).toBe('Needs you1');
    expect(screen.getByTestId('board-filter-option-state-running').textContent).toBe('Running now1');
    expect(screen.queryByTestId('board-filter-taken-back')).toBeNull();
    cleanup();
    render(<Menu cards={[...CARDS, makeCard({ code: 'K-3', column: 'Done', taken_back_delivery_id: 'dlv_1' })]} />);
    fireEvent.click(screen.getByTestId('board-filter-prop-state'));
    fireEvent.click(screen.getByTestId('board-filter-taken-back'));
    expect(screen.getByTestId('filters').textContent).toContain('"needs":["taken_back"]');
  });
});
