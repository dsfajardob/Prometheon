import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DashboardLevel, DashboardQueryParams, DashboardResponse, DashboardRow } from '@prometheon/contracts';
import { consumptionQuery, readDashboardState } from '@prometheon/domain';
import type { DashboardApiClient } from '@prometheon/domain';
import { DashboardPage } from './DashboardPage';

const money = { billed_usd: 1.5, plan_api_equivalent_usd: 4, unpriced_runs: 0 };

function row(key: string, label: string, kind: DashboardRow['kind'], opens: DashboardLevel | null, runs = 3): DashboardRow {
  return { key, label, kind, opens, runs, sessions: 1, input_tokens: 100, output_tokens: 20, cached_tokens: 5, tokens_not_reported: 0, money, last_run_at_utc_ms: null, removed: false };
}

function answer(p: DashboardQueryParams): DashboardResponse {
  const level = p.level ?? 'all';
  const rows: Record<string, DashboardRow[]> = {
    all: [row('prj_shop', 'Shop', 'project', 'project'), { ...row('prj_old', 'Old', 'project', 'project'), removed: true }],
    project: [row('fld_a', 'Web', 'folder', 'folder'), row('shared', 'Shared work', 'shared_work', 'folder'), row('ses_1', 'Checkout', 'session', 'session')],
    folder: [row('ses_1', 'Checkout', 'session', 'session')],
    session: [row('run_1', 'run_1', 'run', null)],
  };
  const cutRows = p.cut === 'cli' ? [row('Codex', 'Codex', 'cut', null)] : p.cut ? [row('x', 'X', 'cut', null)] : null;
  return {
    level, from_day: '2026-11-27', to_day: '2026-12-26', bucket: 'day',
    tokens: { current: 1200, previous: 1000, change_percent: 20 },
    billed_usd: { current: 1.5, previous: null, change_percent: null },
    api_equivalent_usd: { current: 4, previous: 0, change_percent: null },
    sessions: { current: 3, previous: 3, change_percent: 0 },
    kpis: [
      { key: 'success_rate', label: 'Success rate', value: { kind: 'too_few_to_say', items: 3 } },
      { key: 'first_output', label: 'First output', value: { kind: 'value', value: 2.5, unit: 's', items: 9 } },
    ],
    chart: [
      { start_day: '2026-12-25', parts: [{ key: 'prj_shop', label: 'Shop', value: 700 }, { key: 'prj_old', label: 'Old', value: 300 }] },
      { start_day: '2026-12-26', parts: [] },
    ],
    rows: cutRows ?? rows[level] ?? [],
    omitted: [
      { reason: 'not_priced', runs: 2, run_ids: ['run_a', 'run_b'] },
      { reason: 'store_unavailable', runs: 1, run_ids: [] },
    ],
    active_run_count: 2,
  };
}

function fakeClient(read: (p: DashboardQueryParams) => DashboardResponse = answer): DashboardApiClient & {
  readonly calls: DashboardQueryParams[]; readonly csvCalls: DashboardQueryParams[]; readonly forgotten: string[];
} {
  const calls: DashboardQueryParams[] = [];
  const csvCalls: DashboardQueryParams[] = [];
  const forgotten: string[] = [];
  return {
    calls, csvCalls, forgotten,
    dashboard: (p) => {
      calls.push(p);
      if (p.preset === 'custom' && (!p.from_day || !p.to_day)) return Promise.reject(new Error('a custom period needs its first and its last day'));
      return Promise.resolve(read(p));
    },
    dashboardCsv: (p) => { csvCalls.push(p); return Promise.resolve(new Blob(['kind,key\r\n'])); },
    recent: () => Promise.resolve({ days: 30, tokens: 0, sessions: 0, runs: 0, money }),
    forgetProject: (id) => { forgotten.push(id); return Promise.resolve(); },
  };
}


