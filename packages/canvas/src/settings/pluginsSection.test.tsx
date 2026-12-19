import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { PluginListEntry, PluginRefusal, PluginSettingField, PluginState, PrometheonPluginManifest } from '@prometheon/contracts';
import { PluginsApiError, usePluginsStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import { pluginsSearchEntries, pluginsSectionPlugin } from './builtinSections';
import { PluginsSectionView } from './PluginsSection';
import { searchSettings } from './settingsSearch';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const REVIEW = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };

function manifest(id: string, extra: Partial<PrometheonPluginManifest> = {}): PrometheonPluginManifest {
  return { schema_version: 2, plugin_id: id, name: `Plugin ${id}`, version: '1.2.0', description: 'test', capabilities: [], env_names: [], settings_schema: [], ...extra };
}

function entry(id: string, state: PluginState, extra: Partial<PluginListEntry> = {}): PluginListEntry {
  return {
    manifest: manifest(id), state, compatibility: { status: 'compatible' }, trust_review: REVIEW, review_hash: 'h', env: [],
    record: { plugin_id: id, source_id: 's', version: '1.2.0', pin: { kind: 'content_hash', hash: 'c' }, approval: { status: 'pending' }, app_enabled: state === 'on' },
    ...extra,
  };
}

function fakeClient(installed: PluginListEntry[], available: PluginListEntry[] = [], overrides: Partial<PluginsApiClient> = {}): PluginsApiClient {
  return {
    list: vi.fn(() => Promise.resolve({ installed, available })), preview: vi.fn(), install: vi.fn(() => Promise.resolve()),
    uninstall: vi.fn(() => Promise.resolve()), previewUpdate: vi.fn(), applyUpdate: vi.fn(), rollback: vi.fn(),
    dataUsage: vi.fn(() => Promise.resolve([])), setEnablement: vi.fn(() => Promise.resolve({})), setSettings: vi.fn(() => Promise.resolve()),
    ...overrides,
  };
}

async function renderSection(client: PluginsApiClient): Promise<void> {
  render(<PluginsSectionView client={client} onDirtyChange={vi.fn()} focusedEntryId={null} />);
  await waitFor(() => { expect(usePluginsStore.getState().loaded).toBe(true); });
}

