import type { ReactElement } from 'react';
import { act, cleanup, createEvent, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ALL_BOARD_COLUMNS } from '@prometheon/contracts';
import type { BoardColumn, SessionCard } from '@prometheon/contracts';
import { makeCard } from '@prometheon/domain/testing';
import { Toaster, clearToasts } from '@prometheon/ui';
import { dragStartRule, dropVerdict, useBoardDrag } from './useBoardDrag';
import type { DropVerdict } from './useBoardDrag';

afterEach(() => { cleanup(); clearToasts(); });

const card = (column: BoardColumn, extra: Partial<SessionCard> = {}): SessionCard => makeCard({ code: `K-${column}`, column, ...extra });
const TAKEN_BACK: Partial<SessionCard> = { taken_back_delivery_id: 'dlv_1' };

/** Every stage pair's verdict for a card, in `ALL_BOARD_COLUMNS` order. */
const row = (c: SessionCard, canRedo: boolean): readonly DropVerdict[] => ALL_BOARD_COLUMNS.map((target) => dropVerdict(c, target, canRedo));

describe('drag rules (W8-BOARD §5.6)', () => {
  it('lets a person move a card only back to the Backlog; its own stage cancels; nothing else takes it', () => {
    //                                   Backlog   InProgress ToTest    HumanReview Done      Blocked
    expect(row(card('InProgress'), false)).toEqual(['return', 'cancel', 'refuse', 'refuse', 'refuse', 'refuse']);
    expect(row(card('ToTest'), false)).toEqual(['return', 'refuse', 'cancel', 'refuse', 'refuse', 'refuse']);
    expect(row(card('HumanReview'), true)).toEqual(['return', 'refuse', 'refuse', 'cancel', 'refuse', 'refuse']);
    expect(row(card('Blocked'), false)).toEqual(['return', 'refuse', 'refuse', 'refuse', 'refuse', 'cancel']);
    // A taken-back Done card goes back while it can be redone; any other Done card stays.
    expect(row(card('Done', TAKEN_BACK), true)).toEqual(['back_to_backlog', 'refuse', 'refuse', 'refuse', 'cancel', 'refuse']);
    expect(row(card('Done', TAKEN_BACK), false)).toEqual(['refuse', 'refuse', 'refuse', 'refuse', 'cancel', 'refuse']);
    expect(row(card('Done'), true)).toEqual(['refuse', 'refuse', 'refuse', 'refuse', 'cancel', 'refuse']);
    // Backlog and integration cards do not drag at all.
    expect(row(card('Backlog'), true)).toEqual(['cancel', 'refuse', 'refuse', 'refuse', 'refuse', 'refuse']);
    expect(row(card('InProgress', { kind: 'integration' }), true)).toEqual(['refuse', 'cancel', 'refuse', 'refuse', 'refuse', 'refuse']);
  });

  it('says which cards drag, which refuse as the drag starts, and which never drag', () => {
    expect(dragStartRule(card('InProgress'), false)).toBe('drag');
    expect(dragStartRule(card('Done', TAKEN_BACK), true)).toBe('drag');
    expect(dragStartRule(card('Done', TAKEN_BACK), false)).toBe('refuse');
    expect(dragStartRule(card('Done'), true)).toBe('refuse');
    expect(dragStartRule(card('Backlog'), true)).toBe('none');
    expect(dragStartRule(card('HumanReview', { kind: 'integration' }), true)).toBe('none');
  });
});

const COLUMNS: readonly BoardColumn[] = ['Backlog', 'InProgress', 'HumanReview', 'Done'];

function Lanes(props: { readonly cards: readonly SessionCard[]; readonly canRedo: boolean; readonly onReturn: (c: SessionCard) => void; readonly onBack: (c: SessionCard) => void }): ReactElement {
  const drag = useBoardDrag({ canRedo: props.canRedo, onReturn: props.onReturn, onBackToBacklog: props.onBack });
  return (
    <div>
      {COLUMNS.map((column) => (
        <div key={column} data-testid={`col-${column}`} data-look={drag.columnLook(column) ?? 'rest'} {...drag.columnProps(column)}>
          {drag.refusedHere(column) ? <p data-testid={`runs-${column}`}>The run moves cards here</p> : null}
          {props.cards.filter((c) => c.column === column).map((c) => (
            <div key={c.id} data-testid={`card-${c.code}`} data-state={drag.cardPartState(c)} {...drag.cardProps(c)}>{c.code}</div>
          ))}
        </div>
      ))}
    </div>
  );
}

