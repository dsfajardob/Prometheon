import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CreateSessionCardRequest, Session, SessionCard } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { Toaster, clearToasts } from '@prometheon/ui';
import { CardEditDialog } from './CardEditDialog';

const EXISTING = makeCard({ id: 'crd_K-6', code: 'K-6', session_id: 'ses_compose' });

/** A daemon that adds every card it is sent as the next K- code. */
function stubAdd() {
  let next = 7;
  let cards: SessionCard[] = [EXISTING];
  const addCard = vi.fn((sessionId: string, req: CreateSessionCardRequest): Promise<Session | null> => {
    const code = `K-${String(next)}`;
    next += 1;
    cards = [...cards, makeCard({ id: `crd_${code}`, code, session_id: sessionId, title: req.title })];
    const updated = makeSession({ id: sessionId, cards });
    useSessionStore.setState({ sessions: [updated] });
    return Promise.resolve(updated);
  });
  useSessionStore.setState({ addCard, sessions: [makeSession({ id: 'ses_compose', cards })] });
  return addCard;
}

function open(sessionId = 'ses_compose', card: SessionCard | null = null, onClose: () => void = vi.fn()): void {
  render(
    <>
      <CardEditDialog session={makeSession({ id: sessionId, cards: [EXISTING] })} agents={[]} card={card} folders={[]} onClose={onClose} />
      <Toaster />
    </>,
  );
}

const field = (testId: string): HTMLInputElement | HTMLTextAreaElement => {
  const el = screen.getByTestId(testId);
  if (!(el instanceof HTMLInputElement) && !(el instanceof HTMLTextAreaElement)) throw new Error(`${testId} is not a field`);
  return el;
};
const type = (testId: string, value: string): void => { fireEvent.change(field(testId), { target: { value } }); };

beforeEach(() => {
  useSessionStore.getState().reset();
  clearToasts();
});
afterEach(() => {
  cleanup();
  clearToasts();
});

