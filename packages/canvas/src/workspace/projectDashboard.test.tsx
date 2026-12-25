import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { DashboardSeries, Project, ProjectDashboardFilter, ProjectDashboardResponse, ProjectTileDef, ProjectTilePatch } from '@prometheon/contracts';
import { HomeStrip } from '../home/HomeOverviewPage';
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

  it("shows the Home strip's numbers as the daemon gave them", async () => {
    const getHomeStrip = vi.fn(() => Promise.resolve({ from_utc_ms: 0, to_utc_ms: DAY, sessions: 4, succeeded: 3, failed: 1, cards_done: 7, tokens: 12_000, duration_ms: 90_000, days: [] }));
    render(<HomeStrip client={{ getHomeStrip }} />);
    expect((await screen.findByTestId('home-strip-sessions')).textContent).toContain('3 / 4');
    expect(screen.getByTestId('home-strip-cards').textContent).toContain('7');
    expect(screen.getByTestId('home-strip-cost').textContent).toContain('not reported');
  });
});
