import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { DropdownMenuItem } from '@prometheon/ui';
import { BoardColumnHeader } from './BoardColumnHeader';
import { HiddenStages } from './HiddenStages';

afterEach(cleanup);

describe('BoardColumnHeader', () => {
  it('shows the stage glyph, the title with its tone and the count; a filtered count says of how many', () => {
    render(<BoardColumnHeader column="HumanReview" shownCount={3} totalCount={3} />);
    expect(screen.getByTestId('board-col-glyph-HumanReview').getAttribute('data-shape')).toBe('three_quarters');
    const title = screen.getByText('Human review');
    expect(title.getAttribute('data-part')).toBe('board-column-title');
    expect(title.getAttribute('data-tone')).toBe('warning');
    const count = screen.getByTestId('board-col-count-HumanReview');
    expect(count.textContent).toBe('3');
    expect(count.getAttribute('title')).toBeNull();
    cleanup();
    render(<BoardColumnHeader column="Done" shownCount={3} totalCount={12} />);
    expect(screen.getByTestId('board-col-count-Done').getAttribute('title')).toBe('3 of 12 cards');
    expect(screen.getByText('Done').getAttribute('data-tone')).toBe('success');
  });

  it('has a + only when it can add a card, with its key in the tooltip', () => {
    const onAdd = vi.fn();
    render(<BoardColumnHeader column="Backlog" shownCount={0} totalCount={0} onAdd={onAdd} />);
    const add = screen.getByTestId('board-add-card-toggle');
    expect(add.getAttribute('aria-label')).toBe('Add card');
    fireEvent.mouseEnter(add.parentElement ?? add);
    expect(screen.getByRole('tooltip').textContent).toBe('Add card N');
    fireEvent.click(add);
    expect(onAdd).toHaveBeenCalledTimes(1);
    // The Backlog cannot be hidden: with nothing else to offer it has no menu.
    expect(screen.queryByTestId('board-col-menu-Backlog')).toBeNull();
    cleanup();
    render(<BoardColumnHeader column="InProgress" shownCount={1} totalCount={1} />);
    expect(screen.queryByTestId('board-add-card-toggle')).toBeNull();
  });

  it('offers Hide stage only when it can hide, and the extra items it is given', () => {
    const onHide = vi.fn();
    render(
      <BoardColumnHeader
        column="Done"
        shownCount={2}
        totalCount={2}
        onHide={onHide}
        menuExtra={<DropdownMenuItem testId="board-backlog-all">Send all</DropdownMenuItem>}
      />,
    );
    const trigger = screen.getByTestId('board-col-menu-Done');
    expect(trigger.getAttribute('aria-label')).toBe('Actions for Done');
    fireEvent.click(trigger);
    expect(screen.getByTestId('board-backlog-all')).toBeTruthy();
    fireEvent.click(screen.getByTestId('board-col-hide-Done'));
    expect(onHide).toHaveBeenCalledTimes(1);
    cleanup();
    render(<BoardColumnHeader column="ToTest" shownCount={0} totalCount={0} />);
    expect(screen.queryByTestId('board-col-menu-ToTest')).toBeNull();
  });

  it('says what the stage means to a pointer and to the keyboard', () => {
    render(<BoardColumnHeader column="Backlog" shownCount={0} totalCount={0} />);
    const hint = screen.getByTestId('board-col-hint-Backlog');
    expect(hint.tabIndex).toBe(0);
    act(() => { hint.focus(); });
    expect(screen.getByRole('tooltip').textContent).toBe('Cards wait here until a round picks them. Add and edit cards here.');
    act(() => { hint.blur(); });
    expect(screen.queryByRole('tooltip')).toBeNull();
  });
});

describe('HiddenStages', () => {
  it('lists each hidden stage with its count, and a click shows it again', () => {
    const onShow = vi.fn();
    render(<HiddenStages stages={[{ column: 'ToTest', count: 0 }, { column: 'Done', count: 8 }]} onShow={onShow} />);
    expect(screen.getByTestId('board-hidden-stages').textContent).toContain('Hidden stages');
    const done = screen.getByTestId('board-hidden-stage-Done');
    expect(done.textContent).toBe('Done8');
    fireEvent.click(done);
    expect(onShow).toHaveBeenCalledWith('Done');
  });

  it('draws nothing while every stage is shown', () => {
    render(<HiddenStages stages={[]} onShow={() => undefined} />);
    expect(screen.queryByTestId('board-hidden-stages')).toBeNull();
  });
});
