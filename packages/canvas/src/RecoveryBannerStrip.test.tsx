import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { EmergencyStopReport, GeneralSettings, RecoveryBannerSummary, StoppedSessionNotice } from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, useDisclaimerStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import type { RecoveryClient } from '@prometheon/domain';
import { AppSidebar } from './AppSidebar';
import { RecoveryBannerStrip } from './RecoveryBannerStrip';
import { SettingsGeneralPanel } from './pages/SettingsGeneralPanel';
import type { SettingsGeneralPanelProps } from './pages/SettingsGeneralPanel';

const WAITING: RecoveryBannerSummary = {
  sessions: [
    { session_id: 's-1', title: 'Fix login', pause_reason: { reason: 'restart' }, stopped_at_utc_ms: 1, workspace: 'Alpha' },
    { session_id: 's-2', title: 'Ship docs', pause_reason: { reason: 'restart' }, stopped_at_utc_ms: 2, workspace: 'Beta' },
  ],
  triggers_suspended: true,
};
const STOPPED: EmergencyStopReport = {
  stopped_session_ids: ['s-1', 's-2'], cut_run_count: 3, triggers_suspended: true, elapsed_ms: 1240, stopped_at_utc_ms: 5,
};
const STOP_WAITING: RecoveryBannerSummary = {
  sessions: WAITING.sessions.map((n) => ({ ...n, pause_reason: { reason: 'emergency_stop' } })),
  triggers_suspended: true,
};
const EMPTY: RecoveryBannerSummary = { sessions: [], triggers_suspended: false };

type FakeClient = Required<RecoveryClient & SettingsGeneralPanelProps['client']>;

function notice(id: string): StoppedSessionNotice {
  return { session_id: id, title: `Session ${id}`, pause_reason: { reason: 'restart' }, stopped_at_utc_ms: 1, workspace: 'Alpha' };
}

function fakeClient(overrides: Partial<FakeClient> = {}): FakeClient {
  let general: GeneralSettings = { after_restart_policy: 'wait_paused' };
  return {
    ...overrides,
    getRecoveryBanner: vi.fn(async () => WAITING),
    resumeAllStopped: vi.fn(async () => EMPTY),
    dismissRecoveryBanner: vi.fn(async () => EMPTY),
    emergencyStop: vi.fn(async () => STOPPED),
    resumeTriggers: vi.fn(async () => EMPTY),
    getGeneralSettings: vi.fn(async () => general),
    updateGeneralSettings: vi.fn(async (next: GeneralSettings) => { general = next; return general; }),
    getConcurrencySettings: vi.fn(async () => ({})),
    updateConcurrencySettings: vi.fn(async () => ({})),
    ...overrides,
  };
}

afterEach(() => {
  cleanup();
  useSessionStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
});

