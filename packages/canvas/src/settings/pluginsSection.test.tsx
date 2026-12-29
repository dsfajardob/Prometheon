import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type {
  PluginGrantSetting, PluginGrantsView, PluginHostGrant, PluginListEntry, PluginRefusal,
  PluginSettingField, PluginState, PluginThirdPartyNotice, ProjectId, PrometheonPluginManifest,
} from '@prometheon/contracts';
import { PluginsApiError, usePluginsStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import { ARMED_CONFIRM_DELAY_MS } from '@prometheon/ui';
import { pluginsSearchEntries, pluginsSectionPlugin, startPluginsSearch } from './builtinSections';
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

const EMPTY_GRANTS: PluginGrantsView = { requested: [], app: [], effective: [] };

function fakeClient(installed: PluginListEntry[], available: PluginListEntry[] = [], overrides: Partial<PluginsApiClient> = {}): PluginsApiClient {
  return {
    list: vi.fn(() => Promise.resolve({ installed, available })), preview: vi.fn(), install: vi.fn(() => Promise.resolve()),
    uninstall: vi.fn(() => Promise.resolve()), previewUpdate: vi.fn(), applyUpdate: vi.fn(), rollback: vi.fn(),
    dataUsage: vi.fn(() => Promise.resolve([])), setEnablement: vi.fn(() => Promise.resolve({})), setSettings: vi.fn(() => Promise.resolve()),
    getGrants: vi.fn(() => Promise.resolve(EMPTY_GRANTS)), setGrants: vi.fn(() => Promise.resolve(EMPTY_GRANTS)),
    scopes: vi.fn(), traces: vi.fn(), setAgentPlugin: vi.fn(),
    ...overrides,
  };
}

async function renderSection(
  client: PluginsApiClient,
  activeProject: { readonly id: ProjectId; readonly name: string } | null = null,
): Promise<void> {
  render(<PluginsSectionView client={client} onDirtyChange={vi.fn()} focusedEntryId={null} activeProject={activeProject} />);
  await waitFor(() => { expect(usePluginsStore.getState().loaded).toBe(true); });
}

describe('Settings → Plugins (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePluginsStore.setState({ installed: [], available: [], loaded: false, error: null, copyFailures: null });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('lists rows with one state word and one switch each, bundled ones under Available', async () => {
    expect(pluginsSectionPlugin).toMatchObject({ id: 'plugins', label: 'Plugins', order: 65 });
    const cases = [
      { id: 'a', state: 'on', word: 'On', checked: true, disabled: false },
      { id: 'b', state: 'off', word: 'Off', checked: false, disabled: false },
      { id: 'c', state: 'needs_approval', word: 'Needs review', checked: false, disabled: true, reason: 'files changed since approved' },
      { id: 'd', state: 'incompatible', word: 'Not compatible', checked: false, disabled: true },
      { id: 'e', state: 'off', word: 'Update ready', checked: false, disabled: false, update: '2.0.0' },
    ] as const;
    const rows = cases.map((c) => entry(c.id, c.state, { ...('update' in c ? { update_available: c.update } : {}), ...('reason' in c ? { state_reason: c.reason } : {}) }));
    await renderSection(fakeClient(rows, [entry('z', 'needs_approval', { record: null })]));
    for (const c of cases) {
      expect(screen.getByTestId(`plugin-state-${c.id}`).textContent).toBe(c.word);
      const sw = screen.getByTestId<HTMLInputElement>(`plugin-switch-${c.id}`);
      expect([sw.checked, sw.disabled]).toEqual([c.checked, c.disabled]);
      expect(within(screen.getByTestId(`plugin-row-${c.id}`)).getAllByRole('switch')).toHaveLength(1);
    }
    expect(screen.getByTestId('plugin-reason-c').textContent).toBe('files changed since approved');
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

  it('previews the third-party notice and what the plugin asks for before installing it', async () => {
    const notice: PluginThirdPartyNotice = {
      plugin_id: 'n', name: 'Plugin n', version: '1.2.0', author: 'Pat', runs_programs: ['node server.mjs'],
      requested_grants: ['runs.start'], spends_quota: true, reviewed_by_prometheon: false, notice_hash: 'nh-n',
    };
    const preview = vi.fn(() => Promise.resolve({
      manifest: manifest('n'), compatibility: { status: 'compatible' } as const, review_hash: 'rh', pin: { kind: 'commit', commit: 'abc' } as const,
      trust_review: { ...REVIEW, reads_env: ['EMBED_URL'], network_hosts: ['example.test'], uses_grants: ['save_notes', 'runs.start'] },
      notice,
    }));
    const client = fakeClient([], [], { preview });
    await renderSection(client);
    fireEvent.click(screen.getByTestId('plugins-install'));
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: 'https://example.test/p.git' } });
    fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    const noticeEl = await screen.findByTestId('plugin-install-notice');
    const asks = screen.getByTestId('plugin-asks');
    expect(noticeEl.compareDocumentPosition(asks) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(asks.textContent).toContain('EMBED_URL');
    expect(asks.textContent).toContain('example.test');
    expect(asks.textContent).toContain('save_notes');
    expect(client.install).not.toHaveBeenCalled();
    // A plugin notice's confirm ignores a press for its first moments on screen (§4.3).
    await act(() => new Promise<void>((resolve) => { setTimeout(resolve, ARMED_CONFIRM_DELAY_MS); }));
    fireEvent.click(screen.getByTestId('plugin-install-confirm'));
    await waitFor(() => {
      expect(client.install).toHaveBeenCalledWith({
        source: { kind: 'git', url: 'https://example.test/p.git' }, approved_review_hash: 'rh',
        expected_pin: { kind: 'commit', commit: 'abc' }, confirmed_notice_hash: 'nh-n',
      });
    });
  });

  it.each([
    { refusal: { code: 'run_in_progress' }, sentence: 'A run is using it; try again when it ends.' },
    { refusal: { code: 'in_use', agents: ['writer'], flows: ['release'] }, sentence: 'It is in use by agent writer, flow release; remove it there first.' },
    { refusal: { code: 'in_use', agents: [], flows: [], session_templates: ['tpl_mine'] }, sentence: 'It is in use by session template tpl_mine; remove it there first.' },
  ] satisfies { refusal: PluginRefusal; sentence: string }[])('asks before uninstalling and words $refusal.code', async ({ refusal, sentence }) => {
    const uninstall = vi.fn(() => Promise.reject(new PluginsApiError(409, 'conflict', [], refusal)));
    await renderSection(fakeClient([entry('a', 'on')], [], { uninstall }));
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-uninstall-a'));
    fireEvent.click(await screen.findByTestId('plugin-uninstall-confirm'));
    expect((await screen.findByTestId('plugins-error')).textContent).toBe(sentence);
    expect(uninstall).toHaveBeenCalledWith('a', false);
  });

  it.each([{ tick: false }, { tick: true }])('uninstall deletes the data only when asked (ticked: $tick), showing its size', async ({ tick }) => {
    const dataUsage = vi.fn(() => Promise.resolve([{ workspace: '/w/one', bytes: 1024 }, { workspace: '/w/two', bytes: 1024 }]));
    const client = fakeClient([entry('a', 'on')], [], { dataUsage });
    await renderSection(client);
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-uninstall-a'));
    const box = await screen.findByTestId<HTMLInputElement>('plugin-uninstall-delete-data');
    expect([box.checked, screen.getByTestId('plugin-uninstall-size').textContent]).toEqual([false, '2.0 KB']);
    if (tick) fireEvent.click(box);
    fireEvent.click(screen.getByTestId('plugin-uninstall-confirm'));
    await waitFor(() => { expect(client.uninstall).toHaveBeenCalledWith('a', tick); });
  });

  it('opens settings from the saved values, saves them plus only the edited key and shows a refused value beside its field', async () => {
    const schema: PluginSettingField[] = [
      { key: 'depth', label: 'Depth', field_type: 'integer', default_value: 3, min: 1, max: 9, description: 'Hops.' },
      { key: 'mode', label: 'Mode', field_type: 'enum', options: ['fast', 'deep'] },
      { key: 'ratio', label: 'Ratio', field_type: 'number', default_value: 0.5 },
      { key: 'write', label: 'Write notes', field_type: 'boolean', default_value: false, permission: true },
      { key: 'url', label: 'Endpoint', field_type: 'string' },
    ];
    const refuse = (field: string): PluginsApiError => new PluginsApiError(422, 'Some values were refused.', [{ field, code: 'invalid_setting', message: 'Not a valid value.' }], null);
    const setSettings = vi.fn().mockRejectedValueOnce(refuse('settings.url')).mockRejectedValueOnce(refuse('settings.ghost')).mockResolvedValueOnce(undefined);
    const saved = entry('a', 'on', { manifest: manifest('a', { settings_schema: schema }), app_settings: { depth: 7, url: 'http://notes.test', ghost: 1 } });
    await renderSection(fakeClient([saved], [], { setSettings }));
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-open-settings-a'));
    const form = await screen.findByTestId('plugin-settings-form');
    expect(form.querySelector('input[type="password"]')).toBeNull();
    expect(screen.getByTestId<HTMLInputElement>('plugin-setting-depth').value).toBe('7');
    expect(form.textContent).toContain('Hops. From 1 to 9.');
    expect(form.textContent).toContain('Starts at its safe value');
    fireEvent.change(screen.getByTestId('plugin-setting-mode'), { target: { value: 'deep' } });
    fireEvent.click(screen.getByTestId('plugin-settings-save'));
    expect((await screen.findByTestId('plugin-setting-url-error')).textContent).toBe('Not a valid value.');
    fireEvent.click(screen.getByTestId('plugin-settings-save'));
    expect((await screen.findByTestId('plugins-error')).textContent).toBe('Some values were refused.');
    expect(screen.queryByTestId('plugin-setting-url-error')).toBeNull();
    fireEvent.click(screen.getByTestId('plugin-settings-save'));
    await waitFor(() => { expect(setSettings).toHaveBeenCalledTimes(3); });
    expect(setSettings).toHaveBeenLastCalledWith('a', { scope: { kind: 'app' }, settings: { depth: 7, url: 'http://notes.test', mode: 'deep' } });
  });

  it('reopens settings from the value just saved, so a second save does not put the old one back', async () => {
    const schema: PluginSettingField[] = [
      { key: 'depth', label: 'Depth', field_type: 'integer', default_value: 3, min: 1, max: 9 },
      { key: 'mode', label: 'Mode', field_type: 'enum', options: ['fast', 'deep'], default_value: 'fast' },
    ];
    let stored: NonNullable<PluginListEntry['app_settings']> = { depth: 4, mode: 'fast' };
    const current = (): PluginListEntry => entry('a', 'on', { manifest: manifest('a', { settings_schema: schema }), app_settings: { ...stored } });
    const setSettings = vi.fn<PluginsApiClient['setSettings']>((_id, req) => { stored = { ...req.settings }; return Promise.resolve(); });
    const list = vi.fn(() => Promise.resolve({ installed: [current()], available: [] }));
    await renderSection(fakeClient([], [], { list, setSettings }));
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-open-settings-a'));
    fireEvent.change(await screen.findByTestId('plugin-setting-mode'), { target: { value: 'deep' } });
    fireEvent.click(screen.getByTestId('plugin-settings-save'));
    await waitFor(() => { expect(screen.queryByTestId('plugin-settings-form')).toBeNull(); });
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-open-settings-a'));
    expect((await screen.findByTestId<HTMLSelectElement>('plugin-setting-mode')).value).toBe('deep');
    fireEvent.change(screen.getByTestId('plugin-setting-depth'), { target: { value: '6' } });
    fireEvent.blur(screen.getByTestId('plugin-setting-depth'));
    fireEvent.click(screen.getByTestId('plugin-settings-save'));
    await waitFor(() => { expect(setSettings).toHaveBeenCalledTimes(2); });
    expect(setSettings).toHaveBeenLastCalledWith('a', { scope: { kind: 'app' }, settings: { depth: 6, mode: 'deep' } });
  });

  it('shows no size beside "Also delete its data" when the size cannot be read', async () => {
    const dataUsage = vi.fn(() => Promise.reject(new Error('down')));
    await renderSection(fakeClient([entry('a', 'on')], [], { dataUsage }));
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-uninstall-a'));
    await screen.findByTestId('plugin-uninstall-delete-data');
    expect(screen.queryByTestId('plugin-uninstall-size')).toBeNull();
  });

  it('keeps the typed number text and settles it within range on blur', async () => {
    const schema: PluginSettingField[] = [{ key: 'depth', label: 'Depth', field_type: 'integer', default_value: 3, min: 2, max: 9 }];
    await renderSection(fakeClient([entry('a', 'on', { manifest: manifest('a', { settings_schema: schema }) })]));
    fireEvent.click(screen.getByTestId('plugin-menu-a'));
    fireEvent.click(screen.getByTestId('plugin-open-settings-a'));
    const depth = await screen.findByTestId<HTMLInputElement>('plugin-setting-depth');
    fireEvent.change(depth, { target: { value: '1' } });
    expect(depth.value).toBe('1');
    fireEvent.blur(depth);
    expect(depth.value).toBe('2');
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
    expect(line.textContent).toBe('Plugin a: its files could not be prepared in alpha; it still works in your other projects.');
    expect(setEnablement).toHaveBeenCalledWith('a', { scope: { kind: 'app' }, enabled: true });
  });

  it('a switch sends once while busy, shows its target and reverts on failure', async () => {
    let fail: (e: Error) => void = () => undefined;
    const setEnablement = vi.fn(() => new Promise<never>((_, reject) => { fail = reject; }));
    await renderSection(fakeClient([entry('a', 'off')], [], { setEnablement }));
    const sw = screen.getByTestId<HTMLInputElement>('plugin-switch-a');
    fireEvent.click(sw);
    fireEvent.click(sw);
    expect(setEnablement).toHaveBeenCalledTimes(1);
    expect([sw.checked, sw.getAttribute('aria-busy'), sw.disabled]).toEqual([true, 'true', true]);
    fail(new Error('daemon unreachable'));
    expect((await screen.findByTestId('plugins-error')).textContent).toBe('daemon unreachable');
    expect([sw.checked, sw.disabled]).toEqual([false, false]);
  });

  it('lets the Settings search find plugin names and setting labels loaded at app start, without the section', async () => {
    const m = manifest('graph', { name: 'Graph notes', settings_schema: [{ key: 'limit', label: 'Note limit', field_type: 'integer' }] });
    startPluginsSearch(fakeClient([entry('graph', 'on', { manifest: m })]));
    await waitFor(() => { expect(usePluginsStore.getState().loaded).toBe(true); });
    const ids = (q: string): (string | null)[] => searchSettings([pluginsSectionPlugin], q).map((h) => h.entryId);
    expect(ids('graph notes')).toContain('plugin:graph');
    expect(ids('note limit')).toEqual(['plugin:graph:limit']);
    expect(pluginsSearchEntries()[0]?.id).toBe('plugins-install');
    expect(screen.queryByTestId('settings-section-plugins')).toBeNull();
  });

  it('lists each requested grant with app and open-project answers, project wins either way, and revoking runs.start warns about open batches', async () => {
    const requested: PluginHostGrant[] = ['runs.start', 'records.read', 'definitions.propose'];
    let appGrants: PluginGrantSetting[] = [];
    let projectGrants: PluginGrantSetting[] = [];
    const compute = (withProject: boolean): PluginGrantsView => {
      const effective = requested.filter((g) => {
        const proj = withProject ? projectGrants.find((x) => x.grant === g)?.allowed : undefined;
        if (proj !== undefined) return proj;
        return appGrants.find((x) => x.grant === g)?.allowed ?? false;
      });
      return { requested, app: [...appGrants], ...(withProject ? { project: [...projectGrants] } : {}), effective };
    };
    const getGrants = vi.fn((_id: string, projectId?: string) => Promise.resolve(compute(projectId !== undefined)));
    const setGrants = vi.fn((_id: string, req: { scope: { kind: 'app' } | { kind: 'project'; project_id: string }; grants: PluginGrantSetting[] }) => {
      if (req.scope.kind === 'app') {
        appGrants = [...req.grants];
        return Promise.resolve(compute(false));
      }
      projectGrants = [...req.grants];
      return Promise.resolve(compute(true));
    });
    const withGrants = entry('lab', 'on', { grants: compute(false) });
    await renderSection(fakeClient([withGrants], [], { getGrants, setGrants }), { id: 'prj_alpha', name: 'Alpha' });

    fireEvent.click(screen.getByTestId('plugin-grants-lab'));
    await screen.findByTestId('plugin-grants-panel');
    expect(getGrants).toHaveBeenCalledWith('lab', 'prj_alpha');
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('plugins-dialog').outerHTML)).toBe(false);
    for (const grant of requested) {
      expect(screen.getByTestId(`plugin-grant-row-${grant}`)).toBeTruthy();
      expect(screen.getByTestId(`plugin-grant-effective-${grant}`).textContent).toBe('Not allowed in Alpha');
    }

    // Allow runs.start for the whole app -> effective in Alpha becomes allowed.
    fireEvent.change(screen.getByTestId('plugin-grant-app-runs.start'), { target: { value: 'allowed' } });
    await waitFor(() => { expect(screen.getByTestId('plugin-grant-effective-runs.start').textContent).toBe('Allowed in Alpha'); });
    expect(setGrants).toHaveBeenLastCalledWith('lab', { scope: { kind: 'app' }, grants: [{ grant: 'runs.start', allowed: true }] });
    expect(screen.queryByTestId('plugin-grants-runs-revoked')).toBeNull();

    // Project refuses what the app allows -> project wins, and revoking runs.start shows the open-batch stop notice.
    fireEvent.change(screen.getByTestId('plugin-grant-project-runs.start'), { target: { value: 'deny' } });
    await waitFor(() => { expect(screen.getByTestId('plugin-grant-effective-runs.start').textContent).toBe('Not allowed in Alpha'); });
    expect(setGrants).toHaveBeenLastCalledWith('lab', {
      scope: { kind: 'project', project_id: 'prj_alpha' },
      grants: [{ grant: 'runs.start', allowed: false }],
    });
    expect(screen.getByTestId('plugin-grants-runs-revoked').textContent).toContain('Open batches stop after the run that is going.');

    // Project allows what the app leaves unanswered -> project wins.
    fireEvent.change(screen.getByTestId('plugin-grant-project-definitions.propose'), { target: { value: 'allow' } });
    await waitFor(() => { expect(screen.getByTestId('plugin-grant-effective-definitions.propose').textContent).toBe('Allowed in Alpha'); });
    expect(setGrants).toHaveBeenLastCalledWith('lab', {
      scope: { kind: 'project', project_id: 'prj_alpha' },
      grants: [{ grant: 'runs.start', allowed: false }, { grant: 'definitions.propose', allowed: true }],
    });

    // Taking runs.start back at app scope also shows the open-batch stop notice.
    fireEvent.change(screen.getByTestId('plugin-grant-project-runs.start'), { target: { value: 'inherit' } });
    await waitFor(() => { expect(screen.getByTestId('plugin-grant-effective-runs.start').textContent).toBe('Allowed in Alpha'); });
    fireEvent.change(screen.getByTestId('plugin-grant-app-runs.start'), { target: { value: 'not_allowed' } });
    await waitFor(() => { expect(screen.getByTestId('plugin-grant-effective-runs.start').textContent).toBe('Not allowed in Alpha'); });
    expect(screen.getByTestId('plugin-grants-runs-revoked').textContent).toContain('Open batches stop after the run that is going.');
  });

  it('words grant_not_requested refusals and explains when no project is open', async () => {
    const view: PluginGrantsView = { requested: ['runs.start'], app: [], effective: [] };
    const setGrants = vi.fn(() => Promise.reject(new PluginsApiError(422, 'not requested', [], { code: 'grant_not_requested', grant: 'runs.start' })));
    await renderSection(fakeClient([entry('lab', 'on', { grants: view })], [], { getGrants: vi.fn(() => Promise.resolve(view)), setGrants }), null);

    fireEvent.click(screen.getByTestId('plugin-grants-lab'));
    await screen.findByTestId('plugin-grants-panel');
    expect(screen.getByTestId('plugin-grants-no-project').textContent).toBe('Open a project to set grants for one project alone.');
    expect(screen.queryByTestId('plugin-grant-project-runs.start')).toBeNull();
    fireEvent.change(screen.getByTestId('plugin-grant-app-runs.start'), { target: { value: 'allowed' } });
    expect((await screen.findByTestId('plugins-error')).textContent).toBe('This plugin does not ask for the runs.start grant.');
  });
});