/** A drag event with a data transfer the browser would give. */
function dragEvent(kind: 'dragStart' | 'dragOver' | 'drop', el: HTMLElement): Event {
  const event = createEvent[kind](el);
  const data = { setData: vi.fn(), getData: vi.fn(() => ''), effectAllowed: 'none', dropEffect: 'none', setDragImage: vi.fn() };
  Object.defineProperty(event, 'dataTransfer', { value: data });
  return event;
}
function fire(kind: 'dragStart' | 'dragOver' | 'drop', el: HTMLElement): Event {
  const event = dragEvent(kind, el);
  act(() => { fireEvent(el, event); });
  return event;
}

describe('dragging on the Board', () => {
  const inProgress = card('InProgress', { code: 'K-2' });
  const done = card('Done', { code: 'K-9' });
  const takenBack = card('Done', { code: 'K-8', ...TAKEN_BACK });
  const backlog = card('Backlog', { code: 'K-1' });

  it('shows before the drop what the Backlog takes and that the other stages refuse', () => {
    const onReturn = vi.fn<(c: SessionCard) => void>();
    render(<Lanes cards={[backlog, inProgress, done]} canRedo onReturn={onReturn} onBack={vi.fn()} />);
    expect(screen.getByTestId('card-K-1').getAttribute('draggable')).toBe('false');
    expect(screen.getByTestId('card-K-2').getAttribute('draggable')).toBe('true');
    fire('dragStart', screen.getByTestId('card-K-2'));
    expect(screen.getByTestId('card-K-2').getAttribute('data-state')).toBe('dragging');
    expect(COLUMNS.map((c) => screen.getByTestId(`col-${c}`).getAttribute('data-look'))).toEqual(['target', 'source', 'refused', 'refused']);
    // Over the Backlog the drop is accepted; over a refused stage it is not, and that stage says why.
    expect(fire('dragOver', screen.getByTestId('col-Backlog')).defaultPrevented).toBe(true);
    const over = fire('dragOver', screen.getByTestId('col-HumanReview'));
    expect(over.defaultPrevented).toBe(false);
    expect(screen.getByTestId('runs-HumanReview').textContent).toBe('The run moves cards here');
    expect(screen.queryByTestId('runs-Backlog')).toBeNull();
    // A drop there (if the browser let one through) asks for nothing.
    fire('drop', screen.getByTestId('col-HumanReview'));
    expect(onReturn).not.toHaveBeenCalled();
    expect(screen.getByTestId('col-Backlog').getAttribute('data-look')).toBe('rest');
  });

  it('a drop on the Backlog asks for the Return dialog; a drop on its own stage cancels', () => {
    const onReturn = vi.fn<(c: SessionCard) => void>();
    render(<Lanes cards={[backlog, inProgress]} canRedo={false} onReturn={onReturn} onBack={vi.fn()} />);
    fire('dragStart', screen.getByTestId('card-K-2'));
    fire('drop', screen.getByTestId('col-InProgress'));
    expect(onReturn).not.toHaveBeenCalled();
    fire('dragStart', screen.getByTestId('card-K-2'));
    fire('dragOver', screen.getByTestId('col-Backlog'));
    fire('drop', screen.getByTestId('col-Backlog'));
    expect(onReturn.mock.calls.map(([c]) => c.code)).toEqual(['K-2']);
  });

  it('a taken-back Done card dropped on the Backlog goes back; any other Done card refuses its drag with a word', async () => {
    const onBack = vi.fn<(c: SessionCard) => void>();
    render(<><Lanes cards={[backlog, done, takenBack]} canRedo onReturn={vi.fn()} onBack={onBack} /><Toaster /></>);
    fire('dragStart', screen.getByTestId('card-K-8'));
    fire('drop', screen.getByTestId('col-Backlog'));
    expect(onBack.mock.calls.map(([c]) => c.code)).toEqual(['K-8']);
    const start = fire('dragStart', screen.getByTestId('card-K-9'));
    expect(start.defaultPrevented).toBe(true);
    expect(await screen.findByText('A Done card stays Done')).toBeTruthy();
    expect(screen.getByTestId('col-Backlog').getAttribute('data-look')).toBe('rest');
  });
});