describe('RecoveryBannerStrip', () => {
  it('names the waiting sessions and their projects, and each link opens its session', async () => {
    render(<RecoveryBannerStrip client={fakeClient()} />);
    const strip = await screen.findByTestId('recovery-banner-strip');
    expect(strip.textContent).toContain('2 sessions wait after a restart in Alpha, Beta');
    fireEvent.click(screen.getByTestId('recovery-banner-link-s-2'));
    expect(useNavigationStore.getState().activeSessionId).toBe('s-2');
  });

  it.each([
    ['recovery-banner-resume-all', 'resumeAllStopped'],
    ['recovery-banner-dismiss', 'dismissRecoveryBanner'],
    ['recovery-banner-resume-triggers', 'resumeTriggers'],
  ] as const)('%s calls the daemon once and hides the strip when nothing waits', async (testId, method) => {
    const client = fakeClient();
    render(<RecoveryBannerStrip client={client} />);
    fireEvent.click(await screen.findByTestId(testId));
    await waitFor(() => { expect(screen.queryByTestId('recovery-banner-strip')).toBeNull(); });
    expect(client[method]).toHaveBeenCalledTimes(1);
  });

  const refused = async (): Promise<RecoveryBannerSummary> => { throw new Spec002ApiError(500, 'store locked', []); };
  it.each([
    ['recovery-banner-resume-all', { resumeAllStopped: refused }, 'Could not resume the sessions: store locked'],
    ['recovery-banner-dismiss', { dismissRecoveryBanner: refused }, 'Could not dismiss the sessions: store locked'],
    ['recovery-banner-resume-all', { resumeAllStopped: async () => ({ ...WAITING, sessions: [notice('s-2')] }) }, '1 session did not resume; resume it from its own page.'],
  ] as const)('%s says in its own line what did not happen', async (testId, overrides, text) => {
    render(<RecoveryBannerStrip client={fakeClient(overrides)} />);
    fireEvent.click(await screen.findByTestId(testId));
    expect((await screen.findByTestId('recovery-banner-note')).textContent).toBe(text);
    expect(useSessionStore.getState().errorMessage).toBeNull();
  });

  it('says nothing more when Resume all is refused for the disclaimer: its dialog opens instead', async () => {
    const refusal = new Spec002ApiError(409, 'Accept the disclaimer to continue.', [
      { code: 'DISCLAIMER_REQUIRED', field: 'disclaimer', message: 'Accept the disclaimer to continue.' },
    ]);
    render(<RecoveryBannerStrip client={fakeClient({ resumeAllStopped: vi.fn(async () => { throw refusal; }) })} />);
    fireEvent.click(await screen.findByTestId('recovery-banner-resume-all'));
    await waitFor(() => { expect(useDisclaimerStore.getState().promptOpen).toBe(true); });
    expect(screen.queryByTestId('recovery-banner-note')).toBeNull();
    expect(useSessionStore.getState().errorMessage).toBeNull();
    useDisclaimerStore.getState().closePrompt();
  });

  it('links three sessions and counts the rest', async () => {
    const sessions = ['a', 'b', 'c', 'd', 'e'].map(notice);
    render(<RecoveryBannerStrip client={fakeClient({ getRecoveryBanner: async () => ({ ...WAITING, sessions }) })} />);
    expect((await screen.findByTestId('recovery-banner-more')).textContent).toBe('and 2 more');
    expect(screen.queryByTestId('recovery-banner-link-d')).toBeNull();
  });

  it('drops a session from the strip once its own resume succeeds', async () => {
    useSessionStore.setState({ recoveryBanner: WAITING });
    const client = { ...createSpec003ApiClient('http://127.0.0.1:1'), controlSession: async () => makeSession({ id: 's-1', status: 'Running' }) };
    await useSessionStore.getState().controlSession('s-1', 'resume', client);
    expect(useSessionStore.getState().recoveryBanner?.sessions.map((n) => n.session_id)).toEqual(['s-2']);
  });
});

