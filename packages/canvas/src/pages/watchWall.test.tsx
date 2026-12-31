import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { WatchActiveInvocation, WatchActiveResponse } from '@prometheon/contracts';
import { useNavigationStore } from '@prometheon/domain';
import type { WatchWallStream } from '@prometheon/domain';
import { WatchWallPage, wallColumns } from './WatchWallPage';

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

function wall(count: number, extra: { secondScreen?: boolean; onSecondScreenChange?: (on: boolean) => void } = {}) {
  const answer: WatchActiveResponse = { invocations: Array.from({ length: count }, (_, i) => agent(i)) };
  const reader = { getWatchActive: (): Promise<WatchActiveResponse> => Promise.resolve(answer) };
  const props = {
    reader, stream, apiBaseUrl: 'http://127.0.0.1:0',
    secondScreen: extra.secondScreen ?? false,
    onSecondScreenChange: extra.onSecondScreenChange ?? ((): void => {}),
  };
  return { props, ...render(<WatchWallPage {...props} />) };
}

const initialNavigation = useNavigationStore.getState();

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  useNavigationStore.setState(initialNavigation, true);
  Reflect.deleteProperty(navigator, 'wakeLock');
});

describe('WatchWallPage (WALL-02, 1440x900)', () => {
  it('shows 12 live tiles and lists every other agent at work below them', async () => {
    wall(14);
    const grid = await screen.findByTestId('wall-grid');
    expect(grid.querySelectorAll('[data-testid^="wall-tile-"]')).toHaveLength(12);
    expect(grid.getAttribute('data-columns')).toBe('4');
    const rows = screen.getByTestId('wall-overflow').querySelectorAll('[data-testid^="wall-row-"]');
    expect([...rows].map((r) => r.getAttribute('data-testid'))).toEqual(['wall-row-inv_12', 'wall-row-inv_13']);
    const first = screen.getByTestId('wall-tile-inv_00');
    expect(first.textContent).toContain('Agent 0');
    expect(first.textContent).toContain('Login');
    expect(first.textContent).toContain('C-7 · Wire the login');
    expect(screen.getByTestId('wall-ring-inv_00')).toBeTruthy();
    expect([wallColumns(1), wallColumns(3), wallColumns(7)]).toEqual([1, 2, 3]);
    // Only work pulses; a stuck agent shows the error colour.
    expect(screen.getByTestId('wall-dot-inv_00').className).toContain('animate-pulse');
    expect(screen.getByTestId('wall-dot-inv_01').className).toContain('bg-status-error');
    expect(screen.getByTestId('wall-dot-inv_01').className).not.toContain('animate-pulse');
  });

  it('opens the inspector of a tile or of a listed agent on the wall itself', async () => {
    wall(13);
    fireEvent.click(await screen.findByTestId('wall-tile-inv_02'));
    const drawer = await screen.findByTestId('invocation-inspector-drawer');
    expect(drawer.textContent).toBe('inv_02');
    // It opens in the drawer layer over the wall, and shows the running agent from the wall's live picture.
    expect(drawer.closest('[data-drawer-layer]')).not.toBeNull();
    expect(drawer.getAttribute('data-live')).toBe('Agent 2 · Writing');
    expect(screen.getByTestId('wall-grid')).toBeTruthy();
    fireEvent.click(screen.getByTestId('wall-row-inv_12'));
    await waitFor(() => { expect(screen.getByTestId('invocation-inspector-drawer').textContent).toBe('inv_12'); });
    expect(screen.getByTestId('page-watch')).toBeTruthy();
  });

  it('opens the agent\'s session on Turn from its inspector and closes the inspector', async () => {
    wall(13);
    fireEvent.click(await screen.findByTestId('wall-row-inv_12'));
    fireEvent.click(await screen.findByTestId('invocation-open-session'));
    expect(useNavigationStore.getState()).toMatchObject({ activeSessionId: 'ses_a', activeSessionTab: 'turn' });
    expect(screen.queryByTestId('invocation-inspector-drawer')).toBeNull();
  });

  it('says Starting for the first 10 s of an agent that has not said what it does, then Working, on the tile, the row and the inspector', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] });
    const quiet = (n: number): WatchActiveInvocation => ({
      ...agent(n), state: null, elapsed_ms: 0,
      running: { ...agent(n).running, started_at_utc_ms: Date.now() - 2_000 + n },
    });
    // 13 agents: the last one is listed below the tiles.
    const answer: WatchActiveResponse = { invocations: Array.from({ length: 13 }, (_, i) => quiet(i)) };
    render(<WatchWallPage reader={{ getWatchActive: () => Promise.resolve(answer) }} stream={stream} apiBaseUrl="http://127.0.0.1:0" secondScreen={false} onSecondScreenChange={(): void => {}} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(screen.getByTestId('wall-state-inv_00').textContent).toBe('Starting');
    expect(screen.getByTestId('wall-row-inv_12').textContent).toContain('Starting');
    fireEvent.click(screen.getByTestId('wall-tile-inv_00'));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(screen.getByTestId('invocation-inspector-drawer').getAttribute('data-live')).toBe('Agent 0 · Starting');

    await act(async () => { await vi.advanceTimersByTimeAsync(9_000); });
    expect(screen.getByTestId('wall-state-inv_00').textContent).toBe('Working');
    expect(screen.getByTestId('wall-row-inv_12').textContent).toContain('Working');
    expect(screen.getByTestId('invocation-inspector-drawer').getAttribute('data-live')).toBe('Agent 0 · Working');
  });

  it('goes fullscreen with the screen kept awake in second-screen mode and lets both go on leaving', async () => {
    const release = vi.fn(() => Promise.resolve());
    const request = vi.fn(() => Promise.resolve({ release }));
    Object.defineProperty(navigator, 'wakeLock', { value: { request }, configurable: true });
    const requestFullscreen = vi.fn(() => Promise.resolve());
    document.documentElement.requestFullscreen = requestFullscreen;
    const onSecondScreenChange = vi.fn();
    const { props, rerender } = wall(2, { onSecondScreenChange });
    fireEvent.click(await screen.findByTestId('wall-second-screen'));
    expect(onSecondScreenChange).toHaveBeenCalledWith(true);

    rerender(<WatchWallPage {...props} secondScreen />);
    expect(screen.getByTestId('page-watch').getAttribute('data-second-screen')).toBe('true');
    expect(requestFullscreen).toHaveBeenCalledTimes(1);
    expect(request).toHaveBeenCalledWith('screen');
    await act(async () => { await Promise.resolve(); });

    rerender(<WatchWallPage {...props} secondScreen={false} />);
    expect(release).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('wall-second-screen').getAttribute('aria-pressed')).toBe('false');
  });
});
