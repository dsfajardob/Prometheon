import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { KeepAwakeStatus, PlatformCapabilities } from '@prometheon/contracts';
import { parsePlatformCapabilities, useAppSettingsStore } from '@prometheon/domain';
import type { PlatformApiClient } from '@prometheon/domain';
import { BrowserOnlyNotificationsNotice, PlatformServicesPanel } from './PlatformServicesPanel';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

const SUPPORTED: PlatformCapabilities = {
  os: 'macos',
  capabilities: [
    { capability: 'keep_awake', availability: { status: 'supported' } },
    { capability: 'notifications', availability: { status: 'supported' } },
  ],
};

const FALLBACK: PlatformCapabilities = {
  os: 'linux',
  capabilities: [
    { capability: 'keep_awake', availability: { status: 'unsupported', manual_guidance: 'Turn off sleep in your system settings while sessions run.' } },
    { capability: 'notifications', availability: { status: 'fallback', note: 'Notifications show in the browser only.' } },
  ],
  host_tools: [{ name: 'notify-send', capability: 'notifications', found: false }],
};

/** A daemon stand-in that keeps the keep-awake preference between reads. */
function fakeClient(report: PlatformCapabilities): { client: PlatformApiClient; stored: () => boolean } {
  let whileRunning = false;
  const awake = (): KeepAwakeStatus => ({
    while_running: whileRunning, held: false,
    availability: report.capabilities.find((c) => c.capability === 'keep_awake')?.availability ?? { status: 'supported' },
  });
  const client: PlatformApiClient = {
    getCapabilities: vi.fn(() => Promise.resolve(report)),
    getKeepAwake: vi.fn(() => Promise.resolve(awake())),
    setKeepAwake: vi.fn((on: boolean) => { whileRunning = on; return Promise.resolve(awake()); }),
    open: vi.fn(() => Promise.resolve({ outcome: 'opened' as const })),
  };
  return { client, stored: () => whileRunning };
}

function switchOf(): HTMLInputElement {
  const el = screen.getByTestId('platform-keep-awake-switch');
  if (!(el instanceof HTMLInputElement)) throw new Error('the switch is not an input');
  return el;
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  useAppSettingsStore.setState({ settings: { notifications: { enabled: true } } });
});
afterEach(cleanup);

describe('PlatformServicesPanel', () => {
  it('lists every service as available on a supported computer, with no notice and no auto-install', async () => {
    const { client } = fakeClient(SUPPORTED);
    render(<PlatformServicesPanel client={client} getDataFolder={() => Promise.resolve('/data/prometheon')} />);
    expect((await screen.findByTestId('platform-os')).textContent).toContain('macOS');
    expect(screen.getByTestId('platform-capability-keep_awake').getAttribute('data-status')).toBe('supported');
    expect((screen.getByTestId('platform-capability-notifications')).textContent).toContain('Available');
    expect(screen.queryByTestId('platform-keep-awake-notice')).toBeNull();
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.queryByText(/^install$/i)).toBeNull();
    fireEvent.click(await screen.findByTestId('platform-open-data-folder'));
    await waitFor(() => { expect(client.open).toHaveBeenCalledWith({ target: 'path', path: '/data/prometheon' }); });
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('platform-services-panel').outerHTML)).toBe(false);
  });

  it('explains fallbacks in plain words: browser-only notifications, no keep-awake and a tool to obtain by hand', async () => {
    const { client } = fakeClient(FALLBACK);
    render(<PlatformServicesPanel client={client} />);
    expect((await screen.findByTestId('platform-keep-awake-notice')).textContent).toContain('Turn off sleep in your system settings');
    expect((screen.getByTestId('platform-capability-notifications')).textContent).toContain('Notifications show in the browser only.');
    expect((screen.getByTestId('platform-missing-tool-notify-send')).textContent).toContain('install it yourself');
    // The toggle stays usable: a fallback never blocks the controls.
    await waitFor(() => { expect(switchOf().disabled).toBe(false); });
  });

  it('keeps the computer awake only after the person turns it on, and the choice is saved', async () => {
    const { client, stored } = fakeClient(SUPPORTED);
    const first = render(<PlatformServicesPanel client={client} />);
    await waitFor(() => { expect(switchOf().disabled).toBe(false); });
    expect(switchOf().checked).toBe(false);
    fireEvent.click(switchOf());
    await waitFor(() => { expect(client.setKeepAwake).toHaveBeenCalledWith(true); });
    expect(stored()).toBe(true);
    first.unmount();
    render(<PlatformServicesPanel client={client} />);
    await waitFor(() => { expect(switchOf().checked).toBe(true); });
  });
});

describe('BrowserOnlyNotificationsNotice on Home', () => {
  it('shows only when notifications are on and the computer has no desktop ones', async () => {
    const view = render(<BrowserOnlyNotificationsNotice client={fakeClient(FALLBACK).client} />);
    expect((await screen.findByTestId('home-browser-only-notifications')).textContent).toContain('this browser only');
    view.unmount();
    render(<BrowserOnlyNotificationsNotice client={fakeClient(SUPPORTED).client} />);
    await waitFor(() => { expect(screen.queryByTestId('home-browser-only-notifications')).toBeNull(); });
  });

  it('reads the daemon report without hand-written wire types', () => {
    const parsed = parsePlatformCapabilities({ os: 'windows', capabilities: [{ capability: 'open_path', availability: { status: 'supported' } }] });
    expect(parsed).toEqual({ os: 'windows', capabilities: [{ capability: 'open_path', availability: { status: 'supported' } }], host_tools: [] });
    expect(() => parsePlatformCapabilities({ os: 'beos', capabilities: [] })).toThrow();
  });
});
