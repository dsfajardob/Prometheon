import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CardDiffResponse, ChangeSetEntry, ChangeSetRecord, LinkedFolder, OpenGate, Project, ReviewComment, Session, SessionTurn,
} from '@prometheon/contracts';
import { createSpec002ApiClient, createSpec003ApiClient, useProjectStore, useSessionStore } from '@prometheon/domain';
import { TurnView } from './TurnView';
import { DeliveryStatusBar } from './DeliveryStatusBar';

const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const sha = (c: string): string => c.repeat(40);
const REFUSED = 'The comment names a commit this step did not make in this round.';
const OPEN = 'This step still has 1 open review comment(s); confirm approval to continue anyway.';
const COMMENTS = '/api/sessions/ses_c/turns/trn_code/comments';

const TURN: SessionTurn = {
  id: 'trn_code', session_id: 'ses_c', order_index: 0, round: 2, title: 'Build', requires: '',
  output_spec: { requirement: 'Optional', expected_kind: 'Code', description: '' },
  human_gate: false, loop_label: null, status: 'WaitingForYou', started_at_utc_ms: null, ended_at_utc_ms: null,
  duration_ms: 0, tokens: { input_tokens: 0, output_tokens: 0 }, agents: [], outputs: [], conversation: [], activity: [],
};
const SESSION: Session = {
  id: 'ses_c', project_id: 'prj_1', flow_id: null, project_name: 'demo', title: 'Code', brief: '', status: 'NeedsYou',
  yolo_enabled: false, delivered_round: 0, current_round: 2, delivery_policy: 'Manual',
  commit_author_mode: 'KeepAgentName', active_turn_id: 'trn_code', linked_run_id: null, turns: [TURN],
  cards: [], timeline: [], assets: [], created_at_utc_ms: 1, updated_at_utc_ms: 2,
};
const FOLDER: LinkedFolder = { id: 'fld_app', path: '/w/app', label: 'App', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, description: '' };
const PROJECT: Project = {
  id: 'prj_1', name: 'demo', description: '', root_path: '/w', asset_output_subdir: 'assets', core_instruction: '',
  created_at_utc_ms: 1, updated_at_utc_ms: 1, linked_folders: [FOLDER],
};
const GATE: OpenGate = { gate_id: 'gate_1', session_id: 'ses_c', kind: 'approve_output', version: 1, prompt: 'Approve the build', turn_id: 'trn_code', card_id: null, opened_at_utc_ms: 1 };
const RECORD: ChangeSetRecord = {
  id: 'chs_1', session_id: 'ses_c', turn_id: 'trn_code', round: 2, attempt: 1, run_id: 'run_1', folder_id: 'fld_app',
  branch: 'prometheon/session-1a2b3c4d', base_sha: sha('a'), head_sha: sha('b'), review_base_sha: sha('a'), node_ids: ['coder'],
  commits: [], commit_count: 1, diff: 'stored', recorded_at_utc_ms: 1,
  summary: { files: [{ path: 'src/a.ts', status: 'modified', insertions: 1, deletions: 1 }], insertions: 1, deletions: 1 },
};
const DIFF: CardDiffResponse = {
  base_sha: sha('a'), head_sha: sha('b'), since_last_review: false, from_saved_artifact: true, summary: { files: [], insertions: 1, deletions: 1 },
  files: [{ path: 'src/a.ts', status: 'modified', insertions: 1, deletions: 1, is_binary: false, is_image: false, is_large_or_generated: false,
    patch_hash: 'h', viewed: false, hunks: [{ old_start: 30, old_lines: 2, new_start: 30, new_lines: 2, header: '@@ -30,2 +30,2 @@', lines: [
      { kind: 'context', text: 'line 30', old_line: 30, new_line: 30 },
      { kind: 'removed', text: 'old 31', old_line: 31 }, { kind: 'added', text: 'new 31', new_line: 31 },
    ] }] }],
};
// A comment moved to a later head keeps its first commit: it is shown all the same.
const comment = (id: string, over: Partial<ReviewComment> = {}): ReviewComment => ({
  id, session_id: 'ses_c', turn_id: 'trn_code', round: 2, folder_id: 'fld_app', commit_sha: sha('c'), path: 'src/a.ts', side: 'New',
  start_line: 31, end_line: 31, line_text: 'new 31', body: 'Check null', state: 'Open', anchor_status: 'Anchored', created_at_ms: 1, updated_at_ms: 1, ...over,
});

