import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CardActual, CardEstimate, OpenGate, Session, SessionEstimate, SessionPlanResponse, SessionViewProps } from '@prometheon/contracts';
import { createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import type { EstimateApiClient } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { CardDetailContext, CardDetailDrawer } from './CardDetailDrawer';
import { PlanView } from './PlanView';
import { SummaryView } from './SummaryView';
import { CardEstimateLine, EstimateClientContext } from './EstimateRanges';
import { actualText, selectedTotal } from './estimateFormat';

const S = 'ses_est';
const est = (over: Partial<CardEstimate> = {}): CardEstimate => ({
  size: 'S', duration_secs: { min: 120, max: 360 }, tokens: { min: 20_000, max: 80_000 }, usd: { min: 0.4, max: 1.2 },
  provenance: { source: 'harness_defaults', harness_id: 'ClaudeCode' }, ...over,
});
const forecast = (over: Partial<SessionEstimate> = {}): SessionEstimate => ({
  duration_secs: { min: 600, max: 1_500 }, tokens: { min: 20_000, max: 80_000 }, usd: { min: 0.4, max: 1.2 },
  cards: { 'crd_C-2': est() }, unestimated_card_ids: ['crd_C-3'], computed_at_utc_ms: 5, ...over,
});
const card = (code: string, column: 'Backlog' | 'Done') => makeCard({ id: `crd_${code}`, session_id: S, code, title: `Card ${code}`, column });
const SESSION: Session = makeSession({
  id: S, cards: [card('C-1', 'Done'), card('C-2', 'Backlog'), card('C-3', 'Backlog')],
  current_estimate: forecast(), first_estimate: forecast({ cards: { 'crd_C-1': est(), 'crd_C-2': est() }, unestimated_card_ids: [] }),
});
const ACTUAL: CardActual = {
  active_secs: 420, input_tokens: 30_000, output_tokens: 10_000, cache_read_tokens: 2_000, usd: null,
  usd_missing: { reason: 'usage_missing', run_ids: ['run_a', 'run_b'] }, runs_missing_usage: ['run_a', 'run_b'],
};
const NO_PRICE_ACTUAL: CardActual = { ...ACTUAL, usd: null, usd_missing: { reason: 'no_price', model: 'm' }, runs_missing_usage: [] };
const PLAN: SessionPlanResponse = {
  session_id: S, waves: [{ number: 1, card_codes: ['C-2', 'C-3'] }], edges: [], critical_path_codes: [], max_parallel_cards: 2,
  later_codes: [], waiting_on_blocked_codes: [], preselected_codes: ['C-2'],
};
const GATE: OpenGate = { gate_id: 'gt_sel', session_id: S, kind: 'select_items', version: 1, prompt: 'Choose', opened_at_utc_ms: 1 };
// The views call only these; the rest of the client is never reached (and `fetch` is faked anyway).
const store = {
  ...createSpec003ApiClient('http://127.0.0.1:1'),
  listAttention: vi.fn(async () => { throw new Error('offline'); }),
  getSessionPlan: vi.fn(async () => PLAN),
  getSessionRoutes: vi.fn(async () => { throw new Error('offline'); }),
};
const fake = (fails = false, actual: CardActual = ACTUAL) => ({
  preRun: vi.fn(() => Promise.reject(new Error('unused'))),
  session: vi.fn(() => (fails ? Promise.reject(new Error('down')) : Promise.resolve({ estimate: forecast(), actuals: { 'crd_C-1': actual } }))),
}) satisfies EstimateApiClient;
const props = (session: Session): SessionViewProps => ({ session, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['plan', 'summary'], onAddTurn: () => {} });
const view = (client: EstimateApiClient, el: ReactElement): ReactElement => <EstimateClientContext value={client}>{el}</EstimateClientContext>;
/** The Plan with the card panel the session page opens from it. */
function PlanWithPanel(p: { readonly session: Session }): ReactElement {
  const [open, setOpen] = useState<string | null>(null);
  const shown = p.session.cards.find((c) => c.id === open);
  return (
    <CardDetailContext value={setOpen}>
      <PlanView {...props(p.session)} />
      {shown !== undefined ? <CardDetailDrawer key={shown.id} session={p.session} card={shown} client={null} artifactsClient={null} invocations={[]} onInspectInvocation={() => {}} onClose={() => { setOpen(null); }} /> : null}
    </CardDetailContext>
  );
}
const text = (id: string): string => screen.getByTestId(id).textContent ?? '';
const TOOK = 'Took 7 min · at least 42k tokens · No USD: 2 runs reported no usage';
const SOURCE = 'Rough, from the harness defaults';
const RANGES = `2 to 6 min · 20k to 80k tokens · $0.40 to $1.20 · ${SOURCE}`;
const NOTES = 'Waits at gates are not counted. Tokens here include cache reads.';
const CACHE_TITLE = '[title="Tokens here include cache reads"]';

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.clearAllMocks();
  vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('no network in tests'))));
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client: store, gates: [GATE] });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

