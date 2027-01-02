import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AppSettings, EffectivePreferences } from '@prometheon/contracts';
import { useAppSettingsStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { notificationsSectionPlugin } from './builtinSections';
import NotificationsSection from './NotificationsSection';
import { SettingsClientsContext } from './SettingsPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

/** A stand-in for the browser's Notification API; `answer` is what a request returns. */
function stubNotification(permission: NotificationPermission, answer: NotificationPermission = permission): { shown: string[]; asked: ReturnType<typeof vi.fn> } {
  const shown: string[] = [];
  const asked = vi.fn(() => { FakeNotification.permission = answer; return Promise.resolve(answer); });
  class FakeNotification {
    static permission: NotificationPermission = permission;
    static requestPermission = asked;
    onclick: (() => void) | null = null;
    constructor(title: string) { shown.push(title); }
    close(): void { /* nothing to close */ }
  }
  vi.stubGlobal('Notification', FakeNotification);
  return { shown, asked };
}

function renderSection(settings: AppSettings): ReturnType<typeof vi.fn> {
  let current = settings;
  const patch = vi.fn((body: AppSettings) => { current = { ...current, notifications: { ...current.notifications, ...body.notifications } }; return Promise.resolve(current); });
  const effective = (): EffectivePreferences => ({ settings: current, sources: {}, default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false } });
  const client: WorkerApiClient = {
    getSettings: vi.fn(() => Promise.resolve(current)), getEffectivePreferences: vi.fn(() => Promise.resolve(effective())), patchSettings: patch,
    checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
  useAppSettingsStore.setState({ settings, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  render(
    <SettingsClientsContext.Provider value={{ workerClient: client }}>
      <NotificationsSection onDirtyChange={vi.fn()} focusedEntryId={null} />
    </SettingsClientsContext.Provider>,
  );
  return patch;
}

describe('Notifications section (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('is section 40 and is off by default with the sound on', () => {
    expect(notificationsSectionPlugin).toMatchObject({ id: 'notifications', order: 40 });
    stubNotification('default');
    renderSection({});
    expect(screen.getByTestId<HTMLInputElement>('settings-notifications-enabled-switch').checked).toBe(false);
    expect(screen.getByTestId<HTMLInputElement>('settings-notifications-sound-switch').checked).toBe(true);
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('settings-section-notifications').outerHTML)).toBe(false);
  });

  it('names the three kinds in words a person uses', () => {
    stubNotification('granted');
    renderSection({ notifications: { enabled: true } });
    expect(screen.getByTestId('settings-notifications-kinds').textContent).toContain(
      'Something needs youA session endedA CLI is out of quota or everybody waits for a plan',
    );
  });

  it.each([
    { permission: 'granted', text: 'Allowed', ask: false, test: true },
    { permission: 'denied', text: 'Blocked in the browser', ask: false, test: false },
    { permission: 'default', text: 'Not asked yet', ask: true, test: false },
  ] as const)('reads $permission as "$text"', ({ permission, text, ask, test }) => {
    stubNotification(permission);
    renderSection({ notifications: { enabled: true } });
    expect(screen.getByTestId('settings-notifications-permission').textContent).toBe(text);
    expect(screen.queryByTestId('settings-notifications-ask') !== null).toBe(ask);
    expect(screen.getByTestId<HTMLButtonElement>('settings-notifications-test').disabled).toBe(!test);
  });

  it('says so where the browser has no notifications', () => {
    Reflect.deleteProperty(window, 'Notification');
    renderSection({});
    expect(screen.getByTestId('settings-notifications-permission').textContent).toBe('Not available here');
    expect(screen.queryByTestId('settings-notifications-ask')).toBeNull();
  });

  it('turning on saves and asks once; a blocked permission is never asked', async () => {
    const { asked } = stubNotification('default', 'granted');
    const patch = renderSection({});
    fireEvent.click(screen.getByTestId('settings-notifications-enabled-switch'));
    await waitFor(() => { expect(screen.getByTestId('settings-notifications-permission').textContent).toBe('Allowed'); });
    expect(patch).toHaveBeenCalledWith({ notifications: { enabled: true } });
    expect(asked).toHaveBeenCalledTimes(1);
    cleanup();
    const blocked = stubNotification('denied');
    renderSection({});
    await act(async () => { fireEvent.click(screen.getByTestId('settings-notifications-enabled-switch')); await Promise.resolve(); });
    expect(blocked.asked).not.toHaveBeenCalled();
  });

  it('Send a test shows one notification', () => {
    const { shown } = stubNotification('granted');
    renderSection({ notifications: { enabled: true, sound: false } });
    fireEvent.click(screen.getByTestId('settings-notifications-test'));
    expect(shown).toEqual(['Prometheon']);
  });
});
