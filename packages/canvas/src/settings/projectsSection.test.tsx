import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AppSettings, BrowseDirectoryResponse, Project } from '@prometheon/contracts';
import { Spec002ApiError, createSpec002ApiClient, useAppSettingsStore, useNavigationStore, useProjectStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import ProjectsSection from './ProjectsSection';
import { BUILTIN_SETTINGS_SECTION_PLUGINS } from './builtinSections';
import { SettingsClientsContext } from './SettingsPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

function project(id: string, available: boolean, settings: NonNullable<Project['settings']>): Project {
  return {
    id, name: `Project ${id}`, description: '', root_path: `/repos/${id}`, asset_output_subdir: '.', linked_folders: [],
    core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, available, settings,
  };
}

describe('Projects section (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useNavigationStore.getState().resetNavigation();
  });
  afterEach(() => { cleanup(); useProjectStore.getState().reset(); useNavigationStore.getState().resetNavigation(); vi.restoreAllMocks(); });

  it('holds the moved folder control with its picker, lists projects with their overrides, and opens a project tab', async () => {
    let current: AppSettings = { workspace_root: '/Users/dev/old' };
    const patchSettings = vi.fn((patch: AppSettings) => {
      if (patch.workspace_root === '/bad') return Promise.reject(new Spec002ApiError(422, 'Invalid', [{ field: 'workspace_root', code: 'invalid', message: 'Daemon rejected the folder' }]));
      current = { ...current, ...patch };
      return Promise.resolve(current);
    });
    const workerClient: WorkerApiClient = {
      getSettings: vi.fn(() => Promise.resolve(current)), patchSettings,
      getEffectivePreferences: vi.fn(() => Promise.resolve({ settings: current, sources: {}, default_cli: { status: 'not_set' as const, source: 'app_default' as const, can_run_builder: true } })),
      checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
      exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
    };
    let browsed = '/Users/dev/repos';
    const onBrowseDirectory = vi.fn((): Promise<BrowseDirectoryResponse> => Promise.resolve({ current_path: browsed, parent_path: '/Users/dev', is_writable_on_disk: true, entries: [], shortcuts: [] }));
    useAppSettingsStore.setState({ settings: current, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
    useProjectStore.setState({
      projects: [
        project('p1', true, { preferences: { default_cli: { harness_id: 'Codex' }, default_max_parallel_cards: 3 }, yolo: { auto_answer_questions: true } }),
        project('p2', false, { yolo_defaults: false }),
      ],
    });
    const selectProject = vi.spyOn(useProjectStore.getState(), 'selectProject').mockResolvedValue(undefined);
    render(
      <SettingsClientsContext.Provider value={{ workerClient, onBrowseDirectory, spec002Client: createSpec002ApiClient('http://127.0.0.1:1') }}>
        <ProjectsSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </SettingsClientsContext.Provider>,
    );

    expect(BUILTIN_SETTINGS_SECTION_PLUGINS.find((p) => p.id === 'projects')?.order).toBe(50);
    expect(screen.getByTestId('settings-workspace-root-input').getAttribute('value')).toBe('/Users/dev/old');
    fireEvent.click(screen.getByTestId('settings-workspace-root-browse'));
    fireEvent.click(await screen.findByRole('button', { name: /select folder/i }));
    await waitFor(() => { expect(patchSettings).toHaveBeenLastCalledWith({ workspace_root: '/Users/dev/repos' }); });
    await waitFor(() => { expect(screen.getByTestId('settings-workspace-root-input').getAttribute('value')).toBe('/Users/dev/repos'); });
    browsed = '/bad';
    fireEvent.click(screen.getByTestId('settings-workspace-root-browse'));
    fireEvent.click(await screen.findByRole('button', { name: /select folder/i }));
    expect(await screen.findByText('Daemon rejected the folder')).toBeDefined();
    fireEvent.click(screen.getByTestId('settings-workspace-root-clear'));
    await waitFor(() => { expect(patchSettings).toHaveBeenLastCalledWith({ workspace_root: null }); });

    expect(screen.getByTestId('settings-project-p1-overrides').textContent).toBe('3 overrides');
    expect(screen.getByTestId('settings-project-p1-overrides').className).toContain('tabular-nums');
    expect(screen.queryByTestId('settings-project-p1-missing')).toBeNull();
    expect(screen.getByTestId('settings-project-p2-missing').textContent).toBe('Folder not found');
    expect(screen.getByTestId('settings-project-p2-overrides').textContent).toBe('No overrides');
    expect(screen.queryByRole('button', { name: /remove|delete/i })).toBeNull();

    useNavigationStore.getState().setActivePage('settings');
    fireEvent.click(screen.getByTestId('settings-project-p2'));
    expect(useNavigationStore.getState().activePage).toBe('home');
    expect(useProjectStore.getState().activeTab).toBe('settings');
    expect(selectProject.mock.calls[0]?.[1]).toBe('p2');

    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('lists a project without opening it when the app gives no project client', () => {
    useProjectStore.setState({ projects: [project('p1', true, {})] });
    const selectProject = vi.spyOn(useProjectStore.getState(), 'selectProject');
    render(<ProjectsSection onDirtyChange={vi.fn()} focusedEntryId={null} />);
    const row = screen.getByTestId('settings-project-p1');
    expect(row.hasAttribute('disabled')).toBe(true);
    fireEvent.click(row);
    expect(selectProject).not.toHaveBeenCalled();
    expect(useProjectStore.getState().activeTab).not.toBe('settings');
  });
});
