import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { HarnessOverview, ModelPrice, PlanPriceEntry, SessionUsageReport, UsageTotals } from '@prometheon/contracts';
import { makeSession } from '@prometheon/domain/testing';
import { setLocale } from '@prometheon/ui';
import { moneyShownIn } from '../dashboard/consumptionWords';
import { CostLimitsEditor, ModelPriceCatalogEditor, PlanPricesEditor, PlanWorthView, withModelPrice } from '../settings/PlansPricesSection';
import { SessionPauseBanner } from './SessionPauseBanner';
import { UsageView } from './UsageView';

afterEach(cleanup);

const totals = (over: Partial<UsageTotals> = {}): UsageTotals => ({
  key: null, invocations: 4, tokens: { input_tokens: 1000, output_tokens: 200, cached_tokens: 0 },
  input_not_reported: 0, output_not_reported: 0, cached_not_reported: 0, duration_ms: 1000, tool_calls: null,
  checked_outputs: 0, valid_outputs: 0, limit_hits: 0, ...over,
});

const priced = totals({
  money: { billed_usd: 1.5, plan_api_equivalent_usd: 12.25, unpriced_runs: 1 },
  unknown_billing: 1, library_tool_runs: 2, priced_as_of: '2026-12-01',
});

const report = (sum: UsageTotals): SessionUsageReport => ({
  session_id: 'ses_1', totals: sum, incomplete_agents: [], by_agent: [{ ...sum, key: 'agt_dev' }], by_harness: [], by_turn: [],
  by_round: [], top_cards: [], consults: [], column_durations: [], gate_waits: [],
});

const harness = (models: HarnessOverview['descriptor']['models']): HarnessOverview => ({
  descriptor: {
    harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude',
    capabilities: { structured_stream: true, list_models: false }, commands: [], default_model: null, models,
  },
  detection: { harness_id: 'ClaudeCode', installed: true, login: 'signed_in' },
});