describe('DashboardPage (1440x900)', () => {
  beforeEach(() => { window.history.replaceState(null, '', '/?page=dashboard'); });
  afterEach(() => { cleanup(); });

  it('shows the big numbers with their change, the disclosures, the KPI row and the link to Sessions', async () => {
    const client = fakeClient();
    const onWatch = vi.fn();
    const onOpenRun = vi.fn();
    render(<DashboardPage client={client} onWatch={onWatch} onOpenRun={onOpenRun} />);
    expect((await screen.findByTestId('big-tokens')).textContent).toContain('1,200');
    expect(screen.getByTestId('big-tokens').textContent).toContain('+20% on the period before');
    expect(screen.getByTestId('big-billed_usd').textContent).toContain('Nothing in the period before');
    expect(screen.getByTestId('big-sessions').textContent).toContain('Same as the period before');
    expect(screen.getByTestId('kpi-success_rate').textContent).toContain('Too few to say (3)');
    expect(screen.getByTestId('kpi-first_output').textContent).toContain('2.5 s');
    expect(screen.getByText('1 project could not be read; its usage is not in these totals.')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /2 runs with no price/ }));
    fireEvent.click(screen.getByRole('button', { name: 'run_b' }));
    expect(onOpenRun).toHaveBeenCalledWith('run_b');
    fireEvent.click(screen.getByRole('button', { name: 'See 2 running' }));
    expect(onWatch).toHaveBeenCalledOnce();
    expect(screen.getByText('Removed')).toBeTruthy();
  });

  it('drills from all projects to a session with breadcrumbs, keeping the place in the address', async () => {
    const client = fakeClient();
    render(<DashboardPage client={client} />);
    fireEvent.click(await screen.findByRole('button', { name: 'Shop' }));
    await waitFor(() => { expect(client.calls.at(-1)).toMatchObject({ level: 'project', project_id: 'prj_shop' }); });
    expect(readDashboardState(window.location.search)).toMatchObject({ level: 'project', project_id: 'prj_shop' });
    expect(new URLSearchParams(window.location.search).get('page')).toBe('dashboard');
    const crumbs = screen.getByRole('navigation', { name: 'Dashboard level' });
    expect(within(crumbs).getByText('Shop').getAttribute('aria-current')).toBe('page');
    // A project's rows: its folders and Shared work, then its sessions under their own tab.
    expect(await screen.findByRole('button', { name: 'Web' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Checkout' })).toBeNull();
    expect(screen.getByText('Shared work').closest('tr')?.getAttribute('title')).toContain('card work only');
    fireEvent.click(within(screen.getByRole('group', { name: 'Show' })).getByRole('button', { name: 'Sessions' }));
    fireEvent.click(screen.getByRole('button', { name: 'Checkout' }));
    await waitFor(() => { expect(client.calls.at(-1)).toMatchObject({ level: 'session', session_id: 'ses_1' }); });
    expect(within(crumbs).getByText('Checkout').getAttribute('aria-current')).toBe('page');
    fireEvent.click(within(crumbs).getByRole('button', { name: 'All projects' }));
    await waitFor(() => { expect(client.calls.at(-1)).toMatchObject({ level: 'all', project_id: null, session_id: null }); });
  });

  it('plots one figure at a time with patterns, a legend, gaps kept and a table behind it', async () => {
    const client = fakeClient();
    render(<DashboardPage client={client} />);
    const chart = await screen.findByRole('region', { name: 'Consumption chart' });
    expect(within(chart).getByRole('img', { name: 'Tokens by day, stacked' })).toBeTruthy();
    expect(chart.querySelectorAll('pattern')).toHaveLength(2);
    expect(chart.querySelectorAll('g')).toHaveLength(2);
    expect(within(chart).getByRole('list', { name: 'Legend' }).textContent).toContain('ShopOld');
    expect(within(chart).getAllByRole('row')).toHaveLength(3);
    fireEvent.click(within(chart).getByRole('button', { name: 'Billed' }));
    await waitFor(() => { expect(client.calls.at(-1)?.metric).toBe('billed_usd'); });
    expect(within(chart).getByRole('button', { name: 'Billed' }).getAttribute('aria-pressed')).toBe('true');
    expect(within(chart).getByRole('button', { name: 'API-equivalent' }).getAttribute('aria-pressed')).toBe('false');
  });

  it('sorts by any column, recuts the rows and saves the CSV of what is shown', async () => {
    const client = fakeClient();
    render(<DashboardPage client={client} />);
    const table = await screen.findByRole('region', { name: 'Rows' });
    fireEvent.click(within(table).getByRole('button', { name: 'Runs' }));
    await waitFor(() => { expect(client.calls.at(-1)).toMatchObject({ sort: 'runs', ascending: false }); });
    fireEvent.click(within(table).getByRole('button', { name: /Runs/ }));
    await waitFor(() => { expect(client.calls.at(-1)).toMatchObject({ sort: 'runs', ascending: true }); });
    fireEvent.change(within(table).getByLabelText('Recut'), { target: { value: 'agent' } });
    await waitFor(() => { expect(client.calls.at(-1)?.cut).toBe('agent'); });
    const saved: string[] = [];
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) { saved.push(this.download); });
    const made = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:csv');
    vi.spyOn(URL, 'revokeObjectURL').mockReturnValue(undefined);
    fireEvent.click(within(table).getByRole('button', { name: 'Export CSV' }));
    await waitFor(() => { expect(saved).toEqual(['consumption-2026-11-27-2026-12-26.csv']); });
    expect(made).toHaveBeenCalledOnce();
    click.mockRestore();
    vi.restoreAllMocks();
    expect(client.csvCalls.at(-1)).toMatchObject({ cut: 'agent', sort: 'runs', ascending: true });
    expect(consumptionQuery(client.csvCalls.at(-1) ?? {})).toBe('?cut=agent&ascending=true&sort=runs');
  });

  it('filters by a CLI chosen from its recut and shows it as a chip', async () => {
    const client = fakeClient();
    render(<DashboardPage client={client} />);
    fireEvent.click(await screen.findByRole('button', { name: 'Filters' }));
    const cli = await screen.findByLabelText('CLI');
    await waitFor(() => { expect(cli.hasAttribute('disabled')).toBe(false); });
    expect(client.calls.filter((p) => p.cut != null).map((p) => p.cut)).toEqual(['cli', 'model', 'flow', 'agent']);
    fireEvent.change(cli, { target: { value: 'Codex' } });
    await waitFor(() => { expect(client.calls.at(-1)).toMatchObject({ harness_id: 'Codex' }); });
    expect(screen.getByText(/CLI: Codex/)).toBeTruthy();
  });

  it('offers no filter choice for the part nobody reported, which has no key to filter by', async () => {
    const client = fakeClient((p) => (p.cut === 'model' ? { ...answer(p), rows: [row('sonnet', 'sonnet', 'cut', null), row('', 'Not reported', 'cut', null)] } : answer(p)));
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});
    render(<DashboardPage client={client} />);
    fireEvent.click(await screen.findByRole('button', { name: 'Filters' }));
    const model = await screen.findByLabelText('Model');
    await waitFor(() => { expect(model.hasAttribute('disabled')).toBe(false); });
    expect(Array.from(model.querySelectorAll('option')).map((o) => o.textContent)).toEqual(['Any Model', 'sonnet']);
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });

  it('reads counts nobody reported as not reported and money nobody priced as not priced, never 0, and a part as at least', async () => {
    const unpriced = { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 11, billed_priced_runs: 0, billed_unpriced_runs: 0, plan_priced_runs: 0, plan_unpriced_runs: 11 };
    const silent: DashboardRow = { ...row('prj_quiet', 'Quiet', 'project', 'project', 11), input_tokens: 0, output_tokens: 0, cached_tokens: 0, tokens_not_reported: 11, money: unpriced };
    const partial: DashboardRow = { ...row('prj_part', 'Part', 'project', 'project', 4), tokens_not_reported: 1 };
    const noCache: DashboardRow = { ...row('prj_nocache', 'No cache', 'project', 'project', 5), cached_tokens: 0, cached_not_reported: 5 };
    const client = fakeClient((p) => ({
      ...answer(p), rows: [silent, partial, noCache],
      tokens: { current: 0, previous: null, change_percent: null }, billed_usd: { current: 0, previous: 0, change_percent: null },
      money: unpriced, runs: 11, tokens_not_reported: 11,
    }));
    render(<DashboardPage client={client} />);
    const cells = async (label: string): Promise<string[]> => {
      const name = await screen.findByText(label);
      return Array.from(name.closest('tr')?.querySelectorAll('td') ?? []).map((td) => td.textContent);
    };
    expect(await cells('Quiet')).toEqual(['Quiet', '11', '1', 'not reported', 'not reported', 'not priced', 'not priced', '—']);
    expect((await cells('Part')).slice(3, 5)).toEqual(['at least 120', 'at least 5']);
    // Input and output reported, no cached count: Cached reads not reported, never 0.
    expect((await cells('No cache')).slice(3, 5)).toEqual(['120', 'not reported']);
    expect(screen.getByTestId('big-tokens').textContent).toContain('not reported');
    expect(screen.getByTestId('big-billed_usd').textContent).toContain('not priced');
    expect(screen.getByTestId('big-billed_usd').textContent).toContain('Same as the period before');
    expect(screen.getByTestId('big-api_equivalent_usd').textContent).toContain('not priced');
  });

  it('forgets a removed project for good behind a confirmation that says its usage goes and its files stay', async () => {
    const client = fakeClient();
    render(<DashboardPage client={client} />);
    const old = (await screen.findByRole('button', { name: 'Old' })).closest('tr');
    fireEvent.click(within(old ?? document.body).getByRole('button', { name: 'Forget for good' }));
    const dialog = screen.getByTestId('dashboard-forget-dialog');
    expect(dialog.textContent).toContain('usage totals leave the Dashboard');
    expect(dialog.textContent).toContain('files in it stay');
    expect(client.forgotten).toEqual([]);
    const before = client.calls.length;
    fireEvent.click(screen.getByTestId('dashboard-forget-confirm'));
    await waitFor(() => { expect(client.forgotten).toEqual(['prj_old']); });
    await waitFor(() => { expect(client.calls.length).toBe(before + 1); });
    expect(screen.queryByTestId('dashboard-forget-dialog')).toBeNull();
    // A live project's row has no such action.
    expect(within(screen.getByRole('button', { name: 'Shop' }).closest('tr') ?? document.body).queryByRole('button', { name: 'Forget for good' })).toBeNull();
  });

  it('starts picked days from the period on screen, so nothing is refused before the person picks', async () => {
    const client = fakeClient();
    render(<DashboardPage client={client} />);
    await screen.findByTestId('big-tokens');
    fireEvent.change(screen.getByLabelText('Days'), { target: { value: 'custom' } });
    await waitFor(() => { expect(client.calls.at(-1)).toMatchObject({ preset: 'custom', from_day: '2026-11-27', to_day: '2026-12-26' }); });
    expect(screen.getByDisplayValue('2026-11-27').getAttribute('aria-label')).toBe('From');
    expect(screen.queryByRole('alert')).toBeNull();
    expect(client.calls.every((p) => p.preset !== 'custom' || (p.from_day != null && p.to_day != null))).toBe(true);
  });
});