describe('Stop everything', () => {
  function renderBoth(client: FakeClient): void {
    render(
      <>
        <AppSidebar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} onCreateNewFlowForProject={vi.fn()} onApplyProjectRepo={vi.fn()} recoveryClient={client} />
        <RecoveryBannerStrip client={client} />
      </>,
    );
  }

  it.each([false, true])('stops on a single click with no confirmation (sidebar collapsed: %s) and the strip counts what stopped', async (collapsed) => {
    useNavigationStore.getState().setSidebarCollapsed(collapsed);
    let waiting = EMPTY;
    const client = fakeClient({ getRecoveryBanner: vi.fn(async () => waiting) });
    renderBoth(client);
    await waitFor(() => { expect(client.getRecoveryBanner).toHaveBeenCalledTimes(1); });
    waiting = STOP_WAITING;
    fireEvent.click(screen.getByTestId('sidebar-stop-everything'));
    expect(client.emergencyStop).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect((await screen.findByTestId('emergency-stop-counts')).textContent).toBe('Stopped everything: 2 sessions paused, 3 runs cut in 1.2 s');
    expect(screen.getByTestId('recovery-banner-waiting').textContent).toBe('2 sessions wait after an emergency stop in Alpha, Beta');
    expect(screen.getByTestId('recovery-banner-resume-all')).toBeTruthy();
    expect(screen.getByTestId('recovery-banner-resume-triggers')).toBeTruthy();
  });

  it('drops the paused count after Resume all and says in plain words that some runs still stop', async () => {
    const client = fakeClient({
      getRecoveryBanner: vi.fn(async () => STOP_WAITING),
      emergencyStop: vi.fn(async () => ({ ...STOPPED, unfinished_hooks: ['runs', 'sessions'] })),
      resumeAllStopped: vi.fn(async () => ({ sessions: [], triggers_suspended: true })),
    });
    renderBoth(client);
    fireEvent.click(screen.getByTestId('sidebar-stop-everything'));
    expect((await screen.findByTestId('emergency-stop-counts')).textContent).toBe('Stopped everything: 2 sessions paused, 3 runs cut in 1.2 s; some runs are still stopping');
    fireEvent.click(screen.getByTestId('recovery-banner-resume-all'));
    await waitFor(() => { expect(screen.queryByTestId('recovery-banner-resume-all')).toBeNull(); });
    expect(screen.getByTestId('emergency-stop-counts').textContent).toBe('Stopped everything: 3 runs cut in 1.2 s; some runs are still stopping');
  });

  it.each([
    [[STOP_WAITING.sessions[0], STOP_WAITING.sessions[1]], '2 sessions wait after an emergency stop in Alpha, Beta'],
    [[WAITING.sessions[0], STOP_WAITING.sessions[1]], '1 session waits after a restart and 1 after an emergency stop in Alpha, Beta'],
  ])('words each session by its own pause reason after a reload (%#)', async (sessions, text) => {
    const banner = { sessions: sessions.filter((n) => n !== undefined), triggers_suspended: true };
    render(<RecoveryBannerStrip client={fakeClient({ getRecoveryBanner: async () => banner })} />);
    expect((await screen.findByTestId('recovery-banner-waiting')).textContent).toBe(text);
    expect(screen.queryByTestId('emergency-stop-counts')).toBeNull();
  });

  it('reports the stop as done when the daemon answered, though the strip and lists could not be read again', async () => {
    const listSessions = vi.fn(async () => []);
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://127.0.0.1:1'), listSessions } });
    const client = fakeClient({ getRecoveryBanner: async () => { throw new Spec002ApiError(500, 'store locked', []); } });
    expect(await useSessionStore.getState().recoveryAction('emergency-stop', client)).toBeNull();
    expect(useSessionStore.getState().emergencyStopReport).toEqual(STOPPED);
    expect(listSessions).toHaveBeenCalledTimes(1);
  });

  it.each([false, true])('announces a failed stop (sidebar collapsed: %s)', async (collapsed) => {
    useNavigationStore.getState().setSidebarCollapsed(collapsed);
    const client = fakeClient({ getRecoveryBanner: async () => EMPTY, emergencyStop: async () => { throw new Spec002ApiError(500, 'store locked', []); } });
    renderBoth(client);
    fireEvent.click(screen.getByTestId('sidebar-stop-everything'));
    await waitFor(() => { expect(screen.getByRole('alert').textContent).toBe('Could not stop everything: store locked'); });
    expect(screen.getByRole('alert').className.includes('sr-only')).toBe(collapsed);
    expect(screen.queryByTestId('sidebar-stop-everything-error-dot') !== null).toBe(collapsed);
  });
});

describe('SettingsGeneralPanel', () => {
  it('locks the choice until it is read and while it saves, and keeps Resume on its own across a reload', async () => {
    const client = fakeClient();
    const first = render(<SettingsGeneralPanel client={client} harnesses={[]} />);
    const auto = screen.getByTestId('settings-after-restart-auto_resume');
    expect(auto.hasAttribute('disabled')).toBe(true);
    await waitFor(() => { expect(auto.hasAttribute('disabled')).toBe(false); });
    expect(screen.getByTestId('settings-after-restart-wait_paused').getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(auto);
    expect(auto.hasAttribute('disabled')).toBe(true);
    fireEvent.click(screen.getByTestId('settings-after-restart-wait_paused'));
    await waitFor(() => { expect(auto.hasAttribute('disabled')).toBe(false); });
    expect(client.updateGeneralSettings).toHaveBeenCalledTimes(1);
    expect(client.updateGeneralSettings).toHaveBeenCalledWith({ after_restart_policy: 'auto_resume' });
    first.unmount();
    render(<SettingsGeneralPanel client={client} harnesses={[]} />);
    await waitFor(() => {
      expect(screen.getByTestId('settings-after-restart-auto_resume').getAttribute('aria-pressed')).toBe('true');
    });
  });
});
