import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Session, WatchActiveInvocation, WatchActiveResponse } from '@prometheon/contracts';
import { useNavigationStore, useRunTelemetryStore, useWatchWallStore } from '@prometheon/domain';
import type { WatchWallStream } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { FINISHED_SHOWN, SessionsPage } from './SessionsPage';
import type { SessionsPageProps } from './SessionsPage';

vi.mock('@prometheon/inspectors', () => ({
  loadInvocationInspectorDrawer: () => Promise.resolve({
    default: (props: { readonly invocationId?: string | null; readonly live?: { readonly agentName?: string | null; readonly stateLabel: string | null } | null; readonly onOpenSession?: () => void }) => (
      <>
        <div data-testid="invocation-inspector-drawer" data-live={props.live == null ? '' : `${props.live.agentName ?? ''} · ${props.live.stateLabel ?? ''}`}>{props.invocationId}</div>
        {props.onOpenSession === undefined ? null : <button type="button" data-testid="invocation-open-session" onClick={props.onOpenSession}>Open session</button>}
      </>
    ),
  }),
}));

const FORBIDDEN = /#[0-9a-f]{3,8}\b|bg-(zinc|gray|slate|neutral|black|white)|dark:|transition-all/i;

const agent = (n: number): WatchActiveInvocation => ({
  session_id: n % 2 === 0 ? 'ses_a' : 'ses_b',
  session_title: n % 2 === 0 ? 'Login' : 'Billing',
  project_name: 'P',
  running: { invocation_id: `inv_${String(n).padStart(2, '0')}`, node_id: 'dev', agent_id: `agt_${String(n)}`, started_at_utc_ms: 1_000 + n },
  agent_name: `Agent ${String(n)}`,
  active_card_code: n === 0 ? 'C-7' : null,
  active_card_title: n === 0 ? 'Wire the login' : null,
  state: n === 1 ? { kind: 'stuck' } : { kind: 'writing' },
  elapsed_ms: 65_000,
  tightest_limit_ratio: n === 0 ? 0.9 : null,
  tightest_limit: n === 0 ? 'time' : null,
});

const stream: WatchWallStream = {
  subscribeGlobal: () => (): void => {},
  subscribeInvocation: () => (): void => {},
};

const NOW = Date.now();
const SESSIONS: readonly Session[] = [
  makeSession({ id: 'ses_a', title: 'Login', project_name: 'P', status: 'Running', created_at_utc_ms: NOW - 65_000 }),
  makeSession({ id: 'ses_b', title: 'Billing', project_name: 'P', status: 'Running', created_at_utc_ms: NOW - 30_000 }),
  makeSession({ id: 'ses_ask', title: 'Pick a font', project_name: 'Site', status: 'NeedsYou', created_at_utc_ms: NOW - 600_000 }),
  makeSession({ id: 'ses_done', title: 'Old report', project_name: 'Site', status: 'Completed', created_at_utc_ms: NOW - 7_200_000, updated_at_utc_ms: NOW - 3_600_000 }),
];

function page(extra: Partial<SessionsPageProps> & { readonly agents?: number } = {}) {
  const answer: WatchActiveResponse = { invocations: Array.from({ length: extra.agents ?? 0 }, (_, i) => agent(i)) };
  const props: SessionsPageProps = {
    sessions: SESSIONS,
    reader: { getWatchActive: (): Promise<WatchActiveResponse> => Promise.resolve(answer) },
    stream,
    apiBaseUrl: 'http://127.0.0.1:0',
    onOpenSession: (id, tab): void => { useNavigationStore.getState().openSession(id, tab); },
    ...extra,
  };
  return render(<SessionsPage {...props} />);
}

const rowIds = (group: string): string[] =>
  [...screen.getByTestId(`sessions-group-${group}`).querySelectorAll('[data-testid^="sessions-row-"]')].map((el) => (el.getAttribute('data-testid') ?? '').slice('sessions-row-'.length));

const initialNavigation = useNavigationStore.getState();

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  useNavigationStore.setState(initialNavigation, true);
  useRunTelemetryStore.getState().reset();
});

