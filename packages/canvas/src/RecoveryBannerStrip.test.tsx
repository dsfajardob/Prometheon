import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { GeneralSettings, RecoveryBannerSummary } from '@prometheon/contracts';
import { useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { RecoveryClient } from '@prometheon/domain';
import { RecoveryBannerStrip } from './RecoveryBannerStrip';
import { SettingsGeneralPanel } from './pages/SettingsGeneralPanel';
import type { SettingsGeneralPanelProps } from './pages/SettingsGeneralPanel';

const WAITING: RecoveryBannerSummary = {
  sessions: [
    { session_id: 's-1', title: 'Fix login', pause_reason: { reason: 'restart' }, stopped_at_utc_ms: 1, workspace: 'Alpha' },
    { session_id: 's-2', title: 'Ship docs', pause_reason: { reason: 'restart' }, stopped_at_utc_ms: 2, workspace: 'Beta' },
  ],
  triggers_suspended: false,
};
const EMPTY: RecoveryBannerSummary = { sessions: [], triggers_suspended: false };

type FakeClient = Required<RecoveryClient & SettingsGeneralPanelProps['client']>;

function fakeClient(): FakeClient {
  let general: GeneralSettings = { after_restart_policy: 'wait_paused' };
  return {
    getRecoveryBanner: vi.fn(async () => WAITING),
    resumeAllStopped: vi.fn(async () => EMPTY),
    dismissRecoveryBanner: vi.fn(async () => EMPTY),
    getGeneralSettings: vi.fn(async () => general),
    updateGeneralSettings: vi.fn(async (next: GeneralSettings) => { general = next; return general; }),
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
  ] as const)('%s calls the daemon once and hides the strip when nothing waits', async (testId, method) => {
    const client = fakeClient();
    render(<RecoveryBannerStrip client={client} />);
    fireEvent.click(await screen.findByTestId(testId));
    await waitFor(() => { expect(screen.queryByTestId('recovery-banner-strip')).toBeNull(); });
    expect(client[method]).toHaveBeenCalledTimes(1);
  });
});

describe('SettingsGeneralPanel', () => {
  it('defaults to Wait paused and keeps Resume on its own across a reload', async () => {
    const client = fakeClient();
    const first = render(<SettingsGeneralPanel client={client} />);
    const waitPaused = await screen.findByTestId('settings-after-restart-wait_paused');
    expect(waitPaused.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(screen.getByTestId('settings-after-restart-auto_resume'));
    await waitFor(() => { expect(client.updateGeneralSettings).toHaveBeenCalledWith({ after_restart_policy: 'auto_resume' }); });
    first.unmount();
    render(<SettingsGeneralPanel client={client} />);
    await waitFor(() => {
      expect(screen.getByTestId('settings-after-restart-auto_resume').getAttribute('aria-pressed')).toBe('true');
    });
  });
});
