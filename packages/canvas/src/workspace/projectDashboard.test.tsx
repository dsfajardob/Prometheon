import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  DashboardResponse, DashboardSeries, Project, ProjectDashboardFilter, ProjectDashboardResponse, ProjectTileDef, ProjectTilePatch, UsageTotals,
} from '@prometheon/contracts';
import type { DashboardApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { DashboardClientContext } from '../dashboard/dashboardLinks';
import { figuresToDraw } from '../figureSignal';
import { daemonLast30Figures } from '../home/Last30DaysSection';
import { ProjectOverviewTab } from '../projects/ProjectOverviewTab';
import { ProjectDashboardTab } from './ProjectDashboardTab';
import type { DashboardClient } from './ProjectDashboardTab';

const DAY = 86_400_000;
const PROJECT: Project = { id: 'prj_1', name: 'P', description: '', root_path: '/w', asset_output_subdir: '', core_instruction: '', linked_folders: [], created_at_utc_ms: 0, updated_at_utc_ms: 0 };
const TILE: ProjectTileDef = { id: 'tile_1', project_id: 'prj_1', title: 'Coverage', source: { kind: 'pin', pin_name: 'coverage' }, mode: 'line', position: 0 };
const series = (version: string, values: readonly (number | null)[]): DashboardSeries => ({
  name: 'coverage', value_kind: 'number', unit: '%', flow_version_id: version,
  points: values.map((value, i) => ({ bucket_start_utc_ms: i * DAY, value, sessions: value === null ? 0 : 1 })),
});
const answer = (tile: ProjectTileDef): ProjectDashboardResponse => ({
  project_id: 'prj_1', filter: {}, bucket: 'day', bucket_starts_utc_ms: [0, DAY, 2 * DAY],
  tiles: [{ tile, unit: '%', series: [series('v1', [60, null, 70]), series('v2', [null, 90, null])], other_units: ['lines'] }],
  flows: [{ id: 'flw_a', label: 'Build' }], triggers: [],
});

function fakeClient(): DashboardClient & { readonly calls: ProjectDashboardFilter[] } {
  let tile = TILE;
  const calls: ProjectDashboardFilter[] = [];
  return {
    calls,
    getProjectDashboard: vi.fn((_id: string, filter: ProjectDashboardFilter) => { calls.push(filter); return Promise.resolve(answer(tile)); }),
    downloadProjectDashboardCsv: vi.fn((_id: string, _filter: ProjectDashboardFilter) => Promise.resolve(new Blob(['tile\r\n'], { type: 'text/csv' }))),
    createProjectTile: vi.fn(() => Promise.resolve(TILE)),
    updateProjectTile: vi.fn((_p: string, _t: string, patch: ProjectTilePatch) => { tile = { ...tile, mode: patch.mode ?? tile.mode }; return Promise.resolve(tile); }),
    deleteProjectTile: vi.fn(() => Promise.resolve()),
  };
}

afterEach(cleanup);

describe('ProjectDashboardTab (PROJECTDASH-04, 1440x900)', () => {
  it('adds, changes and removes tiles; the table splits series by version and shows gaps', async () => {
    const client = fakeClient();
    render(<ProjectDashboardTab project={PROJECT} client={client} />);
    expect(await screen.findByTestId('dashboard-line-tile_1-1')).toBeTruthy();
    expect(screen.getByTestId('dashboard-other-units-tile_1').textContent).toContain('lines');

    fireEvent.change(screen.getByTestId('dashboard-add-title'), { target: { value: 'Done' } });
    fireEvent.change(screen.getByTestId('dashboard-add-source'), { target: { value: 'cards_done' } });
    fireEvent.click(screen.getByTestId('dashboard-add-submit'));
    await waitFor(() => { expect(client.createProjectTile).toHaveBeenCalledWith('prj_1', { title: 'Done', source: { kind: 'measure', measure: 'cards_done' }, mode: 'line' }); });

    expect(screen.getByTestId('dashboard-mode-tile_1-line').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('dashboard-remove-tile_1').getAttribute('aria-label')).toBe('Remove Coverage');
    fireEvent.click(screen.getByTestId('dashboard-mode-tile_1-table'));
    const table = await screen.findByTestId('dashboard-table-tile_1');
    const headers = within(table).getAllByRole('columnheader').map((h) => h.textContent);
    expect(headers).toEqual(['Day', 'coverage · flow v1', 'coverage · flow v2']);
    expect(within(table).getAllByLabelText('No session')).toHaveLength(3);

    fireEvent.click(screen.getByTestId('dashboard-remove-tile_1'));
    await waitFor(() => { expect(client.deleteProjectTile).toHaveBeenCalledWith('prj_1', 'tile_1'); });
  });

  it('filters by flow and downloads the filtered CSV', async () => {
    const client = fakeClient();
    render(<ProjectDashboardTab project={PROJECT} client={client} />);
    await screen.findByTestId('dashboard-tile-tile_1');
    fireEvent.change(screen.getByTestId('dashboard-filter-flow'), { target: { value: 'flw_a' } });
    await waitFor(() => { expect(client.calls.at(-1)).toEqual({ flow_id: 'flw_a' }); });
    const revoke = vi.fn();
    URL.createObjectURL = vi.fn(() => 'blob:csv');
    URL.revokeObjectURL = revoke;
    fireEvent.click(screen.getByTestId('dashboard-csv'));
    await waitFor(() => { expect(client.downloadProjectDashboardCsv).toHaveBeenCalledWith('prj_1', { flow_id: 'flw_a' }); });
    await waitFor(() => { expect(revoke).toHaveBeenCalledWith('blob:csv'); });
  });

  it("reads the Home strip's finished sessions as the daemon gave them, and nothing of a strip where none finished", () => {
    const recent = { days: 30, tokens: 1_155, sessions: 3, runs: 7, tokens_not_reported: 0, money: { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 7 } };
    const strip = { from_utc_ms: 0, to_utc_ms: DAY, sessions: 4, succeeded: 3, failed: 1, cards_done: 7, tokens: 12_000, duration_ms: 90_000, days: [] };
    const shown = (s: typeof strip): readonly (readonly [string, string])[] => figuresToDraw(daemonLast30Figures(recent, s, 'en').figures).map((f) => [f.key, f.text] as const);
    // The cost nobody reported and the money nobody priced are not drawn.
    expect(shown(strip)).toEqual([['sessions', '3'], ['runs', '7'], ['succeeded', '3 of 4'], ['cards', '7'], ['tokens', '1.2k'], ['time', '2 min']]);
    // No session finished: its cards and time are not measured, not "0".
    expect(shown({ ...strip, sessions: 0, succeeded: 0, failed: 0, cards_done: 0, duration_ms: 0 })).toEqual([['sessions', '3'], ['runs', '7'], ['tokens', '1.2k']]);
  });
});

const OVERVIEW_PROJECT: Project = { ...PROJECT, id: 'prj_site', name: 'Site' };
const seededDashboard: DashboardResponse = {
  level: 'project', from_day: '2026-12-01', to_day: '2026-12-30', bucket: 'day',
  tokens: { current: 990, previous: null, change_percent: null },
  billed_usd: { current: 0, previous: null, change_percent: null },
  api_equivalent_usd: { current: 0, previous: null, change_percent: null },
  sessions: { current: 2, previous: null, change_percent: null },
  runs: 6, tokens_not_reported: 0, money: { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 6 },
  kpis: [{ key: 'success_rate', label: 'Output passed its check', value: { kind: 'too_few_to_say', items: 0 } }],
  chart: [], rows: [], omitted: [{ reason: 'not_priced', runs: 6 }], active_run_count: 0,
};
const seededTotals: UsageTotals = {
  key: null, invocations: 6, tokens: { input_tokens: 720, output_tokens: 270, cached_tokens: null },
  input_not_reported: 0, output_not_reported: 0, cached_not_reported: 6, duration_ms: 1_000, tool_calls: 0,
  checked_outputs: 0, valid_outputs: 0, limit_hits: 0,
};

function renderOverview(dashboard: DashboardResponse, totals: UsageTotals, statuses: readonly ('NeedsYou' | 'Running' | 'Paused')[]): void {
  const client: DashboardApiClient = {
    dashboard: () => Promise.resolve(dashboard), dashboardCsv: () => Promise.resolve(new Blob([])),
    recent: () => Promise.reject(new Error('unused')), forgetProject: () => Promise.resolve(),
  };
  const sessions = statuses.map((status, i) => makeSession({ id: `ses_${String(i)}`, project_id: OVERVIEW_PROJECT.id, status }));
  render(
    <DashboardClientContext value={client}>
      <ProjectOverviewTab project={OVERVIEW_PROJECT} sessions={sessions} agents={[]} harnesses={[]} projectFlows={[]}
        onSelectTab={vi.fn()} usageClient={{ usageTotals: () => Promise.resolve(totals), sessionUsage: vi.fn() }} />
    </DashboardClientContext>,
  );
}

describe('Project Overview metrics: quiet numbers (1440x900)', () => {
  it('draws what was measured in a fixed order, zeros beside a figure with signal, and no unknown, KPI or delta', async () => {
    renderOverview(seededDashboard, seededTotals, ['NeedsYou', 'NeedsYou']);
    const usage = await screen.findByTestId('project-overview-usage-totals');
    await waitFor(() => { expect(within(usage).getByTestId('project-usage-duration').textContent).toBe('1s'); });
    const stats = screen.getByTestId('project-overview-session-stats');
    expect([...stats.querySelectorAll('[data-part="stat"]')].map((t) => t.textContent)).toEqual(['Needs you2', 'Running0', 'Failed0', 'Completed0']);
    // Tokens, run time and tool calls (a zero beside them); checked outputs over none and money nobody priced are not drawn.
    expect([...usage.querySelectorAll('[data-part="stat"]')].map((t) => t.textContent)).toEqual(['Tokens990', 'Run time1s', 'Tool calls0']);
    const text = screen.getByTestId('project-overview-metrics').textContent ?? '';
    for (const dead of ['not priced', 'not reported', 'Too few to say', '0 / 0', 'period before', 'no price']) expect(text).not.toContain(dead);
  });

  it('says one sentence when nothing was measured, and shows Billed once a run was priced', async () => {
    const silent: DashboardResponse = { ...seededDashboard, tokens: { current: 0, previous: null, change_percent: null }, runs: 0, money: { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 0 } };
    renderOverview(silent, { ...seededTotals, invocations: 0, duration_ms: 0 }, ['Paused']);
    expect((await screen.findByTestId('project-overview-no-metrics')).textContent).toBe('Nothing measured in the last 30 days yet.');
    expect(screen.queryByTestId('project-overview-session-stats')).toBeNull();
    cleanup();
    const priced: DashboardResponse = {
      ...seededDashboard,
      money: { billed_usd: 2.5, plan_api_equivalent_usd: 0, unpriced_runs: 0, billed_priced_runs: 6, billed_unpriced_runs: 0, plan_priced_runs: 0, plan_unpriced_runs: 0 },
    };
    renderOverview(priced, seededTotals, ['Running']);
    expect((await screen.findByTestId('project-usage-billed')).textContent).toBe('$2.50');
  });
});
