import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { OpenGate, SessionPlanResponse, SessionViewProps, UpdateSessionRequest } from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { CardDetailContext, CardDetailDrawer } from './CardDetailDrawer';
import { PlanView } from './PlanView';

const S = 'ses_plan';
const card = (code: string, column: 'Backlog' | 'Done' | 'Blocked' | 'InProgress', deps: string[] = [], extra = {}) =>
  makeCard({ id: `crd_${code}`, session_id: S, code, title: `Card ${code}`, column, depends_on_codes: deps, ...extra });
const SESSION = makeSession({ id: S, cards: [
  card('C-1', 'Done'), card('C-2', 'Backlog', ['C-1'], { folder_id: 'fld_api' }), card('C-3', 'Backlog', ['C-2']),
  card('C-4', 'Blocked'), card('C-5', 'Backlog', ['C-4']), card('C-6', 'InProgress'),
  card('C-7', 'Backlog', [], { later: true }), card('C-8', 'Backlog', ['C-7']), card('C-9', 'Backlog', ['GONE']),
] });
const PLAN: SessionPlanResponse = {
  session_id: S, waves: [{ number: 1, card_codes: ['C-2', 'C-4', 'C-6', 'C-9'] }, { number: 2, card_codes: ['C-3', 'C-5'] }],
  edges: [['C-1', 'C-2'], ['C-2', 'C-3'], ['C-4', 'C-5'], ['C-7', 'C-8']].map(([p, c]) => ({ prerequisite_code: p ?? '', card_code: c ?? '' })),
  critical_path_codes: ['C-2', 'C-3'], max_parallel_cards: 2, later_codes: ['C-7', 'C-8'], waiting_on_blocked_codes: ['C-5', 'C-9'],
  preselected_codes: ['C-2'],
};
const GATE: OpenGate = { gate_id: 'gt_sel', session_id: S, kind: 'select_items', version: 3, prompt: 'Choose the cards to build', opened_at_utc_ms: 1 };
const CYCLE = 'These cards would wait for each other: C-3 -> C-2 -> C-3';

