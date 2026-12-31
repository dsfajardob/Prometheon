import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { AppSettings, EffectivePreferences } from '@prometheon/contracts';
import { NOTIFICATION_ASKED_KEY, useAppSettingsStore, useSessionStore } from '@prometheon/domain';
import type { NotificationPermissionState, NotificationPort, WorkerApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { NOTIFICATION_PROMPT_DELAY_MS, NotificationPrompt } from './NotificationPrompt';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const QUESTION = 'Tell you when something needs you?';
const running = makeSession({ id: 'ses_a', status: 'Running' });

/** A stand-in for the browser: its permission, and what it answers when asked. */
function fakePort(permission: NotificationPermissionState, answer: NotificationPermissionState = permission): NotificationPort {
  return {
    permission: () => permission,
    requestPermission: vi.fn(() => Promise.resolve(answer)),
    show: vi.fn(), hasFocus: () => false, focusWindow: vi.fn(), playSound: vi.fn(),
  };
}

function fakeClient(): WorkerApiClient {
  const effective: EffectivePreferences = { settings: {}, sources: {}, default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false } };
  return {
    getSettings: vi.fn(() => Promise.resolve({})), getEffectivePreferences: vi.fn(() => Promise.resolve(effective)),
    patchSettings: vi.fn((body: AppSettings) => Promise.resolve(body)),
    checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
}

function mount(port: NotificationPort | undefined, client: WorkerApiClient | null = fakeClient()): void {
  render(<NotificationPrompt settingsClient={client} port={port} />);
}
const pass = (ms: number): void => { act(() => { vi.advanceTimersByTime(ms); }); };
const asked = (): string | null => localStorage.getItem(NOTIFICATION_ASKED_KEY);
const settle = async (): Promise<void> => { for (let i = 0; i < 8; i += 1) await Promise.resolve(); };

describe('the one question about notifications (1440x900)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    // A local storage of this test's own.
    const kept = new Map<string, string>();
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => kept.get(key) ?? null, setItem: (key: string, value: string) => { kept.set(key, value); },
      removeItem: (key: string) => { kept.delete(key); }, clear: () => { kept.clear(); }, key: () => null, length: 0,
    });
    useSessionStore.setState({ sessions: [running] });
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    useSessionStore.setState({ sessions: [] });
    useAppSettingsStore.setState({ settings: {} });
  });

  it('never at the first visit: only once a session has run for over a minute, quietly in a line above the page', () => {
    mount(fakePort('default'));
    expect(screen.queryByText(QUESTION)).toBeNull();
    pass(NOTIFICATION_PROMPT_DELAY_MS - 1);
    expect(screen.queryByText(QUESTION)).toBeNull();
    pass(1);
    expect(screen.getByText(QUESTION)).toBeTruthy();
    const region = screen.getByTestId('notification-prompt-region');
    expect(region.getAttribute('role')).toBe('status');
    // In the page's flow with the other strips, never floating over what is below (#38).
    expect(region.className).not.toMatch(/\b(fixed|absolute)\b/);
    expect(screen.getByTestId('notification-prompt').className).toContain('border-b');
    expect(region.contains(document.activeElement)).toBe(false);
    expect(FORBIDDEN_CLASSES.test(region.outerHTML)).toBe(false);
  });

  it.each([
    { name: 'notifications are on', port: fakePort('default'), setup: (): void => { useAppSettingsStore.setState({ settings: { notifications: { enabled: true } } }); } },
    { name: 'the browser already allows them', port: fakePort('granted'), setup: (): void => undefined },
    { name: 'the browser blocks them', port: fakePort('denied'), setup: (): void => undefined },
    { name: 'the browser has no notifications', port: undefined, setup: (): void => { Reflect.deleteProperty(window, 'Notification'); } },
    { name: 'it was answered before', port: fakePort('default'), setup: (): void => { localStorage.setItem(NOTIFICATION_ASKED_KEY, '1'); } },
    { name: 'no session runs', port: fakePort('default'), setup: (): void => { useSessionStore.setState({ sessions: [{ ...running, status: 'Paused' }] }); } },
  ])('not asked when $name', ({ port, setup }) => {
    setup();
    mount(port);
    pass(NOTIFICATION_PROMPT_DELAY_MS * 2);
    expect(screen.queryByText(QUESTION)).toBeNull();
  });

  it('a session that stops before the minute is no reason', () => {
    mount(fakePort('default'));
    pass(NOTIFICATION_PROMPT_DELAY_MS / 2);
    act(() => { useSessionStore.setState({ sessions: [{ ...running, status: 'Completed' }] }); });
    pass(NOTIFICATION_PROMPT_DELAY_MS);
    expect(screen.queryByText(QUESTION)).toBeNull();
  });

  it('waits while a dialog is open, and never shows over it', () => {
    const dialog = document.createElement('div');
    dialog.setAttribute('aria-modal', 'true');
    document.body.append(dialog);
    mount(fakePort('default'));
    pass(NOTIFICATION_PROMPT_DELAY_MS + 10_000);
    expect(screen.queryByText(QUESTION)).toBeNull();
    dialog.remove();
    pass(5_000);
    expect(screen.getByText(QUESTION)).toBeTruthy();
  });

  it('"Not now" (or Escape) remembers the answer and the question never returns', () => {
    mount(fakePort('default'));
    pass(NOTIFICATION_PROMPT_DELAY_MS + 1);
    fireEvent.keyDown(screen.getByTestId('notification-prompt'), { key: 'Escape' });
    expect(screen.queryByText(QUESTION)).toBeNull();
    expect(asked()).not.toBeNull();
    cleanup();
    mount(fakePort('default'));
    pass(NOTIFICATION_PROMPT_DELAY_MS * 2);
    expect(screen.queryByText(QUESTION)).toBeNull();
    localStorage.removeItem(NOTIFICATION_ASKED_KEY);
    cleanup();
    mount(fakePort('default'));
    pass(NOTIFICATION_PROMPT_DELAY_MS + 1);
    fireEvent.click(screen.getByText('Not now'));
    expect(asked()).not.toBeNull();
  });

  it.each([
    { answer: 'granted', saved: [{ notifications: { enabled: true } }] },
    { answer: 'denied', saved: [] },
  ] as const)('"Turn on" asks the browser once; on "$answer" it saves $saved and says nothing more', async ({ answer, saved }) => {
    const port = fakePort('default', answer);
    const patchSettings = vi.fn((body: AppSettings) => Promise.resolve(body));
    const client: WorkerApiClient = { ...fakeClient(), patchSettings };
    mount(port, client);
    pass(NOTIFICATION_PROMPT_DELAY_MS + 1);
    await act(async () => { fireEvent.click(screen.getByText('Turn on')); await settle(); });
    expect(port.requestPermission).toHaveBeenCalledTimes(1);
    expect(patchSettings.mock.calls.map(([body]) => body)).toEqual(saved);
    expect(asked()).not.toBeNull();
    expect(screen.getByTestId('notification-prompt-region').textContent).toBe('');
  });
});
