import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  AppSettings,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CompiledThemePack,
  CreateDirectoryRequest,
  CreateProjectRequest,
  Project,
  ThemeSlotValues,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  createFlowApiClient,
  createHarnessConfigApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  useAgentRosterStore,
  useAppSettingsStore,
  useNavigationStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  FlowApiClient,
  HarnessConfigApiClient,
  Spec002ApiClient,
  Spec003ApiClient,
  WorkerApiClient,
} from '@prometheon/domain';
import { clearActiveThemePack, setActiveThemePack } from '@prometheon/ui';
import { FlowWorkbench } from '../FlowWorkbench';
import ProjectsSection from '../settings/ProjectsSection';
import { SettingsClientsContext } from '../settings/SettingsPage';
import {
  deriveFolderName,
  findMatchingProjectByPath,
  isNativeFolderPickerAvailable,
  normalizeFolderPath,
  pickNativeFolder,
  resolveDefaultWorkspaceInitialPath,
} from './nativeFolderPicker';

function packWithSlots(slots: Partial<ThemeSlotValues>): CompiledThemePack {
  return {
    id: 'test-explorer-nav',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_explorer',
    stylesheet: '',
    runtime: { slots },
  };
}

function makeProject(overrides: Partial<Project> = {}): Project {
  const rootPath = overrides.root_path ?? '/Users/dev/existing-app';
  return {
    id: overrides.id ?? 'prj_existing',
    name: overrides.name ?? 'existing-app',
    description: overrides.description ?? '',
    root_path: rootPath,
    asset_output_subdir: overrides.asset_output_subdir ?? 'outputs',
    linked_folders: [
      {
        id: 'fld_primary',
        path: rootPath,
        label: 'Primary',
        is_primary_output: true,
        access: 'ReadWrite',
        is_writable_on_disk: true,
        git_branch: 'main',
        description: '',
      },
    ],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_100_000,
    ...overrides,
  };
}

function setTauriInvoke(
  invokeFn: ((cmd: string, args?: Record<string, unknown>) => Promise<unknown>) | null,
): void {
  if (invokeFn === null) {
    Reflect.deleteProperty(globalThis, '__TAURI_INTERNALS__');
    return;
  }
  Reflect.set(globalThis, '__TAURI_INTERNALS__', { invoke: invokeFn });
}