describe('Money reads as the daemon priced it (PRICING-04)', () => {
  it('reads not priced, never $0, when no record was priced', () => {
    expect(moneyShownIn(totals(), 'en').billed).toBe('not priced');
    expect(moneyShownIn(totals({ money: { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 4 } }), 'en').apiEquivalent).toBe('not priced');
    expect(moneyShownIn(null, 'en').billed).toBe('not priced');
    const shown = moneyShownIn(priced, 'en');
    expect([shown.billed, shown.apiEquivalent, shown.pricedAsOf]).toEqual(['$1.50', '$12.25', 'priced as of 2026-12-01']);
    expect(shown.notes).toEqual(['1 run not priced', '1 run: billing not confirmed', '2 runs used a tool from your library']);
  });

  it('a class whose runs have no figure reads not priced and its note names the class', () => {
    const billedUnpriced = totals({
      money: {
        billed_usd: 0, plan_api_equivalent_usd: 3, unpriced_runs: 2,
        billed_priced_runs: 0, billed_unpriced_runs: 2, plan_priced_runs: 2, plan_unpriced_runs: 0,
      },
    });
    const shown = moneyShownIn(billedUnpriced, 'en');
    expect([shown.billed, shown.apiEquivalent]).toEqual(['not priced', '$3.00']);
    expect(shown.notes).toEqual(['2 runs billed, not fully priced']);
    // A run that moved keeps its reported $4 as a floor: shown as "at least".
    const floor = moneyShownIn(totals({
      invocations: 1,
      money: {
        billed_usd: 4, plan_api_equivalent_usd: 0, unpriced_runs: 1,
        billed_priced_runs: 0, billed_unpriced_runs: 1, plan_priced_runs: 0, plan_unpriced_runs: 0,
      },
    }), 'en');
    expect(floor.billed).toBe('at least $4.00');
  });

  it('the usage view shows billed and API-equivalent side by side with the price date and the notes', async () => {
    render(<UsageView session={makeSession({ id: 'ses_1' })} usageClient={{ sessionUsage: () => Promise.resolve(report(priced)) }} />);
    await waitFor(() => { expect(screen.getByTestId('usage-billed').textContent).toBe('$1.50'); });
    expect(screen.getByTestId('usage-api-equivalent').textContent).toBe('$12.25');
    const notes = screen.getByTestId('usage-money-notes').textContent ?? '';
    for (const text of ['priced as of 2026-12-01', 'billing not confirmed', 'used a tool from your library']) expect(notes).toContain(text);
    const row = within(screen.getByTestId('usage-by-agent')).getByText('agt_dev').closest('tr');
    expect(row?.textContent).toContain('$1.50');
  });

  it('says the pause banner and the cost limit in Spanish, with Spanish dollars', async () => {
    const session = makeSession({ id: 'ses_1', status: 'Paused', paused_at_utc_ms: 1, pause_reason: { reason: 'limit', kind: 'billed_cost' } });
    const sessionCostLimit = (): Promise<{ max_billed_usd: number; own: boolean; billed_usd: number; billed_unpriced_runs: number }> =>
      Promise.resolve({ max_billed_usd: 5, own: true, billed_usd: 6, billed_unpriced_runs: 1 });
    const dollars = (n: number): string => new Intl.NumberFormat('es', { style: 'currency', currency: 'USD' }).format(n);
    setLocale('es');
    try {
      render(<SessionPauseBanner session={session} busy={false} onStopNow={vi.fn()} onResume={vi.fn()} costLimit={{ plansClient: { saveSessionCostLimit: vi.fn(), sessionCostLimit }, onStop: vi.fn() }} />);
      const banner = (await screen.findByTestId('session-pause-banner')).textContent ?? '';
      for (const text of ['En pausa desde', 'porque sus ejecuciones facturadas llegaron al límite de coste de la sesión.', `Facturado hasta ahora ${dollars(6)} de un límite de ${dollars(5)}`, '1 ejecución facturada', 'Subir el límite de esta sesión']) expect(banner).toContain(text);
      for (const text of ['Paused since', 'because', 'Billed so far']) expect(banner).not.toContain(text);
    } finally {
      setLocale(null);
    }
  });

  it('a session paused at its cost limit shows what it billed, raises the limit then resumes, or stops', async () => {
    const session = makeSession({ id: 'ses_1', status: 'Paused', paused_at_utc_ms: 1, pause_reason: { reason: 'limit', kind: 'billed_cost' } });
    const saveSessionCostLimit = vi.fn((_id: string, max: number) => Promise.resolve({ max_billed_usd: max }));
    const sessionCostLimit = (): Promise<{ max_billed_usd: number; own: boolean; billed_usd: number; billed_unpriced_runs: number }> =>
      Promise.resolve({ max_billed_usd: 5, own: true, billed_usd: 6, billed_unpriced_runs: 2 });
    const onResume = vi.fn();
    const onStop = vi.fn();
    render(
      <SessionPauseBanner
        session={session} busy={false} onStopNow={vi.fn()} onResume={onResume}
        costLimit={{ plansClient: { saveSessionCostLimit, sessionCostLimit }, onStop }}
      />,
    );
    const billed = (await screen.findByTestId('session-cost-limit-billed')).textContent ?? '';
    for (const text of ['$6.00', 'of a $5.00 limit', '2 billed runs are not fully priced: the limit counts only what is known']) expect(billed).toContain(text);
    expect(screen.queryByTestId('session-pause-resume')).toBeNull();
    // A limit at or below what is billed would not lift the pause.
    fireEvent.change(screen.getByTestId('session-cost-limit-input'), { target: { value: '6' } });
    fireEvent.click(screen.getByTestId('session-cost-limit-raise'));
    expect(await screen.findByText(/more than the \$6\.00 billed/)).toBeTruthy();
    expect(saveSessionCostLimit).not.toHaveBeenCalled();
    fireEvent.change(screen.getByTestId('session-cost-limit-input'), { target: { value: '25' } });
    fireEvent.click(screen.getByTestId('session-cost-limit-raise'));
    await waitFor(() => { expect(onResume).toHaveBeenCalledTimes(1); });
    expect(saveSessionCostLimit).toHaveBeenCalledWith('ses_1', 25);
    fireEvent.click(screen.getByTestId('session-cost-limit-stop'));
    expect(onStop).toHaveBeenCalledTimes(1);
  });
});

