import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SessionPlanResponse, SessionViewProps } from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { CardDetailContext, CardDetailDrawer } from './CardDetailDrawer';
import { PlanView } from './PlanView';
import { criteriaLines, forgetCardDrafts } from './CardPanelAbout';

const S = 'ses_panel';
const SESSION = makeSession({ id: S, cards: [
  makeCard({ id: 'crd_1', session_id: S, code: 'A-1', title: 'Sign in', brief: 'People sign in with their email.', column: 'Backlog', acceptance_criteria: '- Logs in\n- Shows errors' }),
  makeCard({ id: 'crd_2', session_id: S, code: 'A-2', title: 'Profile', brief: 'A profile page.', column: 'InProgress', acceptance_criteria: 'Loads fast' }),
  makeCard({ id: 'crd_3', session_id: S, code: 'A-3', title: 'Logo', brief: 'The logo.', column: 'Done', acceptance_criteria: '1. Shows the logo', qa_passed: true }),
  makeCard({ id: 'crd_4', session_id: S, code: 'A-4', title: 'Footer', brief: 'The footer.', column: 'Done', acceptance_criteria: 'Has links', qa_passed: false }),
  makeCard({ id: 'crd_5', session_id: S, code: 'A-5', title: 'Search', brief: 'Search.', column: 'HumanReview', acceptance_criteria: 'Finds', asks_changed: true }),
  makeCard({ id: 'crd_6', session_id: S, code: 'A-6', title: 'Later', brief: 'Later.', column: 'Backlog', later: true }),
  makeCard({ id: 'crd_7', session_id: S, code: 'A-7', title: 'Export', brief: 'Export.', column: 'InProgress', acceptance_criteria: '## Must\n- [ ] Saves a file\n- [ ] Names it\n\n## Nice\n1. Opens it', qa_passed: false, asks_changed: true }),
  makeCard({ id: 'crd_8', session_id: S, code: 'A-8', title: 'Import', brief: 'Import.', column: 'Blocked', acceptance_criteria: 'Reads a file' }),
] });
const PLAN: SessionPlanResponse = {
  session_id: S, waves: [{ number: 1, card_codes: ['A-1', 'A-2'] }], edges: [], critical_path_codes: [], max_parallel_cards: 2,
  later_codes: [], waiting_on_blocked_codes: [], preselected_codes: [],
};
const client = {
  ...createSpec003ApiClient('http://daemon'),
  listAttention: vi.fn(async () => { throw new Error('offline'); }),
  getSessionPlan: vi.fn(async () => PLAN),
  updateSessionCard: vi.fn(async () => ({ ...SESSION, updated_at_utc_ms: SESSION.updated_at_utc_ms + 1 })),
  getConcurrencySettings: vi.fn(async () => ({ global_max_workers: 4 })),
};

/** Board or Plan with the card panel the session page opens for both. */
function Host(p: { readonly view: 'board' | 'plan' }): ReactElement {
  const sessions = useSessionStore((s) => s.sessions);
  const session = sessions[0] ?? SESSION;
  const [open, setOpen] = useState<string | null>(null);
  const props: SessionViewProps = { session, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['plan', 'board'], onAddTurn: () => {} };
  const card = session.cards.find((c) => c.id === open);
  return (
    <CardDetailContext value={setOpen}>
      {p.view === 'board' ? <BoardView {...props} /> : <PlanView {...props} />}
      {card !== undefined ? <CardDetailDrawer key={card.id} session={session} card={card} client={null} artifactsClient={null} invocations={[]} onInspectInvocation={() => {}} onClose={() => { setOpen(null); }} /> : null}
    </CardDetailContext>
  );
}

const panel = (): HTMLElement => screen.getByTestId('card-detail-drawer');
const criteriaOf = (): string[] => within(panel()).getAllByTestId(/^card-panel-criterion-/u).map((li) => li.textContent ?? '');

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.clearAllMocks();
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client });
});
afterEach(() => { cleanup(); useSessionStore.getState().reset(); forgetCardDrafts(); });