let listed: ChangeSetEntry[] = [];
let commentsListed: ReviewComment[] = [];
let openGates: OpenGate[] = [];
let folders: unknown[] = [];
let replies: { status: number; body: unknown }[] = [];
const calls: { method: string; url: string; body: unknown }[] = [];
const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  [listed, commentsListed, openGates, folders, replies] = [[], [], [], [], []];
  calls.length = 0;
  // Every line of the diff on screen at once, so a line can be commented.
  vi.stubGlobal('IntersectionObserver', undefined);
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit): Promise<Response> => {
    const method = init?.method ?? 'GET';
    if (method !== 'GET') {
      const at = new URL(url);
      calls.push({ method, url: at.pathname + at.search, body: typeof init?.body === 'string' ? JSON.parse(init.body) : null });
      const reply = replies.shift() ?? { status: 204, body: null };
      return reply.status === 204 ? new Response(null, { status: 204 }) : json(reply.body, reply.status);
    }
    if (url.endsWith('/api/attention')) {
      return json({ items: openGates.map((g) => ({ id: `att_${g.gate_id}`, kind: 'HumanReviewGate', session_id: 'ses_c', session_title: 'Code',
        project_name: 'demo', turn_id: g.turn_id, sentence: g.prompt, action_label: 'Approve', waiting_since_utc_ms: 1, gate: g })), notices: [], activity: [] });
    }
    if (url.includes('/change-sets?')) return json({ change_sets: listed });
    if (url.includes('/change-sets/')) return json(DIFF);
    if (url.includes('/comments?')) return json(commentsListed);
    if (url.endsWith('/delivery-status')) return json(folders);
    return json(SESSION);
  }));
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client: { ...createSpec003ApiClient('http://daemon'), connectSessionEvents: () => () => {} } });
  useProjectStore.setState({ projects: [PROJECT] });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
  useProjectStore.setState({ projects: [] });
});

const mount = (): ReturnType<typeof render> => render(
  <TurnView session={SESSION} agents={[]} flows={[]} selectedTurnId="trn_code" onSelectTurn={() => {}} onOpenView={() => {}} visibleViewIds={['turn']} onAddTurn={() => {}} />,
);
const forbiddenIn = (): string[] => [...document.body.querySelectorAll('[class]')].map((el) => el.getAttribute('class') ?? '').filter((c) => FORBIDDEN.test(c));
const button = (root: HTMLElement, name: string): HTMLElement => within(root).getByRole('button', { name });

