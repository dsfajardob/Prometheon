import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Mock } from 'vitest';
import type { LinkedFolder, Project, ProjectId, Session } from '@prometheon/contracts';
import { Spec002ApiError, createStarterAgents, useProjectStore, useSessionStore } from '@prometheon/domain';
import { NewSessionModal } from '../NewSessionModal';

function folder(overrides: Partial<LinkedFolder> = {}): LinkedFolder {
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

function project(folders: readonly LinkedFolder[]): Project {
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
  };
}

interface Opened {
  readonly onCreated: Mock<(s: Session) => void>;
  readonly branches: Mock<(projectId: ProjectId, folderId: string) => Promise<readonly string[]>>;
}

function open(folders: readonly LinkedFolder[]): Opened {
  const p = project(folders);
  const listFolderBranches = vi.fn<(projectId: ProjectId, folderId: string) => Promise<readonly string[]>>()
    .mockResolvedValue(['main', 'develop', 'feature/login']);
  const identityClient = {
    getIdentity: vi.fn().mockResolvedValue({ global: null, stale: false, folders: [] }),
    readIdentity: vi.fn(),
    listFolderBranches,
  };
  const onCreated = vi.fn<(s: Session) => void>();
  render(
    <NewSessionModal
      isOpen
      projects={[p]}
      defaultProjectId={p.id}
      agents={createStarterAgents(1_765_000_000_000)}
      identityClient={identityClient}
      onClose={vi.fn()}
      onCreated={onCreated}
    />,
  );
  // The first template writes code, so "Where the work goes" shows.
  fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Branch test' } });
  return { onCreated, branches: listFolderBranches };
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

describe('new session: create a target branch', () => {
  it('offers the typed name, checks it as it is typed and sends it with its start branch', async () => {
    const createSpy = vi.spyOn(useSessionStore.getState(), 'createSession');
    const { onCreated, branches } = open([folder()]);
    await waitFor(() => { expect(branches).toHaveBeenCalled(); });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    fireEvent.click(screen.getByTestId('new-session-folder-branch-trigger-fld_app'));
    fireEvent.change(screen.getByTestId('new-session-folder-branch-search-fld_app'), { target: { value: 'my branch' } });
    fireEvent.click(screen.getByTestId('new-session-folder-branch-create-fld_app'));

    const name = screen.getByTestId('new-session-folder-branch-new-name-fld_app');
    const hint = (): string => screen.getByTestId('new-session-folder-branch-new-hint-fld_app').textContent;
    const submit = screen.getByTestId('new-session-submit');
    expect(name).toHaveProperty('value', 'my branch');
    expect(screen.getByTestId('new-session-folder-branch-new-start-fld_app')).toHaveProperty('value', 'main');
    expect(hint()).toContain('cannot contain spaces');
    expect(submit).toHaveProperty('disabled', true);
    expect(submit.getAttribute('title')).toContain("App: the new branch can't be made. A branch name cannot contain spaces.");

    for (const [typed, says] of [['--force', 'cannot start with "-"'], ['Develop', '"develop" already exists'], ['feature', 'beside the branch "feature/login"'], ['a..b', '".."']] as const) {
      fireEvent.change(name, { target: { value: typed } });
      expect(hint(), typed).toContain(says);
      expect(submit).toHaveProperty('disabled', true);
    }

    fireEvent.change(name, { target: { value: 'feature/signup' } });
    fireEvent.change(screen.getByTestId('new-session-folder-branch-new-start-fld_app'), { target: { value: 'develop' } });
    expect(hint()).toContain('Made from develop when the session starts');
    expect(screen.getByTestId('new-session-delivery-summary').textContent).toContain('App → feature/signup (new)');
    await waitFor(() => { expect(submit).toHaveProperty('disabled', false); });
    // Enter in the name never submits the form: a session starts only from the Start button.
    expect(fireEvent.keyDown(name, { key: 'Enter' })).toBe(false);
    expect(onCreated).not.toHaveBeenCalled();
    fireEvent.click(submit);
    await waitFor(() => { expect(onCreated).toHaveBeenCalledTimes(1); });
    const req = createSpy.mock.calls[0]?.[0];
    expect(req?.folder_new_branches).toEqual({ fld_app: { name: 'feature/signup', start_from: 'develop' } });
    expect(req?.folder_bindings).toEqual([{ folder_id: 'fld_app', target_branch: null, session_branch: null }]);
    expect(req?.folder_target_branches).toBeUndefined();
  });

  it('reads the folder\'s branches again when the start refuses the new branch', async () => {
    vi.spyOn(useSessionStore.getState(), 'createSession').mockRejectedValue(new Spec002ApiError(422, 'It exists.', [
      { field: 'folder_new_branches.fld_app', code: 'branch_exists', message: "'App' already has a branch named 'feature/signup'." },
    ]));
    const { onCreated, branches } = open([folder()]);
    await waitFor(() => { expect(branches).toHaveBeenCalledTimes(1); });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    fireEvent.click(screen.getByTestId('new-session-folder-branch-trigger-fld_app'));
    fireEvent.click(screen.getByTestId('new-session-folder-branch-create-fld_app'));
    fireEvent.change(screen.getByTestId('new-session-folder-branch-new-name-fld_app'), { target: { value: 'feature/signup' } });
    const submit = screen.getByTestId('new-session-submit');
    await waitFor(() => { expect(submit).toHaveProperty('disabled', false); });
    branches.mockResolvedValue(['main', 'develop', 'feature/login', 'feature/signup']);
    fireEvent.click(submit);
    await waitFor(() => { expect(branches).toHaveBeenCalledTimes(2); });
    await waitFor(() => {
      expect(screen.getByTestId('new-session-folder-branch-new-hint-fld_app').textContent).toContain('"feature/signup" already exists');
    });
    expect(submit).toHaveProperty('disabled', true);
    expect(onCreated).not.toHaveBeenCalled();
  });

  it('keeps a refusal only the daemon can make under the name, with Start off, until the draft changes', async () => {
    const message = "'feature/remote' exists on origin. Check it out first, or pick another name.";
    const createSpy = vi.spyOn(useSessionStore.getState(), 'createSession').mockRejectedValue(new Spec002ApiError(422, message, [
      { field: 'folder_new_branches.fld_app', code: 'branch_on_remote', message },
    ]));
    const { branches } = open([folder()]);
    await waitFor(() => { expect(branches).toHaveBeenCalledTimes(1); });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    fireEvent.click(screen.getByTestId('new-session-folder-branch-trigger-fld_app'));
    fireEvent.click(screen.getByTestId('new-session-folder-branch-create-fld_app'));
    const name = screen.getByTestId('new-session-folder-branch-new-name-fld_app');
    fireEvent.change(name, { target: { value: 'feature/remote' } });
    const submit = screen.getByTestId('new-session-submit');
    const hint = (): string => screen.getByTestId('new-session-folder-branch-new-hint-fld_app').textContent;
    await waitFor(() => { expect(submit).toHaveProperty('disabled', false); });
    fireEvent.click(submit);
    await waitFor(() => { expect(hint()).toBe(message); });
    expect(submit).toHaveProperty('disabled', true);
    expect(submit.getAttribute('title')).toContain(`App: the new branch can't be made. ${message}`);
    expect(createSpy).toHaveBeenCalledTimes(1);
    fireEvent.change(name, { target: { value: 'feature/remote-2' } });
    expect(hint()).toContain('Made from main');
    await waitFor(() => { expect(submit).toHaveProperty('disabled', false); });
  });

  it('goes back to the list, keeping the branch chosen before', async () => {
    const { branches } = open([folder()]);
    await waitFor(() => { expect(branches).toHaveBeenCalled(); });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    fireEvent.click(screen.getByTestId('new-session-folder-branch-trigger-fld_app'));
    expect(screen.getByTestId('new-session-folder-branch-create-fld_app').textContent).toBe('Create a branch');
    fireEvent.click(screen.getByTestId('new-session-folder-branch-create-fld_app'));
    // An empty name says nothing until something is typed, but Start waits for one.
    expect(screen.getByTestId('new-session-folder-branch-new-hint-fld_app').textContent).toContain('Made from main');
    expect(screen.getByTestId('new-session-submit')).toHaveProperty('disabled', true);
    fireEvent.click(screen.getByTestId('new-session-folder-branch-new-cancel-fld_app'));
    expect(screen.queryByTestId('new-session-folder-branch-new-fld_app')).toBeNull();
    expect(screen.getByTestId('new-session-folder-branch-trigger-fld_app').textContent).toContain('main');
  });

  it('hides the option for a read-only folder and for a folder that is not a Git repository', async () => {
    const { branches } = open([
      folder({ id: 'fld_docs', label: 'Docs', access: 'ReadOnly', is_primary_output: false }),
      folder({ id: 'fld_notes', label: 'Notes', is_git_repo: false, link_status: 'NonGit', git_branch: null, is_primary_output: false }),
      folder(),
    ]);
    await waitFor(() => { expect(branches).toHaveBeenCalledWith('prj_git', 'fld_docs'); });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    expect(screen.getByTestId('new-session-folder-branch-not-git-fld_notes')).toBeTruthy();
    fireEvent.click(screen.getByTestId('new-session-folder-branch-trigger-fld_docs'));
    expect(screen.getByTestId('new-session-folder-branch-option-fld_docs-develop')).toBeTruthy();
    expect(screen.queryByTestId('new-session-folder-branch-create-fld_docs')).toBeNull();
  });
});