describe('Plan estimates (1440x900)', () => {
  it('shows each card\'s ranges on one line with the provenance in a title, a Done card\'s actual beside its first estimate, and the selected total', async () => {
    render(view(fake(), <PlanView {...props(SESSION)} />));
    await screen.findByTestId('plan-lane-wave-1');
    const ranges = screen.getByTestId('plan-card-C-2').querySelector('[data-testid="estimate-ranges"]');
    expect(ranges?.textContent).toBe('2 to 6 min · 20k to 80k tokens · $0.40 to $1.20');
    expect(ranges?.getAttribute('title')).toBe(SOURCE);
    expect(ranges?.querySelector(CACHE_TITLE)?.textContent).toBe('20k to 80k tokens');
    expect(text('card-no-estimate-C-3')).toBe('No estimate');
    expect(await screen.findByTestId('card-actual-C-1')).toHaveProperty('textContent', `${TOOK} · first said 2 to 6 min`);
    expect(screen.getByTestId('card-actual-C-1').querySelector(CACHE_TITLE)?.textContent).toBe('at least 42k tokens');
    // C-2 alone: tokens and USD summed, no time (cards run side by side), partial since C-3 has no estimate.
    await waitFor(() => { expect(text('plan-selected-total')).toBe(' · 20k to 80k tokens · $0.40 to $1.20 · Rough, from the harness defaults · partial'); });
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    // Every card still to do is chosen: the time is said once, beside the appetite, and "1 not estimated" replaces "partial".
    expect(text('plan-selected-total')).toBe(' · 20k to 80k tokens · $0.40 to $1.20 · Rough, from the harness defaults');
  });

  it.each([
    ['says No estimate on a card when the forecast estimates some card', forecast(), true],
    ['says nothing on a card when the forecast estimates no card at all', forecast({ cards: {}, unestimated_card_ids: ['crd_C-2', 'crd_C-3'] }), false],
  ])('%s', async (_name, current, said) => {
    render(view(fake(), <PlanView {...props({ ...SESSION, current_estimate: current })} />));
    await screen.findByTestId('plan-lane-wave-1');
    expect(screen.queryByTestId('card-no-estimate-C-3') !== null).toBe(said);
  });

  it.each([
    ['leaves out a USD missing for want of a price and keeps it in the title', 'Backlog' as const,
      { estimate: est({ usd: null, usd_missing: { reason: 'no_price', model: 'm' } }), actual: undefined }, '2 to 6 min · 20k to 80k tokens', `${SOURCE} · No price`],
    ['still says why when usage is missing', 'Backlog' as const,
      { estimate: est({ usd: null, usd_missing: { reason: 'usage_missing', run_ids: ['run_a'] } }), actual: undefined },
      '2 to 6 min · 20k to 80k tokens · No USD: 1 run reported no usage', SOURCE],
    ['leaves out an actual\'s missing price', 'Done' as const,
      { estimate: undefined, actual: NO_PRICE_ACTUAL }, 'Took 7 min · 42k tokens', 'No price'],
    ['keeps an actual\'s missing usage', 'Done' as const, { estimate: undefined, actual: ACTUAL }, TOOK, null],
  ])('a card line %s', (_name, column, numbers, want, title) => {
    const { container } = render(<CardEstimateLine card={card('C-2', column)} numbers={{ first: undefined, ...numbers }} hasForecast priceInTitle />);
    const line = container.firstElementChild;
    expect(line?.textContent).toBe(want);
    expect(line?.getAttribute('title') ?? null).toBe(title);
  });

  it.each([
    ['sums tokens and USD', [est(), est({ tokens: { min: 10_000, max: 20_000 }, usd: { min: 1, max: 2 } })], false,
      { text: '30k to 100k tokens · $1.40 to $3.20 · Rough, from the harness defaults', partial: false }],
    ['says No price and mixed sources', [est(), est({ usd: null, usd_missing: { reason: 'no_price', model: 'm' }, provenance: { source: 'history', sample_count: 3 } })], false,
      { text: '40k to 160k tokens · No price · mixed sources', partial: false }],
    ['says usage is missing for the whole total, not one card\'s runs', [est({ usd: null, usd_missing: { reason: 'usage_missing', run_ids: ['run_a'] } }), est()], false,
      { text: `40k to 160k tokens · No USD: usage missing · ${SOURCE}`, partial: false }],
    ['is partial when a card has no estimate', [est(), undefined], false, { text: `20k to 80k tokens · $0.40 to $1.20 · Rough, from the harness defaults`, partial: true }],
    ['is partial when the session has unestimated cards', [est()], true, { text: '20k to 80k tokens · $0.40 to $1.20 · Rough, from the harness defaults', partial: true }],
    ['says nothing without any estimate', [undefined], false, null],
  ])('selected total %s', (_name, estimates, unestimated, want) => {
    expect(selectedTotal(estimates, null, unestimated)).toEqual(want);
  });

  it.each([
    ['a lower bound when some runs reported no usage', ACTUAL, '7 min · at least 42k tokens · No USD: 2 runs reported no usage'],
    ['no tokens when no run did, under 1 min below a minute', { ...ACTUAL, active_secs: 40, input_tokens: 0, output_tokens: 0, cache_read_tokens: 0 },
      'under 1 min · No tokens: usage missing · No USD: 2 runs reported no usage'],
    ['whole minutes and exact tokens when every run did', { ...ACTUAL, active_secs: 125, usd: 0.8, usd_missing: null, runs_missing_usage: [] }, '2 min · 42k tokens · $0.80'],
  ])('an actual reads %s', (_name, actual, want) => { expect(actualText(actual)).toBe(want); });
});