function makeWorkbenchClients(initialProjects: readonly Project[] = []) {
  const projectsById = new Map<string, Project>(
    initialProjects.map((project) => [project.id, project]),
  );
  let seq = 1;

  const createProjectMock = vi.fn(
    async (req: CreateProjectRequest): Promise<Project> => {
      const id = `prj_created_${String(seq)}`;
      seq += 1;
      const created = makeProject({
        id,
        name: req.name,
        description: req.description ?? '',
        root_path: req.root_path,
        asset_output_subdir: req.asset_output_subdir ?? 'outputs',
      });
      projectsById.set(created.id, created);
      return created;
    },
  );

  const flowClient: FlowApiClient = {
    ...createFlowApiClient('http://127.0.0.1:4310'),
    listFlows: vi.fn(async () => []),
  };

  const harnessClient: HarnessConfigApiClient = {
    ...createHarnessConfigApiClient('http://127.0.0.1:4310'),
    listHarnesses: vi.fn(async () => []),
    listFlowGraphTemplates: vi.fn(async () => []),
  };

  const spec002Client: Spec002ApiClient = {
    ...createSpec002ApiClient('http://127.0.0.1:4310'),
    listProjects: vi.fn(async () => [...projectsById.values()]),
    createProject: createProjectMock,
    getProject: vi.fn(async (id: string) => {
      const found = projectsById.get(id);
      if (found === undefined) throw new Error(`Project ${id} not found`);
      return found;
    }),
    listProjectSpecs: vi.fn(async () => []),
    listProjectFlows: vi.fn(async () => []),
    listAgents: vi.fn(async () => []),
  };

  const browseDirectoryMock = vi.fn(
    async (path?: string): Promise<BrowseDirectoryResponse> => {
      const current = path ?? '/Users/dev';
      if (current === '/Users/dev/brand-new') {
        return {
          current_path: '/Users/dev/brand-new',
          parent_path: '/Users/dev',
          is_writable_on_disk: true,
          git_branch: null,
          shortcuts: [{ label: 'Dev', path: '/Users/dev' }],
          entries: [],
        };
      }
      return {
        current_path: current,
        parent_path: '/Users',
        is_writable_on_disk: true,
        git_branch: null,
        shortcuts: [{ label: 'Dev', path: '/Users/dev' }],
        entries: [
          {
            name: 'existing-app',
            path: '/Users/dev/existing-app',
            is_writable_on_disk: true,
            git_branch: 'main',
            is_hidden: false,
          },
          {
            name: 'fresh-repo',
            path: '/Users/dev/fresh-repo',
            is_writable_on_disk: true,
            git_branch: 'main',
            is_hidden: false,
          },
        ],
      };
    },
  );

  const checkDirectoryMock = vi.fn(
    async (path: string): Promise<CheckDirectoryResponse> => ({
      canonical_path: path,
      is_writable_on_disk: path !== '/readonly/dir',
      git_branch: null,
    }),
  );

  const createDirectoryMock = vi.fn(
    async (req: CreateDirectoryRequest): Promise<BrowseDirectoryResponse> => {
      const createdPath = `${req.parent_path.replace(/\/+$/, '')}/${req.name}`;
      return {
        current_path: createdPath,
        parent_path: req.parent_path,
        is_writable_on_disk: true,
        git_branch: null,
        shortcuts: [{ label: 'Dev', path: '/Users/dev' }],
        entries: [],
      };
    },
  );

  const spec003Client: Spec003ApiClient = {
    ...createSpec003ApiClient('http://127.0.0.1:4310'),
    browseDirectory: browseDirectoryMock,
    checkDirectory: checkDirectoryMock,
    createDirectory: createDirectoryMock,
    listSessions: vi.fn(async () => []),
    listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })),
    listProjectTriggers: vi.fn(async () => []),
  };

  return {
    flowClient,
    harnessClient,
    spec002Client,
    spec003Client,
    createProjectMock,
    browseDirectoryMock,
    checkDirectoryMock,
    createDirectoryMock,
  };
}

