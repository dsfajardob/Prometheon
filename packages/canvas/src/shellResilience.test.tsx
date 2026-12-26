import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DaemonHealth } from '@prometheon/contracts';
import {
  OFFLINE_REASON,
  createEventStreamClient,
  createFlowApiClient,
  useConnectionStore,
  useNavigationStore,
  useSessionStore,
} from '@prometheon/domain';
import type { EventStreamClient, EventWebSocketLike } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { Button, toast } from '@prometheon/ui';
import { OfflineGuard } from './ConnectionStatusStrip';
import { FlowWorkbench } from './FlowWorkbench';

const BASE = 'http://127.0.0.1:4310';

class FakeSocket implements EventWebSocketLike {
  readyState = 0;
  private readonly listeners = new Map<string, ((event: unknown) => void)[]>();
  constructor(readonly url: string) {}
  send(): void {}
  close(): void { this.readyState = 3; }
  addEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }
  emit(type: 'open' | 'message' | 'close', event: unknown = {}): void {
    if (type === 'open') this.readyState = 1;
    if (type === 'close') this.readyState = 3;
    act(() => { for (const l of this.listeners.get(type) ?? []) l(event); });
  }
}

function renderShell(health: DaemonHealth, clientVersion: string | null, extra: { readonly renderSessionWorkspace?: () => ReactElement } = {}): {
  readonly sockets: FakeSocket[];
  readonly getHealth: ReturnType<typeof vi.fn>;
} {
  const sockets: FakeSocket[] = [];
  const stream: EventStreamClient = createEventStreamClient({
    baseUrl: BASE,
    reconnectBaseDelayMs: 5_000,
    webSocketFactory: (url) => { const s = new FakeSocket(url); sockets.push(s); return s; },
  });
  const getHealth = vi.fn(() => Promise.resolve(health));
  const apiClient = { ...createFlowApiClient(BASE), eventStreamClient: (): EventStreamClient => stream };
  render(<FlowWorkbench apiBaseUrl={BASE} apiClient={apiClient} healthClient={{ getHealth }} clientVersion={clientVersion} {...extra} />);
  return { sockets, getHealth };
}

const flush = async (): Promise<void> => { await act(async () => { await Promise.resolve(); }); };

beforeEach(() => {
  useNavigationStore.getState().resetNavigation();
  useSessionStore.getState().setSessions([]);
  toast.clear();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('shell resilience at 1440x900', () => {
  it('counts down while offline, turns live controls off with a reason, and catches up through since_seq', async () => {
    expect(window.innerWidth).toBe(1440);
    vi.useFakeTimers();
    const { sockets, getHealth } = renderShell({ status: 'ok', version: '0.1.0' }, '0.1.0');
    await flush();
    const global = sockets.find((s) => s.url.includes('/ws/global'));
    if (global === undefined) throw new Error('no global socket');
    global.emit('open');
    global.emit('message', { data: JSON.stringify({ seq: 7, ts_utc_ms: 1, session_id: 'ses_x', payload: { stream: 'session', event: { type: 'turn_started', turn_id: 'trn_x', step_id: 's', round: 1 } } }) });
    expect(screen.queryByTestId('connection-offline-strip')).toBeNull();

    global.emit('close', { code: 1006 });
    const strip = screen.getByTestId('connection-offline-strip');
    expect(strip.textContent).toContain('Offline: live views are paused.');
    expect(strip.textContent).toContain('Last seen now');
    expect(strip.textContent).toContain('Trying again in 5s');
    expect(screen.getByTestId('flow-workbench').querySelector('[data-live]')?.getAttribute('data-live')).toBe('offline');
    act(() => { vi.advanceTimersByTime(2_000); });
    expect(screen.getByTestId('connection-offline-strip').textContent).toContain('Trying again in 3s');

    // A live control: off, and its tooltip says why.
    render(<OfflineGuard>{(offline) => <Button testId="guarded-send" disabled={offline}>Send</Button>}</OfflineGuard>);
    expect(screen.getByTestId('guarded-send').hasAttribute('disabled')).toBe(true);
    fireEvent.mouseEnter(screen.getByTestId('offline-guard'));
    expect(screen.getByRole('tooltip').textContent).toBe(OFFLINE_REASON);

    act(() => { vi.advanceTimersByTime(3_000); });
    const next = sockets.filter((s) => s.url.includes('/ws/global')).at(-1);
    expect(next?.url).toBe('ws://127.0.0.1:4310/ws/global?attention=1&since_seq=7');
    next?.emit('open');
    await flush();
    expect(screen.queryByTestId('connection-offline-strip')).toBeNull();
    expect(screen.getByTestId('guarded-send').hasAttribute('disabled')).toBe(false);
    expect(screen.getByText('Back online')).toBeTruthy();
    // Health is read at start and once after the reconnect, never on a timer.
    expect(getHealth).toHaveBeenCalledTimes(2);
  });

  it('offers a reload when the daemon runs another version than this page', async () => {
    renderShell({ status: 'ok', version: '0.2.0' }, '0.1.0');
    await flush();
    expect(screen.getByTestId('connection-version-strip').textContent).toContain('0.2.0');
    expect(screen.getByTestId('connection-reload')).toBeTruthy();
    cleanup();
    renderShell({ status: 'ok', version: '0.1.0' }, '0.1.0');
    await flush();
    expect(screen.queryByTestId('connection-version-strip')).toBeNull();
  });

  it('keeps a crashing page inside its boundary while the sidebar still works', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const Boom = (): ReactElement => { throw new Error('panel broke'); };
    useSessionStore.getState().setSessions([makeSession({ id: 'ses_boom' })]);
    renderShell({ status: 'ok' }, null, { renderSessionWorkspace: () => <Boom /> });
    await flush();
    act(() => { useNavigationStore.getState().openSession('ses_boom'); });
    expect(screen.getByTestId('page-error-boundary').textContent).toContain('Something went wrong on this screen.');
    fireEvent.click(screen.getByTestId('nav-item-library'));
    expect(screen.getByTestId('page-library')).toBeTruthy();
    expect(screen.queryByTestId('page-error-boundary')).toBeNull();
  });

  it('folds the sidebar to its icon rail from 1024 to 1199px and opens it again when wider', async () => {
    window.innerWidth = 1100;
    renderShell({ status: 'ok' }, null);
    await flush();
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(true);
    window.innerWidth = 1440;
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(false);
  });

  it('shows Open and Undo action toasts that run their action and close', async () => {
    renderShell({ status: 'ok' }, null);
    await flush();
    const open = vi.fn(), undo = vi.fn();
    act(() => {
      toast.success('Session started', { action: { label: 'Open', onClick: open } });
      toast.info('Node deleted', { action: { label: 'Undo', onClick: undo } });
    });
    fireEvent.click(screen.getByRole('button', { name: 'Open' }));
    fireEvent.click(screen.getByRole('button', { name: 'Undo' }));
    expect([open.mock.calls.length, undo.mock.calls.length]).toEqual([1, 1]);
    expect(screen.queryByText('Node deleted')).toBeNull();
    expect(useConnectionStore.getState().reach).not.toBe('offline');
  });
});
