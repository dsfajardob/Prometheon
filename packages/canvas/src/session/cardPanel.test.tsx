import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SessionPlanResponse, SessionViewProps } from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { CardDetailContext, CardDetailDrawer } from './CardDetailDrawer';
import { PlanView } from './PlanView';
import { criteriaLines } from './CardPanelAbout';

const S = 'ses_panel';
const SESSION = makeSession({ id: S, cards: [
  makeCard({ id: 'crd_1', session_id: S, code: 'A-1', title: 'Sign in', brief: 'People sign in with their email.', column: 'Backlog', acceptance_criteria: '- Logs in\n- Shows errors' }),
  makeCard({ id: 'crd_2', session_id: S, code: 'A-2', title: 'Profile', brief: 'A profile page.', column: 'InProgress', acceptance_criteria: 'Loads fast' }),
  makeCard({ id: 'crd_3', session_id: S, code: 'A-3', title: 'Logo', brief: 'The logo.', column: 'Done', acceptance_criteria: '1. Shows the logo', qa_passed: true }),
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
afterEach(() => { cleanup(); useSessionStore.getState().reset(); });

describe('The card panel Board and Plan share', () => {
  it('reads criteria one per line without their list marks', () => {
    expect(criteriaLines('- a\n\n* b\n[x] c\n2) d\n  e  ')).toEqual(['a', 'b', 'c', 'd', 'e']);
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
    expect(screen.queryByTestId('card-panel-next-try')).toBeNull();
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-0'), { target: { value: 'Logs in with email' } });
    fireEvent.click(screen.getByTestId('card-panel-remove-criterion-1'));
    fireEvent.click(screen.getByTestId('card-panel-add-criterion'));
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-1'), { target: { value: 'Remembers me' } });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    await waitFor(() => { expect(client.updateSessionCard).toHaveBeenCalledWith(S, 'crd_1', { acceptance_criteria: 'Logs in with email\nRemembers me' }); });
    await waitFor(() => { expect(screen.queryByTestId('card-panel-editor')).toBeNull(); });
    expect(screen.queryByTestId('card-panel-saved-next-try')).toBeNull();
  });

  it('says a change to a card at work applies to its next try, keeps a Done card read-only, and shows a refusal in place', async () => {
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-2'));
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    expect(screen.getByTestId('card-panel-next-try').textContent).toContain('next try');
    fireEvent.change(screen.getByTestId('card-panel-edit-brief'), { target: { value: 'A profile page with a photo.' } });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    await waitFor(() => { expect(client.updateSessionCard).toHaveBeenCalledWith(S, 'crd_2', { brief: 'A profile page with a photo.' }); });
    expect((await screen.findByTestId('card-panel-saved-next-try')).textContent).toContain('next try');

    // The daemon's refusal stays in the panel, not on the board.
    client.updateSessionCard.mockImplementationOnce(async () => { throw new Spec002ApiError(409, 'The card is Done; it is no longer changed.'); });
    fireEvent.click(screen.getByTestId('card-panel-edit'));
    fireEvent.change(screen.getByTestId('card-panel-edit-criterion-0'), { target: { value: 'Loads in a second' } });
    fireEvent.click(screen.getByTestId('card-panel-save'));
    expect((await screen.findByTestId('card-panel-edit-error')).textContent).toBe('The card is Done; it is no longer changed.');
    expect(useSessionStore.getState().errorMessage).toBeNull();

    cleanup();
    render(<Host view="board" />);
    fireEvent.click(screen.getByTestId('board-card-open-A-3'));
    expect(screen.queryByTestId('card-panel-edit')).toBeNull();
    expect(criteriaOf()).toEqual(['Shows the logo']);
    expect(within(panel()).getByTestId('card-panel-criterion-0').getAttribute('data-met')).toBe('true');
    expect(within(panel()).getByTestId('card-panel-criteria-count').textContent).toBe('1 of 1 met');
  });
});