describe('nativeFolderPicker bridge', () => {
  beforeEach(() => {
    setTauriInvoke(null);
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  });

  afterEach(() => {
    setTauriInvoke(null);
  });

  it('detects Tauri internals safely, handles all pick_folder outcomes, and resolves workspace_root default', async () => {
    expect(isNativeFolderPickerAvailable()).toBe(false);
    expect(await pickNativeFolder()).toEqual({ kind: 'fallback' });

    expect(deriveFolderName('/Users/dev/my-app/')).toBe('my-app');
    expect(normalizeFolderPath('/Users/dev/my-app///')).toBe('/Users/dev/my-app');
    expect(normalizeFolderPath('/')).toBe('/');
    expect(
      findMatchingProjectByPath(
        [makeProject({ id: 'prj_1', root_path: '/Users/dev/existing-app/' })],
        ['/Users/dev/existing-app'],
      )?.id,
    ).toBe('prj_1');

    useAppSettingsStore.setState({
      settings: { workspace_root: '/Users/dev/Projects' },
      effective: null,
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    expect(resolveDefaultWorkspaceInitialPath(undefined)).toBe('/Users/dev/Projects');
    expect(resolveDefaultWorkspaceInitialPath('/custom/dir')).toBe('/custom/dir');

    const invokeMock = vi.fn(async (_cmd: string, _args?: Record<string, unknown>): Promise<unknown> => '/Users/dev/Projects/new-one');
    setTauriInvoke(invokeMock);
    expect(isNativeFolderPickerAvailable()).toBe(true);

    expect(await pickNativeFolder({ title: 'Pick folder' })).toEqual({
      kind: 'picked',
      path: '/Users/dev/Projects/new-one',
    });
    expect(invokeMock).toHaveBeenCalledWith('pick_folder', {
      initialPath: '/Users/dev/Projects',
      title: 'Pick folder',
    });

    invokeMock.mockResolvedValueOnce(null);
    expect(await pickNativeFolder()).toEqual({ kind: 'cancelled' });

    invokeMock.mockRejectedValueOnce('picker_busy');
    expect(await pickNativeFolder()).toEqual({ kind: 'busy' });

    invokeMock.mockRejectedValueOnce('picker_unsupported');
    expect(await pickNativeFolder()).toEqual({ kind: 'fallback' });

    invokeMock.mockRejectedValueOnce(new Error('picker_failed: unexpected'));
    expect(await pickNativeFolder()).toEqual({ kind: 'fallback' });
  });
});

describe('Project Explorer Flow across Sidebar, Topbar, ContextBar, Home, Settings, and Tauri (1440x900)', () => {
  beforeEach(() => {
    window.localStorage.clear();
    setTauriInvoke(null);
    clearActiveThemePack();
    useNavigationStore.getState().resetNavigation();
    useProjectStore.getState().reset();
    useSessionStore.getState().reset();
    useAgentRosterStore.getState().reset();
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  });

  afterEach(() => {
    cleanup();
    setTauriInvoke(null);
    clearActiveThemePack();
    vi.restoreAllMocks();
  });

  it('Sidebar empty-state "Open a folder…" opens FolderPickerModal, creates a new folder, and creates & opens the project', async () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' }));
    const clients = makeWorkbenchClients([]);
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.flowClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    const openFolderBtn = await screen.findByTestId('sidebar-open-folder-button');
    fireEvent.click(openFolderBtn);

    const picker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(picker).getByText('fresh-repo')).toBeTruthy();
    });

    // Create a brand new folder inside the explorer
    fireEvent.click(within(picker).getByTestId('folder-picker-new-folder-toggle'));
    fireEvent.change(within(picker).getByTestId('folder-picker-new-folder-input'), {
      target: { value: 'brand-new' },
    });
    fireEvent.click(within(picker).getByTestId('folder-picker-create-folder'));
    await waitFor(() => {
      expect(clients.createDirectoryMock).toHaveBeenCalledWith({
        parent_path: '/Users/dev',
        name: 'brand-new',
        init_git: true,
      });
    });

    // Confirm the newly created folder -> opens portaled Create Project dialog pre-filled
    fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));
    const form = await screen.findByTestId('new-project-form');
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();

    const rootInput = within(form).getByLabelText(/Workspace root folder/i);
    const nameInput = within(form).getByLabelText(/Project name/i);
    expect(rootInput instanceof HTMLInputElement ? rootInput.value : '').toBe('/Users/dev/brand-new');
    expect(nameInput instanceof HTMLInputElement ? nameInput.value : '').toBe('brand-new');

    fireEvent.click(within(form).getByTestId('create-project-submit'));
    await waitFor(() => {
      expect(clients.createProjectMock).toHaveBeenCalledWith({
        name: 'brand-new',
        description: '',
        root_path: '/Users/dev/brand-new',
        asset_output_subdir: 'outputs',
        init_git: true,
      });
    });
    expect(await screen.findByTestId('project-workspace-view')).toBeTruthy();
    expect(screen.getByTestId('workspace-project-name').textContent).toBe('brand-new');
  });

  it('Sidebar "+" button works from any page, opens an existing project when its folder is picked, and cancels cleanly', async () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' }));
    const existing = makeProject({ id: 'prj_existing', name: 'existing-app', root_path: '/Users/dev/existing-app' });
    const clients = makeWorkbenchClients([existing]);
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.flowClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    await screen.findByTestId('workspace-switcher-item-prj_existing');

    // Navigate away from Home (to Flows) so we verify the shell-level picker works from anywhere
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    expect(useNavigationStore.getState().activePage).toBe('flows');

    // Click "+" -> cancel leaves zero modal open
    fireEvent.click(screen.getByTestId('sidebar-all-workspaces-button'));
    const cancelledPicker = await screen.findByTestId('folder-picker-modal');
    fireEvent.click(within(cancelledPicker).getByRole('button', { name: /Cancel/i }));
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();
    expect(screen.queryByTestId('new-project-form')).toBeNull();

    // Click "+" -> pick existing project folder -> opens that existing project workspace directly
    fireEvent.click(screen.getByTestId('sidebar-all-workspaces-button'));
    const picker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(picker).getByText('existing-app')).toBeTruthy();
    });
    fireEvent.click(within(picker).getByText('existing-app'));
    fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));

    await waitFor(() => {
      expect(screen.getByTestId('project-workspace-view')).toBeTruthy();
    });
    expect(screen.getByTestId('workspace-project-name').textContent).toBe('existing-app');
    expect(screen.queryByTestId('new-project-form')).toBeNull();
    expect(clients.createProjectMock).not.toHaveBeenCalled();
  });

  it('Topbar ("topbar-project-trigger") and Rail ("nav-item-projects" -> New project) open the folder explorer cleanly', async () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'topbar' }));
    const clients = makeWorkbenchClients([]);
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.flowClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    fireEvent.click(screen.getByTestId('topbar-project-trigger'));
    const topbarPanel = screen.getByTestId('topbar-project-panel');
    fireEvent.click(within(topbarPanel).getByTestId('sidebar-open-folder-button'));

    // Popover closed and FolderPickerModal opened
    expect(screen.queryByTestId('topbar-project-panel')).toBeNull();
    const picker1 = await screen.findByTestId('folder-picker-modal');
    fireEvent.click(within(picker1).getByRole('button', { name: /Cancel/i }));
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();

    // Switch to rail nav model (informative AppContextBar + AppRail with Projects nav item)
    act(() => {
      setActiveThemePack(packWithSlots({ 'nav.model': 'rail' }));
    });
    expect(screen.queryByTestId('context-bar-project-trigger')).toBeNull();

    fireEvent.click(screen.getByTestId('nav-item-projects'));
    fireEvent.click(await screen.findByTestId('projects-page-new-project-button'));

    const picker2 = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(picker2).getByText('fresh-repo')).toBeTruthy();
    });
    fireEvent.click(within(picker2).getByText('fresh-repo'));
    fireEvent.click(within(picker2).getByTestId('folder-picker-confirm'));

    const form = await screen.findByTestId('new-project-form');
    fireEvent.click(within(form).getByTestId('create-project-submit'));
    expect(await screen.findByTestId('project-workspace-view')).toBeTruthy();
    expect(screen.getByTestId('workspace-project-name').textContent).toBe('fresh-repo');
  });

  it('Tauri desktop path handles picked, read-only warning, cancelled, picker_busy, and picker_unsupported fallback', async () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' }));
    useAppSettingsStore.setState({
      settings: { workspace_root: '/Users/dev/Workspaces' },
      effective: null,
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });

    const invokeMock = vi.fn(async (_cmd: string, _args?: Record<string, unknown>): Promise<unknown> => null);
    setTauriInvoke(invokeMock);

    const clients = makeWorkbenchClients([]);
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.flowClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    // 1. Cancelled -> no dialog and no FolderPickerModal fallback
    invokeMock.mockResolvedValueOnce(null);
    fireEvent.click(screen.getByTestId('home-open-project-button'));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledTimes(1);
    });
    expect(invokeMock).toHaveBeenLastCalledWith('pick_folder', {
      initialPath: '/Users/dev/Workspaces',
      title: 'Select workspace root folder',
    });
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();
    expect(screen.queryByTestId('new-project-form')).toBeNull();

    // 2. picker_busy -> ignored cleanly, NO fallback modal
    invokeMock.mockRejectedValueOnce('picker_busy');
    fireEvent.click(screen.getByTestId('sidebar-all-workspaces-button'));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledTimes(2);
    });
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();
    expect(screen.queryByTestId('new-project-form')).toBeNull();

    // 3. picker_unsupported -> falls back seamlessly to FolderPickerModal seeded with workspace_root
    invokeMock.mockRejectedValueOnce('picker_unsupported');
    fireEvent.click(screen.getByTestId('sidebar-open-folder-button'));
    const fallbackPicker = await screen.findByTestId('folder-picker-modal');
    expect(clients.browseDirectoryMock).toHaveBeenCalledWith('/Users/dev/Workspaces', false);
    fireEvent.click(within(fallbackPicker).getByRole('button', { name: /Cancel/i }));
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();

    // 4. Native pick of read-only directory -> runs checkDirectory, opens Create Project dialog with warning, then Browse... switches to writable folder
    invokeMock.mockResolvedValueOnce('/readonly/dir');
    fireEvent.click(screen.getByTestId('home-open-project-button'));
    const form = await screen.findByTestId('new-project-form');
    expect(clients.checkDirectoryMock).toHaveBeenCalledWith('/readonly/dir');
    expect(screen.getByTestId('new-project-root-path-error').textContent).toContain('read-only');

    // Click Browse... inside dialog -> native pick returns writable folder, clears warning and updates auto-derived name
    invokeMock.mockResolvedValueOnce('/Users/dev/native-project');
    fireEvent.click(within(form).getByTestId('browse-root-folder-button'));
    await waitFor(() => {
      const rootInput = within(form).getByLabelText(/Workspace root folder/i);
      expect(rootInput instanceof HTMLInputElement ? rootInput.value : '').toBe('/Users/dev/native-project');
    });
    const nameInput = within(form).getByLabelText(/Project name/i);
    expect(nameInput instanceof HTMLInputElement ? nameInput.value : '').toBe('native-project');
    expect(screen.queryByTestId('new-project-root-path-error')).toBeNull();

    fireEvent.click(within(form).getByTestId('create-project-submit'));
    expect(await screen.findByTestId('project-workspace-view')).toBeTruthy();
    expect(screen.getByTestId('workspace-project-name').textContent).toBe('native-project');
    expect(clients.createProjectMock).toHaveBeenCalledWith({
      name: 'native-project',
      description: '',
      root_path: '/Users/dev/native-project',
      asset_output_subdir: 'outputs',
      init_git: true,
    });
  });

  it('Settings -> Projects Browse button uses native Tauri picker, falls back to FolderPickerModal on picker_unsupported, and never passes initGit when creating workspace_root folders', async () => {
    let current: AppSettings = {};
    const patchSettings = vi.fn(async (patch: AppSettings) => {
      current = { ...current, ...patch };
      return current;
    });
    const workerClient: WorkerApiClient = {
      getSettings: vi.fn(async () => current),
      patchSettings,
      getEffectivePreferences: vi.fn(async () => ({
        settings: current,
        sources: {},
        default_cli: { status: 'not_set' as const, source: 'app_default' as const, can_run_builder: true },
      })),
      checkLocalModels: vi.fn(),
      uploadAgentAvatar: vi.fn(),
      deleteAgentAvatar: vi.fn(),
      agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
      exportSettings: vi.fn(),
      importSettings: vi.fn(),
      resetSettings: vi.fn(),
      getSettingsStorage: vi.fn(async () => { throw new Error('offline'); }),
    };
    const onBrowseDirectory = vi.fn(async (): Promise<BrowseDirectoryResponse> => ({
      current_path: '/Users/dev/fallback-root',
      parent_path: '/Users/dev',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [],
      entries: [],
    }));
    const createDirectorySpy = vi.fn(async (req: CreateDirectoryRequest): Promise<BrowseDirectoryResponse> => ({
      current_path: req.parent_path,
      parent_path: '/Users/dev',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [],
      entries: [
        {
          name: req.name,
          path: `${req.parent_path}/${req.name}`,
          is_writable_on_disk: true,
          git_branch: null,
          is_hidden: false,
        },
      ],
    }));
    const onCreateDirectory = vi.fn(
      (
        parentPath: string,
        name: string,
        options?: { readonly initGit?: boolean | undefined },
      ): Promise<BrowseDirectoryResponse> =>
        createDirectorySpy({
          parent_path: parentPath,
          name,
          ...(options?.initGit === true ? { init_git: true } : {}),
        }),
    );

    const invokeMock = vi.fn(async (): Promise<unknown> => '/Users/dev/native-root');
    setTauriInvoke(invokeMock);

    render(
      <SettingsClientsContext.Provider value={{ workerClient, onBrowseDirectory, onCreateDirectory }}>
        <ProjectsSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </SettingsClientsContext.Provider>,
    );

    fireEvent.click(screen.getByTestId('settings-workspace-root-browse'));
    await waitFor(() => {
      expect(patchSettings).toHaveBeenCalledWith({ workspace_root: '/Users/dev/native-root' });
    });

    invokeMock.mockRejectedValueOnce('picker_unsupported');
    fireEvent.click(screen.getByTestId('settings-workspace-root-browse'));
    const picker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(picker).getByTestId('folder-picker-confirm').hasAttribute('disabled')).toBe(false);
    });

    // Creating a folder inside Settings -> workspace_root must NOT pass initGit / init_git
    fireEvent.click(within(picker).getByTestId('folder-picker-new-folder-toggle'));
    fireEvent.change(within(picker).getByTestId('folder-picker-new-folder-input'), {
      target: { value: 'all-projects' },
    });
    fireEvent.click(within(picker).getByTestId('folder-picker-create-folder'));
    await waitFor(() => {
      expect(onCreateDirectory).toHaveBeenCalledWith('/Users/dev/fallback-root', 'all-projects');
    });
    expect(createDirectorySpy).toHaveBeenCalledWith({
      parent_path: '/Users/dev/fallback-root',
      name: 'all-projects',
    });

    fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));
    await waitFor(() => {
      expect(patchSettings).toHaveBeenLastCalledWith({ workspace_root: '/Users/dev/fallback-root/all-projects' });
    });
  });

  it('clears stale server 422 error banner and root_path field error when picking a new folder via Browse…', async () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' }));
    const clients = makeWorkbenchClients([]);
    clients.createProjectMock.mockRejectedValueOnce(
      new Spec002ApiError(422, 'Validation failed.', [
        {
          field: 'root_path',
          code: 'not_writable',
          message: 'Directory /Users/dev/fresh-repo is not writable on disk.',
        },
      ]),
    );

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.flowClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    fireEvent.click(await screen.findByTestId('sidebar-open-folder-button'));
    const initialPicker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(initialPicker).getByText('fresh-repo')).toBeTruthy();
    });
    fireEvent.click(within(initialPicker).getByText('fresh-repo'));
    fireEvent.click(within(initialPicker).getByTestId('folder-picker-confirm'));

    const form = await screen.findByTestId('new-project-form');
    fireEvent.click(within(form).getByTestId('create-project-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('new-project-error-banner')).toBeTruthy();
      expect(screen.getByTestId('new-project-root-path-error').textContent).toContain(
        'not writable on disk',
      );
    });

    // Picking a new writable folder via Browse… clears both the store banner and the root_path error immediately.
    fireEvent.click(within(form).getByTestId('browse-root-folder-button'));
    const rePicker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(rePicker).getByText('existing-app')).toBeTruthy();
    });
    fireEvent.click(within(rePicker).getByText('existing-app'));
    fireEvent.click(within(rePicker).getByTestId('folder-picker-confirm'));

    await waitFor(() => {
      expect(screen.queryByTestId('new-project-error-banner')).toBeNull();
      expect(screen.queryByTestId('new-project-root-path-error')).toBeNull();
    });
    expect(useProjectStore.getState().errorMessage).toBeNull();
    expect(useProjectStore.getState().fieldErrors).toEqual({});
  });

  it('surfaces linked_folders[0].path, unmapped, and empty-field 422 errors in NewProjectDialog and clears store root_path error on edit', async () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'sidebar' }));
    const clients = makeWorkbenchClients([]);
    clients.createProjectMock.mockRejectedValueOnce(
      new Spec002ApiError(422, 'Project validation failed', [
        {
          field: 'linked_folders[0].path',
          code: 'invalid_folder',
          message: 'Primary folder .git directory is locked.',
        },
        {
          field: 'workspace_policy',
          code: 'policy_violation',
          message: 'Workspace policy rejected this location.',
        },
        {
          field: '',
          code: 'unkeyed_reason',
          message: 'Check folder permissions before retrying.',
        },
      ]),
    );

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.flowClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    fireEvent.click(screen.getByTestId('home-open-project-button'));
    const picker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(picker).getByText('existing-app')).toBeTruthy();
    });
    fireEvent.click(within(picker).getByText('existing-app'));
    fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));

    const form = await screen.findByTestId('new-project-form');
    fireEvent.click(within(form).getByTestId('create-project-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('new-project-root-path-error').textContent).toContain(
        'Primary folder .git directory is locked.',
      );
      const bannerText = screen.getByTestId('new-project-error-banner').textContent ?? '';
      expect(bannerText).toContain('Workspace policy rejected this location.');
      expect(bannerText).toContain('Check folder permissions before retrying.');
    });

    // Editing the root_path input clears the store-sourced linked_folders[0].path error immediately.
    fireEvent.change(screen.getByLabelText(/Workspace Root Folder/i), {
      target: { value: '/Users/dev/clean-app' },
    });
    expect(screen.queryByTestId('new-project-root-path-error')).toBeNull();
  });

  it('Dock circular "+" quick-create radial launches Project explorer, New Session modal, and Create Agent editor from any page', async () => {
    setActiveThemePack(packWithSlots({ 'nav.model': 'dock', 'dock.labels': 'always' }));
    const clients = makeWorkbenchClients([]);
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.flowClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    // 1. Project radial item launches FolderPickerModal immediately
    fireEvent.click(screen.getByTestId('dock-quick-create-trigger'));
    fireEvent.click(screen.getByTestId('dock-quick-create-project'));
    const picker = await screen.findByTestId('folder-picker-modal');
    fireEvent.click(within(picker).getByRole('button', { name: /Cancel/i }));
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();

    // 2. Session radial item launches NewSessionModal
    fireEvent.click(screen.getByTestId('dock-quick-create-trigger'));
    fireEvent.click(screen.getByTestId('dock-quick-create-session'));
    const sessionModal = await screen.findByTestId('new-session-modal');
    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => {
      expect(screen.queryByTestId('new-session-modal')).toBeNull();
    });
    expect(sessionModal).toBeTruthy();

    // 3. Agent radial item navigates to Agents and immediately opens the Create Agent editor
    fireEvent.click(screen.getByTestId('dock-quick-create-trigger'));
    fireEvent.click(screen.getByTestId('dock-quick-create-agent'));
    expect(useNavigationStore.getState().activePage).toBe('agents');
    expect(await screen.findByTestId('inside-agent-editor')).toBeTruthy();

    // Navigating away and back via normal Agents dock item shows the roster (not a stale create editor)
    fireEvent.click(screen.getByTestId('nav-item-home'));
    await waitFor(() => {
      expect(useNavigationStore.getState().activePage).toBe('home');
    });
    fireEvent.click(screen.getByTestId('nav-item-agents'));
    expect(await screen.findByTestId('new-agent-button')).toBeTruthy();
    expect(screen.queryByTestId('inside-agent-editor')).toBeNull();
  });
});