describe('the card composer', () => {
  it('creates the card with Mod Enter from any field and closes', async () => {
    const addCard = stubAdd();
    const onClose = vi.fn();
    open('ses_compose', null, onClose);
    expect(document.activeElement).toBe(screen.getByPlaceholderText('Card title...'));
    type('card-edit-title', 'Download button');
    type('board-add-card-ac', 'It downloads');
    fireEvent.keyDown(field('board-add-card-ac'), { key: 'Enter', metaKey: true });
    await waitFor(() => { expect(onClose).toHaveBeenCalledTimes(1); });
    expect(addCard).toHaveBeenCalledWith('ses_compose', expect.objectContaining({ title: 'Download button', acceptance_criteria: 'It downloads', column: 'Backlog' }));
    // A plain Enter in a text area is a new line, not a save.
    addCard.mockClear();
    cleanup();
    open();
    type('card-edit-title', 'Another');
    fireEvent.keyDown(field('card-edit-brief'), { key: 'Enter' });
    expect(addCard).not.toHaveBeenCalled();
  });

  it('with Create more stays open: the texts go, the pills stay, and it says which card was added', async () => {
    const addCard = stubAdd();
    const onClose = vi.fn();
    open('ses_compose', null, onClose);
    fireEvent.click(screen.getByTestId('card-edit-create-more'));
    type('card-edit-title', 'First card');
    type('card-edit-brief', 'Do the first thing');
    type('board-add-card-ac', 'One\nTwo');
    type('card-edit-tags', 'web');
    type('board-add-card-deps', 'K-6');
    fireEvent.click(screen.getByTestId('card-edit-save'));
    expect((await screen.findByTestId('prometheon-toaster')).textContent).toContain('K-7 added to the Backlog');
    expect(onClose).not.toHaveBeenCalled();
    expect(field('card-edit-title').value).toBe('');
    expect(field('card-edit-brief').value).toBe('');
    expect(field('board-add-card-ac').value).toBe('');
    expect(field('card-edit-tags').value).toBe('web');
    expect(field('board-add-card-deps').value).toBe('K-6');
    expect(document.activeElement).toBe(field('card-edit-title'));

    type('card-edit-title', 'Second card');
    fireEvent.click(screen.getByTestId('card-edit-save'));
    await waitFor(() => { expect(screen.getByTestId('prometheon-toaster').textContent).toContain('K-8 added to the Backlog'); });
    expect(addCard).toHaveBeenLastCalledWith('ses_compose', expect.objectContaining({ title: 'Second card', tags: ['web'], depends_on_codes: ['K-6'] }));
    // The switch is remembered for the app's run; put it back.
    fireEvent.click(screen.getByTestId('card-edit-create-more'));
    expect(screen.getByTestId('card-edit-create-more').getAttribute('aria-checked')).toBe('false');
  });

  it('keeps a typed new card when it is closed, brings it back, and forgets it once created', async () => {
    stubAdd();
    const onClose = vi.fn();
    open('ses_compose', null, onClose);
    type('card-edit-title', 'Half typed');
    type('board-add-card-ac', 'Keeps this');
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(onClose).toHaveBeenCalledTimes(1);
    cleanup();

    open();
    expect(field('card-edit-title').value).toBe('Half typed');
    expect(field('board-add-card-ac').value).toBe('Keeps this');
    cleanup();
    // The draft is this session's only.
    open('ses_elsewhere');
    expect(field('card-edit-title').value).toBe('');
    cleanup();

    const closed = vi.fn();
    open('ses_compose', null, closed);
    fireEvent.click(screen.getByTestId('card-edit-save'));
    await waitFor(() => { expect(closed).toHaveBeenCalledTimes(1); });
    cleanup();
    open();
    expect(field('card-edit-title').value).toBe('');
  });

  it('shows a refusal in place and keeps what was typed', async () => {
    const addCard = vi.fn((): Promise<Session | null> => {
      useSessionStore.setState({ errorMessage: 'Remove the secret value before saving.' });
      return Promise.resolve(null);
    });
    useSessionStore.setState({ addCard });
    const onClose = vi.fn();
    open('ses_refused', null, onClose);
    type('card-edit-title', 'With a key in it');
    fireEvent.submit(field('card-edit-title'));
    expect((await screen.findByTestId('card-edit-error')).textContent).toBe('Remove the secret value before saving.');
    expect(field('card-edit-title').value).toBe('With a key in it');
    expect(onClose).not.toHaveBeenCalled();
  });

  it('edits a Backlog card in the same layout and sends only what changed', async () => {
    const card = makeCard({ id: 'crd_K-3', code: 'K-3', session_id: 'ses_edit', title: 'Old title', tags: ['web'], depends_on_codes: [] });
    const updateCard = vi.fn((): Promise<Session | null> => Promise.resolve(makeSession({ id: 'ses_edit', cards: [card] })));
    const editCardDependency = vi.fn((): Promise<string | null> => Promise.resolve(null));
    useSessionStore.setState({ updateCard, editCardDependency, sessions: [makeSession({ id: 'ses_edit', cards: [card] })] });
    const onClose = vi.fn();
    open('ses_edit', card, onClose);
    expect(screen.getByText('Edit K-3')).toBeTruthy();
    expect(screen.queryByTestId('card-edit-create-more')).toBeNull();
    expect(screen.queryByTestId('board-add-card-owner')).toBeNull();
    type('card-edit-title', 'New title');
    await act(async () => { fireEvent.click(screen.getByTestId('card-edit-save')); await Promise.resolve(); });
    await waitFor(() => { expect(onClose).toHaveBeenCalledTimes(1); });
    expect(updateCard).toHaveBeenCalledWith('ses_edit', 'crd_K-3', { title: 'New title' });
    expect(editCardDependency).not.toHaveBeenCalled();
  });
});