describe('SessionsPage (W7-LIVE, 1440x900)', () => {
  it('lists every session in Running, Needs you and Finished, newest first, each with its duration', () => {
    page({ reader: undefined, stream: undefined });
    expect(rowIds('running')).toEqual(['ses_b', 'ses_a']);
    expect(rowIds('needs_you')).toEqual(['ses_ask']);
    expect(rowIds('finished')).toEqual(['ses_done']);
    expect(screen.getByTestId('sessions-group-count-running').textContent).toBe('2');
    // A running session counts up; a finished one keeps the time it took.
    expect(screen.getByTestId('sessions-duration-ses_a').textContent).toMatch(/^1:0\d$/);
    expect(screen.getByTestId('sessions-duration-ses_done').textContent).toBe('1:00:00');
    expect(screen.getByTestId('sessions-row-ses_done').textContent).toContain('Site');
    // The row's button is named by all it says: the status, the name, the project and where the session stands.
    fireEvent.click(within(screen.getByTestId('sessions-row-ses_ask')).getByRole('button', { name: /^\S.* Pick a font Site · / }));
    expect(useNavigationStore.getState()).toMatchObject({ activePage: 'home', activeSessionId: 'ses_ask' });
    expect(document.body.innerHTML).not.toMatch(FORBIDDEN);
  });

  it('finds sessions by name or project, says when none matches, and hides empty groups', () => {
    page({ reader: undefined, stream: undefined });
    const search = screen.getByTestId('sessions-search');
    fireEvent.change(search, { target: { value: 'site' } });
    expect(screen.queryByTestId('sessions-group-running')).toBeNull();
    expect([rowIds('needs_you'), rowIds('finished')]).toEqual([['ses_ask'], ['ses_done']]);
    fireEvent.change(search, { target: { value: 'BILL' } });
    expect(rowIds('running')).toEqual(['ses_b']);
    fireEvent.change(search, { target: { value: 'nothing like it' } });
    expect(screen.getByTestId('sessions-empty').textContent).toBe('No session matches “nothing like it”.');
  });

  it('shows the first finished sessions and the rest on asking', () => {
    const finished = Array.from({ length: FINISHED_SHOWN + 3 }, (_, i) =>
      makeSession({ id: `ses_f${String(i)}`, title: `F${String(i)}`, status: 'Completed', created_at_utc_ms: NOW - 1_000_000, updated_at_utc_ms: NOW - 1_000 * i }));
    page({ sessions: finished, reader: undefined, stream: undefined });
    expect(rowIds('finished')).toHaveLength(FINISHED_SHOWN);
    expect(rowIds('finished')[0]).toBe('ses_f0');
    fireEvent.click(screen.getByTestId('sessions-show-more'));
    expect(rowIds('finished')).toHaveLength(FINISHED_SHOWN + 3);
    expect(screen.queryByTestId('sessions-show-more')).toBeNull();
  });

  it('shows the agents at work under Running with their own count: 12 live tiles, the others listed below', async () => {
    page({ agents: 14 });
    const grid = await screen.findByTestId('wall-grid');
    expect(screen.getByTestId('sessions-at-work').contains(grid)).toBe(true);
    expect(screen.getByTestId('sessions-at-work-count').textContent).toBe('14');
    expect(grid.querySelectorAll('[data-testid^="wall-tile-"]')).toHaveLength(12);
    const rows = screen.getByTestId('wall-overflow').querySelectorAll('[data-testid^="wall-row-"]');
    expect([...rows].map((r) => r.getAttribute('data-testid'))).toEqual(['wall-row-inv_12', 'wall-row-inv_13']);
    expect(screen.getByTestId('wall-at-work').textContent).toBe('14 agents at work');
    const first = screen.getByTestId('wall-tile-inv_00');
    expect(first.textContent).toContain('Agent 0');
    expect(first.textContent).toContain('C-7 · Wire the login');
    expect(screen.getByTestId('wall-ring-inv_00')).toBeTruthy();
    // Only work pulses; a stuck agent shows the error colour.
    expect(screen.getByTestId('wall-dot-inv_00').className).toContain('animate-pulse');
    expect(screen.getByTestId('wall-dot-inv_01').className).toContain('bg-status-error');
    // The search finds agents too, by their session.
    fireEvent.change(screen.getByTestId('sessions-search'), { target: { value: 'billing' } });
    expect(screen.getByTestId('wall-grid').querySelectorAll('[data-testid^="wall-tile-"]')).toHaveLength(6);
    expect(document.body.innerHTML).not.toMatch(FORBIDDEN);
  });

  it('opens an agent\'s inspector on the page, and its session on Turn from there', async () => {
    page({ agents: 13 });
    fireEvent.click(await screen.findByTestId('wall-tile-inv_02'));
    const drawer = await screen.findByTestId('invocation-inspector-drawer');
    expect(drawer.textContent).toBe('inv_02');
    expect(drawer.closest('[data-drawer-layer]')).not.toBeNull();
    expect(drawer.getAttribute('data-live')).toBe('Agent 2 · Writing');
    fireEvent.click(screen.getByTestId('wall-row-inv_12'));
    await waitFor(() => { expect(screen.getByTestId('invocation-inspector-drawer').textContent).toBe('inv_12'); });
    fireEvent.click(screen.getByTestId('invocation-open-session'));
    expect(useNavigationStore.getState()).toMatchObject({ activeSessionId: 'ses_a', activeSessionTab: 'turn' });
    expect(screen.queryByTestId('invocation-inspector-drawer')).toBeNull();
  });

  it('says Starting for the first 10 s of an agent that has not said what it does, then Working, and its session\'s time moves each second', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] });
    const start = Date.now();
    const quiet = (n: number): WatchActiveInvocation => ({
      ...agent(n), state: null, elapsed_ms: 0,
      running: { ...agent(n).running, started_at_utc_ms: start - 2_000 + n },
    });
    const answer: WatchActiveResponse = { invocations: Array.from({ length: 13 }, (_, i) => quiet(i)) };
    const sessions = [makeSession({ id: 'ses_a', title: 'Login', status: 'Running', created_at_utc_ms: start - 5_000 })];
    page({ sessions, reader: { getWatchActive: () => Promise.resolve(answer) } });
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(screen.getByTestId('wall-state-inv_00').textContent).toBe('Starting');
    expect(screen.getByTestId('wall-row-inv_12').textContent).toContain('Starting');
    expect(screen.getByTestId('sessions-duration-ses_a').textContent).toBe('0:05');
    fireEvent.click(screen.getByTestId('wall-tile-inv_00'));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(screen.getByTestId('invocation-inspector-drawer').getAttribute('data-live')).toBe('Agent 0 · Starting');

    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
    expect(screen.getByTestId('sessions-duration-ses_a').textContent).toBe('0:06');
    await act(async () => { await vi.advanceTimersByTimeAsync(8_000); });
    expect(screen.getByTestId('wall-state-inv_00').textContent).toBe('Working');
    expect(screen.getByTestId('wall-row-inv_12').textContent).toContain('Working');
    expect(screen.getByTestId('invocation-inspector-drawer').getAttribute('data-live')).toBe('Agent 0 · Working');
  });

  it('counts the agents at work of a session that waits for the person on their own, and finds nothing when the search finds nothing', async () => {
    const waiting = [makeSession({ id: 'ses_a', title: 'Login', project_name: 'P', status: 'NeedsYou', created_at_utc_ms: NOW - 65_000 })];
    page({ sessions: waiting, agents: 2 });
    expect((await screen.findByTestId('sessions-at-work-count')).textContent).toBe('2');
    // No "Running 0": the session waits, its agents work.
    expect(screen.queryByTestId('sessions-group-running')).toBeNull();
    expect(rowIds('needs_you')).toEqual(['ses_a']);
    fireEvent.change(screen.getByTestId('sessions-search'), { target: { value: 'nothing like it' } });
    expect(screen.queryByTestId('sessions-at-work')).toBeNull();
    expect(screen.queryByTestId('sessions-group-running')).toBeNull();
    expect(screen.getByTestId('sessions-empty').textContent).toBe('No session matches “nothing like it”.');
  });

  it('keeps an agent\'s inspector open when its agent ends and no agent works any more', async () => {
    page({ agents: 1 });
    fireEvent.click(await screen.findByTestId('wall-tile-inv_00'));
    expect((await screen.findByTestId('invocation-inspector-drawer')).textContent).toBe('inv_00');
    act(() => { useWatchWallStore.setState({ agents: [], tiles: [], overflow: [] }); });
    expect(screen.queryByTestId('sessions-at-work')).toBeNull();
    expect(screen.getByTestId('invocation-inspector-drawer').textContent).toBe('inv_00');
  });

  it('shows a top session\'s sessions inside on asking, indented under it', () => {
    const top = makeSession({ id: 'ses_top', title: 'Game', project_name: 'P', status: 'Running', created_at_utc_ms: NOW - 60_000 });
    const kid = makeSession({
      id: 'ses_kid', title: 'Art', project_name: 'P', status: 'Running', created_at_utc_ms: NOW - 30_000,
      child_of: { parent_session_id: 'ses_top', top_session_id: 'ses_top', parent_node_id: 'art', parent_run_key: 'k', attempt: 1, depth: 1, session_path: ['ses_top'], start_commits: {} },
    });
    page({ sessions: [top, kid], reader: undefined, stream: undefined });
    expect(rowIds('running')).toEqual(['ses_top']);
    const toggle = screen.getByTestId('sessions-inside-ses_top');
    expect([toggle.textContent, toggle.getAttribute('aria-expanded')]).toEqual(['1 inside', 'false']);
    fireEvent.click(toggle);
    expect(rowIds('running')).toEqual(['ses_top', 'ses_kid']);
    // The same session with its tree open renders again: the toggle says it is open.
    expect(screen.getByTestId('sessions-inside-ses_top').getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByTestId('sessions-row-ses_kid').className).toContain('pl-10');
    expect(screen.getByTestId('sessions-duration-ses_kid').textContent).toMatch(/^0:3\d$/);
    fireEvent.click(screen.getByTestId('sessions-inside-ses_top'));
    expect([rowIds('running'), screen.getByTestId('sessions-inside-ses_top').getAttribute('aria-expanded')]).toEqual([['ses_top'], 'false']);
  });

  it('leaves out a flow run that ended', () => {
    useRunTelemetryStore.setState({ activeRunId: 'run_01J_DONE', runStatus: 'Succeeded' });
    page({ sessions: [], reader: undefined, stream: undefined, onOpenFlows: vi.fn() });
    expect(screen.queryByTestId('sessions-flow-run')).toBeNull();
    expect(screen.getByTestId('sessions-empty')).toBeTruthy();
  });

  it('lists a followed flow run in Running with the way to its graph, and the one New session action', () => {
    const onOpenFlows = vi.fn();
    const onNewSession = vi.fn();
    useRunTelemetryStore.setState({ activeRunId: 'run_01J_LIVE', runStatus: 'Running' });
    page({ sessions: [], reader: undefined, stream: undefined, onOpenFlows, onNewSession });
    expect(screen.getByTestId('sessions-flow-run').textContent).toContain('run_01J_LIVE');
    fireEvent.click(screen.getByTestId('sessions-flow-run-open'));
    expect(onOpenFlows).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('sessions-new'));
    expect(onNewSession).toHaveBeenCalledTimes(1);
  });

  it('says so quietly when there is no session yet, and nothing while they are read', () => {
    const { rerender } = render(<SessionsPage sessions={[]} loading apiBaseUrl="" onOpenSession={vi.fn()} />);
    expect(screen.queryByTestId('sessions-empty')).toBeNull();
    rerender(<SessionsPage sessions={[]} apiBaseUrl="" onOpenSession={vi.fn()} />);
    expect(screen.getByTestId('sessions-empty')).toBeTruthy();
    expect(screen.queryByTestId('sessions-new')).toBeNull();
  });
});
