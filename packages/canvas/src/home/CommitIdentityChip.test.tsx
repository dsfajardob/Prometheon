import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  FlowGraph, FolderIdentity, GitIdentityReading, IdentityOverview, LinkedFolder, Project, SessionPreflightResponse,
} from '@prometheon/contracts';
import { createSpec003ApiClient } from '@prometheon/domain';
import type { GitDeliveryApiClient, SessionEventHandlers, Spec003ApiClient } from '@prometheon/domain';
import { FoldersTab } from '../workspace/FoldersTab';
import { NewSessionModal } from '../session/NewSessionModal';
import { HomeOverviewPage } from './HomeOverviewPage';
import { IdentityChangedNotice } from './CommitIdentityChip';

const ME: GitIdentityReading = { identity: { name: 'Ada', email: 'ada@example.com' }, source: 'global', origin: '/home/ada/.gitconfig' };
const WORK: GitIdentityReading = { identity: { name: 'Ada W', email: 'ada@work.example' }, source: 'local', origin: '.git/config' };

function folder(id: string, access: LinkedFolder['access'], git = true): LinkedFolder {
  return { id, path: `/p/${id}`, label: id, is_primary_output: id === 'f1', access, is_writable_on_disk: true, description: '', is_git_repo: git };
}
function ident(id: string, reading: GitIdentityReading | null, differs: boolean, stale = false): FolderIdentity {
  return { folder_id: id, path: `/p/${id}`, reading, differs_from_global: differs, stale };
}
function project(id: string, folders: LinkedFolder[]): Project {
  return { id, name: id, description: '', root_path: `/p/${id}`, asset_output_subdir: 'out', linked_folders: folders, core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };
}
function fakeClient(global: GitIdentityReading | null, byProject: Record<string, FolderIdentity[]>): GitDeliveryApiClient & { reads: number } {
  const answer = (pid?: string): Promise<IdentityOverview> => Promise.resolve({ global, stale: false, folders: pid === undefined ? [] : byProject[pid] ?? [] });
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
  it('Home header chip: name and email, source tooltip, copyable commands with Check again, or an amber missing warning', async () => {
    const cases: ReadonlyArray<[GitIdentityReading | null, string, boolean]> = [[ME, 'Ada · ada@example.com', false], [null, 'No Git identity', true]];
    for (const [global, label, warn] of cases) {
      const client = fakeClient(global, {});
      render(<HomeOverviewPage {...homeProps} projects={[]} identityClient={client} />);
      const chip = await screen.findByTestId('home-commit-identity-chip');
      expect(screen.getByTestId('home-commit-identity-label').textContent).toBe(label);
      expect(chip.className.includes('text-status-warning')).toBe(warn);
      fireEvent.mouseEnter(chip.parentElement ?? chip);
      expect(screen.getByRole('tooltip').textContent).toContain(global === null ? 'no name and email' : 'global Git config (/home/ada/.gitconfig)');
      fireEvent.click(chip);
      expect(screen.getByTestId('home-commit-identity-commands').textContent).toContain('git config --global user.email "<your email>"');
      fireEvent.click(screen.getByTestId('home-commit-identity-check'));
      await waitFor(() => expect(client.reads).toBe(1));
      cleanup();
    }
  });

  it('Home project cards: up to two differing folders and an overflow line; nothing when all match', async () => {
    const byProject = {
      differs: [ident('a', WORK, true), ident('b', WORK, true), ident('c', null, true), ident('d', ME, false)],
      same: [ident('e', ME, false), ident('f', null, true, true)],
    };
    render(<HomeOverviewPage {...homeProps} projects={[project('differs', []), project('same', [])]} identityClient={fakeClient(ME, byProject)} />);
    const note = await screen.findByTestId('project-identity-differs');
    expect(note.querySelectorAll('li')).toHaveLength(3);
    expect(note.textContent).toContain('a commits as Ada W <ada@work.example>');
    expect(screen.getByTestId('project-identity-more-differs').textContent).toBe('and 1 more');
    expect(screen.queryByTestId('project-identity-same')).toBeNull();
    expect(screen.getByTestId('home-commit-identity-chip').className).toContain('text-status-warning');
  });

  it('FoldersTab: a Commits column for every folder, read-only included, with a worded differing marker', async () => {
    const folders = [folder('f1', 'ReadWrite'), folder('f2', 'ReadOnly'), folder('f3', 'ReadOnly', false)];
    const client = fakeClient(ME, { prj: [ident('f1', ME, false), ident('f2', WORK, true)] });
    render(<FoldersTab project={project('prj', folders)} onUpdateFolders={vi.fn()} identityClient={client} />);
    await waitFor(() => expect(screen.getByTestId('linked-folder-commits-f2').textContent).toContain('ada@work.example'));
    const expected: Record<string, string[]> = { f1: ['Ada', 'ada@example.com', 'global config'], f2: ['Ada W', 'local config', 'Differs from global'], f3: ['Not a Git folder'] };
    for (const [id, words] of Object.entries(expected)) {
      for (const w of words) expect(screen.getByTestId(`linked-folder-commits-${id}`).textContent).toContain(w);
    }
    expect(screen.queryByTestId('linked-folder-commits-differs-f1')).toBeNull();
    fireEvent.click(screen.getByTestId('folders-identity-check'));
    await waitFor(() => expect(client.reads).toBe(1));
  });

  it('NewSessionModal shows merge identity and blocks on missing identity; SessionWorkspace notices an identity change', async () => {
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
    render(
      <NewSessionModal isOpen projects={[project('prj', [folder('f1', 'ReadWrite'), folder('f9', 'ReadWrite')])]} defaultProjectId="prj" agents={[]} flows={[flow]}
        spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} identityClient={fakeClient(ME, { prj: [ident('f1', WORK, true), ident('f9', null, true)] })}
        onClose={vi.fn()} onCreated={vi.fn()} />,
    );
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Go' } });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_code' } });
    const blocker = await screen.findByTestId('new-session-missing-git-identity');
    expect(blocker.textContent).toContain('git config user.name "<your name>"');
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('new-session-folder-identity-f1').textContent).toBe('Merges as Ada W <ada@work.example>');
    cleanup();

    let handlers: SessionEventHandlers | null = null;
    const events: Pick<Spec003ApiClient, 'connectSessionEvents'> = { connectSessionEvents: (_id, h) => { handlers = h; return () => undefined; } };
    render(<IdentityChangedNotice client={events} sessionId="ses_1" folders={[folder('f1', 'ReadWrite')]} />);
    expect(screen.queryByTestId('session-identity-changed-notice')).toBeNull();
    act(() => { handlers?.onEvent({ seq: 1, stream: 'session', type: 'git_identity_changed', identityChanged: { folderId: 'f1', source: 'local' } }); });
    expect(screen.getByTestId('session-identity-changed-notice').textContent).toContain("in f1 than when this session started; merges used the identity from the repository's own config");
  });
});
