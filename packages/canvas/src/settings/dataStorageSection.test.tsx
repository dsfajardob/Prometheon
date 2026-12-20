import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AppSettings, EffectivePreferences, SettingsImportPreview } from '@prometheon/contracts';
import { useAppSettingsStore, useNavigationStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import AboutSection from './AboutSection';
import { aboutSectionPlugin, dataStorageSectionPlugin } from './builtinSections';
import DataStorageSection from './DataStorageSection';
import { SettingsClientsContext } from './SettingsPage';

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
});
