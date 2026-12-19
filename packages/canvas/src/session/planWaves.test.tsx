import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { OpenGate, SessionPlanResponse, SessionViewProps } from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { PlanView } from './PlanView';

const S = 'ses_plan';
const card = (code: string, column: 'Backlog' | 'Done' | 'Blocked' | 'InProgress', deps: string[] = [], extra = {}) =>
  makeCard({ id: `crd_${code}`, session_id: S, code, title: `Card ${code}`, column, depends_on_codes: deps, ...extra });
const SESSION = makeSession({ id: S, cards: [
  card('C-1', 'Done'), card('C-2', 'Backlog', ['C-1'], { folder_id: 'fld_api' }), card('C-3', 'Backlog', ['C-2']),
  card('C-4', 'Blocked'), card('C-5', 'Backlog', ['C-4']), card('C-6', 'InProgress'),
  card('C-7', 'Backlog', [], { later: true }), card('C-8', 'Backlog', ['C-7']),
] });
const PLAN: SessionPlanResponse = {
  session_id: S, waves: [{ number: 1, card_codes: ['C-2', 'C-4', 'C-6'] }, { number: 2, card_codes: ['C-3', 'C-5'] }],
  edges: [['C-1', 'C-2'], ['C-2', 'C-3'], ['C-4', 'C-5'], ['C-7', 'C-8']].map(([p, c]) => ({ prerequisite_code: p ?? '', card_code: c ?? '' })),
  critical_path_codes: ['C-2', 'C-3'], max_parallel_cards: 2, later_codes: ['C-7', 'C-8'], waiting_on_blocked_codes: ['C-5'],
};
const GATE: OpenGate = { gate_id: 'gt_sel', session_id: S, kind: 'select_items', version: 3, prompt: 'Choose the cards to build', opened_at_utc_ms: 1 };
const CYCLE = 'These cards would wait for each other: C-3 -> C-2 -> C-3';

const client = {
  ...createSpec003ApiClient('http://daemon'),
  listAttention: vi.fn(async () => { throw new Error('offline'); }),
  getSessionPlan: vi.fn(async () => PLAN),
  addCardDependency: vi.fn(async () => { throw new Spec002ApiError(422, CYCLE); }),
  removeCardDependency: vi.fn(async () => ({ ...SESSION, updated_at_utc_ms: SESSION.updated_at_utc_ms + 1 })),
  selectGateCards: vi.fn(async () => {}),
};
const props = (): SessionViewProps => ({ session: useSessionStore.getState().sessions[0] ?? SESSION, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['plan', 'board'], onAddTurn: () => {} });
function Live(p: { readonly board?: boolean }): ReactElement {
  useSessionStore((s) => s.sessions);
  return p.board === true ? <BoardView {...props()} /> : <PlanView {...props()} />;
}
const cardEl = (code: string): HTMLElement => screen.getByTestId(`plan-card-${code}`);

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.clearAllMocks();
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client });
});
afterEach(() => { cleanup(); useSessionStore.getState().reset(); });

