import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type {
  BrowseDirectoryResponse, PluginGrantsView, PluginListEntry, PluginPreview, PluginThirdPartyNotice,
  PluginTrustReview, PluginUpdatePreview, PrometheonPluginManifest,
} from '@prometheon/contracts';
import { PluginsApiError, createPluginsApiClient, usePluginsStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import { ARMED_CONFIRM_DELAY_MS } from '@prometheon/ui';
import { pluginErrorSentence } from './pluginErrorWords';
import { PluginsSectionView } from './PluginsSection';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const EMPTY: PluginTrustReview = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };
const FULL: PluginTrustReview = {
  runs: ['node server.js'], script_files: ['bin/index.sh'],
  tools: ['action:sync->sync_notes', 'host_listener:->on_host_event'], definition_files: ['agents/note-taker.json'], reads_env: ['EMBED_URL'],
  writes: ['.prometheon/plugins/notes'], network_hosts: ['embed.test'], uses_grants: ['save_notes', 'runs.start', 'records.read', 'definitions.propose'],
  permission_settings: [{ label: 'write_notes', value: 'false' }], spends_quota: true,
};
const manifest = (id: string, extra: Partial<PrometheonPluginManifest> = {}): PrometheonPluginManifest => ({ schema_version: 2, plugin_id: id, name: `Plugin ${id}`, version: '1.0.0', description: 't', capabilities: [], env_names: [], settings_schema: [], ...extra });
const noticeOf = (id: string, extra: Partial<PluginThirdPartyNotice> = {}): PluginThirdPartyNotice => ({
  plugin_id: id, name: `Plugin ${id}`, version: '1.0.0', author: 'Pat', runs_programs: ['node server.js'],
  requested_grants: ['runs.start', 'records.read', 'definitions.propose'], spends_quota: true, reads_records: true,
  reviewed_by_prometheon: false, notice_hash: 'nh1', ...extra,
});
const EMPTY_GRANTS: PluginGrantsView = { requested: [], app: [], effective: [] };
const preview = (extra: Partial<PluginPreview> = {}): PluginPreview => ({
  manifest: manifest('n'), compatibility: { status: 'compatible' }, trust_review: FULL, review_hash: 'rh',
  pin: { kind: 'content_hash', hash: 'c1' }, notice: noticeOf('n'), ...extra,
});
const entry = (id: string, extra: Partial<PluginListEntry> = {}): PluginListEntry => ({
  manifest: manifest(id), state: 'on', compatibility: { status: 'compatible' }, trust_review: EMPTY, review_hash: 'h', env: [],
  record: { plugin_id: id, source_id: 's', version: '1.0.0', pin: { kind: 'commit', commit: 'a' }, previous_pin: { kind: 'commit', commit: 'z' }, approval: { status: 'pending' }, app_enabled: true },
  ...extra,
});
const browse = (): Promise<BrowseDirectoryResponse> => Promise.resolve({ current_path: '/plugins/notes', parent_path: '/plugins', is_writable_on_disk: true, shortcuts: [], entries: [] });

function fakeClient(overrides: Partial<PluginsApiClient> = {}, installed: PluginListEntry[] = [entry('a')]): PluginsApiClient {
  return {
    list: vi.fn(() => Promise.resolve({ installed, available: [] })), preview: vi.fn(() => Promise.resolve(preview())), install: vi.fn(() => Promise.resolve()),
    uninstall: vi.fn(() => Promise.resolve()), previewUpdate: vi.fn(), applyUpdate: vi.fn(() => Promise.resolve(entry('a'))), rollback: vi.fn(() => Promise.resolve(entry('a'))),
    dataUsage: vi.fn(() => Promise.resolve([])), setEnablement: vi.fn(() => Promise.resolve({})), setSettings: vi.fn(() => Promise.resolve()),
    getGrants: vi.fn(() => Promise.resolve(EMPTY_GRANTS)), setGrants: vi.fn(() => Promise.resolve(EMPTY_GRANTS)),
    scopes: vi.fn(), traces: vi.fn(), setAgentPlugin: vi.fn(),
    ...overrides,
  };
}

