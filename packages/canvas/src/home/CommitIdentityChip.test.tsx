import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  FlowGraph, FolderIdentity, GitIdentityReading, IdentityOverview, LinkedFolder, Project, SessionPreflightResponse,
} from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, gitIdentityBlockers, useSessionStore } from '@prometheon/domain';
import type { GitDeliveryApiClient, SessionEventHandlers } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { FoldersTab } from '../workspace/FoldersTab';
import { NewSessionModal } from '../session/NewSessionModal';
import { HomeOverviewPage } from './HomeOverviewPage';
import { setLocale } from '@prometheon/ui';
import { IdentityChangedNotice } from './CommitIdentityChip';

const ME: GitIdentityReading = { identity: { name: 'Ada', email: 'ada@example.com' }, source: 'global', origin: '/home/ada/.gitconfig' };
const WORK: GitIdentityReading = { identity: { name: 'Ada W', email: 'ada@work.example' }, source: 'local', origin: '.git/config' };

function folder(id: string, access: LinkedFolder['access'], git = true): LinkedFolder {
  return { id, path: `/p/${id}`, label: id, is_primary_output: id === 'f1', access, is_writable_on_disk: true, description: '', is_git_repo: git };
}
function ident(id: string, reading: GitIdentityReading | null, differs: boolean, stale = false, read = true): FolderIdentity {
  return { folder_id: id, path: `/p/${id}`, reading, differs_from_global: differs, stale, read };
}
function project(id: string, folders: LinkedFolder[]): Project {
  return { id, name: id, description: '', root_path: `/p/${id}`, asset_output_subdir: 'out', linked_folders: folders, core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };
}
const GLOBAL_COMMANDS = ["git config --global user.name '<your name>'", "git config --global user.email '<your email>'"];
function fakeClient(
  global: GitIdentityReading | null, byProject: Record<string, FolderIdentity[]>, mark: { readonly stale: boolean; readonly read: boolean } = { stale: false, read: true },
): GitDeliveryApiClient & { reads: number } {
  const answer = (pid?: string): Promise<IdentityOverview> => Promise.resolve({ global, ...mark, commands: GLOBAL_COMMANDS, folders: pid === undefined ? [] : byProject[pid] ?? [] });
  const client = {
    reads: 0,
    getIdentity: answer,
    readIdentity: (pid?: string): Promise<IdentityOverview> => { client.reads += 1; return answer(pid); },
  };
  return client;
}
const homeProps = { sessions: [], agents: [], onOpenSession: vi.fn(), onOpenProject: vi.fn(), onCreateProject: vi.fn(), onDeleteProject: vi.fn() };

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('commit identity', () => {
  it('Home header chip: name and email, source tooltip, copyable commands with Check again, or an amber missing warning that outlives a minute', async () => {
    // (global, stale, read, label, warn, tooltip): a known-missing identity read over a minute ago still warns.
    const cases: ReadonlyArray<[GitIdentityReading | null, boolean, boolean, string, boolean, string]> = [
      [ME, false, true, 'Ada · ada@example.com', false, 'global Git config (/home/ada/.gitconfig)'],
      [null, false, true, 'No Git identity', true, 'no name and email'],
      [null, true, true, 'No Git identity', true, 'no name and email'],
      [null, true, false, 'Not checked yet', false, 'Not read yet'],
    ];
    for (const [global, stale, read, label, warn, tip] of cases) {
      const client = fakeClient(global, {}, { stale, read });
      render(<HomeOverviewPage {...homeProps} projects={[]} identityClient={client} />);
      const chip = await screen.findByTestId('home-commit-identity-chip');
      expect(screen.getByTestId('home-commit-identity-label').textContent).toBe(label);
      expect(chip.className.includes('text-status-warning')).toBe(warn);
      fireEvent.mouseEnter(chip.parentElement ?? chip);
      expect(screen.getByRole('tooltip').textContent).toContain(tip);
      fireEvent.click(chip);
      expect(screen.queryByRole('tooltip')).toBeNull();
      expect(screen.getByTestId('home-commit-identity-commands').textContent).toContain("git config --global user.email '<your email>'");
      fireEvent.click(screen.getByTestId('home-commit-identity-check'));
      await waitFor(() => expect(client.reads).toBe(1));
      cleanup();
    }
  });

  it('Home project cards: up to two differing folders and an overflow line; nothing when all match', async () => {
    const byProject = {
      // c: known missing, read over a minute ago; f: never read.
      differs: [ident('c', null, true, true), ident('a', WORK, true, true), ident('b', WORK, true), ident('d', ME, false)],
      same: [ident('e', ME, false), ident('f', null, true, true, false)],
    };
    const client = fakeClient(ME, byProject);
    render(<HomeOverviewPage {...homeProps} projects={[project('differs', []), project('same', [])]} identityClient={client} />);
    const note = await screen.findByTestId('project-identity-differs');
    expect(client.reads).toBe(0);
    expect(note.querySelectorAll('li')).toHaveLength(3);
    expect(note.textContent).toContain('a commits as Ada W <ada@work.example>');
    expect(note.textContent).toContain('c commits as no one (no Git identity)');
    expect(screen.getByTestId('project-identity-more-differs').textContent).toBe('and 1 more');
    expect(note.querySelectorAll('[data-testid="identity-stale-mark"]')).toHaveLength(2);
    expect(screen.queryByTestId('project-identity-same')).toBeNull();
    expect(screen.getByTestId('home-commit-identity-chip').className).toContain('text-status-warning');
  });

  it('FoldersTab: a Commits column for every folder, read-only included, with a worded differing marker', async () => {
    const folders = [folder('f1', 'ReadWrite'), folder('f2', 'ReadOnly'), folder('f3', 'ReadOnly', false), folder('f4', 'ReadWrite'), folder('f5', 'ReadWrite')];
    const client = fakeClient(ME, { prj: [ident('f1', ME, false, true), ident('f2', WORK, true), ident('f4', null, true, true), ident('f5', null, true, true, false)] });
    render(<FoldersTab project={project('prj', folders)} onUpdateFolders={vi.fn()} identityClient={client} />);
    await waitFor(() => expect(screen.getByTestId('linked-folder-commits-f2').textContent).toContain('ada@work.example'));
    expect(client.reads).toBe(0);
    const expected: Record<string, string[]> = { f1: ['Ada', 'ada@example.com', 'global config', 'checked earlier'], f2: ['Ada W', 'local config', 'Differs from global'], f3: ['Not a Git folder'], f4: ['No Git identity'], f5: ['Not checked yet'] };
    for (const [id, words] of Object.entries(expected)) {
      for (const w of words) expect(screen.getByTestId(`linked-folder-commits-${id}`).textContent).toContain(w);
    }
    expect(screen.queryByTestId('linked-folder-commits-differs-f1')).toBeNull();
    fireEvent.click(screen.getByTestId('folders-identity-check'));
    await waitFor(() => expect(client.reads).toBe(1));
  });

  it('NewSessionModal shows merge identity, blocks only on a checked folder without identity, and shows 422 bodies', async () => {
    const flow: FlowGraph = {
      id: 'flw_code', name: 'Code', description: '', edges: [],
      nodes: [{ id: 'n', label: 'Dev', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } }],
      ui_meta: { is_template: false, turns: [{ id: 's0', order_index: 1, title: 'Build', description: '', skippable_when: null }] },
    };
    const preflight: SessionPreflightResponse = {
      report: { can_launch: true, skipped_step_ids: [], checks: [] },
      defaults: { title: '', brief: '', yolo_enabled: false, turns: [] },
      inputs: [],
      missing_git_identity: [{ folder_id: 'f9', path: '/p/f9', commands: ['git config user.name "<your name>"'] }],
    };
    vi.stubGlobal('fetch', (url: string): Promise<Response> => Promise.resolve(new Response(url.endsWith('/api/sessions/preflight') ? JSON.stringify(preflight) : '[]')));
    const client = fakeClient(ME, { prj: [ident('f1', WORK, true), ident('f9', null, true)] });
    render(
      <NewSessionModal isOpen projects={[project('prj', [folder('f1', 'ReadWrite'), folder('f9', 'ReadWrite')])]} defaultProjectId="prj" agents={[]} flows={[flow]}
        spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} identityClient={client}
        onClose={vi.fn()} onCreated={vi.fn()} />,
    );
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Go' } });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_code' } });
    const blocker = await screen.findByTestId('new-session-missing-git-identity');
    expect(blocker.textContent).toContain('git config user.name "<your name>"');
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('new-session-folder-identity-f1').textContent).toBe('Merges as Ada W <ada@work.example>');
    expect(client.reads).toBe(0);
    fireEvent.click(screen.getByTestId('new-session-folder-check-f9'));
    await waitFor(() => expect(screen.queryByTestId('new-session-missing-git-identity')).toBeNull());
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(false);

    const commands = ["git -C '/p/f9' config user.name '<your name>'", "git -C '/p/f9' config user.email '<your email>'"];
    const refused = new Spec002ApiError(422, 'A folder cannot commit with Git', [
      { field: 'folder_bindings.0.folder_id', code: 'missing_git_identity', message: "Git has no name and email to commit with in '/p/f9'. Set them, then start again." },
      { field: 'folder_bindings.1.folder_id', code: 'git_identity_unreadable', message: 'Git could not be read in /p/f8.' },
      { field: 'title', code: 'required', message: 'Title is required' },
    ], [{ folder_id: 'f9', path: '/p/f9', commands }]);
    expect(gitIdentityBlockers(refused)).toEqual([
      { message: 'Git has no name and email to commit with in /p/f9.', commands },
      { message: 'Git could not be read in /p/f8.', commands: [] },
    ]);
    expect(gitIdentityBlockers(new Error('offline'))).toEqual([]);

    // Over the wire: the 422 body carries the commands as data.
    const body = { status: 422, detail: 'A folder cannot commit with Git', fields: [refused.fields[0]], missing_git_identity: [{ folder_id: 'f9', path: '/p/f9', commands }] };
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(new Response(JSON.stringify(body), { status: 422 })));
    const err: unknown = await createSpec003ApiClient('http://127.0.0.1:4999').createSession({ title: 'Go', brief: '', yolo_enabled: false, turns: [] }).then((): null => null, (e: unknown): unknown => e);
    expect(gitIdentityBlockers(err)).toEqual([{ message: 'Git has no name and email to commit with in /p/f9.', commands }]);
  });

  it('SessionWorkspace notice: the store records identity changes from the one session stream', () => {
    let handlers: SessionEventHandlers | null = null;
    const session = makeSession({ id: 'ses_1' });
    const client = {
      ...createSpec003ApiClient('http://127.0.0.1:1'),
      getSession: vi.fn(async () => session),
      connectSessionEvents: (_id: string, h: SessionEventHandlers): (() => void) => { handlers = h; return (): void => {}; },
    };
    useSessionStore.setState({ client, sessions: [session] });
    const stop = useSessionStore.getState().watchSession('ses_1');
    render(<IdentityChangedNotice sessionId="ses_1" folders={[folder('f1', 'ReadWrite')]} />);
    expect(screen.queryByTestId('session-identity-changed-notice')).toBeNull();
    act(() => { handlers?.onEvent({ seq: 1, stream: 'session', type: 'git_identity_changed', identityChanged: { folderId: 'f1', source: 'local' } }); });
    expect(useSessionStore.getState().identityChanges).toEqual({ ses_1: { f1: 'local' } });
    expect(screen.getByTestId('session-identity-changed-notice').textContent).toContain("in f1 than when this session started; merges used the identity from the repository's own config");
    act(() => { setLocale('es'); });
    try {
      const cases: readonly (readonly [string, string])[] = [
        [screen.getByTestId('session-identity-changed-notice').textContent ?? '', 'en f1 que al empezar esta sesión; las fusiones usaron la identidad de la configuración propia del repositorio'],
      ];
      for (const [said, expected] of cases) expect(said).toContain(expected);
    } finally {
      act(() => { setLocale(null); });
    }
    stop();
    useSessionStore.getState().reset();
  });
});