describe('Plan view', () => {
  it('shows waves with their limit, arrows, linking with an inline cycle error, arrow removal, folders, grouping and the longest chain', async () => {
    const { container } = render(<Live />);
    const wave1 = await screen.findByTestId('plan-lane-wave-1');
    expect(wave1.textContent).toContain('Wave 1');
    expect(wave1.textContent).toContain('Can run 2 at a time');
    expect(screen.getByTestId('plan-lane-later').textContent).toContain('Later');
    expect(screen.getByTestId('plan-arrows').querySelectorAll('[data-testid^="plan-arrow-C"]')).toHaveLength(4);
    // Drag C-3 onto C-2: C-2 would wait for C-3; the daemon names the cycle at the card.
    fireEvent.dragStart(cardEl('C-3'), { dataTransfer: { setData: () => {} } });
    fireEvent.dragOver(cardEl('C-2'));
    fireEvent.drop(cardEl('C-2'));
    expect((await screen.findByTestId('plan-card-error-C-2')).textContent).toBe(CYCLE);
    expect(client.addCardDependency).toHaveBeenCalledWith(S, 'crd_C-2', 'C-3');
    expect(screen.queryByRole('dialog')).toBeNull();
    fireEvent.click(screen.getByTestId('plan-arrow-remove-C-2-C-3'));
    await waitFor(() => { expect(client.removeCardDependency).toHaveBeenCalledWith(S, 'crd_C-3', 'C-2'); });
    await waitFor(() => { expect(client.getSessionPlan).toHaveBeenCalledTimes(2); });
    expect(screen.queryByTestId('plan-arrow-remove-C-4-C-5')).not.toBeNull();
    expect(screen.queryByTestId('plan-arrow-remove-C-1-C-6')).toBeNull();
    expect(screen.getByTestId('plan-card-folder-C-2').className).toContain('text-muted-foreground');
    fireEvent.click(screen.getByTestId('plan-group-by-folder'));
    expect(within(wave1).getByText('No folder')).toBeDefined();
    fireEvent.click(screen.getByTestId('plan-show-chain'));
    expect(screen.getByTestId('plan-arrow-C-2-C-3').getAttribute('data-highlighted')).toBe('true');
    expect(screen.getByTestId('plan-arrow-C-4-C-5').getAttribute('data-highlighted')).toBeNull();
    expect(cardEl('C-3').className).toContain('ring-primary');
    expect(container.innerHTML).not.toMatch(/(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{6}\b|transition-all/);
  });

  it('marks blocked, waiting and running cards, and hovering a card highlights what it waits for and what waits for it on Plan and Board', async () => {
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    expect(cardEl('C-4').getAttribute('data-state')).toBe('blocked');
    expect(cardEl('C-4').className).toContain('ring-status-error');
    expect(cardEl('C-5').getAttribute('data-state')).toBe('waiting');
    expect(cardEl('C-5').className).toContain('var(--status-error)');
    expect(screen.getByTestId('plan-card-running-C-6').className).toContain('animate-pulse');
    expect(screen.queryByTestId('plan-card-running-C-2')).toBeNull();
    for (const [view, prefix] of [[false, 'plan-card-'], [true, 'board-card-']] as const) {
      cleanup();
      render(<Live board={view} />);
      fireEvent.mouseEnter(await screen.findByTestId(`${prefix}C-2`));
      const marks = ['C-1', 'C-2', 'C-3', 'C-5'].map((code) => screen.getByTestId(`${prefix}${code}`).getAttribute('data-hover'));
      expect(marks).toEqual(['related', 'related', 'related', 'dimmed']);
      fireEvent.mouseLeave(screen.getByTestId(`${prefix}C-2`));
      expect(screen.getByTestId(`${prefix}C-5`).getAttribute('data-hover')).toBeNull();
    }
  });

  it('selects wave 1, ticks prerequisites, explains later cards, opens the drawer and implements the selection', async () => {
    useSessionStore.setState({ gates: [GATE] });
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    fireEvent.click(screen.getByTestId('plan-select-wave-1'));
    expect(['C-2', 'C-4', 'C-6', 'C-3'].map((c) => (screen.getByTestId<HTMLInputElement>(`plan-card-select-${c}`)).checked)).toEqual([true, true, true, false]);
    fireEvent.click(screen.getByTestId('plan-card-select-C-2'));
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    expect(screen.getByTestId<HTMLInputElement>('plan-card-select-C-2').checked).toBe(true);
    expect(screen.getByTestId('plan-card-later-C-7').textContent).toBe('Put off for later because you chose to.');
    expect(screen.getByTestId('plan-card-later-C-8').textContent).toContain('because it waits for C-7');
    expect(screen.getByTestId<HTMLInputElement>('plan-card-select-C-8').disabled).toBe(true);
    fireEvent.click(cardEl('C-3'));
    const drawer = screen.getByTestId('plan-card-drawer');
    expect(drawer.textContent).toContain('Waits for');
    expect(drawer.textContent).toContain('C-2');
    fireEvent.click(screen.getByTestId('plan-implement-selected'));
    await waitFor(() => { expect(client.selectGateCards).toHaveBeenCalledTimes(1); });
    const sent = client.selectGateCards.mock.calls[0] as unknown[];
    expect(sent.slice(0, 2)).toEqual([S, 'gt_sel']);
    expect(sent[2]).toEqual({ expected_version: 3, card_ids: expect.arrayContaining(['crd_C-2', 'crd_C-4', 'crd_C-6', 'crd_C-3']) as unknown });
  });
});
