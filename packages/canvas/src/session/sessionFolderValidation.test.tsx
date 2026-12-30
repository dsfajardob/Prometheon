import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CreateSessionRequest, LinkedFolder, Project, ProjectId, Session } from '@prometheon/contracts';
import {
  Spec002ApiError,
  createSpec003ApiClient,
  createStarterAgents,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { NewSessionModal } from './NewSessionModal';
import { defaultBranchMap, isUsableTargetBranch } from './newSession/newSessionHelpers';

function makeFolder(overrides: Partial<LinkedFolder> = {}): LinkedFolder {
  return {
    id: 'fld_app',
    path: '/Users/dev/repo',
    label: 'App',
    is_primary_output: true,
    access: 'ReadWrite',
    is_writable_on_disk: true,
    git_branch: 'main',
    is_git_repo: true,
    link_status: 'Ready',
    description: '',
    ...overrides,
  };
}

function makeProject(folders: readonly LinkedFolder[], overrides: Partial<Project> = {}): Project {
  return {
    id: 'prj_git',
    name: 'Git Repo',
    description: '',
    root_path: '/Users/dev/repo',
    asset_output_subdir: 'outputs',
    linked_folders: [...folders],
    core_instruction: '',
    available: true,
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_000_000,
    ...overrides,
  };
}

beforeEach(() => {
  window.localStorage.clear();
  useProjectStore.getState().reset();
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('NewSessionModal folder_bindings & 422 Session folder validation handling', () => {
  it('defaultBranchMap filters HEAD, .invalid, prometheon/*, detached short SHAs, and non-Git folders', () => {
    expect(isUsableTargetBranch('main')).toBe(true);
    expect(isUsableTargetBranch('HEAD')).toBe(false);
    expect(isUsableTargetBranch('.invalid')).toBe(false);
    expect(isUsableTargetBranch('prometheon/ses_123')).toBe(false);
    expect(isUsableTargetBranch('a1b2c3d')).toBe(false);
    expect(isUsableTargetBranch('a1b2c3d', ['a1b2c3d'])).toBe(true);
    expect(isUsableTargetBranch('main', [])).toBe(false);

    const project = makeProject([
      makeFolder({ id: 'fld_ok', git_branch: 'main' }),
      makeFolder({ id: 'fld_head', git_branch: 'HEAD' }),
      makeFolder({ id: 'fld_reftable', git_branch: '.invalid' }),
      makeFolder({ id: 'fld_app_branch', git_branch: 'prometheon/ses_abc' }),
      makeFolder({ id: 'fld_sha', git_branch: '9f8e7d6' }),
      makeFolder({ id: 'fld_nongit', git_branch: 'main', is_git_repo: false, link_status: 'NonGit' }),
    ]);

    expect(defaultBranchMap(project)).toEqual({
      fld_ok: 'main',
      fld_head: '',
      fld_reftable: '',
      fld_app_branch: '',
      fld_sha: '',
      fld_nongit: '',
    });
  });

  it('sends target_branch: null for unborn Git repos (git_branch: "main", branches: []), detached HEAD, and prometheon/* branches', async () => {
    const project = makeProject([
      makeFolder({ id: 'fld_unborn', label: 'Unborn', git_branch: 'main' }),
      makeFolder({ id: 'fld_sha', label: 'Detached', is_primary_output: false, git_branch: 'a1b2c3d' }),
      makeFolder({ id: 'fld_app_br', label: 'AppBranch', is_primary_output: false, git_branch: 'prometheon/ses_1' }),
    ]);
    const listFolderBranches = vi.fn<(projectId: ProjectId, folderId: string) => Promise<readonly string[]>>()
      .mockResolvedValue([]);
    const identityClient = {
      getIdentity: vi.fn().mockResolvedValue({ global: null, stale: false, folders: [] }),
      readIdentity: vi.fn(),
      listFolderBranches,
    };
    const createSpy = vi.spyOn(useSessionStore.getState(), 'createSession');
    const onCreated = vi.fn<(session: Session) => void>();

    render(
      <NewSessionModal
        isOpen
        projects={[project]}
        defaultProjectId={project.id}
        agents={createStarterAgents(1_765_000_000_000)}
        identityClient={identityClient}
        onClose={vi.fn()}
        onCreated={onCreated}
      />,
    );

    await waitFor(() => {
      expect(listFolderBranches).toHaveBeenCalledWith(project.id, 'fld_unborn');
    });

    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Unborn Launch' } });
    fireEvent.change(screen.getByTestId('new-session-template-select'), { target: { value: 'custom' } });
    fireEvent.click(screen.getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(onCreated).toHaveBeenCalledTimes(1);
    });
    const req = createSpy.mock.calls[0]?.[0];
    expect(req?.folder_bindings).toEqual([
      { folder_id: 'fld_unborn', target_branch: null, session_branch: null },
      { folder_id: 'fld_sha', target_branch: null, session_branch: null },
      { folder_id: 'fld_app_br', target_branch: null, session_branch: null },
    ]);
    expect(req?.folder_target_branches).toBeUndefined();
  });

  it('uses the user-picked branch directly in folder_bindings[0].target_branch and lets the user clear back to default via noneLabel', async () => {
    const project = makeProject([
      makeFolder({ id: 'fld_app', label: 'App', git_branch: 'prometheon/ses_stale' }),
    ]);
    const listFolderBranches = vi.fn<(projectId: ProjectId, folderId: string) => Promise<readonly string[]>>()
      .mockResolvedValue(['main', 'develop', 'prometheon/ses_stale']);
    const identityClient = {
      getIdentity: vi.fn().mockResolvedValue({ global: null, stale: false, folders: [] }),
      readIdentity: vi.fn(),
      listFolderBranches,
    };
    const createSpy = vi.spyOn(useSessionStore.getState(), 'createSession');
    const onCreated = vi.fn<(session: Session) => void>();

    render(
      <NewSessionModal
        isOpen
        projects={[project]}
        defaultProjectId={project.id}
        agents={createStarterAgents(1_765_000_000_000)}
        identityClient={identityClient}
        onClose={vi.fn()}
        onCreated={onCreated}
      />,
    );

    await waitFor(() => {
      expect(listFolderBranches).toHaveBeenCalledWith(project.id, 'fld_app');
    });

    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    fireEvent.click(screen.getByTestId('new-session-folder-branch-trigger-fld_app'));

    // App branches (prometheon/*) are filtered out of picker options; noneLabel is offered
    expect(screen.queryByTestId('new-session-folder-branch-option-fld_app-prometheon/ses_stale')).toBeNull();
    expect(screen.getByTestId('new-session-folder-branch-none-fld_app')).toBeTruthy();

    fireEvent.click(screen.getByTestId('new-session-folder-branch-option-fld_app-develop'));
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Override Target' } });
    fireEvent.change(screen.getByTestId('new-session-template-select'), { target: { value: 'custom' } });
    fireEvent.click(screen.getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(onCreated).toHaveBeenCalledTimes(1);
    });
    expect(createSpy.mock.calls[0]?.[0]).toMatchObject({
      folder_bindings: [{ folder_id: 'fld_app', target_branch: 'develop', session_branch: null }],
      folder_target_branches: { fld_app: 'develop' },
    });
  });

  it('re-seeds checkedFolderIds cleanly when project.linked_folders hydrates after mount', async () => {
    const emptyProject = makeProject([]);
    const hydratedProject = makeProject([makeFolder({ id: 'fld_hydrated', git_branch: 'main' })]);
    const createSpy = vi.spyOn(useSessionStore.getState(), 'createSession');
    const onCreated = vi.fn<(session: Session) => void>();

    const { rerender } = render(
      <NewSessionModal
        isOpen
        projects={[emptyProject]}
        defaultProjectId={emptyProject.id}
        agents={createStarterAgents(1_765_000_000_000)}
        onClose={vi.fn()}
        onCreated={onCreated}
      />,
    );

    rerender(
      <NewSessionModal
        isOpen
        projects={[hydratedProject]}
        defaultProjectId={hydratedProject.id}
        agents={createStarterAgents(1_765_000_000_000)}
        onClose={vi.fn()}
        onCreated={onCreated}
      />,
    );

    const check = await screen.findByTestId('new-session-folder-check-fld_hydrated');
    expect(check instanceof HTMLInputElement && check.checked).toBe(true);

    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Hydrated Launch' } });
    fireEvent.change(screen.getByTestId('new-session-template-select'), { target: { value: 'custom' } });
    fireEvent.click(screen.getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(onCreated).toHaveBeenCalledTimes(1);
    });
    expect(createSpy.mock.calls[0]?.[0]?.folder_bindings).toEqual([
      { folder_id: 'fld_hydrated', target_branch: 'main', session_branch: null },
    ]);
  });

  it('surfaces folder_bindings field messages inside new-session-launch-error and sessionStore on 422 Session folder validation failed', async () => {
    const project = makeProject([makeFolder({ id: 'fld_app', git_branch: 'main' })]);
    const createSessionMock = vi.fn<(req: CreateSessionRequest) => Promise<Session>>().mockRejectedValueOnce(
      new Spec002ApiError(422, 'Session folder validation failed', [
        {
          field: 'folder_bindings.0.target_branch',
          code: 'unborn_head',
          message: 'This Git repository has no commits yet — create an initial commit first, or leave target branch unset.',
        },
      ]),
    );
    const spec003Client: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      listSessionTemplates: vi.fn(async () => []),
      createSession: createSessionMock,
    };

    render(
      <NewSessionModal
        isOpen
        projects={[project]}
        defaultProjectId={project.id}
        agents={createStarterAgents(1_765_000_000_000)}
        spec003Client={spec003Client}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    );

    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Failing Launch' } });
    fireEvent.click(screen.getByTestId('new-session-submit'));

    const alert = await screen.findByTestId('new-session-launch-error');
    expect(alert.textContent).toContain('Session folder validation failed');
    const fieldsList = screen.getByTestId('new-session-launch-error-fields');
    expect(fieldsList.textContent).toContain(
      'This Git repository has no commits yet — create an initial commit first, or leave target branch unset.',
    );
    expect(useSessionStore.getState().errorMessage).toContain(
      'This Git repository has no commits yet',
    );
  });
});