describe('comments on a step\'s change, its send back and its delivery', () => {
  it('a line is commented, edited, resolved and deleted through the step\'s routes, and a refusal shows its sentence', async () => {
    listed = [{ record: RECORD }];
    commentsListed = [comment('cmt_open', { body: '<b>keep</b> it' })];
    mount();
    fireEvent.click(await screen.findByTestId('change-set-review-chs_1'));
    const dialog = await screen.findByTestId('change-set-diff');
    const open = await within(dialog).findByTestId('comment-thread-cmt_open');
    expect(open.textContent).toContain('<b>keep</b> it');
    expect(open.querySelector('b')).toBeNull();
    replies = [{ status: 200, body: comment('cmt_open', { state: 'Resolved' }) }];
    fireEvent.click(button(open, 'Resolve'));
    await waitFor(() => { expect(within(dialog).getByTestId('comment-state-cmt_open').textContent).toBe('Resolved'); });

    const gutter = dialog.querySelector<HTMLElement>('[data-diff-path="src/a.ts"][data-diff-new-line="30"] [data-diff-gutter]');
    if (gutter === null) throw new Error('no gutter on line 30');
    fireEvent.click(gutter);
    const box = await within(dialog).findByTestId('inline-comment-composer');
    fireEvent.change(within(box).getByRole('textbox'), { target: { value: 'Name it' } });
    replies = [{ status: 422, body: { status: 422, detail: REFUSED, fields: [{ field: 'commit_sha', code: 'commit_not_of_step', message: REFUSED }] } }];
    fireEvent.click(button(box, 'Comment'));
    expect((await within(box).findByTestId('inline-comment-error')).textContent).toBe(REFUSED);
    const made = comment('cmt_new', { state: 'Draft', start_line: 30, end_line: 30, line_text: 'line 30', commit_sha: sha('b'), body: 'Name it' });
    replies = [{ status: 201, body: made }];
    fireEvent.click(button(box, 'Comment'));
    const draft = await within(dialog).findByTestId('comment-thread-cmt_new');
    expect(forbiddenIn()).toEqual([]);

    replies = [{ status: 200, body: { ...made, body: 'Name it well' } }];
    fireEvent.click(button(draft, 'Edit'));
    const editor = within(draft).getByTestId('comment-editor-cmt_new');
    fireEvent.change(within(editor).getByRole('textbox'), { target: { value: 'Name it well' } });
    fireEvent.click(button(editor, 'Save'));
    await within(draft).findByText('Name it well');
    fireEvent.click(button(draft, 'Delete'));
    fireEvent.click(button(draft, 'Delete'));
    await waitFor(() => { expect(within(dialog).queryByTestId('comment-thread-cmt_new')).toBeNull(); });

    expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual([
      `PATCH ${COMMENTS}/cmt_open?round=2`, `POST ${COMMENTS}?round=2`, `POST ${COMMENTS}?round=2`,
      `PATCH ${COMMENTS}/cmt_new?round=2`, `DELETE ${COMMENTS}/cmt_new?round=2`,
    ]);
    expect(calls.map((c) => c.body).slice(0, 2)).toEqual([{ state: 'Resolved' }, {
      commit_sha: sha('b'), path: 'src/a.ts', side: 'New', start_line: 30, end_line: 30, line_text: 'line 30', body: 'Name it', folder_id: 'fld_app',
    }]);
    expect(calls[3]?.body).toEqual({ body: 'Name it well' });
  });

  it('Send back takes an empty note when the step has drafts and says how many go with it', async () => {
    openGates = [GATE];
    listed = [{ record: RECORD }];
    commentsListed = [comment('cmt_1', { state: 'Draft' }), comment('cmt_2', { state: 'Draft', start_line: 30, end_line: 30 }), comment('cmt_3')];
    mount();
    fireEvent.click(await screen.findByTestId('turn-gate-menu'));
    fireEvent.click(await screen.findByTestId('turn-gate-send-back'));
    expect((await screen.findByTestId('turn-gate-send-back-drafts')).textContent).toBe('2 draft comments go with it.');
    expect(forbiddenIn()).toEqual([]);
    replies = [{ status: 202, body: {} }];
    fireEvent.click(button(screen.getByTestId('turn-gate-banner'), 'Send back'));
    await waitFor(() => { expect(calls).toHaveLength(1); });
    expect(calls[0]).toEqual({ method: 'POST', url: '/api/sessions/ses_c/gates/gate_1/decide', body: { expected_version: 1, round: 2, decision: { decision: 'send_back', note: '' } } });
  });

  it('Approve with open comments shows the daemon\'s sentence and approves when confirmed', async () => {
    openGates = [GATE];
    mount();
    replies = [{ status: 409, body: { error: OPEN, reason: 'open_comments', current_version: 1 } }, { status: 202, body: {} }];
    fireEvent.click(await screen.findByTestId('turn-gate-go-on'));
    const ask = await screen.findByTestId('turn-gate-open-comments');
    expect(ask.textContent).toContain(OPEN);
    expect(forbiddenIn()).toEqual([]);
    fireEvent.click(within(ask).getByTestId('turn-gate-open-comments-accept'));
    await waitFor(() => { expect(calls).toHaveLength(2); });
    expect(calls.map((c) => c.body)).toEqual([
      { expected_version: 1, round: 2, decision: { decision: 'approve' } },
      { expected_version: 1, round: 2, decision: { decision: 'approve' }, confirm_open_comments: true },
    ]);
    expect(screen.queryByTestId('turn-gate-refused')).toBeNull();
  });

  const onlyChanges = (waiting: unknown): unknown[] => [{
    folder_id: 'fld_app', delivered: [], undelivered: [], undelivered_change_sets: ['chs_1'], waiting, unverified_by_integration: false,
  }];
  it.each([
    [{ wait: 'review', turn_id: 'trn_code' }, 'waits for your review'],
    [{ wait: 'you' }, 'waits for you to deliver'],
    [{ wait: 'final_turn' }, 'waits for the final turn'],
    [{ wait: 'round_integration' }, 'lands after the round\'s Integration'],
    [{ wait: 'due' }, 'due now'],
  ])('the delivery bar shows a folder whose only waiting work is a step\'s change (%j)', async (waiting, words) => {
    folders = onlyChanges(waiting);
    render(<DeliveryStatusBar session={SESSION} folders={[FOLDER]} />);
    const line = await screen.findByTestId('delivery-folder-fld_app');
    expect(line.textContent).toBe(`App0 delivered· 1 waiting: ${words}`);
    fireEvent.click(line);
    expect(screen.getByTestId('delivery-folder-details-fld_app').textContent).toBe('Waiting: 1 step change');
    expect(forbiddenIn()).toEqual([]);
  });

  it('the delivery bar counts a step\'s change that a delivery brought (FINDINGS #2)', async () => {
    // The bar shows while work waits; what a delivery already brought is counted on its line.
    folders = [{ folder_id: 'fld_app', delivered: [], undelivered: [], delivered_change_sets: ['chs_1'], undelivered_change_sets: ['chs_2'], waiting: { wait: 'you' }, unverified_by_integration: false }];
    render(<DeliveryStatusBar session={SESSION} folders={[FOLDER]} />);
    expect((await screen.findByTestId('delivery-folder-fld_app')).textContent).toBe('App1 delivered· 1 waiting: waits for you to deliver');
  });

  it('a folder with no check command is offered its README\'s test command, saved only by a click through the folder\'s route', async () => {
    folders = [{ folder_id: 'fld_app', delivered: [], undelivered: [], unverified_by_integration: false, check_offer: 'npm test' }];
    replies = [{ status: 200, body: { ...FOLDER, check_command: 'npm test' } }];
    render(<DeliveryStatusBar session={SESSION} folders={[FOLDER]} folderClient={createSpec002ApiClient('http://daemon')} />);
    const offer = await screen.findByTestId('delivery-check-offer-fld_app');
    expect(offer.textContent).toBe('README says tests run with this command. Use it as this folder’s check?Use itnpm test');
    // Drawn for the offer alone: no delivery line, and nothing saved or run before the click.
    expect(screen.queryByTestId('delivery-folder-fld_app')).toBeNull();
    expect(calls).toEqual([]);
    fireEvent.click(screen.getByTestId('delivery-check-offer-use-fld_app'));
    await waitFor(() => { expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual(['PUT /api/folders/fld_app']); });
    expect(calls[0]?.body).toMatchObject({ id: 'fld_app', path: '/w/app', label: 'App', check_command: 'npm test' });
    await waitFor(() => { expect(useProjectStore.getState().projects[0]?.linked_folders[0]?.check_command).toBe('npm test'); });
    expect(forbiddenIn()).toEqual([]);
  });

  it('an offered command is shown whole, wrapped and never cut, and goes once the folder has a check', async () => {
    const long = `npm test -- ${Array.from({ length: 20 }, (_, i) => `--case-${String(i)}`).join(' ')}; make verify`;
    folders = [{ folder_id: 'fld_app', delivered: [], undelivered: [], unverified_by_integration: false, check_offer: long }];
    const { rerender } = render(<DeliveryStatusBar session={SESSION} folders={[FOLDER]} />);
    const command = await screen.findByTestId('delivery-check-offer-command-fld_app');
    // The command is the whole text of its own element: nothing of it in the sentence, nothing cut.
    expect(command.tagName).toBe('CODE');
    expect(command.textContent).toBe(long);
    expect(command.className).toContain('whitespace-pre-wrap');
    expect(command.className).toContain('break-all');
    expect(command.className).not.toContain('truncate');
    expect(screen.getByTestId('delivery-check-offer-fld_app').querySelector('.truncate')).toBeNull();
    // A check command set on the folder elsewhere: the offer goes at once, and the bar is read again.
    const reads = (): number => vi.mocked(globalThis.fetch).mock.calls.filter(([url]) => typeof url === 'string' && url.endsWith('/delivery-status')).length;
    const before = reads();
    rerender(<DeliveryStatusBar session={SESSION} folders={[{ ...FOLDER, check_command: 'make test' }]} />);
    expect(screen.queryByTestId('delivery-check-offer-fld_app')).toBeNull();
    await waitFor(() => { expect(reads()).toBe(before + 1); });
    expect(calls).toEqual([]);
  });

  it('a step\'s change held by a conflict offers Try again, which delivers as for cards', async () => {
    folders = onlyChanges({ wait: 'conflict', files: ['src/a.ts'] });
    replies = [{ status: 200, body: { results: [] } }];
    render(<DeliveryStatusBar session={SESSION} folders={[FOLDER]} />);
    fireEvent.click(await screen.findByTestId('delivery-folder-fld_app'));
    fireEvent.click(screen.getByTestId('delivery-try-again-fld_app'));
    await waitFor(() => { expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual(['POST /api/sessions/ses_c/deliver']); });
  });
});