describe('The card panel Board and Plan share', () => {
  it('reads criteria one per line without their list marks or headings', () => {
    expect(criteriaLines('- a\n\n* b\n[x] c\n2) d\n  e  ')).toEqual(['a', 'b', 'c', 'd', 'e']);
    expect(criteriaLines('## Acceptance criteria\n- [ ] x\n- [x] y\n1. [ ] z\n2024. was a year')).toEqual(['x', 'y', 'z', '2024. was a year']);
    expect(criteriaLines(null)).toEqual([]);
  });

  it('opens the same panel from Board and from Plan, with the acceptance criteria near the top', async () => {
    for (const view of ['board', 'plan'] as const) {
      cleanup();
      render(<Host view={view} />);
      fireEvent.click(view === 'board' ? screen.getByTestId('board-card-open-A-1') : await screen.findByTestId('plan-card-A-1'));
      const about = within(panel()).getByTestId('card-panel-about');
      expect(within(about).getByTestId('card-panel-brief').textContent).toBe('People sign in with their email.');
      expect(criteriaOf()).toEqual(['Logs in', 'Shows errors']);
      expect(within(about).getByTestId('card-panel-criteria-count').textContent).toBe('2');
      expect(within(panel()).getByTestId('card-panel-column').textContent).toBe('Backlog');
      // What the card asks comes before its history.
      const tabs = within(panel()).getByRole('tablist');
      expect(about.compareDocumentPosition(tabs) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(within(panel()).getByTestId('card-panel-waits-for').textContent).toContain('nothing');
    }
  });

  it('edits the criteria of a card not started freely, sending only what changed', async () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    expect(document.activeElement).toBe(screen.getByTestId('card-panel-edit-brief'));
    expect(screen.queryByTestId('card-panel-change-note')).toBeNull();
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-0'), { target: { value: 'Logs in with email' } });
    fireEvent.click(screen.getByTestId('card-panel-remove-criterion-1'));
    fireEvent.click(screen.getByTestId('card-panel-add-criterion'));
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-1'), { target: { value: 'Remembers me' } });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    // Each line keeps its list mark; the one added takes its neighbour's.
    await waitFor(() => { expect(client.updateSessionCard).toHaveBeenCalledWith(S, 'crd_1', { acceptance_criteria: '- Logs in with email\n- Remembers me' }); });
    await waitFor(() => { expect(screen.queryByTestId('card-panel-editor')).toBeNull(); });
    expect(screen.queryByTestId('card-panel-saved')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('card-panel-edit'));

    // A change of the description alone leaves the criteria as they are written.
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    fireEvent.change(screen.getByTestId('card-panel-edit-brief'), { target: { value: 'People sign in.' } });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    await waitFor(() => { expect(client.updateSessionCard).toHaveBeenLastCalledWith(S, 'crd_1', { brief: 'People sign in.' }); });
  });

  it('closes the editor, not the panel, on Escape', async () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    fireEvent.keyDown(screen.getByTestId('card-panel-edit-criterion-0'), { key: 'Escape' });
    expect(screen.queryByTestId('card-panel-editor')).toBeNull();
    expect(screen.getByTestId('card-detail-drawer')).not.toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('card-panel-edit'));
    expect(client.updateSessionCard).not.toHaveBeenCalled();
  });

  it('rewrites only the criterion changed, keeping headings and marks as written', async () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-7'));
    expect(within(panel()).getAllByTestId('card-panel-criteria-heading').map((h) => h.textContent)).toEqual(['Must', 'Nice']);
    expect(criteriaOf()).toEqual(['Saves a file', 'Names it', 'Opens it']);
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    expect(screen.getAllByTestId('card-panel-edit-heading').map((h) => h.textContent)).toEqual(['Must', 'Nice']);
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-1'), { target: { value: 'Names it by date' } });
    fireEvent.keyDown(screen.getByTestId('card-panel-edit-criterion-2'), { key: 'Enter' });
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-3'), { target: { value: 'Shows where' } });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    const criteria = '## Must\n- [ ] Saves a file\n- [ ] Names it by date\n\n## Nice\n1. Opens it\n2. Shows where';
    await waitFor(() => { expect(client.updateSessionCard).toHaveBeenCalledWith(S, 'crd_7', { acceptance_criteria: criteria }); });
  });

  it('says when a change to a card out of the Backlog is worked to, from where the card stands', () => {
    const noteOf = (code: string): string => {
      cleanup();
      forgetCardDrafts();
      render(<Host view="board" />);
      fireEvent.click(screen.getByTestId(`board-card-open-${code}`));
      fireEvent.click(screen.getByTestId('card-panel-edit'));
      return screen.getByTestId('card-panel-change-note').textContent ?? '';
    };
    // Held by the run, queued or running: its next run reads it, when this one ends.
    expect(noteOf('A-2')).toContain("next run reads it, when this run ends");
    expect(noteOf('A-5')).toContain('after your review the card runs again with it');
    expect(noteOf('A-8')).toBe("The card's next run reads this change.");
    for (const code of ['A-2', 'A-5', 'A-8']) expect(noteOf(code)).not.toContain('working on');
  });

  it('says once saved when the change is worked to', async () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-2'));
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    fireEvent.change(screen.getByTestId('card-panel-edit-brief'), { target: { value: 'A profile page with a photo.' } });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    await waitFor(() => { expect(client.updateSessionCard).toHaveBeenCalledWith(S, 'crd_2', { brief: 'A profile page with a photo.' }); });
    expect((await screen.findByTestId('card-panel-saved')).textContent).toBe("Saved. The work going on now doesn't see this change: the card's next run reads it, when this run ends.");
  });

  it('keeps an open draft while the panel is away, as under the review page', () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-0'), { target: { value: 'Logs in fast' } });
    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    expect(screen.getByTestId<HTMLInputElement>('card-panel-edit-criterion-0').value).toBe('Logs in fast');
    fireEvent.click(screen.getByTestId('card-panel-cancel'));
    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    expect(screen.queryByTestId('card-panel-editor')).toBeNull();
  });

  it('keeps no draft of an editor left as it was, and none once the panel is closed', () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    expect(screen.queryByTestId('card-panel-editor')).toBeNull();

    fireEvent.click(screen.getByTestId('card-panel-edit'));
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-0'), { target: { value: 'Logs in fast' } });
    fireEvent.click(within(panel()).getByRole('button', { name: 'Close drawer' }));
    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    expect(screen.queryByTestId('card-panel-editor')).toBeNull();
  });

  it('rebases a kept draft on what the card says now, keeping only what the person changed', () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-0'), { target: { value: 'Logs in fast' } });
    cleanup();
    act(() => { useSessionStore.setState({ sessions: [{ ...SESSION, cards: SESSION.cards.map((c) => (c.id === 'crd_1' ? { ...c, brief: 'Sign in, now with a code.' } : c)) }] }); });
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    expect(screen.getByTestId<HTMLTextAreaElement>('card-panel-edit-brief').value).toBe('Sign in, now with a code.');
    expect(screen.getByTestId<HTMLInputElement>('card-panel-edit-criterion-0').value).toBe('Logs in fast');
  });

  it('says what approving does once what the card asks changed after its work read it', () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-5'));
    expect(within(panel()).getByTestId('card-panel-asks-changed').textContent).toBe('Criteria changed after this work was done: approving runs it again with the new text.');
    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-7'));
    expect(within(panel()).getByTestId('card-panel-asks-changed').textContent).toBe('Criteria changed after its run read them: it runs again with the new text.');
    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    expect(within(panel()).queryByTestId('card-panel-asks-changed')).toBeNull();
  });

  it('keeps nothing unless the daemon kept it, and shows its refusal in place', async () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-2'));
    client.updateSessionCard.mockImplementationOnce(async () => { throw new Spec002ApiError(409, 'The card is Done; it is no longer changed.'); });
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-0'), { target: { value: 'Loads in a second' } });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    expect((await screen.findByTestId('card-panel-edit-error')).textContent).toBe('The card is Done; it is no longer changed.');
    expect(useSessionStore.getState().errorMessage).toBeNull();

    // Without the daemon the edit is not kept here either.
    act(() => { useSessionStore.setState({ client: null }); });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    expect((await screen.findByTestId('card-panel-edit-error')).textContent).toContain('needs the Prometheon service');
    expect(useSessionStore.getState().sessions[0]?.cards.find((c) => c.id === 'crd_2')?.acceptance_criteria).toBe('Loads fast');
  });

  it('says so when the card turns Done while it is edited', () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-2'));
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    act(() => { useSessionStore.setState({ sessions: [{ ...SESSION, cards: SESSION.cards.map((c) => (c.id === 'crd_2' ? { ...c, column: 'Done' } : c)) }] }); });
    expect(screen.getByTestId('card-panel-done-now').textContent).toContain('Done now');
    expect(screen.getByTestId<HTMLButtonElement>('card-panel-save').disabled).toBe(true);
  });

  it('keeps a Done card read-only and says in one line what its checks said', () => {
    // Where its work lands, beside its column, as the Board says it.
    act(() => { useSessionStore.setState({ deliveries: { [S]: { folders: [{ folder_id: 'fld_app', delivered: [], undelivered: ['crd_3'], waiting: { wait: 'you' }, unverified_by_integration: false }], error: null, notice: null, busy: false } } }); });
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-3'));
    expect(within(panel()).getByTestId('card-panel-landing').textContent).toMatch(/^lands on .+ when you deliver$/u);
    expect(screen.queryByTestId('card-panel-edit')).toBeNull();
    expect(criteriaOf()).toEqual(['Shows the logo']);
    expect(within(panel()).getByTestId('card-panel-checks').textContent).toBe('Checks passed');
    expect(within(panel()).getByTestId('card-panel-criteria-count').textContent).toBe('1');

    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-4'));
    expect(within(panel()).getByTestId('card-panel-checks').textContent).toBe('Approved by you, checks not passed');

    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-7'));
    expect(within(panel()).getByTestId('card-panel-checks').textContent).toBe('Checks not passed · criteria changed since the checks ran');

    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-1'));
    expect(within(panel()).queryByTestId('card-panel-checks')).toBeNull();
  });

  it('says a card is put off from its own mark, on the Board too', () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-6'));
    expect(within(panel()).getByTestId('card-panel-later').textContent).not.toBe('');
  });
});
