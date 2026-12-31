import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type { LinkedFolder, OpenGate, PreviewInstance, Project, StartPreviewRequest } from '@prometheon/contracts';
import {
  Spec002ApiError,
  createPreviewApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  parseLinkedFolder,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { FoldersTab } from '../workspace/FoldersTab';
import { linkedFolderToInput } from '../workspace/shared';
import { CardReviewPanel } from './CardReviewPanel';
import { PreviewControlsPanel } from './PreviewControlsPanel';
import type { PreviewCommentAttachment } from './PreviewControlsPanel';
import { TurnView } from './TurnView';

const DESIGN_TOKEN_RE = /(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/;
const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
const urlOf = (input: RequestInfo | URL): string =>
  typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;

function makeFolder(over: Partial<LinkedFolder> = {}): LinkedFolder {
  return {
    id: 'fld_web',
    path: '/repo/web',
    label: 'Web App',
    is_primary_output: true,
    access: 'ReadWrite',
    is_writable_on_disk: true,
    git_branch: 'main',
    description: 'Frontend app',
    is_git_repo: true,
    link_status: 'Ready',
    ...over,
  };
}

function makePreview(over: Partial<PreviewInstance> = {}): PreviewInstance {
  return {
    id: 'prv_01',
    folder_id: 'fld_web',
    session_id: 'ses_p',
    card_id: 'crd_1',
    worktree_key: 'card:ses_p:fld_web:crd_1',
    url: 'http://127.0.0.1:4173/',
    port: 4173,
    mode: 'command',
    started_at_utc_ms: 1_760_000_000_000,
    last_active_utc_ms: 1_760_000_000_000,
    status: 'running',
    exit_code: null,
    error: null,
    ...over,
  };
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  useSessionStore.getState().reset();
  useProjectStore.getState().reset();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
  useProjectStore.getState().reset();
});

describe('Preview settings, warning dialog, browser-launched controls, and CAS screenshot comments (PREVIEW-04)', () => {
  it('edits preview_command/preview_path in FoldersTab, preserves all 5 fields on round-trip, and accepts agent-proposed commands', async () => {
    const proposedFolder = makeFolder({
      preview_command: null,
      preview_path: '/app',
      proposed_preview_command: 'pnpm dev --port $PORT',
      preview_command_read_at_utc_ms: null,
      preview_first_start_warned_at_utc_ms: null,
    });
    const project: Project = {
      id: 'prj_p',
      name: 'Preview Studio',
      description: 'Test project',
      root_path: '/repo/web',
      asset_output_subdir: 'outputs',
      linked_folders: [proposedFolder],
      core_instruction: DEFAULT_CORE_INSTRUCTION,
      created_at_utc_ms: 1_760_000_000_000,
      updated_at_utc_ms: 1_760_000_000_000,
    };

    const parsedRoundTrip = parseLinkedFolder(
      {
        ...proposedFolder,
        preview_command: 'pnpm dev --port $PORT',
        preview_command_read_at_utc_ms: 1_760_000_010_000,
        preview_first_start_warned_at_utc_ms: 1_760_000_020_000,
      },
      'LinkedFolder',
    );
    expect(linkedFolderToInput(parsedRoundTrip)).toMatchObject({
      preview_command: 'pnpm dev --port $PORT',
      preview_path: '/app',
      proposed_preview_command: 'pnpm dev --port $PORT',
      preview_command_read_at_utc_ms: 1_760_000_010_000,
      preview_first_start_warned_at_utc_ms: 1_760_000_020_000,
    });

    const calls: string[] = [];
    vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = urlOf(input);
      calls.push(`${init?.method ?? 'GET'} ${url}`);
      if (url.endsWith('/api/folders/fld_web/preview/accept') && init?.method === 'POST') {
        return Promise.resolve(json({
          ...proposedFolder,
          preview_command: 'pnpm dev --port $PORT',
          proposed_preview_command: null,
          preview_command_read_at_utc_ms: 1_760_000_500_000,
        }));
      }
      if (url.endsWith('/api/folders/fld_web') && init?.method === 'PUT') {
        const body: unknown = JSON.parse(typeof init.body === 'string' ? init.body : '{}');
        return Promise.resolve(json({ ...proposedFolder, ...(typeof body === 'object' && body !== null ? body : {}) }));
      }
      return Promise.resolve(json({ detail: 'unexpected' }, 404));
    }));

    const apiClient = createSpec002ApiClient('http://daemon.test');
    render(<FoldersTab project={project} apiClient={apiClient} onUpdateFolders={vi.fn()} />);

    const proposedRow = screen.getByTestId('linked-folder-proposed-preview-fld_web');
    expect(proposedRow.textContent).toContain('pnpm dev --port $PORT');
    fireEvent.click(screen.getByTestId('accept-folder-preview-fld_web'));

    await waitFor(() => {
      expect(calls).toContain('POST http://daemon.test/api/folders/fld_web/preview/accept');
      expect(screen.queryByTestId('linked-folder-proposed-preview-fld_web')).toBeNull();
    });
    expect(screen.getByTestId('linked-folder-preview-cmd-fld_web').textContent).toContain('pnpm dev --port $PORT');

    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_web'));
    fireEvent.click(screen.getByTestId('edit-linked-folder-fld_web'));
    fireEvent.change(screen.getByTestId('dialog-folder-preview-command'), { target: { value: 'vite --port $PORT' } });
    fireEvent.change(screen.getByTestId('dialog-folder-preview-path'), { target: { value: '/dashboard' } });
    fireEvent.submit(screen.getByTestId('folder-editor-form'));

    await waitFor(() => {
      expect(screen.getByTestId('linked-folder-preview-cmd-fld_web').textContent).toContain('vite --port $PORT');
      expect(screen.getByTestId('linked-folder-preview-cmd-fld_web').textContent).toContain('/dashboard');
    });
  });

  it('shows the first-start host-permissions AlertDialog before starting, then starts directly once warned', async () => {
    const startRequests: StartPreviewRequest[] = [];
    const folder = makeFolder({
      preview_command: 'pnpm dev --port $PORT',
      preview_path: '/',
      preview_command_read_at_utc_ms: 1_760_000_001_000,
      preview_first_start_warned_at_utc_ms: null,
    });
    const previewClient = {
      startPreview: vi.fn(async (req: StartPreviewRequest): Promise<PreviewInstance> => {
        startRequests.push(req);
        return makePreview();
      }),
      openPreview: vi.fn(async (): Promise<PreviewInstance> => makePreview()),
      stopPreview: vi.fn(async (): Promise<PreviewInstance> => makePreview({ status: 'stopped' })),
      getPreviewLogs: vi.fn(async () => ({ preview: makePreview(), logs: 'ready on 4173\n' })),
    };

    render(<PreviewControlsPanel folders={[folder]} sessionId="ses_p" cardId="crd_1" client={previewClient} testIdPrefix="p" />);
    fireEvent.click(screen.getByTestId('p-start'));

    const dialog = await screen.findByTestId('p-first-start-dialog');
    expect(dialog.getAttribute('role')).toBe('alertdialog');
    expect(dialog.textContent).toContain('pnpm dev --port $PORT');
    expect(dialog.textContent).toContain('user permissions');
    expect(startRequests).toHaveLength(0);

    fireEvent.click(screen.getByTestId('p-first-start-confirm'));
    await waitFor(() => { expect(startRequests).toHaveLength(1); });
    expect(startRequests[0]).toEqual({
      folder_id: 'fld_web',
      session_id: 'ses_p',
      card_id: 'crd_1',
      acknowledge_first_start_warning: true,
      open_on_start: true,
    });
    await waitFor(() => { expect(screen.queryByTestId('p-first-start-dialog')).toBeNull(); });

    // Stop then start again: folder is already warned so no second dialog appears.
    fireEvent.click(screen.getByTestId('p-stop'));
    await waitFor(() => { expect(screen.getByTestId('p-status').textContent).toContain('Stopped'); });
    fireEvent.click(screen.getByTestId('p-start'));
    await waitFor(() => { expect(startRequests).toHaveLength(2); });
    expect(screen.queryByTestId('p-first-start-dialog')).toBeNull();
    expect(startRequests[1]?.acknowledge_first_start_warning).toBe(false);

    // Also verifies Spec002ApiError field codes are preserved by previewApiClient.
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(json({
      status: 409,
      detail: 'first-start warning required',
      fields: [{ field: 'preview_command', code: 'first_start_warning_required', message: 'ack required' }],
    }, 409))));
    await expect(createPreviewApiClient('http://daemon.test').startPreview({ folder_id: 'fld_web' })).rejects.toMatchObject({
      name: 'Spec002ApiError',
      status: 409,
      fields: [{ field: 'preview_command', code: 'first_start_warning_required', message: 'ack required' }],
    } satisfies Partial<Spec002ApiError>);
  });

  it('renders zero iframes across PreviewControlsPanel, CardReviewPanel, and TurnView, streams logs, and runs Open in browser / Stop', async () => {
    const folder = makeFolder({
      preview_command: 'pnpm dev --port $PORT',
      preview_path: '/',
      preview_command_read_at_utc_ms: 100,
      preview_first_start_warned_at_utc_ms: 200,
    });
    const card = makeCard({ id: 'crd_1', session_id: 'ses_p', code: 'C-1', column: 'HumanReview', folder_id: 'fld_web', branch_name: 'b/C-1' });
    const turn = makeTurn({ id: 'trn_int', session_id: 'ses_p', title: 'Integration', status: 'Running' });
    const session = makeSession({ id: 'ses_p', project_id: 'prj_p', turns: [turn], cards: [card] });
    const gate: OpenGate = { gate_id: 'gat_1', session_id: 'ses_p', kind: 'approve_card', version: 1, prompt: 'Review', turn_id: 'trn_int', card_id: 'crd_1', opened_at_utc_ms: 100 };

    const calls: string[] = [];
    let current = makePreview();
    vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = urlOf(input);
      calls.push(`${init?.method ?? 'GET'} ${url}`);
      if (url.endsWith('/api/previews/start')) return Promise.resolve(json(current, 201));
      if (url.endsWith('/api/previews/prv_01/logs')) return Promise.resolve(json({ preview: current, logs: 'PORT=4173 ready\n' }));
      if (url.endsWith('/api/previews/prv_01/open')) return Promise.resolve(json(current));
      if (url.endsWith('/api/previews/prv_01/stop')) {
        current = makePreview({ status: 'stopped', exit_code: 0 });
        return Promise.resolve(json(current));
      }
      if (url.includes('/diff')) return Promise.resolve(json({ base_sha: 'a', head_sha: 'b', since_last_review: false, from_saved_artifact: false, summary: { files: [], insertions: 0, deletions: 0 }, files: [] }));
      if (url.includes('/test-results')) return Promise.resolve(json({ runs: [] }));
      if (url.includes('/api/git/identity')) return Promise.resolve(json({ global: null, stale: false, folders: [] }));
      if (url.includes('/reviews') || url.includes('/advice') || url.includes('/comments') || url.endsWith('/api/attention')) return Promise.resolve(json([]));
      return Promise.resolve(json(session));
    }));

    const client = { ...createSpec003ApiClient('http://daemon.test'), connectSessionEvents: () => () => {} };
    useSessionStore.setState({ sessions: [session], gates: [gate], client });
    useProjectStore.setState({
      projects: [{ id: 'prj_p', name: 'P', description: '', root_path: '/repo/web', asset_output_subdir: 'out', linked_folders: [folder], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1 }],
    });

    const { container } = render(<CardReviewPanel session={session} card={card} folders={[folder]} client={client} expanded={false} />);
    expect(container.querySelectorAll('iframe')).toHaveLength(0);
    expect(calls.some((c) => c.includes('/api/previews'))).toBe(false);

    fireEvent.click(screen.getByTestId('card-preview-start'));
    await waitFor(() => {
      expect(screen.getByTestId('card-preview-logs').textContent).toContain('PORT=4173 ready');
    });
    expect(document.querySelectorAll('iframe')).toHaveLength(0);

    fireEvent.click(screen.getByTestId('card-preview-open'));
    await waitFor(() => { expect(calls).toContain('POST http://daemon.test/api/previews/prv_01/open'); });

    fireEvent.click(screen.getByTestId('card-preview-stop'));
    await waitFor(() => {
      expect(calls).toContain('POST http://daemon.test/api/previews/prv_01/stop');
      expect(screen.getByTestId('card-preview-status').textContent).toContain('Stopped');
    });

    cleanup();
    render(<TurnView session={session} agents={[]} flows={[]} selectedTurnId="trn_int" visibleViewIds={['turn']} onSelectTurn={() => {}} onOpenView={() => {}} onAddTurn={() => {}} />);
    expect(await screen.findByTestId('turn-preview-panel')).toBeTruthy();
    expect(document.querySelectorAll('iframe')).toHaveLength(0);
  });

  it('keeps Open disabled while the server starts, shows the address as a link once it answers, and says why a preview failed (R14)', async () => {
    const folder = makeFolder({ preview_command: 'pnpm dev --port $PORT', preview_command_read_at_utc_ms: 100, preview_first_start_warned_at_utc_ms: 200 });
    let current = makePreview({ status: 'starting' });
    const previewClient = {
      startPreview: vi.fn(async (): Promise<PreviewInstance> => current),
      openPreview: vi.fn(async (): Promise<PreviewInstance> => current),
      stopPreview: vi.fn(async (): Promise<PreviewInstance> => makePreview({ status: 'stopped' })),
      getPreviewLogs: vi.fn(async () => ({ preview: current, logs: 'compiling\n' })),
    };

    render(<PreviewControlsPanel folders={[folder]} client={previewClient} testIdPrefix="r" />);
    fireEvent.click(screen.getByTestId('r-start'));
    const open = await screen.findByTestId('r-open');
    expect(open.hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('r-waiting').textContent).toContain('port 4173');
    expect(screen.queryByTestId('r-url')).toBeNull();
    fireEvent.click(open);
    expect(previewClient.openPreview).not.toHaveBeenCalled();

    // The daemon's probe reached the port: the next poll reads `running`.
    current = makePreview({ status: 'running' });
    const link = await screen.findByTestId('r-url', {}, { timeout: 3000 });
    expect(link.tagName).toBe('A');
    expect(link.getAttribute('href')).toBe('http://127.0.0.1:4173/');
    expect(link.textContent).toBe('http://127.0.0.1:4173/');
    expect(screen.getByTestId('r-open').hasAttribute('disabled')).toBe(false);
    expect(screen.queryByTestId('r-waiting')).toBeNull();
    fireEvent.click(link);
    await waitFor(() => { expect(previewClient.openPreview).toHaveBeenCalledTimes(1); });
    cleanup();

    // A server that never answered: the reason, its last lines and the next step, in words.
    current = makePreview({ status: 'starting' });
    const failing = {
      ...previewClient,
      getPreviewLogs: vi.fn(async () => ({
        preview: current,
        logs: 'booting\nline 2\nline 3\nline 4\nline 5\nline 6\nError: listen EADDRINUSE\n',
      })),
    };
    render(<PreviewControlsPanel folders={[folder]} client={failing} testIdPrefix="f" />);
    fireEvent.click(screen.getByTestId('f-start'));
    await screen.findByTestId('f-waiting');
    current = makePreview({ status: 'failed', error: 'It did not answer on port 4173 within 30 seconds, so the browser was not opened.' });
    const failure = await screen.findByTestId('f-failure', {}, { timeout: 3000 });
    expect(failure.getAttribute('role')).toBe('alert');
    expect(failure.textContent).toContain('did not answer on port 4173 within 30 seconds');
    expect(failure.textContent).toContain('start the preview again');
    const lines = screen.getByTestId('f-failure-lines').textContent ?? '';
    expect(lines.split('\n')).toEqual(['line 2', 'line 3', 'line 4', 'line 5', 'line 6', 'Error: listen EADDRINUSE']);
    expect(screen.getByTestId('f-status').textContent).toContain('Failed');
    expect(screen.queryByTestId('f-open')).toBeNull();
    expect(screen.queryByTestId('f-logs')).toBeNull();
    expect(screen.getByTestId('f-start').hasAttribute('disabled')).toBe(false);
  });

  it('attaches a CAS-hashed screenshot chip on image paste and submits the comment with attachment metadata', async () => {
    const folder = makeFolder({ preview_command: 'pnpm dev --port $PORT', preview_command_read_at_utc_ms: 100, preview_first_start_warned_at_utc_ms: 200 });
    const submitted: { readonly body: string; readonly attachments: readonly PreviewCommentAttachment[] }[] = [];
    const uploadAttachment = vi.fn(async (_file: File): Promise<string> => 'b3deadbeef0123456789abcdef0123456789abcdef0123456789abcdef012345');

    render(
      <PreviewControlsPanel
        folders={[folder]}
        client={{ startPreview: vi.fn() }}
        testIdPrefix="paste"
        uploadAttachment={uploadAttachment}
        onSubmitComment={(body, attachments) => { submitted.push({ body, attachments }); }}
      />,
    );

    // The hint speaks of a picture, never of the store's address scheme (calm, FIX-016-C).
    expect(screen.getByText('Paste a picture to attach it.')).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/\bCAS\b/);
    const png = new File([new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10])], 'layout-bug.png', { type: 'image/png' });
    const input = screen.getByTestId('paste-comment-input');
    fireEvent.change(input, { target: { value: 'Header overlaps button at 1440px.' } });
    fireEvent.paste(input, {
      clipboardData: {
        items: [{ kind: 'file', type: 'image/png', getAsFile: () => png }],
        files: [png],
      },
    });

    const chip = await screen.findByTestId('paste-attachment-chip');
    expect(uploadAttachment).toHaveBeenCalledWith(png);
    expect(chip.textContent).toContain('layout-bug.png');
    expect(chip.getAttribute('data-asset-url')).toBe('/api/assets/b3deadbeef0123456789abcdef0123456789abcdef0123456789abcdef012345');

    fireEvent.click(screen.getByTestId('paste-comment-submit'));
    await waitFor(() => { expect(submitted).toHaveLength(1); });
    expect(submitted[0]?.body).toContain('Header overlaps button at 1440px.');
    expect(submitted[0]?.body).toContain('[screenshot: layout-bug.png (/api/assets/b3deadbeef0123456789abcdef0123456789abcdef0123456789abcdef012345)]');
    expect(submitted[0]?.attachments).toHaveLength(1);
    expect(screen.queryByTestId('paste-attachment-chip')).toBeNull();
  });

  it('has zero DESIGN.md token violations across FoldersTab, PreviewControlsPanel, AlertDialog, CardReviewPanel, and TurnView', async () => {
    const folder = makeFolder({
      preview_command: 'pnpm dev --port $PORT',
      preview_path: '/',
      proposed_preview_command: 'vite --port $PORT',
      preview_command_read_at_utc_ms: null,
      preview_first_start_warned_at_utc_ms: null,
    });
    const project: Project = {
      id: 'prj_tok',
      name: 'Tokens',
      description: '',
      root_path: '/repo/web',
      asset_output_subdir: 'out',
      linked_folders: [folder],
      core_instruction: DEFAULT_CORE_INSTRUCTION,
      created_at_utc_ms: 1,
      updated_at_utc_ms: 1,
    };

    const assertZeroViolations = (): void => {
      const attrs = Array.from(document.querySelectorAll('[class], [style]')).flatMap((el) => [
        ...(el.getAttribute('class') ?? '').split(/\s+/),
        el.getAttribute('style') ?? '',
      ]);
      expect(attrs.filter((tok) => DESIGN_TOKEN_RE.test(tok))).toEqual([]);
    };

    render(<FoldersTab project={project} onUpdateFolders={vi.fn()} />);
    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_web'));
    fireEvent.click(screen.getByTestId('edit-linked-folder-fld_web'));
    assertZeroViolations();
    cleanup();

    const readyFolder = makeFolder({ preview_command: 'pnpm dev --port $PORT', preview_command_read_at_utc_ms: 100, preview_first_start_warned_at_utc_ms: null });
    render(<PreviewControlsPanel folders={[readyFolder]} client={{ startPreview: vi.fn() }} testIdPrefix="tok" />);
    fireEvent.click(screen.getByTestId('tok-start'));
    await screen.findByTestId('tok-first-start-dialog');
    assertZeroViolations();
    cleanup();

    const card = makeCard({ id: 'crd_1', session_id: 'ses_tok', code: 'C-1', column: 'HumanReview', folder_id: 'fld_web' });
    const turn = makeTurn({ id: 'trn_tok', session_id: 'ses_tok', title: 'Review', status: 'Running' });
    const session = makeSession({ id: 'ses_tok', project_id: 'prj_tok', turns: [turn], cards: [card] });
    const previewClient = {
      listPreviews: vi.fn(async () => []),
      startPreview: vi.fn(async () => makePreview()),
      openPreview: vi.fn(async () => makePreview()),
      stopPreview: vi.fn(async () => makePreview({ status: 'stopped' })),
      getPreviewLogs: vi.fn(async () => ({ preview: makePreview(), logs: 'ready' })),
      acceptFolderPreview: vi.fn(async () => readyFolder),
    };
    useProjectStore.setState({ projects: [{ ...project, linked_folders: [readyFolder] }] });
    useSessionStore.setState({ sessions: [session], gates: [], client: { ...createSpec003ApiClient('http://daemon.test'), ...previewClient, listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })), getCardDiff: vi.fn(async () => ({ base_sha: 'a', head_sha: 'b', since_last_review: false, from_saved_artifact: false, summary: { files: [], insertions: 0, deletions: 0 }, files: [] })), getCardReviews: vi.fn(async () => []), getCardAdvice: vi.fn(async () => []), getCardTestResults: vi.fn(async () => ({ runs: [] })), getSessionTestResults: vi.fn(async () => ({ runs: [] })), listCardComments: vi.fn(async () => []) } });

    render(<CardReviewPanel session={session} card={card} folders={[readyFolder]} client={useSessionStore.getState().client} previewClient={previewClient} expanded={false} />);
    await waitFor(() => { expect(screen.getByTestId('card-preview-panel')).toBeTruthy(); });
    assertZeroViolations();
    cleanup();

    render(<TurnView session={session} agents={[]} flows={[]} selectedTurnId="trn_tok" visibleViewIds={['turn']} onSelectTurn={() => {}} onOpenView={() => {}} onAddTurn={() => {}} />);
    await waitFor(() => { expect(screen.getByTestId('turn-preview-panel')).toBeTruthy(); });
    assertZeroViolations();
  });
});