describe('Settings → Plugins (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePluginsStore.setState({ installed: [], available: [], loaded: false, error: null, copyFailures: [] });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('lists rows with one state word and one switch each, bundled ones under Available', async () => {
    expect(pluginsSectionPlugin).toMatchObject({ id: 'plugins', label: 'Plugins', order: 65 });
    const cases = [
      { id: 'a', state: 'on', word: 'On', checked: true, disabled: false },
      { id: 'b', state: 'off', word: 'Off', checked: false, disabled: false },
      { id: 'c', state: 'needs_approval', word: 'Needs review', checked: false, disabled: true },
      { id: 'd', state: 'incompatible', word: 'Not compatible', checked: false, disabled: true },
      { id: 'e', state: 'off', word: 'Update ready', checked: false, disabled: false, update: '2.0.0' },
    ] as const;
    const rows = cases.map((c) => entry(c.id, c.state, 'update' in c ? { update_available: c.update } : {}));
    await renderSection(fakeClient(rows, [entry('z', 'needs_approval', { record: null })]));
    for (const c of cases) {
      expect(screen.getByTestId(`plugin-state-${c.id}`).textContent).toBe(c.word);
      const sw = screen.getByTestId<HTMLInputElement>(`plugin-switch-${c.id}`);
      expect([sw.checked, sw.disabled]).toEqual([c.checked, c.disabled]);
      expect(within(screen.getByTestId(`plugin-row-${c.id}`)).getAllByRole('switch')).toHaveLength(1);
    }
    const bundled = within(screen.getByTestId('plugins-available')).getByTestId('plugin-row-z');
    expect(bundled.textContent).toContain('Bundled');
    expect(within(bundled).queryByRole('switch')).toBeNull();
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('settings-section-plugins').outerHTML)).toBe(false);
  });

  it('with nothing installed or bundled shows one line and the install action', async () => {
    await renderSection(fakeClient([]));
    expect(screen.getByTestId('plugins-empty').textContent).toContain('No plugins yet');
    expect(screen.getByTestId('plugins-install')).toBeTruthy();
  });

  it('previews what the plugin asks for before installing it', async () => {
    const preview = vi.fn(() => Promise.resolve({
      manifest: manifest('n'), compatibility: { status: 'compatible' } as const, review_hash: 'rh', pin: { kind: 'commit', commit: 'abc' } as const,
      trust_review: { ...REVIEW, reads_env: ['EMBED_URL'], network_hosts: ['example.test'], uses_grants: ['brain_write'] },
    }));
    const client = fakeClient([], [], { preview });
    await renderSection(client);
    fireEvent.click(screen.getByTestId('plugins-install'));
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: 'https://example.test/p.git' } });
    fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    const asks = await screen.findByTestId('plugin-asks');
    expect(asks.textContent).toContain('EMBED_URL');
    expect(asks.textContent).toContain('example.test');
    expect(asks.textContent).toContain('brain_write');
    expect(client.install).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('plugin-install-confirm'));
    await waitFor(() => { expect(client.install).toHaveBeenCalledWith({ source: { kind: 'git', url: 'https://example.test/p.git' }, approved_review_hash: 'rh', expected_pin: { kind: 'commit', commit: 'abc' } }); });
  });

  it.each([
    { refusal: { code: 'run_in_progress' }, sentence: 'A run is using it; try again when it ends.' },
    { refusal: { code: 'in_use', agents: ['writer'], flows: ['release'] }, sentence: 'It is in use by agent writer, flow release; remove it there first.' },
  ] satisfies { refusal: PluginRefusal; sentence: string }[])('asks before uninstalling and words $refusal.code', async ({ refusal, sentence }) => {
    const uninstall = vi.fn(() => Promise.reject(new PluginsApiError(409, 'conflict', [], refusal)));
    await renderSection(fakeClient([entry('a', 'on')], [], { uninstall }));
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-uninstall-a'));
    expect(uninstall).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('plugin-uninstall-confirm'));
    expect((await screen.findByTestId('plugins-error')).textContent).toBe(sentence);
    expect(uninstall).toHaveBeenCalledWith('a', true);
  });

  it('draws the settings form without a password field and shows a refused value beside its field', async () => {
    const schema: PluginSettingField[] = [
      { key: 'depth', label: 'Depth', field_type: 'integer', default_value: 3, min: 1, max: 9, description: 'Hops.' },
      { key: 'mode', label: 'Mode', field_type: 'enum', options: ['fast', 'deep'] },
      { key: 'ratio', label: 'Ratio', field_type: 'number', default_value: 0.5 },
      { key: 'write', label: 'Write notes', field_type: 'boolean', default_value: false, permission: true },
      { key: 'url', label: 'Endpoint', field_type: 'string' },
    ];
    const setSettings = vi.fn(() => Promise.reject(new PluginsApiError(422, 'refused', [{ field: 'settings.url', code: 'invalid_setting', message: 'Not a valid value.' }], null)));
    await renderSection(fakeClient([entry('a', 'on', { manifest: manifest('a', { settings_schema: schema }) })], [], { setSettings }));
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-open-settings-a'));
    const form = await screen.findByTestId('plugin-settings-form');
    expect(form.querySelector('input[type="password"]')).toBeNull();
    expect(screen.getByTestId<HTMLInputElement>('plugin-setting-depth').value).toBe('3');
    expect(form.textContent).toContain('Hops. From 1 to 9.');
    expect(form.textContent).toContain('Starts at its safe value');
    expect(screen.getByTestId<HTMLSelectElement>('plugin-setting-mode').value).toBe('fast');
    fireEvent.click(screen.getByTestId('plugin-settings-save'));
    expect((await screen.findByTestId('plugin-setting-url-error')).textContent).toBe('Not a valid value.');
    expect(setSettings).toHaveBeenCalledWith('a', { scope: { kind: 'app' }, settings: { depth: 3, mode: 'fast', ratio: 0.5, write: false, url: '' } });
  });

  it('shows each env var name with set or not set and never a value', async () => {
    await renderSection(fakeClient([entry('a', 'off', { env: [{ name: 'EMBED_URL', is_set: true }, { name: 'VECTOR_DB', is_set: false }] })]));
    const env = screen.getByTestId('plugin-env-a');
    expect(env.textContent).toBe('EMBED_URL setVECTOR_DB not set');
    expect(screen.getByTestId('settings-section-plugins').querySelectorAll('input:not([role="switch"])')).toHaveLength(0);
  });

  it('shows copy failures of a turn-on as one calm line naming the projects', async () => {
    const setEnablement = vi.fn(() => Promise.resolve({ copy_failures: [{ workspace: '/work/alpha', detail: 'fetch failed' }] }));
    const client = fakeClient([entry('a', 'off')], [], { setEnablement });
    await renderSection(client);
    fireEvent.click(screen.getByTestId('plugin-switch-a'));
    const line = await screen.findByTestId('plugins-copy-failures');
    expect(line.textContent).toBe('Its files could not be prepared in alpha; it still works in your other projects.');
    expect(setEnablement).toHaveBeenCalledWith('a', { scope: { kind: 'app' }, enabled: true });
  });

  it('lets the Settings search find plugin names and their setting labels', async () => {
    const m = manifest('graph', { name: 'Graph notes', settings_schema: [{ key: 'limit', label: 'Note limit', field_type: 'integer' }] });
    await renderSection(fakeClient([entry('graph', 'on', { manifest: m })]));
    const ids = (q: string): (string | null)[] => searchSettings([pluginsSectionPlugin], q).map((h) => h.entryId);
    expect(ids('graph notes')).toContain('plugin:graph');
    expect(ids('note limit')).toEqual(['plugin:graph:limit']);
    expect(pluginsSearchEntries()[0]?.id).toBe('plugins-install');
  });
});
