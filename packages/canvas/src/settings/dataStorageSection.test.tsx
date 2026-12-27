import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AppSettings, EffectivePreferences, RestorePreview, SettingsImportPreview, StorageUsageResponse } from '@prometheon/contracts';
import { Spec002ApiError, useAppSettingsStore, useNavigationStore, useProjectStore } from '@prometheon/domain';
import type { StorageApiClient, WorkerApiClient } from '@prometheon/domain';
import AboutSection from './AboutSection';
import { aboutSectionPlugin, dataStorageSectionPlugin } from './builtinSections';
import DataStorageSection from './DataStorageSection';
import { SettingsClientsContext } from './SettingsPage';
import { setLocale } from '@prometheon/ui';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

const PREVIEW: SettingsImportPreview = {
  changed: ['appearance.theme'],
  unchanged: ['profile.display_name'],
  refused: [{ field: 'stall_warn_minutes', code: 'out_of_range', message: 'raw' }, { field: 'colour', code: 'unknown_setting', message: 'raw' }],
};

function setup(): { client: WorkerApiClient; importSettings: ReturnType<typeof vi.fn>; getSettings: ReturnType<typeof vi.fn>; resetSettings: ReturnType<typeof vi.fn> } {
  const settings: AppSettings = {};
  const effective: EffectivePreferences = { settings, sources: {}, default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false } };
  const importSettings = vi.fn(() => Promise.resolve(PREVIEW));
  const getSettings = vi.fn(() => Promise.resolve(settings));
  const resetSettings = vi.fn(() => Promise.resolve(settings));
  const client: WorkerApiClient = {
    getSettings, getEffectivePreferences: vi.fn(() => Promise.resolve(effective)), patchSettings: vi.fn(),
    checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(() => Promise.resolve({ schema_version: 1, kind: 'prometheon_settings', exported_at_utc_ms: 1, settings })), importSettings, resetSettings,
    getSettingsStorage: vi.fn(() => Promise.resolve({ data_dir: '/home/me/.prometheon', settings_file: '/home/me/.prometheon/settings.json', daemon_version: '0.9.2', known_workspace_count: 3 })),
  };
  useAppSettingsStore.setState({ settings, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  return { client, importSettings, getSettings, resetSettings };
}

function renderData(client: WorkerApiClient): void {
  render(
    <SettingsClientsContext.Provider value={{ workerClient: client }}>
      <DataStorageSection onDirtyChange={vi.fn()} focusedEntryId={null} />
    </SettingsClientsContext.Provider>,
  );
}

function pickFile(text: string): void {
  const file = new File([text], 'prometheon-settings.json', { type: 'application/json' });
  fireEvent.change(screen.getByTestId('settings-data-import-file'), { target: { files: [file] } });
}

const GOOD_FILE = JSON.stringify({ schema_version: 1, kind: 'prometheon_settings', exported_at_utc_ms: 1, settings: { appearance: { theme: 'dark' } } });

describe('Data and storage and About sections (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useNavigationStore.getState().resetNavigation();
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('speaks Spanish when Spanish is picked (LANGUAGE-05B)', async () => {
    setLocale('es');
    try {
      renderData(setup().client);
      await waitFor(() => { expect(screen.getByTestId('settings-data-project-count').textContent).toBe('3 proyectos conocidos'); });
      expect(screen.getByTestId('settings-data-folder').textContent).toContain('Carpeta de ajustes');
      expect(screen.getByTestId('settings-data-export-button').textContent).toBe('Exportar');
    } finally {
      setLocale('en');
    }
  });

  it('says where things live, links to Projects, and the About section shows version and address', async () => {
    expect(dataStorageSectionPlugin).toMatchObject({ id: 'data', order: 70 });
    expect(aboutSectionPlugin).toMatchObject({ id: 'about', order: 90 });
    const { client } = setup();
    renderData(client);
    await waitFor(() => { expect(screen.getByTestId('settings-data-project-count').textContent).toBe('3 known projects'); });
    expect(screen.getByTestId('settings-data-file-path').textContent).toBe('/home/me/.prometheon/settings.json');
    expect(screen.getByTestId('settings-data-project-count').className).toContain('tabular-nums');
    fireEvent.click(screen.getByTestId('settings-data-open-projects'));
    expect(useNavigationStore.getState().settingsSectionId).toBe('projects');
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('settings-section-data').outerHTML)).toBe(false);
    cleanup();
    render(
      <SettingsClientsContext.Provider value={{ workerClient: client }}>
        <AboutSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </SettingsClientsContext.Provider>,
    );
    await waitFor(() => { expect(screen.getByTestId('settings-about-version-value').textContent).toBe('0.9.2'); });
    expect(screen.getByTestId('settings-about-address-value').textContent).not.toBe('');
    expect(screen.getByTestId('settings-section-about').textContent).not.toMatch(/licen|account|update/i);
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('settings-section-about').outerHTML)).toBe(false);
  });

  it('refuses a file with a secret before anything is sent', async () => {
    const { client, importSettings } = setup();
    renderData(client);
    pickFile(GOOD_FILE.replace('dark', ['sk', 'abc123def456ghi789jkl0'].join('-')));
    await waitFor(() => { expect(screen.getByTestId('settings-data-import-error').textContent).toMatch(/key or token/); });
    expect(importSettings).not.toHaveBeenCalled();
    expect(screen.queryByTestId('settings-data-preview')).toBeNull();
  });

  it('previews in words, writes only on Confirm, then reloads the store and says what was refused', async () => {
    const { client, importSettings, getSettings } = setup();
    renderData(client);
    pickFile(GOOD_FILE);
    const dialog = await screen.findByTestId('settings-data-preview');
    expect(importSettings).toHaveBeenCalledTimes(1);
    expect(importSettings.mock.calls[0]?.[1]).toBe(true);
    expect(screen.getByTestId('settings-data-preview-counts').textContent).toBe('1 change, 1 unchanged, 2 refused');
    expect(screen.getByTestId('settings-data-preview-refused').textContent).toContain('The value is outside the allowed range.');
    expect(dialog.textContent).not.toMatch(/out_of_range|unknown_setting/);
    fireEvent.click(screen.getByTestId('settings-data-preview-confirm'));
    await waitFor(() => { expect(screen.getByTestId('settings-data-import-result').textContent).toContain('1 setting imported.'); });
    expect(importSettings.mock.calls[1]?.[1]).toBe(false);
    expect(getSettings).toHaveBeenCalled();
    expect(screen.getByTestId('settings-data-import-result-refused').textContent).toContain('This version has no such setting.');
    expect(screen.queryByTestId('settings-data-preview')).toBeNull();
  });

  it('sends the text it previewed for the write, even if the file changes after the preview', async () => {
    const { client, importSettings } = setup();
    renderData(client);
    let contents = GOOD_FILE;
    const file = new File([GOOD_FILE], 'prometheon-settings.json', { type: 'application/json' });
    const text = vi.spyOn(file, 'text').mockImplementation(() => Promise.resolve(contents));
    fireEvent.change(screen.getByTestId('settings-data-import-file'), { target: { files: [file] } });
    await screen.findByTestId('settings-data-preview');
    contents = GOOD_FILE.replace('dark', ['sk', 'abc123def456ghi789jkl0'].join('-'));
    fireEvent.click(screen.getByTestId('settings-data-preview-confirm'));
    await waitFor(() => { expect(importSettings).toHaveBeenCalledTimes(2); });
    expect(text).toHaveBeenCalledTimes(1);
    const bodies = await Promise.all(importSettings.mock.calls.map(async (call): Promise<string> => {
      const body: unknown = call[0];
      if (!(body instanceof Blob)) throw new Error('the request body is not a Blob');
      return body.text();
    }));
    expect(bodies).toEqual([GOOD_FILE, GOOD_FILE]);
  });

  it('keeps the dialog open while the write is in flight and shows a failed write inside it', async () => {
    const { client, importSettings } = setup();
    renderData(client);
    pickFile(GOOD_FILE);
    await screen.findByTestId('settings-data-preview');
    let failWrite: (err: Error) => void = () => undefined;
    importSettings.mockReturnValueOnce(new Promise<SettingsImportPreview>((_resolve, reject) => { failWrite = reject; }));
    fireEvent.click(screen.getByTestId('settings-data-preview-confirm'));
    await waitFor(() => { expect(screen.getByTestId('settings-data-preview-cancel')).toHaveProperty('disabled', true); });
    fireEvent.click(screen.getByTestId('settings-data-preview-cancel'));
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.getByTestId('settings-data-preview')).toBeTruthy();
    failWrite(new Error('The daemon could not be reached.'));
    await waitFor(() => { expect(screen.getByTestId('settings-data-preview-error').textContent).toBe('The daemon could not be reached.'); });
    expect(screen.getByTestId('settings-data-preview').contains(screen.getByTestId('settings-data-preview-error'))).toBe(true);
    expect(screen.queryByTestId('settings-data-import-error')).toBeNull();
    expect(screen.getByTestId('settings-data-preview-cancel')).toHaveProperty('disabled', false);
    fireEvent.click(screen.getByTestId('settings-data-preview-cancel'));
    expect(screen.queryByTestId('settings-data-preview')).toBeNull();
    expect(screen.queryByTestId('settings-data-import-error')).toBeNull();
  });

  it.each([
    { name: 'no download support', createObjectURL: undefined, reason: 'this window cannot download files.' },
    { name: 'a refused download', createObjectURL: (): string => { throw new Error('blocked'); }, reason: 'this window refused the download.' },
  ])('says in words when the export cannot be saved: $name', async ({ createObjectURL, reason }) => {
    vi.stubGlobal('URL', { createObjectURL, revokeObjectURL: vi.fn() });
    const { client } = setup();
    renderData(client);
    fireEvent.click(screen.getByTestId('settings-data-export-button'));
    await waitFor(() => { expect(screen.getByTestId('settings-data-export-error').textContent).toBe(`The export could not be saved here: ${reason}`); });
  });

  it('attaches the export link to the document body and defers revoking the blob URL', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const createObjectURL = vi.fn(() => 'blob:http://127.0.0.1:41234/export-1');
    const revokeObjectURL = vi.fn();
    vi.stubGlobal('URL', { createObjectURL, revokeObjectURL });
    let attachedOnClick = false;
    let downloadName = '';
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement): void {
      attachedOnClick = document.body.contains(this);
      downloadName = this.download;
    });
    try {
      const { client } = setup();
      renderData(client);
      fireEvent.click(screen.getByTestId('settings-data-export-button'));
      await waitFor(() => { expect(clickSpy).toHaveBeenCalledTimes(1); });
      expect(attachedOnClick).toBe(true);
      expect(downloadName).toBe('prometheon-settings.json');
      expect(document.body.querySelector('a[download="prometheon-settings.json"]')).toBeNull();
      expect(revokeObjectURL).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1000);
      expect(revokeObjectURL).toHaveBeenCalledWith('blob:http://127.0.0.1:41234/export-1');
    } finally {
      clickSpy.mockRestore();
      vi.useRealTimers();
    }
  });

  it('resets only after the AlertDialog that names what is kept', async () => {
    const { client, getSettings, resetSettings } = setup();
    renderData(client);
    fireEvent.click(screen.getByTestId('settings-data-actions'));
    fireEvent.click(screen.getByTestId('settings-data-reset'));
    expect(screen.getByTestId('settings-data-reset-dialog').textContent).toMatch(/projects, agents and flows are kept/);
    expect(resetSettings).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('settings-data-reset-confirm'));
    await waitFor(() => { expect(getSettings).toHaveBeenCalled(); });
    expect(resetSettings).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('settings-data-reset-dialog')).toBeNull();
  });

  it('shows tabular-nums usage tiles, single primary Back up now destination dialog, restore preview + 409 handling, and daily toggle off by default', async () => {
    const usage: StorageUsageResponse = {
      total_bytes: 1_572_864, total_files: 12,
      categories: [
        { category: 'database', bytes: 262_144, file_count: 1 }, { category: 'assets', bytes: 524_288, file_count: 4 },
        { category: 'worktrees', bytes: 524_288, file_count: 3 }, { category: 'backups', bytes: 131_072, file_count: 2 }, { category: 'runs', bytes: 131_072, file_count: 2 },
      ],
      workspaces: [{ project_id: 'prj_demo', workspace_root: '/work/demo', total_bytes: 1_572_864, total_files: 12, categories: [], measured_at_utc_ms: 10 }],
      daily_backup: { enabled: false }, measured_at_utc_ms: 10,
    };
    const restorePreview: RestorePreview = {
      archive_version: 1, schema_version: 32, created_at_utc_ms: 10, payload_blake3: 'deadbeef',
      total_bytes: 131_072, needs_schema_upgrade: false, creates_fallback_snapshot: true,
      replacements: {
        replaced: { sessions: 3, runs: 5, cards: 8, agents: 2, documents: 1, assets: 4 },
        incoming: { sessions: 2, runs: 4, cards: 6, agents: 2, documents: 1, assets: 3 },
        files_replaced: 3, files_added: 1, files_removed: 2,
      },
    };
    const createBackup = vi.fn(() => Promise.resolve({
      archive_path: '/tmp/backups/demo-backup.prometheon-backup',
      manifest: { archive_version: 1, schema_version: 32, created_at_utc_ms: 10, payload_blake3: 'abcd', total_bytes: 131_072, counts: restorePreview.replacements.incoming, entries: [] },
    }));
    const previewRestore = vi.fn(() => Promise.resolve(restorePreview));
    const restoreBackup = vi.fn()
      .mockRejectedValueOnce(new Spec002ApiError(409, 'Cannot restore a backup while runs are actively executing.', []))
      .mockResolvedValueOnce({ preview: restorePreview, fallback_backup_path: '/work/demo/.prometheon/backups/pre-restore-fallback.prometheon-backup' });
    const updateSettings = vi.fn(({ daily_backup_enabled }: { daily_backup_enabled?: boolean | null }) =>
      Promise.resolve({ daily_backup: { enabled: daily_backup_enabled === true } }),
    );
    const storageClient: StorageApiClient = { getUsage: vi.fn(() => Promise.resolve(usage)), createBackup, previewRestore, restoreBackup, updateSettings };
    const onBrowseDirectory = vi.fn(() => Promise.resolve({ current_path: '/tmp/backups', parent_path: '/tmp', is_writable_on_disk: true, shortcuts: [], entries: [] }));
    useProjectStore.setState({ projects: [], activeProjectId: null });
    const { client } = setup();
    render(
      <SettingsClientsContext.Provider value={{ workerClient: client, storageClient, onBrowseDirectory }}>
        <DataStorageSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </SettingsClientsContext.Provider>,
    );

    await waitFor(() => { expect(screen.getByTestId('settings-data-usage-projects-value').textContent).toBe('1.5 MB'); });
    for (const [id, expected] of [['projects', '1.5 MB'], ['sessions', '256 KB'], ['blobs', '512 KB'], ['worktrees', '512 KB'], ['backups', '128 KB']] as const) {
      const val = screen.getByTestId(`settings-data-usage-${id}-value`);
      expect(val.textContent).toBe(expected);
      expect(val.className).toContain('tabular-nums');
    }
    expect(screen.getByTestId('settings-data-folder-path').textContent).toBe('/home/me/.prometheon');
    const primaryButtons = screen.getByTestId('settings-section-data').querySelectorAll('button.bg-primary-solid');
    expect(primaryButtons).toHaveLength(1);
    expect(primaryButtons[0]?.textContent).toBe('Back up now');

    const dailySwitch = screen.getByTestId('settings-data-daily-backup-switch');
    expect(dailySwitch).toHaveProperty('checked', false);
    fireEvent.click(dailySwitch);
    await waitFor(() => { expect(dailySwitch).toHaveProperty('checked', true); });
    expect(updateSettings).toHaveBeenCalledWith({ daily_backup_enabled: true });

    fireEvent.click(screen.getByTestId('settings-backup-open'));
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('settings-backup-dialog').outerHTML)).toBe(false);
    fireEvent.click(screen.getByTestId('settings-backup-browse'));
    await screen.findByTestId('folder-picker-modal');
    await waitFor(() => { expect(screen.getByTestId('folder-picker-confirm')).toHaveProperty('disabled', false); });
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    await waitFor(() => { expect(screen.getByTestId('settings-backup-destination')).toHaveProperty('value', '/tmp/backups/demo-backup.prometheon-backup'); });
    fireEvent.click(screen.getByTestId('settings-backup-confirm'));
    await waitFor(() => { expect(screen.getByTestId('settings-backup-result').textContent).toContain('/tmp/backups/demo-backup.prometheon-backup'); });
    expect(createBackup).toHaveBeenCalledWith({ project_id: 'prj_demo', destination: '/tmp/backups/demo-backup.prometheon-backup' });

    fireEvent.click(screen.getByTestId('settings-restore-open'));
    expect(screen.getByTestId('settings-restore-confirm')).toHaveProperty('disabled', true);
    fireEvent.change(screen.getByTestId('settings-restore-path'), { target: { value: '/tmp/backups/demo-backup.prometheon-backup' } });
    fireEvent.click(screen.getByTestId('settings-restore-preview-button'));
    await screen.findByTestId('settings-restore-preview-counts');
    expect(screen.getByTestId('settings-restore-preview-counts').textContent).toContain('3 files replaced, 1 added, 2 removed');
    expect(screen.getByTestId('settings-restore-preview-counts').textContent).toContain('3 replaced → 2');
    expect(screen.getByTestId('settings-restore-fallback-note').textContent).toMatch(/safety fallback snapshot/i);
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('settings-restore-dialog').outerHTML)).toBe(false);

    fireEvent.click(screen.getByTestId('settings-restore-confirm'));
    await waitFor(() => { expect(screen.getByTestId('settings-restore-conflict').textContent).toMatch(/actively executing/); });
    fireEvent.click(screen.getByTestId('settings-restore-confirm'));
    await waitFor(() => { expect(screen.getByTestId('settings-restore-result').textContent).toContain('pre-restore-fallback.prometheon-backup'); });
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('settings-section-data').outerHTML)).toBe(false);
  });
});