describe('first estimate, forecast and actuals', () => {
  it('keeps saying No price in full on the Summary\'s Done rows', async () => {
    render(view(fake(false, NO_PRICE_ACTUAL), <SummaryView {...props(SESSION)} />));
    const row = await screen.findByTestId('card-actual-C-1');
    expect(row.textContent).toBe('Took 7 min · 42k tokens · No price · first said 2 to 6 min');
    expect(row.getAttribute('title')).toBeNull();
  });

  it('compares them in the drawer and the Summary, names runs with no usage and says once what is not counted and what tokens count', async () => {
    const client = fake();
    render(view(client, <PlanWithPanel session={SESSION} />));
    await screen.findByTestId('card-actual-C-1');
    fireEvent.click(screen.getByTestId('plan-card-C-1'));
    await screen.findByTestId('card-estimate-took');
    expect(text('card-estimate-first')).toBe(`First said ${RANGES}`);
    expect(text('card-estimate-took')).toBe(TOOK);
    expect(screen.getByTestId('card-estimate-missing-usage')).toHaveProperty('title', 'run_a, run_b');
    expect(text('card-estimate-compare')).toContain(NOTES);
    fireEvent.click(screen.getByTestId('plan-card-C-2'));
    expect(text('card-estimate-now')).toBe(`Now ${RANGES}`);
    cleanup();

    const { rerender } = render(view(client, <SummaryView {...props(SESSION)} />));
    expect(await screen.findByTestId('card-actual-C-1')).toHaveProperty('textContent', `${TOOK} · first said 2 to 6 min`);
    expect(text('summary-estimate-first')).toBe('First said 10 to 25 min · 20k to 80k tokens · $0.40 to $1.20');
    expect(text('summary-estimate-now')).toBe('Left now 10 to 25 min · 20k to 80k tokens · $0.40 to $1.20 · partial');
    expect(text('summary-estimate-missing-usage')).toBe('2 runs reported no usage');
    expect(text('summary-estimate')).toContain(NOTES);
    // A recomputed forecast reads the actuals again.
    const reads = client.session.mock.calls.length;
    rerender(view(client, <SummaryView {...props({ ...SESSION, current_estimate: forecast({ computed_at_utc_ms: 9 }) })} />));
    await waitFor(() => { expect(client.session).toHaveBeenCalledTimes(reads + 1); });
    cleanup();

    // A failed read shows the estimates without actuals.
    const failing = fake(true);
    render(view(failing, <SummaryView {...props(SESSION)} />));
    expect(text('summary-estimate-first')).toContain('First said');
    await waitFor(() => { expect(failing.session).toHaveBeenCalled(); });
    await waitFor(() => { expect(screen.queryByTestId('card-actual-C-1')).toBeNull(); });
    cleanup();

    // A first estimate of nothing (every card unestimated) is a total of 0: nothing is said, not "0 min" or "$0".
    const nothing = forecast({ duration_secs: { min: 0, max: 0 }, tokens: { min: 0, max: 0 }, usd: { min: 0, max: 0 }, cards: {} });
    render(<SummaryView {...props({ ...SESSION, first_estimate: nothing, current_estimate: nothing, cards: [] })} />);
    expect(screen.queryByTestId('summary-estimate')).toBeNull();
  });

  it('uses semantic tokens, tabular numbers and never a made-up 0', async () => {
    const { container } = render(view(fake(), <PlanView {...props(SESSION)} />));
    await screen.findByTestId('card-actual-C-1');
    const html = container.innerHTML;
    expect(html).not.toMatch(/#[0-9a-f]{3,8}\b|bg-(zinc|gray|slate|neutral|black|white)|dark:|transition-all/i);
    expect(container.textContent).not.toMatch(/\$0\.00|\b0 tokens|0 to 0/);
    for (const el of screen.getAllByTestId('estimate-ranges')) expect(el.querySelector('.tabular-nums')).not.toBeNull();
  });
});
