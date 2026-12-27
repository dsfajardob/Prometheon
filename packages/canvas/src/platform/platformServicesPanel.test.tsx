import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { AppSettings, GeneralSettings, KeepAwakeStatus, PlatformCapabilities } from '@prometheon/contracts';
import { parsePlatformCapabilities, useAppSettingsStore } from '@prometheon/domain';
import type { PlatformApiClient } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import { SettingsGeneralPanel } from '../pages/SettingsGeneralPanel';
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
    { capability: 'open_path', availability: { status: 'unsupported', manual_guidance: 'Install xdg-open yourself; Prometheon installs nothing.' } },
    { capability: 'open_url', availability: { status: 'unsupported', manual_guidance: 'Install xdg-open yourself; Prometheon installs nothing.' } },
    { capability: 'process_tree', availability: { status: 'supported' } },
  ],
  // One tool behind two services: listed once per service by the daemon.
  host_tools: [
    { name: 'notify-send', capability: 'notifications', found: false },
    { name: 'xdg-open', capability: 'open_path', found: false },
    { name: 'xdg-open', capability: 'open_url', found: false },
  ],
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
  it('speaks Spanish', async () => {
    setLocale('es');
    try {
      const { client } = fakeClient(SUPPORTED);
      render(<PlatformServicesPanel client={client} getDataFolder={() => Promise.resolve('/data/prometheon')} />);
      expect((await screen.findByTestId('platform-all-available')).textContent).toBe(' Todo lo que usa esta app está disponible en este equipo.');
      expect(screen.getByTestId('platform-os').textContent).toContain('Prometheon funciona en macOS.');
      expect(screen.getByTestId('platform-services-panel').textContent).toContain('Este equipo');
      expect((await screen.findByTestId('platform-open-data-folder')).textContent).toBe('Abrir la carpeta de datos');
    } finally {
      setLocale(null);
    }
  });

  it('says in one quiet line that everything is available, with no service rows and no auto-install', async () => {
    const { client } = fakeClient(SUPPORTED);
    render(<PlatformServicesPanel client={client} getDataFolder={() => Promise.resolve('/data/prometheon')} />);
    expect((await screen.findByTestId('platform-all-available')).textContent).toBe(' Everything this app uses is available on this computer.');
    expect(screen.getByTestId('platform-os').textContent).toContain('macOS');
    expect(screen.queryByTestId('platform-capabilities')).toBeNull();
    expect(screen.queryByText('Available')).toBeNull();
    expect(screen.queryByTestId('platform-keep-awake-notice')).toBeNull();
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.queryByText(/^install$/i)).toBeNull();
    // The Data folder label names the path itself, shown quietly in mono.
    const path = await screen.findByLabelText('Data folder', { selector: 'output' });
    expect(path.textContent).toBe('/data/prometheon');
    expect(path.className).toContain('font-mono');
    expect(path.className).toContain('text-muted-foreground');
    fireEvent.click(screen.getByTestId('platform-open-data-folder'));
    await waitFor(() => { expect(client.open).toHaveBeenCalledWith({ target: 'path', path: '/data/prometheon' }); });
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('platform-services-panel').outerHTML)).toBe(false);
  });

  it('lists only what is limited or missing, each once with its plain reason, and no tool list', async () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const { client } = fakeClient(FALLBACK);
    render(<PlatformServicesPanel client={client} />);
    expect((await screen.findByTestId('platform-keep-awake-notice')).textContent).toContain('Turn off sleep in your system settings');
    const rows = within(screen.getByTestId('platform-capabilities')).getAllByRole('listitem');
    expect(rows.map((r) => r.getAttribute('data-testid'))).toEqual([
      'platform-capability-notifications', 'platform-capability-open_path', 'platform-capability-open_url',
    ]);
    expect(rows[0]?.textContent).toContain('Notifications show in the browser only.');
    expect(rows[1]?.textContent).toContain('Not available');
    expect(screen.queryByTestId('platform-all-available')).toBeNull();
    expect(screen.queryAllByText(/xdg-open/)).toHaveLength(2);
    expect(screen.queryByText(/is not installed/)).toBeNull();
    expect(consoleError.mock.calls.some((call) => String(call[0]).includes('same key'))).toBe(false);
    consoleError.mockRestore();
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

describe('Runtime and limits', () => {
  it('shows one keep-awake switch: the General panel has none of its own', async () => {
    const patchSettings = vi.fn(async (patch: AppSettings) => patch);
    const general = { getGeneralSettings: async () => ({ after_restart_policy: 'wait_paused' as const }), updateGeneralSettings: async (s: GeneralSettings) => s };
    render(
      <>
        <SettingsGeneralPanel client={general} harnesses={[]} settingsClient={{ getSettings: async () => ({}), patchSettings }} />
        <PlatformServicesPanel client={fakeClient(SUPPORTED).client} />
      </>,
    );
    await waitFor(() => { expect(switchOf().disabled).toBe(false); });
    expect(screen.getByTestId('settings-kept-rounds')).toBeTruthy();
    expect(screen.getAllByRole('switch', { name: /awake/i })).toHaveLength(1);
    expect(screen.queryByTestId('settings-keep-awake')).toBeNull();
    fireEvent.click(switchOf());
    await waitFor(() => { expect(switchOf().checked).toBe(true); });
    expect(patchSettings).not.toHaveBeenCalled();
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