async function renderSection(client: PluginsApiClient): Promise<void> {
  render(<PluginsSectionView client={client} onDirtyChange={vi.fn()} focusedEntryId={null} onBrowseDirectory={browse} />);
  await waitFor(() => { expect(usePluginsStore.getState().loaded).toBe(true); });
}
/** A plugin notice's confirm ignores a press for its first moments on screen (§4.3): wait them out. */
const armed = (): Promise<void> => act(() => new Promise<void>((resolve) => { setTimeout(resolve, ARMED_CONFIRM_DELAY_MS); }));
const menu = (id: string, item: string): void => { fireEvent.click(screen.getByTestId(`plugin-menu-${id}`)); fireEvent.click(screen.getByTestId(`plugin-${item}-${id}`)); };

describe('Plugin install, update and uninstall (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePluginsStore.setState({ installed: [], available: [], loaded: false, error: null, copyFailures: null });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it.each([
    { path: 'folder picker', source: { kind: 'local_folder', path: '/plugins/notes' } },
    { path: 'Git URL', source: { kind: 'git', url: 'https://example.test/notes.git' } },
  ] as const)('installs from the $path only after showing the full trust review', async ({ source }) => {
    const client = fakeClient();
    await renderSection(client);
    fireEvent.click(screen.getByTestId('plugins-install'));
    if (source.kind === 'git') {
      fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: source.url } });
      fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    } else {
      fireEvent.click(screen.getByTestId('plugin-install-choose-folder'));
      const picker = await screen.findByTestId('folder-picker-modal');
      await waitFor(() => { expect(within(picker).getByTestId('folder-picker-confirm').hasAttribute('disabled')).toBe(false); });
      fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));
    }
    const noticeEl = await screen.findByTestId('plugin-install-notice');
    const reviewEl = screen.getByTestId('plugin-asks');
    // The third-party notice comes before the trust review.
    expect(noticeEl.compareDocumentPosition(reviewEl) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByTestId('plugin-install-notice-author').textContent).toBe('Made by Pat.');
    expect(screen.getByTestId('plugin-install-notice-not-reviewed').textContent).toContain('Prometheon did not make this plugin, has not reviewed it');
    expect(screen.getByTestId('plugin-install-notice-runs-as-user').textContent).toBe('It runs programs on this computer, as you.');
    expect(screen.getByTestId('plugin-install-notice-programs').textContent).toContain('node server.js');
    expect(screen.getByTestId('plugin-install-notice-grant-runs.start').textContent).toContain('Start agent runs, which spend your own CLI subscriptions');
    expect(screen.getByTestId('plugin-install-notice-grant-records.read').textContent).toContain('Read this project’s sessions and past runs');
    expect(screen.getByTestId('plugin-install-notice-grant-definitions.propose').textContent).toContain('Propose changes to your agents and flows');

    const review = reviewEl.textContent;
    for (const s of ['It runs these commands:node server.js', 'scripts and programs:bin/index.sh',
      'call these tools:action:sync->sync_notes', 'runs or proposals change:on_host_event', 'session templates:agents/note-taker.json', 'never their values):EMBED_URL', 'It writes to:.prometheon/plugins/notes',
      'contacts these hosts:embed.test', 'app grants:save_notes', 'safe value:write_notes = false', 'spend your CLI quota.']) expect(review).toContain(s);
    expect(client.preview).toHaveBeenCalledWith(source);
    expect(client.install).not.toHaveBeenCalled();
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('plugins-dialog').outerHTML)).toBe(false);
    await armed();
    fireEvent.click(screen.getByTestId('plugin-install-confirm'));
    fireEvent.click(screen.getByTestId('plugin-install-confirm'));
    await waitFor(() => {
      expect(client.install).toHaveBeenCalledWith({
        source, approved_review_hash: 'rh', expected_pin: { kind: 'content_hash', hash: 'c1' }, confirmed_notice_hash: 'nh1',
      });
    });
    expect(client.install).toHaveBeenCalledTimes(1);
  });

  it('installs a plugin with no stated author and says so in the notice', async () => {
    const client = fakeClient({ preview: vi.fn(() => Promise.resolve(preview({ notice: noticeOf('n', { author: null, requested_grants: [], notice_hash: 'nh-no-author' }) }))) });
    await renderSection(client);
    fireEvent.click(screen.getByTestId('plugins-install'));
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: '/plugins/n' } });
    fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    expect((await screen.findByTestId('plugin-install-notice-author')).textContent).toBe('No stated author.');
    await armed();
    fireEvent.click(screen.getByTestId('plugin-install-confirm'));
    await waitFor(() => {
      expect(client.install).toHaveBeenCalledWith(expect.objectContaining({ confirmed_notice_hash: 'nh-no-author' }));
    });
  });

  it('a new location hides the old review and Install, and a late answer for an old source is ignored', async () => {
    const answers = new Map<string, (p: PluginPreview) => void>();
    const client = fakeClient({ preview: vi.fn((src) => new Promise<PluginPreview>((resolve) => { answers.set(JSON.stringify(src), resolve); })) });
    await renderSection(client);
    fireEvent.click(screen.getByTestId('plugins-install'));
    const look = (value: string): void => {
      fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value } });
      fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    };
    const answer = (src: object, p: PluginPreview): void => { answers.get(JSON.stringify(src))?.(p); };
    look('file:///repos/a');
    answer({ kind: 'git', url: 'file:///repos/a' }, preview({ review_hash: 'ha' }));
    await screen.findByTestId('plugin-install-confirm');
    fireEvent.click(screen.getByTestId('plugin-install-choose-folder'));
    const picker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => { expect(within(picker).getByTestId('folder-picker-confirm').hasAttribute('disabled')).toBe(false); });
    fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));
    await waitFor(() => { expect(answers.has(JSON.stringify({ kind: 'local_folder', path: '/plugins/notes' }))).toBe(true); });
    expect([screen.queryByTestId('plugin-asks'), screen.queryByTestId('plugin-install-confirm')]).toEqual([null, null]);
    look('/plugins/c');
    answer({ kind: 'local_folder', path: '/plugins/notes' }, preview({ review_hash: 'hb' }));
    answer({ kind: 'local_folder', path: '/plugins/c' }, preview({ review_hash: 'hc' }));
    await screen.findByTestId('plugin-install-confirm');
    await armed();
    fireEvent.click(screen.getByTestId('plugin-install-confirm'));
    await waitFor(() => { expect(client.install).toHaveBeenCalledWith(expect.objectContaining({ source: { kind: 'local_folder', path: '/plugins/c' }, approved_review_hash: 'hc' })); });
  });

  it('a refused install goes back to "Look at it"', async () => {
    const install = vi.fn(() => Promise.reject(new PluginsApiError(409, 'The plugin changed. Review it again.', [], { code: 'review_changed' })));
    await renderSection(fakeClient({ install }));
    fireEvent.click(screen.getByTestId('plugins-install'));
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: '/plugins/n' } });
    fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    await screen.findByTestId('plugin-install-confirm');
    await armed();
    fireEvent.click(screen.getByTestId('plugin-install-confirm'));
    expect((await screen.findByTestId('plugins-error')).textContent).toBe('The plugin changed. Review it again.');
    expect([screen.queryByTestId('plugin-asks'), screen.queryByTestId('plugin-install-preview-button') !== null]).toEqual([null, true]);
  });

  it('an incompatible plugin shows the reason and no Install', async () => {
    const bad = preview({ compatibility: { status: 'incompatible', reason: { reason: 'host_api_out_of_range', min: 3, max: 4, host: 2 } } });
    await renderSection(fakeClient({ preview: vi.fn(() => Promise.resolve(bad)) }));
    fireEvent.click(screen.getByTestId('plugins-install'));
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: '/plugins/old' } });
    fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    expect((await screen.findByTestId('plugin-install-incompatible')).textContent).toBe('It needs app interface 3 to 4; this app has 2.');
    expect(screen.queryByTestId('plugin-install-confirm')).toBeNull();
  });

  it('reads notice, grants, grant routes and new refusals from the daemon', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ ...preview(), trust_review: { ...FULL, capabilities: ['skill'], data_globs: ['out/*.json'], skill_file: 'SKILL.md' } })))
      .mockResolvedValueOnce(new Response(JSON.stringify({ requested: ['runs.start', 'records.read'], app: [{ grant: 'runs.start', allowed: true }], project: [{ grant: 'runs.start', allowed: false }], effective: [] })))
      .mockResolvedValueOnce(new Response(JSON.stringify({ requested: ['runs.start'], app: [{ grant: 'runs.start', allowed: true }], effective: ['runs.start'] })))
      .mockResolvedValueOnce(new Response(JSON.stringify({ status: 409, detail: 'confirm notice', fields: [], plugin_refusal: { code: 'notice_not_confirmed' } }), { status: 409 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ status: 422, detail: 'not requested', fields: [], plugin_refusal: { code: 'grant_not_requested', grant: 'records.read' } }), { status: 422 }));
    vi.stubGlobal('fetch', fetchMock);
    const api = createPluginsApiClient('http://127.0.0.1:1');
    const got = await api.preview({ kind: 'git', url: 'https://example.test/n.git' });
    expect(got.trust_review).toEqual({ ...FULL, capabilities: ['skill'], data_globs: ['out/*.json'], skill_file: 'SKILL.md' });
    expect(got.notice?.notice_hash).toBe('nh1');

    const grants = await api.getGrants('n', 'prj_1');
    expect(grants).toEqual({ requested: ['runs.start', 'records.read'], app: [{ grant: 'runs.start', allowed: true }], project: [{ grant: 'runs.start', allowed: false }], effective: [] });
    expect(fetchMock).toHaveBeenNthCalledWith(2, 'http://127.0.0.1:1/api/plugins/n/grants?project_id=prj_1', { method: 'GET' });

    const setRes = await api.setGrants('n', { scope: { kind: 'app' }, grants: [{ grant: 'runs.start', allowed: true }] });
    expect(setRes.effective).toEqual(['runs.start']);

    await expect(api.install({ source: { kind: 'local_folder', path: '/p' }, approved_review_hash: 'h' }))
      .rejects.toMatchObject({ refusal: { code: 'notice_not_confirmed' } });
    await expect(api.setGrants('n', { scope: { kind: 'app' }, grants: [{ grant: 'records.read', allowed: true }] }))
      .rejects.toMatchObject({ refusal: { code: 'grant_not_requested', grant: 'records.read' } });

    expect(pluginErrorSentence(new PluginsApiError(409, 'raw', [], { code: 'notice_not_confirmed' })))
      .toBe('Read and confirm the plugin’s third-party notice as it is now.');
    expect(pluginErrorSentence(new PluginsApiError(422, 'raw', [], { code: 'grant_not_requested', grant: 'records.read' })))
      .toBe('This plugin does not ask for the records.read grant.');
  });

  it('update with a new notice shows the notice before the trust review and sends confirmed_notice_hash', async () => {
    const current = entry('a', {
      record: {
        plugin_id: 'a', source_id: 's', version: '1.0.0', pin: { kind: 'commit', commit: 'a' },
        approval: { status: 'approved', review: { ...EMPTY, runs: ['node old.js'], uses_grants: ['runs.start'] }, review_hash: 'rh1', approved_at_utc_ms: 1 },
        app_enabled: true, manifest: manifest('a', { author: 'Old Author' }), confirmed_notice_hash: 'nh-old',
      },
    });
    const up: PluginUpdatePreview = {
      from_version: '1.0.0', to_version: '2.0.0', from_pin: { kind: 'commit', commit: 'a' }, to_pin: { kind: 'commit', commit: 'b' },
      review_hash: 'rh2', compatibility: { status: 'compatible' },
      notice: noticeOf('a', { version: '2.0.0', author: 'New Author', runs_programs: ['node new.js'], requested_grants: ['runs.start', 'records.read'], notice_hash: 'nh2' }),
      diff: { added: { ...EMPTY, tools: ['host_listener:->on_host_event'] }, removed: EMPTY, widens: true },
    };
    const client = fakeClient({ previewUpdate: vi.fn(() => Promise.resolve(up)) }, [current]);
    await renderSection(client);
    menu('a', 'update');
    const noticeEl = await screen.findByTestId('plugin-update-notice');
    const reviewEl = screen.getByTestId('plugin-asks');
    expect(noticeEl.compareDocumentPosition(reviewEl) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByTestId('plugin-update-notice-author').textContent).toBe('Made by New Author.');
    expect(screen.getByTestId('plugin-update-notice-author-changed').textContent).toContain('Old Author');
    expect(screen.getByTestId('plugin-update-notice-grant-records.read').textContent).toContain('(new)');
    expect(reviewEl.textContent).toContain('on_host_event');
    await armed();
    fireEvent.click(screen.getByTestId('plugin-update-confirm'));
    await waitFor(() => {
      expect(client.applyUpdate).toHaveBeenCalledWith('a', {
        apply: true, approved_review_hash: 'rh2', expected_pin: { kind: 'commit', commit: 'b' }, confirmed_notice_hash: 'nh2',
      });
    });
  });

  it('a needs_approval plugin with same pin can confirm its third-party notice through Review', async () => {
    const unconfirmed = entry('a', {
      state: 'needs_approval',
      state_reason: 'installed before the third-party notice; confirm it to turn it on',
    });
    const samePin: PluginUpdatePreview = {
      from_version: '1.0.0', to_version: '1.0.0', from_pin: { kind: 'commit', commit: 'a' }, to_pin: { kind: 'commit', commit: 'a' },
      review_hash: 'rh1', compatibility: { status: 'compatible' },
      notice: noticeOf('a', { notice_hash: 'nh-confirm' }),
      diff: { added: EMPTY, removed: EMPTY, widens: false },
    };
    const client = fakeClient({ previewUpdate: vi.fn(() => Promise.resolve(samePin)) }, [unconfirmed]);
    await renderSection(client);
    fireEvent.click(screen.getByTestId('plugin-review-a'));
    await screen.findByTestId('plugin-update-notice');
    expect(screen.getByTestId('plugin-update-confirm').textContent).toBe('Confirm notice');
    await armed();
    fireEvent.click(screen.getByTestId('plugin-update-confirm'));
    await waitFor(() => {
      expect(client.applyUpdate).toHaveBeenCalledWith('a', {
        apply: true, approved_review_hash: 'rh1', expected_pin: { kind: 'commit', commit: 'a' }, confirmed_notice_hash: 'nh-confirm',
      });
    });
  });

  it.each([
    { name: 'a new host', widens: true, added: { ...EMPTY, network_hosts: ['embed.test'] }, lost: [], button: 'Approve and update', shown: 'embed.test' },
    { name: 'a lost permission', widens: true, added: EMPTY, lost: [{ label: 'write_notes', value: 'false' }], button: 'Approve and update', shown: 'no longer protected as permissions:write_notes' },
    { name: 'nothing', widens: false, added: EMPTY, lost: [], button: 'Update', shown: 'It asks for nothing new.' },
  ])('Check for updates shows the versions and only what widened ($name)', async ({ widens, added, lost, button, shown }) => {
    const up: PluginUpdatePreview = {
      from_version: '1.0.0', to_version: '2.0.0', from_pin: { kind: 'commit', commit: 'a' }, to_pin: { kind: 'commit', commit: 'b' }, review_hash: 'rh2', compatibility: { status: 'compatible' },
      diff: { added, removed: { ...EMPTY, reads_env: ['OLD_VAR'], permission_settings: lost }, widens },
    };
    const client = fakeClient({ previewUpdate: vi.fn(() => Promise.resolve(up)) });
    await renderSection(client);
    menu('a', 'update');
    expect((await screen.findByTestId('plugin-update-versions')).textContent).toBe('1.0.0 → 2.0.0');
    const dialog = screen.getByTestId('plugins-dialog');
    expect(dialog.textContent).toContain(shown);
    expect(dialog.textContent).not.toContain('OLD_VAR');
    expect(dialog.textContent).not.toContain('does not spend');
    expect(screen.getByTestId('plugin-update-confirm').textContent).toBe(button);
    await armed();
    fireEvent.click(screen.getByTestId('plugin-update-confirm'));
    await waitFor(() => { expect(client.applyUpdate).toHaveBeenCalledWith('a', { apply: true, approved_review_hash: 'rh2', expected_pin: { kind: 'commit', commit: 'b' } }); });
  });

  it('Roll back returns to the previous version and names projects left behind', async () => {
    const rollback = vi.fn(() => Promise.resolve(entry('a', { copy_failures: [{ workspace: '/w/alpha', detail: 'x' }] })));
    await renderSection(fakeClient({ rollback }));
    menu('a', 'rollback');
    expect((await screen.findByTestId('plugins-copy-failures')).textContent).toContain('alpha');
    expect(rollback).toHaveBeenCalledWith('a');
  });

  it('uninstall asks in an AlertDialog with each project and its data size, and lists who still uses it', async () => {
    const uninstall = vi.fn(() => Promise.reject(new PluginsApiError(409, 'in use', [], { code: 'in_use', agents: ['writer'], flows: ['release'] })));
    const dataUsage = vi.fn(() => Promise.resolve([{ workspace: '/w/alpha', bytes: 2048 }, { workspace: '/w/empty', bytes: 0 }, { workspace: '/w/beta', bytes: 512 }]));
    await renderSection(fakeClient({ uninstall, dataUsage }));
    menu('a', 'uninstall');
    const dialog = await screen.findByTestId('plugin-uninstall-dialog');
    expect(dialog.getAttribute('role')).toBe('alertdialog');
    expect(screen.getByTestId('plugin-uninstall-projects').textContent).toBe('alpha2.0 KBbeta512 B');
    expect(screen.getByTestId('plugin-uninstall-size').textContent).toBe('2.5 KB');
    fireEvent.click(screen.getByTestId('plugin-uninstall-delete-data'));
    fireEvent.click(screen.getByTestId('plugin-uninstall-confirm'));
    expect((await within(dialog).findByTestId('plugins-error')).textContent).toBe('It is in use by agent writer, flow release; remove it there first.');
    expect(uninstall).toHaveBeenCalledWith('a', true);
  });

  it.each([
    { usage: (): Promise<{ workspace: string; bytes: number }[]> => Promise.reject(new Error('down')), line: 'could not be read' },
    { usage: (): Promise<{ workspace: string; bytes: number }[]> => Promise.resolve([{ workspace: '/w/a', bytes: 0 }]), line: 'It keeps no data in your projects.' },
  ])('uninstall shows no size when there is none to show ($line)', async ({ usage, line }) => {
    await renderSection(fakeClient({ dataUsage: vi.fn(usage) }));
    menu('a', 'uninstall');
    expect((await screen.findByTestId('plugin-uninstall-dialog')).textContent).toContain(line);
    expect([screen.queryByTestId('plugin-uninstall-size'), screen.queryByTestId('plugin-uninstall-projects')]).toEqual([null, null]);
  });
});