describe('Settings > Plans and prices (PRICING-04)', () => {
  it('saves a plan price from its month and explains a plan worth that is not shown', async () => {
    const savePlanPrices = vi.fn((list: readonly PlanPriceEntry[]) => Promise.resolve([...list]));
    render(<PlanPricesEditor client={{ planPrices: () => Promise.resolve([]), savePlanPrices }} harnesses={[harness([])]} />);
    fireEvent.click(await screen.findByTestId('plan-add'));
    fireEvent.change(screen.getByTestId('plan-name-0'), { target: { value: 'Max' } });
    fireEvent.change(screen.getByTestId('plan-usd-0'), { target: { value: '100' } });
    fireEvent.change(screen.getByTestId('plan-from-0'), { target: { value: '2026-11' } });
    fireEvent.click(screen.getByTestId('plan-prices-save'));
    await waitFor(() => { expect(savePlanPrices).toHaveBeenCalledTimes(1); });
    expect(savePlanPrices.mock.calls[0]?.[0]).toEqual([{ harness_id: 'ClaudeCode', plan_name: 'Max', monthly_usd: 100, effective_from: '2026-11-01' }]);

    const planWorth = vi.fn(() => Promise.resolve({
      rows: [
        { harness_id: 'ClaudeCode', summary: { harness_id: 'ClaudeCode', plan_usd: 100, api_equivalent_usd: 420, unpriced_runs: 0, period_from_utc_ms: 0, period_to_utc_ms: 1, multiplier: 4.2 } },
        { harness_id: 'Pi', summary: { harness_id: 'Pi', plan_usd: 20, api_equivalent_usd: 30, unpriced_runs: 3, period_from_utc_ms: 0, period_to_utc_ms: 1, multiplier: null } },
        { harness_id: 'Codex', omitted: 'no_plan_price' as const },
        { harness_id: 'Hermes', omitted: 'not_priced' as const },
      ],
      workspaces_left_out: 1,
    }));
    render(<PlanWorthView client={{ planWorth }} harnesses={[harness([])]} nowUtcMs={Date.UTC(2026, 11, 25)} />);
    expect((await screen.findByTestId('plan-worth-ClaudeCode')).textContent).toContain('4.2×');
    // Some runs without a figure: a floor, with no ratio.
    const pi = screen.getByTestId('plan-worth-Pi').textContent ?? '';
    expect(pi).toContain('at least $30.00 on the API');
    expect(pi).not.toContain('×');
    expect(screen.getByTestId('plan-worth-Codex').textContent).toContain('No plan price is set for this CLI.');
    expect(screen.getByTestId('plan-worth-Hermes').textContent).toContain('None of its plan runs this month has a price.');
    expect(screen.getByTestId('plan-worth-left-out').textContent).toContain('1 project could not be read');
    // The latest whole month that is over: November 2026.
    expect(planWorth).toHaveBeenCalledWith(Date.UTC(2026, 10, 1), Date.UTC(2026, 11, 1));
  });

  it('says plan worth in Spanish, with dollars and months as Spanish writes them', async () => {
    const planWorth = vi.fn(() => Promise.resolve({
      rows: [
        { harness_id: 'Pi', summary: { harness_id: 'Pi', plan_usd: 20, api_equivalent_usd: 30, unpriced_runs: 3, period_from_utc_ms: 0, period_to_utc_ms: 1, multiplier: null } },
        { harness_id: 'Codex', omitted: 'no_plan_price' as const },
      ],
      workspaces_left_out: 0,
    }));
    const dollars = (n: number): string => new Intl.NumberFormat('es', { style: 'currency', currency: 'USD' }).format(n);
    setLocale('es');
    try {
      render(<PlanWorthView client={{ planWorth }} harnesses={[harness([])]} nowUtcMs={Date.UTC(2026, 11, 25)} />);
      const pi = (await screen.findByTestId('plan-worth-Pi')).textContent ?? '';
      for (const text of [`${dollars(20)} pagados`, `al menos ${dollars(30)} en la API`, '3 ejecuciones sin precio']) expect(pi).toContain(text);
      expect(screen.getByTestId('plan-worth-Codex').textContent).toContain('Esta CLI no tiene precio de plan.');
      expect(screen.getByTestId('plan-worth-view').textContent).toContain('noviembre de 2026');
      expect(screen.getByTestId('plan-worth-view').textContent).not.toContain('What your plans were worth');
    } finally {
      setLocale(null);
    }
  });

  it('a model with no price reads not priced and a saved price is marked as yours', async () => {
    const saveModelPrice = vi.fn((_h: string, _m: string, p: ModelPrice) => Promise.resolve({ ...p, source: 'user' as const, effective_date: '2026-12-25' }));
    const onSaved = vi.fn();
    const listed = [harness([{ id: 'm1', label: 'Model one', efforts: [] }, { id: 'mlx', label: 'Local', efforts: [], local: true }])];
    render(<ModelPriceCatalogEditor client={{ saveModelPrice }} harnesses={listed} onSaved={onSaved} />);
    expect(screen.getByTestId('model-price-ClaudeCode-mlx').textContent).toContain('Runs on this computer');
    expect(screen.queryByTestId('model-price-mlx-input')).toBeNull();
    const row = screen.getByTestId('model-price-ClaudeCode-m1');
    expect(row.textContent).toContain('not priced');
    fireEvent.change(screen.getByTestId('model-price-m1-input'), { target: { value: '3' } });
    fireEvent.change(screen.getByTestId('model-price-m1-output'), { target: { value: '15' } });
    fireEvent.click(screen.getByTestId('model-price-m1-save'));
    await waitFor(() => { expect(row.textContent).toContain('yours · 2026-12-25'); });
    expect(saveModelPrice).toHaveBeenCalledWith('ClaudeCode', 'm1', { input: 3, output: 15, cached_input: null });
    // The CLI list the app holds takes the saved price: coming back shows it with no reload.
    const saved = { input: 3, output: 15, cached_input: null, source: 'user' as const, effective_date: '2026-12-25' };
    expect(onSaved).toHaveBeenCalledWith('ClaudeCode', 'm1', saved);
    const after = withModelPrice(listed, 'ClaudeCode', 'm1', saved);
    expect(after[0]?.descriptor.models.map((m) => m.price_per_mtok ?? null)).toEqual([saved, null]);
  });

  it('saves the session cost limit and the artifact limit, keeping the default of 200 MB', async () => {
    const patchSettings = vi.fn((patch: object) => Promise.resolve(patch));
    render(<CostLimitsEditor workerClient={{ getSettings: () => Promise.resolve({}), patchSettings }} />);
    const mb = screen.getByTestId('cost-limit-artifact-mb');
    await waitFor(() => { expect(mb instanceof HTMLInputElement ? mb.value : null).toBe('200'); });
    fireEvent.change(screen.getByTestId('cost-limit-session-usd'), { target: { value: '10' } });
    fireEvent.click(screen.getByTestId('cost-limits-save'));
    await waitFor(() => { expect(patchSettings).toHaveBeenCalledTimes(1); });
    expect(patchSettings).toHaveBeenCalledWith({ cost_limits: { max_session_billed_usd: 10, artifact_limit_bytes: 200 * 1024 * 1024 } });
  });
});