const client = {
  ...createSpec003ApiClient('http://daemon'),
  listAttention: vi.fn(async () => { throw new Error('offline'); }),
  getSessionPlan: vi.fn(async () => PLAN),
  addCardDependency: vi.fn(async () => { throw new Spec002ApiError(422, CYCLE); }),
  removeCardDependency: vi.fn(async () => ({ ...SESSION, updated_at_utc_ms: SESSION.updated_at_utc_ms + 1 })),
  updateSessionCard: vi.fn(async () => ({ ...SESSION, updated_at_utc_ms: SESSION.updated_at_utc_ms + 2 })),
  updateSession: vi.fn(async (_id: string, req: UpdateSessionRequest) => ({ ...SESSION, max_parallel_cards: req.max_parallel_cards ?? null, updated_at_utc_ms: SESSION.updated_at_utc_ms + 4 })),
  getConcurrencySettings: vi.fn(async () => ({ global_max_workers: 4 })),
  selectGateCards: vi.fn(async () => {}),
};
const props = (): SessionViewProps => ({ session: useSessionStore.getState().sessions[0] ?? SESSION, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['plan', 'board'], onAddTurn: () => {} });
/** The view under test, with the card panel the session page opens for Board and Plan alike. */
function Live(p: { readonly board?: boolean }): ReactElement {
  useSessionStore((s) => s.sessions);
  const [open, setOpen] = useState<string | null>(null);
  const view = props();
  const shown = view.session.cards.find((c) => c.id === open);
  return (
    <CardDetailContext value={setOpen}>
      {p.board === true ? <BoardView {...view} /> : <PlanView {...view} />}
      {shown !== undefined ? <CardDetailDrawer key={shown.id} session={view.session} card={shown} client={null} artifactsClient={null} invocations={[]} onInspectInvocation={() => {}} onClose={() => { setOpen(null); }} /> : null}
    </CardDetailContext>
  );
}
const cardEl = (code: string): HTMLElement => screen.getByTestId(`plan-card-${code}`);
const ticked = (...codes: string[]): boolean[] => codes.map((c) => screen.getByTestId<HTMLInputElement>(`plan-card-select-${c}`).checked);
/** A promise and the function that settles it, for answers that arrive when the test says. */
function deferred<T>(): { readonly promise: Promise<T>; readonly settle: (value: T) => void } {
  let settle: (value: T) => void = () => {};
  const promise = new Promise<T>((resolve) => { settle = resolve; });
  return { promise, settle };
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.clearAllMocks();
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

describe('Plan view', () => {
  it('shows waves with their limit, arrows, linking with an inline cycle error, arrow removal, folders, grouping and the longest chain', async () => {
    const { container } = render(<Live />);
    const wave1 = await screen.findByTestId('plan-lane-wave-1');
    expect(wave1.textContent).toContain('Wave 1');
    expect(screen.getByTestId('plan-cards-at-once-value').textContent).toBe('2');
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
    // Plan: hovering a card. Board: hovering a card marks nothing; pointing at a "waits on" chip
    // does (C-3 waits on C-2, which waits on the Done C-1: the same chain).
    for (const [view, prefix] of [[false, 'plan-card-'], [true, 'board-card-']] as const) {
      cleanup();
      render(<Live board={view} />);
      const hovered = await screen.findByTestId(`${prefix}C-2`);
      fireEvent.mouseEnter(hovered);
      if (view) {
        expect(screen.getByTestId(`${prefix}C-5`).getAttribute('data-hover')).toBeNull();
        fireEvent.pointerEnter(screen.getByTestId('board-card-blocked-deps-C-3'));
      }
      const marks = ['C-1', 'C-2', 'C-3', 'C-5'].map((code) => screen.getByTestId(`${prefix}${code}`).getAttribute('data-hover'));
      expect(marks).toEqual(['related', 'related', 'related', 'dimmed']);
      if (view) fireEvent.pointerLeave(screen.getByTestId('board-card-blocked-deps-C-3'));
      else fireEvent.mouseLeave(hovered);
      expect(screen.getByTestId(`${prefix}C-5`).getAttribute('data-hover')).toBeNull();
    }
  });

  it('chooses cards only while a select gate is open, so the gate never replaces a choice', async () => {
    useSessionStore.setState({ gates: [] });
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    const box = screen.getByTestId<HTMLInputElement>('plan-card-select-C-4');
    expect(box.disabled).toBe(true);
    fireEvent.click(box);
    act(() => { useSessionStore.setState({ gates: [GATE] }); });
    expect(ticked('C-2', 'C-4')).toEqual([true, false]);
  });

  it('selects wave 1, ticks prerequisites, explains later cards, opens the drawer and implements the selection', async () => {
    useSessionStore.setState({ gates: [GATE] });
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    fireEvent.click(screen.getByTestId('plan-select-wave-1'));
    expect(ticked('C-2', 'C-4', 'C-6', 'C-3')).toEqual([true, false, false, false]);
    fireEvent.click(screen.getByTestId('plan-card-select-C-2'));
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    expect(screen.getByTestId<HTMLInputElement>('plan-card-select-C-2').checked).toBe(true);
    expect(screen.getByTestId('plan-card-later-C-7').textContent).toBe('Put off for later.');
    expect(screen.getByTestId('plan-card-later-C-8').textContent).toContain('because it waits for C-7');
    expect(screen.getByTestId<HTMLInputElement>('plan-card-select-C-8').disabled).toBe(true);
    fireEvent.click(cardEl('C-3'));
    const drawer = screen.getByTestId('card-detail-drawer');
    expect(within(drawer).getByTestId('card-panel-waits-for').textContent).toContain('C-2');
    fireEvent.click(screen.getByTestId('plan-implement-selected'));
    await waitFor(() => { expect(client.selectGateCards).toHaveBeenCalledTimes(1); });
    expect(client.selectGateCards).toHaveBeenCalledWith(S, 'gt_sel', { expected_version: 3, round: 1, card_ids: ['crd_C-3', 'crd_C-2'] });
  });

  it('starts from the plan preselection read from the wire, and Select wave 1 ticks exactly it', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(PLAN), { status: 200, headers: { 'Content-Type': 'application/json' } })));
    const wireRead = createSpec003ApiClient('http://daemon').getSessionPlan;
    if (wireRead === undefined) throw new Error('the client reads no plan');
    useSessionStore.setState({ gates: [GATE], client: { ...client, getSessionPlan: wireRead } });
    render(<Live />);
    await waitFor(() => { expect(ticked('C-2')).toEqual([true]); });
    expect(ticked('C-4', 'C-6', 'C-3')).toEqual([false, false, false]);
    fireEvent.click(screen.getByTestId('plan-card-select-C-2'));
    fireEvent.click(screen.getByTestId('plan-select-wave-1'));
    expect(ticked('C-2', 'C-4', 'C-6', 'C-3')).toEqual([true, false, false, false]);
  });

  it('lets a card waiting on a blocked card be ticked, as the server and Board do', async () => {
    useSessionStore.setState({ gates: [GATE] });
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    expect(screen.getByTestId<HTMLInputElement>('plan-card-select-C-5').disabled).toBe(false);
    fireEvent.click(screen.getByTestId('plan-card-select-C-5'));
    expect(ticked('C-5', 'C-4')).toEqual([true, true]);
    expect(screen.getByTestId('plan-card-waiting-C-5').textContent).toBe('Waits for a blocked card');
  });

  it('says a card waits for a card that no longer exists, never ticks it, and removes the missing code from the drawer', async () => {
    useSessionStore.setState({ gates: [GATE] });
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    expect(cardEl('C-9').textContent).toContain('Waits for a card that no longer exists');
    expect(screen.getByTestId<HTMLInputElement>('plan-card-select-C-9').disabled).toBe(true);
    fireEvent.click(cardEl('C-9'));
    expect(screen.getByTestId('card-panel-missing').textContent).toContain('GONE');
    fireEvent.click(screen.getByTestId('card-panel-remove-GONE'));
    await waitFor(() => { expect(client.removeCardDependency).toHaveBeenCalledWith(S, 'crd_C-9', 'GONE'); });
  });

  it('seeds the ticks again while untouched when an empty first plan is followed by a fresh one', async () => {
    client.getSessionPlan.mockImplementationOnce(async () => ({ ...PLAN, preselected_codes: [] }));
    useSessionStore.setState({ gates: [GATE] });
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    expect(ticked('C-2')).toEqual([false]);
    useSessionStore.setState({ sessions: [{ ...SESSION, updated_at_utc_ms: SESSION.updated_at_utc_ms + 5 }] });
    await waitFor(() => { expect(ticked('C-2')).toEqual([true]); });
  });

  it('keeps the ticks per select gate: the next gate starts from the preselection again', async () => {
    useSessionStore.setState({ gates: [GATE] });
    render(<Live />);
    await waitFor(() => { expect(ticked('C-2')).toEqual([true]); });
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    expect(ticked('C-2', 'C-3')).toEqual([true, true]);
    useSessionStore.setState({ gates: [{ ...GATE, gate_id: 'gt_next', version: 4 }] });
    await waitFor(() => { expect(ticked('C-2', 'C-3')).toEqual([true, false]); });
  });

  it('drops a ticked card the plan now puts off for later from the ticks and the selection sent', async () => {
    useSessionStore.setState({ gates: [GATE] });
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    fireEvent.click(screen.getByTestId('plan-select-wave-1'));
    expect(ticked('C-2')).toEqual([true]);
    // A stale plan read: C-2 is now put off for later; ticking C-3 does not bring it back.
    const stale = { ...PLAN, waves: [{ number: 1, card_codes: ['C-4', 'C-6'] }, { number: 2, card_codes: ['C-3', 'C-5'] }], later_codes: ['C-2', 'C-7', 'C-8'] };
    useSessionStore.setState((st) => ({ plans: { ...st.plans, [S]: stale } }));
    await waitFor(() => { expect(ticked('C-2')).toEqual([false]); });
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    expect(screen.getByTestId('plan-select-gate').textContent).toContain('1 chosen');
    fireEvent.click(screen.getByTestId('plan-implement-selected'));
    await waitFor(() => { expect(client.selectGateCards).toHaveBeenCalledTimes(1); });
    expect(client.selectGateCards).toHaveBeenCalledWith(S, 'gt_sel', { expected_version: 3, round: 1, card_ids: ['crd_C-3'] });
  });

  it('putting a ticked card off for later unticks it', async () => {
    useSessionStore.setState({ gates: [GATE] });
    const putOff = { ...SESSION, cards: SESSION.cards.map((c) => (c.code === 'C-2' ? { ...c, later: true } : c)), updated_at_utc_ms: SESSION.updated_at_utc_ms + 2 };
    client.updateSessionCard.mockImplementationOnce(async () => putOff);
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    fireEvent.click(screen.getByTestId('plan-select-wave-1'));
    expect(ticked('C-2')).toEqual([true]);
    fireEvent.click(cardEl('C-2'));
    fireEvent.click(screen.getByTestId('card-panel-later-toggle'));
    await waitFor(() => { expect(client.updateSessionCard).toHaveBeenCalledWith(S, 'crd_C-2', { later: true }); });
    await waitFor(() => { expect(client.getSessionPlan).toHaveBeenCalledTimes(2); });
    expect(ticked('C-2')).toEqual([false]);
    // Put back, it stays unticked: the person ticks it again if they want it.
    client.updateSessionCard.mockImplementationOnce(async () => ({ ...SESSION, updated_at_utc_ms: SESSION.updated_at_utc_ms + 3 }));
    fireEvent.click(screen.getByTestId('card-panel-later-toggle'));
    await waitFor(() => { expect(client.updateSessionCard).toHaveBeenLastCalledWith(S, 'crd_C-2', { later: false }); });
    await waitFor(() => { expect(screen.getByTestId('card-panel-later-toggle').textContent).toContain('off'); });
    expect(ticked('C-2')).toEqual([false]);
  });

  it('ignores a second arrow click or drop while the card edit is on its way', async () => {
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    const answer = deferred<typeof SESSION>();
    client.removeCardDependency.mockImplementationOnce(async () => answer.promise);
    fireEvent.click(screen.getByTestId('plan-arrow-remove-C-2-C-3'));
    fireEvent.click(screen.getByTestId('plan-arrow-remove-C-2-C-3'));
    fireEvent.dragStart(cardEl('C-5'), { dataTransfer: { setData: () => {} } });
    fireEvent.drop(cardEl('C-3'));
    expect(client.removeCardDependency).toHaveBeenCalledTimes(1);
    expect(client.addCardDependency).not.toHaveBeenCalled();
    answer.settle({ ...SESSION, updated_at_utc_ms: SESSION.updated_at_utc_ms + 3 });
    await waitFor(() => { expect(client.getSessionPlan).toHaveBeenCalledTimes(2); });
    fireEvent.click(screen.getByTestId('plan-arrow-remove-C-2-C-3'));
    await waitFor(() => { expect(client.removeCardDependency).toHaveBeenCalledTimes(2); });
  });

  it('names the field that failed when the refusal detail is generic', async () => {
    render(<Live />);
    await screen.findByTestId('plan-lane-wave-1');
    const group = 'Group grp has a card that waits for itself';
    client.addCardDependency.mockImplementationOnce(async () => { throw new Spec002ApiError(422, 'Card group validation failed', [{ field: 'card_groups.grp', code: 'group_dependency_cycle', message: group }]); });
    fireEvent.dragStart(cardEl('C-5'), { dataTransfer: { setData: () => {} } });
    fireEvent.drop(cardEl('C-3'));
    expect((await screen.findByTestId('plan-card-error-C-3')).textContent).toBe(group);
    expect(client.addCardDependency).toHaveBeenCalledWith(S, 'crd_C-3', 'C-5');
  });

  it('keeps only the newest plan read when answers arrive out of order', async () => {
    const first = deferred<SessionPlanResponse>();
    const second = deferred<SessionPlanResponse>();
    client.getSessionPlan.mockImplementationOnce(async () => first.promise).mockImplementationOnce(async () => second.promise);
    const store = useSessionStore.getState();
    const [older, newer] = [store.loadPlan(S), store.loadPlan(S)];
    second.settle({ ...PLAN, critical_path_codes: ['C-3'] });
    expect(await newer).toBeNull();
    first.settle({ ...PLAN, critical_path_codes: ['C-2'] });
    expect(await older).toBeNull();
    expect(useSessionStore.getState().plans[S]?.critical_path_codes).toEqual(['C-3']);
  });

  it('changes how many cards run at once, one at a time from 1 to 8, with a quota note past 2, and never after the end', async () => {
    render(<Live />);
    const more = await screen.findByTestId('plan-cards-at-once-more');
    expect(screen.queryByTestId('plan-cards-at-once-quota')).toBeNull();
    expect(screen.queryByTestId('plan-cards-at-once-flow')).toBeNull();
    fireEvent.click(more);
    await waitFor(() => { expect(client.updateSession).toHaveBeenCalledWith(S, { max_parallel_cards: 3 }); });
    await waitFor(() => { expect(screen.getByTestId('plan-cards-at-once-value').textContent).toBe('3'); });
    expect(screen.getByTestId('plan-cards-at-once-quota').textContent).toContain('quota');
    expect(screen.queryByTestId('plan-cards-at-once-pool')).toBeNull();
    // Past what this computer runs at once, one line says so and where to change it.
    act(() => { useSessionStore.setState({ sessions: [{ ...SESSION, max_parallel_cards: 8 }] }); });
    await waitFor(() => { expect(screen.getByTestId<HTMLButtonElement>('plan-cards-at-once-more').disabled).toBe(true); });
    const pool = screen.getByTestId('plan-cards-at-once-pool');
    expect(pool.textContent).toContain('Up to 4 agents run at once on this computer.');
    expect(within(pool).getByRole('link').getAttribute('href')).toBe('#/settings/runtime');
    fireEvent.click(screen.getByTestId('plan-cards-at-once-fewer'));
    await waitFor(() => { expect(client.updateSession).toHaveBeenLastCalledWith(S, { max_parallel_cards: 7 }); });
    // Back to each step's own number.
    act(() => { useSessionStore.setState({ sessions: [{ ...SESSION, max_parallel_cards: 5 }] }); });
    fireEvent.click(await screen.findByTestId('plan-cards-at-once-flow'));
    await waitFor(() => { expect(client.updateSession).toHaveBeenLastCalledWith(S, { reset_max_parallel_cards: true }); });
    await waitFor(() => { expect(screen.getByTestId('plan-cards-at-once-value').textContent).toBe('2'); });
    expect(screen.queryByTestId('plan-cards-at-once-flow')).toBeNull();
    cleanup();
    // A flow that runs more than 8 at once still steps down, to 8.
    client.getSessionPlan.mockResolvedValue({ ...PLAN, max_parallel_cards: 12 });
    render(<Live />);
    await waitFor(() => { expect(screen.getByTestId('plan-cards-at-once-value').textContent).toBe('12'); });
    fireEvent.click(screen.getByTestId('plan-cards-at-once-fewer'));
    await waitFor(() => { expect(client.updateSession).toHaveBeenLastCalledWith(S, { max_parallel_cards: 8 }); });
    client.getSessionPlan.mockResolvedValue(PLAN);
    cleanup();
    useSessionStore.setState({ sessions: [{ ...SESSION, status: 'Completed' }] });
    render(<Live />);
    expect((await screen.findByTestId<HTMLButtonElement>('plan-cards-at-once-more')).disabled).toBe(true);
    expect(screen.getByTestId<HTMLButtonElement>('plan-cards-at-once-fewer').disabled).toBe(true);
  });

  it('explains chat_draft cards in the Later lane, disables selecting them, and guards empty waitsOn reasons', async () => {
    const sessionWithDrafts = makeSession({
      id: S,
      cards: [
        ...SESSION.cards,
        card('C-10', 'Backlog', [], { chat_draft: true }),
        card('C-11', 'Backlog', ['C-10']),
        card('C-12', 'Backlog'),
      ],
    });
    const planWithDrafts: SessionPlanResponse = {
      ...PLAN,
      edges: [...PLAN.edges, { prerequisite_code: 'C-10', card_code: 'C-11' }],
      later_codes: [...PLAN.later_codes, 'C-10', 'C-11', 'C-12'],
    };
    client.getSessionPlan.mockImplementationOnce(async () => planWithDrafts);
    useSessionStore.setState({ sessions: [sessionWithDrafts], gates: [GATE] });
    render(<Live />);
    await screen.findByTestId('plan-lane-later');
    expect(screen.getByTestId('plan-card-later-C-10').textContent).toBe('Draft from chat — accept it on the Board to run.');
    expect(screen.getByTestId<HTMLInputElement>('plan-card-select-C-10').disabled).toBe(true);
    expect(screen.getByTestId('plan-card-later-C-11').textContent).toContain('because it waits for C-10');
    expect(screen.getByTestId('plan-card-later-C-12').textContent).toBe('Put off for later.');
  });
});
