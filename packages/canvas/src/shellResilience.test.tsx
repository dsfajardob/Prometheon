import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DaemonHealth, Session, UserQuestion } from '@prometheon/contracts';
import {
  OFFLINE_REASON,
  SIDEBAR_PREFS_STORAGE_KEY,
  createEventStreamClient,
  createFakeQuestionApiClient,
  createFlowApiClient,
  useConnectionStore,
  useNavigationStore,
  useQuestionStore,
  useSessionStore,
} from '@prometheon/domain';
import type { EventStreamClient, EventWebSocketLike } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { Button, setLocale, toast } from '@prometheon/ui';
import { ConnectionStatusStrip, OFFLINE_GUARDED_CONTROLS, OfflineGuard } from './ConnectionStatusStrip';
import { KeyboardShortcutsModal } from './search/KeyboardShortcutsModal';
import { WorkbenchToolbar } from './WorkbenchToolbar';
import { AnswerContext, AnswerGatePanel } from './session/AnswerGatePanel';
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

function renderShell(health: DaemonHealth, clientVersion: string | null, extra: { readonly renderSessionWorkspace?: (session: Session) => ReactElement; readonly reconnectBaseDelayMs?: number } = {}): {
  readonly sockets: FakeSocket[];
  readonly getHealth: ReturnType<typeof vi.fn>;
} {
  const sockets: FakeSocket[] = [];
  const stream: EventStreamClient = createEventStreamClient({
    baseUrl: BASE,
    reconnectBaseDelayMs: extra.reconnectBaseDelayMs ?? 5_000,
    webSocketFactory: (url) => { const s = new FakeSocket(url); sockets.push(s); return s; },
  });
  const getHealth = vi.fn(() => Promise.resolve(health));
  const apiClient = { ...createFlowApiClient(BASE), eventStreamClient: (): EventStreamClient => stream };
  const { reconnectBaseDelayMs: _delay, ...props } = extra;
  render(<FlowWorkbench apiBaseUrl={BASE} apiClient={apiClient} healthClient={{ getHealth }} clientVersion={clientVersion} {...props} />);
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
    // A loss shorter than the grace is a blip: nothing is drawn yet.
    expect(screen.queryByTestId('connection-offline-strip')).toBeNull();
    act(() => { vi.advanceTimersByTime(2_000); });
    const strip = screen.getByTestId('connection-offline-strip');
    expect(strip.textContent).toContain('Offline: live views are paused.');
    expect(strip.textContent).toContain('Last seen');
    expect(strip.textContent).toContain('Trying again in 3s');
    expect(screen.getByTestId('flow-workbench').querySelector('[data-live]')?.getAttribute('data-live')).toBe('offline');
    // No live region of its own: the countdown is never read out, the announcer says "Offline" once.
    expect(strip.closest('[role="status"], [aria-live]')).toBeNull();
    expect(screen.getByText(/Trying again in/).closest('[aria-hidden="true"]')).not.toBeNull();
    expect(screen.getByTestId('live-announcer').textContent).toBe('Offline: live views are paused.');

    // A live control: off, and its tooltip says why.
    render(<OfflineGuard control="chat-send">{(offline) => <Button testId="guarded-send" disabled={offline}>Send</Button>}</OfflineGuard>);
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
    // Said once: by the toast, not by the announcer as well.
    expect(screen.getAllByText(/Caught up on what happened/)).toHaveLength(1);
    // Health is read at start and once after the reconnect, never on a timer.
    expect(getHealth).toHaveBeenCalledTimes(2);
  });

  it('a lagged close and a short blip are not "Offline", and a tail reconnect is not "caught up"', async () => {
    vi.useFakeTimers();
    const { sockets } = renderShell({ status: 'ok', version: '0.1.0' }, '0.1.0', { reconnectBaseDelayMs: 1_000 });
    await flush();
    const globals = (): FakeSocket[] => sockets.filter((s) => s.url.includes('/ws/global'));
    globals()[0]?.emit('open');
    globals()[0]?.emit('message', { data: JSON.stringify({ seq: 7, ts_utc_ms: 1, session_id: 'ses_x', payload: { stream: 'session', event: { type: 'turn_started', turn_id: 'trn_x', step_id: 's', round: 1 } } }) });
    globals()[0]?.emit('close', { code: 1013 });
    act(() => { vi.advanceTimersByTime(100); });
    expect(globals().at(-1)?.url).toBe('ws://127.0.0.1:4310/ws/global?attention=1&tail=true');
    expect(useConnectionStore.getState().reach).toBe('online');
    act(() => { vi.advanceTimersByTime(3_000); });
    expect(screen.queryByTestId('connection-offline-strip')).toBeNull();
    // The tail socket is lost too, and comes back within the grace: still nothing said.
    globals().at(-1)?.emit('close', { code: 1006 });
    act(() => { vi.advanceTimersByTime(1_000); });
    expect(screen.queryByTestId('connection-offline-strip')).toBeNull();
    globals().at(-1)?.emit('open');
    await flush();
    act(() => { vi.advanceTimersByTime(5_000); });
    expect(screen.queryByTestId('connection-offline-strip')).toBeNull();
    expect(screen.queryByText('Back online')).toBeNull();
    // Lost long enough after a tail open that saw nothing: back online, but nothing was replayed.
    globals().at(-1)?.emit('close', { code: 1006 });
    act(() => { vi.advanceTimersByTime(1_000); });
    globals().at(-1)?.emit('close', { code: 1006 });
    act(() => { vi.advanceTimersByTime(2_000); });
    expect(screen.getByTestId('connection-offline-strip')).toBeTruthy();
    expect(globals().at(-1)?.url).toBe('ws://127.0.0.1:4310/ws/global?attention=1');
    globals().at(-1)?.emit('open');
    await flush();
    expect(screen.getByText('Back online')).toBeTruthy();
    expect(screen.queryByText(/Caught up on what happened/)).toBeNull();
  });

  it('turns the named live controls off while offline: an answer\'s Send answers among them', () => {
    expect(OFFLINE_GUARDED_CONTROLS).toEqual(['chat-send', 'rounds-start-now', 'pause', 'stop', 'answer-submit', 'card-approve', 'run']);
    const question: UserQuestion = { id: 'qst_1', session_id: 'ses_1', turn_id: 'trn_1', node_id: 'n', invocation_id: 'inv_1', round_number: 1, dedup_key: 'k', prompt_text: 'Which?', rationale: 'Why', choices: [], default_answer: 'A', asked_at_utc_ms: 1 };
    useQuestionStore.setState({ sessions: { ses_1: { questions: [question], loaded: true, error: null, refusal: null } } });
    useConnectionStore.setState({ reach: 'offline' });
    render(
      <AnswerContext value={{ client: createFakeQuestionApiClient({ questions: [question] }), focusQuestionId: null, focusQuestion: vi.fn() }}>
        <AnswerGatePanel sessionId="ses_1" scope={{ kind: 'turn', turnId: 'trn_1' }} />
      </AnswerContext>,
    );
    fireEvent.click(screen.getByRole('radio', { name: 'Something else' }));
    fireEvent.change(screen.getByTestId('answer-text-qst_1'), { target: { value: 'B' } });
    expect(screen.getByTestId('answer-send').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('answer-you-decide-rest').hasAttribute('disabled')).toBe(true);
    expect(screen.getAllByTestId('offline-guard').map((g) => g.getAttribute('data-guarded-control'))).toEqual(['answer-submit', 'answer-submit']);
    act(() => { useConnectionStore.setState({ reach: 'online' }); });
    expect(screen.getByTestId('answer-send').hasAttribute('disabled')).toBe(false);
    useQuestionStore.setState({ sessions: {} });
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
    useSessionStore.getState().setSessions([makeSession({ id: 'ses_boom' }), makeSession({ id: 'ses_fine' })]);
    renderShell({ status: 'ok' }, null, { renderSessionWorkspace: (session) => (session.id === 'ses_boom' ? <Boom /> : <p data-testid="session-fine">fine</p>) });
    await flush();
    act(() => { useNavigationStore.getState().openSession('ses_boom'); });
    expect(screen.getByTestId('page-error-boundary').textContent).toContain('Something went wrong on this screen.');
    // Another session opened on the same page: its own content, not the old crash.
    act(() => { useNavigationStore.getState().openSession('ses_fine'); });
    expect(screen.queryByTestId('page-error-boundary')).toBeNull();
    expect(screen.getByTestId('session-fine')).toBeTruthy();
    act(() => { useNavigationStore.getState().openSession('ses_boom'); });
    fireEvent.click(screen.getByTestId('nav-item-library'));
    expect(screen.getByTestId('page-library')).toBeTruthy();
    expect(screen.queryByTestId('page-error-boundary')).toBeNull();
  });

  it('folds the sidebar to its icon rail from 1024 to 1199px and opens it again when wider', async () => {
    window.innerWidth = 1100;
    renderShell({ status: 'ok' }, null);
    await flush();
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(true);
    // The fold is view state: the saved choice stays open.
    expect(window.localStorage.getItem(SIDEBAR_PREFS_STORAGE_KEY) ?? '').not.toContain('"collapsed":true');
    // Opened by hand in the narrow window, it stays open at the next resize there.
    act(() => { useNavigationStore.getState().toggleSidebar(); });
    window.innerWidth = 1150;
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(false);
    window.innerWidth = 1440;
    act(() => { window.dispatchEvent(new Event('resize')); });
    expect(useNavigationStore.getState().sidebarCollapsed).toBe(false);
    cleanup();
    // The next visit, wide, starts open.
    window.localStorage.clear();
    useNavigationStore.getState().resetNavigation();
    window.innerWidth = 1100;
    renderShell({ status: 'ok' }, null);
    await flush();
    cleanup();
    window.innerWidth = 1440;
    useNavigationStore.getState().resetNavigation();
    renderShell({ status: 'ok' }, null);
    await flush();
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

describe('Shell chrome in Spanish (1440x900)', () => {
  afterEach(() => { act(() => { setLocale('en'); }); useConnectionStore.setState({ reach: 'online' }); });

  it.each<[string, () => ReactElement, readonly string[]]>([
    ['offline strip', (): ReactElement => <ConnectionStatusStrip />, ['Sin conexión: las vistas en vivo están en pausa.', 'Aún sin conexión']],
    ['shortcuts list', (): ReactElement => <KeyboardShortcutsModal open onOpenChange={(): void => {}} />, ['Atajos de teclado', 'En el lienzo de un flujo', 'Guardar el flujo']],
    ['flow toolbar', (): ReactElement => (
      <WorkbenchToolbar edgeMode="Forward" savedFlows={[]} isSaving={false} isStartingRun={false} isCancellingRun={false}
        onChangeEdgeMode={vi.fn()} onRefreshSavedFlows={vi.fn()} onAddNodeKind={vi.fn()} onSave={vi.fn()} onRun={vi.fn()} onCancel={vi.fn()} />
    ), ['Guardar', 'Ejecutar', 'Conectar con', 'Válido']],
  ])('speaks Spanish in the %s', (_name, view, texts) => {
    useConnectionStore.setState({ reach: 'offline', lastSeenUtcMs: null });
    act(() => { setLocale('es'); });
    render(view());
    for (const text of texts) expect(document.body.textContent).toContain(text);
  });
});
