import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  DashboardQueryParams, DashboardResponse, DashboardRow, InvocationRecord, LinkedFolder, Project, RecentConsumptionSummary,
  SessionUsageReport,
} from '@prometheon/contracts';
import { createSpec002ApiClient, readDashboardState, useNavigationStore } from '@prometheon/domain';
import type { DashboardApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { FoldersTab } from '../workspace/FoldersTab';
import { UsageView } from '../session/UsageView';
import { SessionInvocationContext } from '../session/SessionWorkspace';
import { DashboardClientContext, FolderUsageLine, ProjectConsumptionNumbers, RecentMoneyTiles } from './dashboardLinks';

const recent: RecentConsumptionSummary = {
  days: 30, tokens: 4_200, sessions: 6, runs: 17,
  money: { billed_usd: 1.25, plan_api_equivalent_usd: 9.5, unpriced_runs: 2 },
};
const money = { billed_usd: 0.75, plan_api_equivalent_usd: 3.5, unpriced_runs: 0 };
const folderRow: DashboardRow = {
  key: 'fld_web', label: 'Web', kind: 'folder', opens: 'folder', runs: 4, sessions: 2,
  input_tokens: 1_000, output_tokens: 234, cached_tokens: 0, money, last_run_at_utc_ms: null, removed: false,
};
const projectAnswer: DashboardResponse = {
  level: 'project', from_day: '2026-11-27', to_day: '2026-12-26', bucket: 'day',
  tokens: { current: 1_234, previous: 617, change_percent: 100 },
  billed_usd: { current: 0.75, previous: null, change_percent: null },
  api_equivalent_usd: { current: 3.5, previous: 3.5, change_percent: 0 },
  sessions: { current: 2, previous: null, change_percent: null },
  kpis: [], chart: [], rows: [folderRow], omitted: [], active_run_count: 0,
};

function client(): DashboardApiClient & { readonly reads: DashboardQueryParams[]; readonly recentReads: unknown[] } {
  const reads: DashboardQueryParams[] = [];
  const recentReads: unknown[] = [];
  return {
    reads, recentReads,
    dashboard: (p) => { reads.push(p); return Promise.resolve(projectAnswer); },
    dashboardCsv: () => Promise.resolve(new Blob([])),
    recent: (scope) => { recentReads.push(scope); return Promise.resolve(recent); },
    forgetProject: () => Promise.resolve(),
  };
}

const withClient = (c: DashboardApiClient, view: ReactElement): ReactElement => (
  <div style={{ width: 1440, height: 900 }}><DashboardClientContext value={c}>{view}</DashboardClientContext></div>
);

/** The Dashboard the address now says, after a link was followed. */
const opened = (): DashboardQueryParams => readDashboardState(window.location.search);

describe('Dashboard entry points (1440x900)', () => {
  beforeEach(() => {
    window.history.replaceState(null, '', '/');
    useNavigationStore.setState({ activePage: 'home', activeSessionId: null });
  });
  afterEach(() => { cleanup(); });

  it('Home reads its last 30 days from /api/dashboard/recent, Billed and API-equivalent apart, and opens the dashboard', async () => {
    const c = client();
    render(withClient(c, (
      <HomeOverviewPage sessions={[]} agents={[]} projects={[]} onOpenSession={vi.fn()} onOpenProject={vi.fn()}
        onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />
    )));
    const row = await screen.findByTestId('home-recent-consumption');
    expect(within(row).getByTestId('recent-billed').textContent).toBe('$1.25');
    expect(within(row).getByTestId('recent-api-equivalent').textContent).toBe('$9.50');
    expect(within(row).getByTestId('recent-runs').textContent).toBe('17');
    expect(row.textContent).toContain('2 runs not priced');
    expect(c.recentReads).toEqual([{ days: 30 }]);
    fireEvent.click(screen.getByTestId('home-open-dashboard'));
    expect(useNavigationStore.getState().activePage).toBe('dashboard');
    expect(opened()).toMatchObject({ level: 'all', preset: 'last30_days' });
  });

  it('a project shows its big numbers from the dashboard and links to it filtered to the project', async () => {
    const c = client();
    render(withClient(c, <ProjectConsumptionNumbers projectId="prj_shop" />));
    expect((await screen.findByTestId('big-tokens')).textContent).toContain('1,234');
    expect(screen.getByTestId('big-tokens').textContent).toContain('+100% on the period before');
    expect(screen.getByTestId('big-api_equivalent_usd').textContent).toContain('$3.50');
    expect(c.reads.at(-1)).toMatchObject({ level: 'project', project_id: 'prj_shop' });
    fireEvent.click(screen.getByTestId('project-open-dashboard'));
    expect(opened()).toMatchObject({ level: 'project', project_id: 'prj_shop' });
  });

  it('each folder shows its card work of the last 30 days and opens the dashboard at that folder', async () => {
    const c = client();
    const folder = (id: string, label: string): LinkedFolder => ({
      id, path: `/Users/dev/shop/${label}`, label, is_primary_output: id === 'fld_web', access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', description: '',
    });
    const project: Project = {
      id: 'prj_shop', name: 'Shop', description: '', root_path: '/Users/dev/shop', asset_output_subdir: 'outputs',
      linked_folders: [folder('fld_web', 'web'), folder('fld_api', 'api')], core_instruction: DEFAULT_CORE_INSTRUCTION,
      created_at_utc_ms: 1_760_000_000_000, updated_at_utc_ms: 1_760_000_100_000,
    };
    render(withClient(c, <FoldersTab project={project} apiClient={createSpec002ApiClient('http://127.0.0.1:4310')} onUpdateFolders={vi.fn().mockResolvedValue(null)} />));
    const web = await screen.findByTestId('folder-usage-fld_web');
    expect(web.textContent).toContain('1,234 tokens · $0.75 billed · $3.50 API-equivalent');
    expect(screen.getByTestId('folder-usage-fld_api').textContent).toContain('No card work in the last 30 days');
    expect(c.reads).toHaveLength(1);
    fireEvent.click(screen.getByTestId('folder-open-dashboard-fld_web'));
    expect(opened()).toMatchObject({ level: 'folder', project_id: 'prj_shop', folder_id: 'fld_web' });
  });

  it('Home and a folder read runs that reported nothing as not reported and not priced, never 0', () => {
    const none = { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 11 };
    const silent: DashboardRow = { ...folderRow, runs: 11, input_tokens: 0, output_tokens: 0, tokens_not_reported: 11, money: none };
    render(<div>
      <RecentMoneyTiles summary={{ ...recent, runs: 11, tokens: 0, tokens_not_reported: 11, money: none }} />
      <FolderUsageLine projectId="prj_shop" folderId="fld_web" row={silent} />
    </div>);
    expect(screen.getByTestId('recent-billed').textContent).toBe('not priced');
    expect(screen.getByTestId('recent-api-equivalent').textContent).toBe('not priced');
    expect(screen.getByTestId('folder-usage-fld_web').textContent).toContain('tokens not reported · not priced billed · not priced API-equivalent');
  });

  it('a period where nothing ran reads $0.00, not "not priced"', () => {
    render(<RecentMoneyTiles summary={{ ...recent, runs: 0, sessions: 0, tokens: 0, money: { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 0 } }} />);
    expect(screen.getByTestId('recent-billed').textContent).toBe('$0.00');
    expect(screen.getByTestId('recent-api-equivalent').textContent).toBe('$0.00');
  });

  it("a session's usage opens the dashboard at that session and counts its runs' sub-agents", async () => {
    const run = (id: string, subAgents: number | undefined): InvocationRecord => ({
      id, run_id: 'run_1', node_id: 'dev', agent_id: 'dev', iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: 1,
      duration_ms: 1_000, input_tokens: 10, output_tokens: 2, incomplete_metrics: false,
      ...(subAgents === undefined ? {} : { sub_agent_count: subAgents }),
    });
    const session = makeSession({ id: 'ses_9', project_id: 'prj_shop' });
    useNavigationStore.setState({ activePage: 'home', activeSessionId: 'ses_9' });
    render(withClient(client(), (
      <SessionInvocationContext value={{ onInspectInvocation: vi.fn(), invocations: [run('inv_1', 2), run('inv_2', 1), run('inv_3', undefined)] }}>
        <UsageView session={session} usageClient={{ sessionUsage: () => new Promise(() => undefined) }} />
      </SessionInvocationContext>
    )));
    await waitFor(() => { expect(screen.getByTestId('session-view-usage').textContent).toContain('3 sub-agents'); });
    fireEvent.click(screen.getByTestId('usage-open-dashboard'));
    expect(useNavigationStore.getState()).toMatchObject({ activePage: 'dashboard', activeSessionId: null });
    expect(opened()).toMatchObject({ level: 'session', project_id: 'prj_shop', session_id: 'ses_9' });
  });

  it("the daemon's sub-agent share names their tokens as a part and a silent run as not reported, never 0", async () => {
    const report: SessionUsageReport = {
      session_id: 'ses_9', incomplete_agents: [], by_agent: [], by_harness: [], by_turn: [], by_round: [], top_cards: [],
      consults: [], column_durations: [], gate_waits: [],
      totals: {
        key: null, invocations: 3, tokens: { input_tokens: 9_000, output_tokens: 1_000, cached_tokens: 0 },
        input_not_reported: 0, output_not_reported: 0, cached_not_reported: 0, duration_ms: 1_000, tool_calls: null,
        checked_outputs: 0, valid_outputs: 0, limit_hits: 0,
      },
      sub_agents: { runs: 3, sub_agents: 5, included_tokens: 2_000, added_tokens: 500, not_reported_runs: 1 },
    };
    render(<UsageView session={makeSession({ id: 'ses_9' })} usageClient={{ sessionUsage: () => Promise.resolve(report) }} />);
    await waitFor(() => {
      expect(screen.getByTestId('session-view-usage').textContent).toContain('5 sub-agents, 2.5k of these tokens, 1 run not reported');
    });
  });
});
