import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CardAdvice, CardReviewEntry, IdentityOverview, LinkedFolder, OpenGate, ReviewComment, Session, SessionCard, SessionViewTab } from '@prometheon/contracts';
import { KEYBOARD_PREFS_STORAGE_KEY, createSpec003ApiClient, useConnectionStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { CardReviewPanel } from './CardReviewPanel';
import { SessionWorkspace } from './SessionWorkspace';
import { TurnView } from './TurnView';
import { formatDateTimeStamp } from './sessionFormatters';

const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
const urlOf = (input: RequestInfo | URL): string => (typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);

const FOLDER: LinkedFolder = {
  id: 'fld_api', path: '/repo/api', label: 'API', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, description: '', is_git_repo: true, link_status: 'Ready',
};

const DIFF = {
  base_sha: 'base1', head_sha: 'head1', since_last_review: false, from_saved_artifact: false,
  summary: { files: [{ path: 'src/a.ts', status: 'modified', insertions: 1, deletions: 0 }], insertions: 1, deletions: 0 },
  files: [{
    path: 'src/a.ts', old_path: null, status: 'modified', insertions: 1, deletions: 0, is_binary: false, is_image: false, is_large_or_generated: false, patch_hash: 'h1', viewed: false,
    hunks: [{ old_start: 1, old_lines: 0, new_start: 1, new_lines: 1, header: '@@ -1,0 +1,1 @@', lines: [{ kind: 'added', text: 'ok', old_line: null, new_line: 1 }] }],
  }],
};

const makeGate = (over: Partial<OpenGate> = {}): OpenGate => ({
  gate_id: 'gat_1', session_id: 'ses_r', kind: 'approve_card', version: 2, prompt: 'Review C-1',
  turn_id: 'trn_rev', card_id: 'crd_1', opened_at_utc_ms: 1_760_000_000_000, ...over,
});

const identityOverview = (name: string | null): IdentityOverview => ({
  global: null, stale: false, read: true, commands: [],
  folders: [{
    folder_id: 'fld_api', path: '/repo/api', differs_from_global: true, stale: false, read: true,
    reading: name === null ? null : { identity: { name, email: 'ada@example.com' }, source: 'local', origin: null },
  }],
});

function makeFixture(cards: readonly SessionCard[]): Session {
  return makeSession({
    id: 'ses_r', project_id: 'prj_r', project_name: 'demo', status: 'NeedsYou',
    folder_bindings: [{ folder_id: 'fld_api', target_branch: 'main', session_branch: null }],
    turns: [makeTurn({ id: 'trn_rev', session_id: 'ses_r', title: 'Review', status: 'WaitingForYou' })],
    cards: [...cards],
  });
}

interface StubState {
  gates: OpenGate[];
  reviews: CardReviewEntry[];
  advice: CardAdvice[];
  adviceFetches: number;
  comments: ReviewComment[];
  identity: IdentityOverview;
  decideReply: { status: number; body: unknown };
  session: Session;
  decides: { url: string; body: unknown }[];
}

function installStub(init: Partial<StubState>): StubState {
  const state: StubState = {
    gates: [], reviews: [], advice: [], adviceFetches: 0, comments: [], identity: identityOverview('Ada Lovelace'),
    decideReply: { status: 202, body: {} }, session: makeFixture([]), decides: [], ...init,
  };
  vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL, req?: RequestInit): Promise<Response> => {
    const url = urlOf(input);
    if (url.includes('/api/git/identity')) return Promise.resolve(json(state.identity));
    if (url.includes('/reviews')) return Promise.resolve(json(state.reviews));
    if (url.includes('/advice')) {
      state.adviceFetches += 1;
      return Promise.resolve(json(state.advice));
    }
    if (url.includes('/comments') && (req?.method === undefined || req.method === 'GET')) return Promise.resolve(json(state.comments));
    if (url.includes('/diff')) return Promise.resolve(json(DIFF));
    if (url.endsWith('/api/attention')) {
      return Promise.resolve(json({ items: state.gates.map((g) => ({
        id: `att_gate_${g.gate_id}`, kind: 'HumanReviewGate', session_id: g.session_id, session_title: state.session.title,
        project_name: 'demo', turn_id: g.turn_id, card_id: g.card_id, card_code: state.session.cards.find((c) => c.id === g.card_id)?.code,
        sentence: g.prompt, action_label: 'Review', waiting_since_utc_ms: 1, gate: g,
      })), notices: [], activity: [] }));
    }
    if (url.includes('/decide') && req?.method === 'POST') {
      state.decides.push({ url, body: JSON.parse(typeof req.body === 'string' ? req.body : 'null') });
      return Promise.resolve(json(state.decideReply.body, state.decideReply.status));
    }
    return Promise.resolve(json(state.session));
  }));
  const client = { ...createSpec003ApiClient('http://daemon'), connectSessionEvents: () => () => {} };
  useSessionStore.setState({ sessions: [state.session], gates: [...state.gates], client });
  return state;
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  localStorage.clear();
  useSessionStore.getState().reset();
  useProjectStore.setState({ projects: [{ id: 'prj_r', name: 'demo', description: '', root_path: '/repo/api', asset_output_subdir: 'a', linked_folders: [FOLDER], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1 }] });
});

afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useProjectStore.getState().reset(); });

describe('Card review panel, history, keyboard queue, and Needs you entry', () => {
  it('merges with the folder identity name (never email), drops buttons on success, and falls back when identity is absent', async () => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', column: 'HumanReview', folder_id: 'fld_api', branch_name: 'b/C-1' });
    const session = makeFixture([card]);
    const stub = installStub({ session, gates: [makeGate({ version: 3 })] });
    useSessionStore.getState().openCardDiff('ses_r', 'crd_1');
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);

    const mergeBtn = await screen.findByTestId('card-review-merge');
    await waitFor(() => { expect(mergeBtn.textContent).toBe('Merge as Ada Lovelace'); });
    // Offline, the merge is off behind the guard (fix check 16).
    act(() => { useConnectionStore.setState({ reach: 'offline' }); });
    expect(screen.getByTestId('card-review-merge').hasAttribute('disabled')).toBe(true);
    act(() => { useConnectionStore.setState({ reach: 'online' }); });
    expect(document.body.textContent).not.toContain('ada@example.com');
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);

    stub.gates = [];
    fireEvent.click(screen.getByTestId('card-review-merge'));
    await waitFor(() => { expect(stub.decides).toHaveLength(1); });
    expect(stub.decides[0]).toEqual({ url: 'http://daemon/api/sessions/ses_r/gates/gat_1/decide', body: { expected_version: 3, round: 1, decision: { decision: 'approve' } } });
    await waitFor(() => { expect(screen.queryByTestId('card-review-merge')).toBeNull(); });
    expect(useSessionStore.getState().cardDiff?.cardId).toBe('crd_1');

    cleanup();
    installStub({ session, gates: [makeGate()], identity: identityOverview(null) });
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);
    expect((await screen.findByTestId('card-review-no-identity')).textContent).toContain('Git identity');
    expect(screen.getByTestId('card-review-merge').textContent).toBe('Merge');
  });

  it('requires a non-blank comment for Send back, sends it, and on 409 shows the daemon sentence while keeping buttons', async () => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', column: 'HumanReview', folder_id: 'fld_api', branch_name: 'b/C-1' });
    const session = makeFixture([card]);
    const stub = installStub({
      session, gates: [makeGate({ version: 2 })],
      decideReply: { status: 409, body: { error: 'The gate changed since you saw it', reason: 'stale', current_version: 3 } },
    });
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);

    fireEvent.click(await screen.findByTestId('card-review-send-back'));
    const submit = screen.getByTestId<HTMLButtonElement>('card-review-send-back-submit');
    expect(submit.disabled).toBe(true);
    fireEvent.change(screen.getByTestId('card-review-send-back-note'), { target: { value: '   ' } });
    expect(submit.disabled).toBe(true);
    fireEvent.change(screen.getByTestId('card-review-send-back-note'), { target: { value: 'Add null check' } });
    expect(submit.disabled).toBe(false);

    stub.gates = [makeGate({ version: 3 })];
    fireEvent.click(submit);
    expect((await screen.findByTestId('card-review-refusal')).textContent).toBe('The gate changed since you saw it');
    expect(screen.getByTestId('card-review-merge')).toBeTruthy();
    expect(stub.decides[0]?.body).toEqual({ expected_version: 2, round: 1, decision: { decision: 'send_back', note: 'Add null check' } });

    stub.decideReply = { status: 202, body: {} };
    stub.gates = [];
    fireEvent.click(screen.getByTestId('card-review-send-back-submit'));
    await waitFor(() => { expect(stub.decides).toHaveLength(2); });
    expect(stub.decides[1]?.body).toEqual({ expected_version: 3, round: 1, decision: { decision: 'send_back', note: 'Add null check' } });
    await waitFor(() => { expect(screen.queryByTestId('card-review-merge')).toBeNull(); });
  });

  it.each<[string, Partial<SessionCard>, string, string]>([
    ['QA not passed flag', { qa_not_passed_flag: true }, 'card-review-notice-qa', 'QA not passed'],
    ['QA passed false', { qa_passed: false }, 'card-review-notice-qa', 'QA not passed'],
    ['conflict retry used', { conflict_retry_used: true }, 'card-review-notice-conflict', 'A refused merge was already sent back once'],
    ['Blocked with move comment', { column: 'Blocked' }, 'card-review-notice-blocked', 'Blocked: Conflicting migration'],
  ])('shows quiet notice for %s', async (_name, patch, testId, expected) => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', column: 'HumanReview', branch_name: 'b/C-1', ...patch });
    const session = makeFixture([card]);
    installStub({ session, gates: [makeGate()] });
    if (patch.column === 'Blocked') {
      useSessionStore.setState({ cardMoves: { ses_r: { crd_1: { cardId: 'crd_1', from: 'HumanReview', to: 'Blocked', reason: 'merge_blocked', comment: 'Conflicting migration', atUtcMs: 1 } } } });
    }
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);
    expect((await screen.findByTestId(testId)).textContent).toBe(expected);
  });

  it.each([
    ['HumanReview without open gate', { column: 'HumanReview' as const }, 'Waiting for the review step to finish.'],
    ['InProgress after conflict retry', { column: 'InProgress' as const, conflict_retry_used: true }, 'Being reworked after a refused merge.'],
    ['Done without open gate', { column: 'Done' as const }, null],
  ])('shows waiting sentence instead of buttons for %s', async (_name, patch, expected) => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', branch_name: 'b/C-1', ...patch });
    const session = makeFixture([card]);
    installStub({ session, gates: [] });
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);
    await screen.findByLabelText('Viewed src/a.ts');
    expect(screen.queryByTestId('card-review-merge')).toBeNull();
    expect(screen.queryByTestId('card-review-send-back')).toBeNull();
    expect(screen.queryByTestId('card-review-waiting')?.textContent ?? null).toBe(expected);
  });

  it('shows review history oldest first, folds past three entries, and validates client responses', async () => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', column: 'HumanReview', branch_name: 'b/C-1' });
    const session = makeFixture([card]);
    const t1 = 1_760_000_000_000;
    const makeEntry = (i: number, decision: CardReviewEntry['decision'], by: CardReviewEntry['by']): CardReviewEntry => ({
      gate_id: `g${String(i)}`, round: i, decision, by, decided_at_utc_ms: t1 + i * 60_000,
    });
    const four = [
      makeEntry(1, { decision: 'send_back', note: 'Fix edge case' }, { kind: 'user' }),
      makeEntry(2, { decision: 'send_back', note: 'Missing test' }, { kind: 'agent', agent_id: 'reviewer' }),
      makeEntry(3, { decision: 'approve' }, { kind: 'system' }),
      makeEntry(4, { decision: 'approve' }, { kind: 'user' }),
    ];
    installStub({ session, reviews: four });
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);
    const toggle = await screen.findByTestId('card-review-history-toggle');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(screen.queryAllByTestId('card-review-history-entry')).toHaveLength(0);
    fireEvent.click(toggle);
    const rows = screen.getAllByTestId('card-review-history-entry').map((el) => el.textContent ?? '');
    expect(rows).toHaveLength(4);
    expect(rows[0]).toContain('R1');
    expect(rows[0]).toContain('Sent back: Fix edge case');
    expect(rows[0]).toContain('You');
    expect(rows[0]).toContain(formatDateTimeStamp(t1 + 60_000));
    expect(rows[2]).toContain('Approved');
    expect(rows[2]).toContain('System');

    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(json([{ gate_id: 42 }]))));
    await expect(createSpec003ApiClient('http://daemon').getCardReviews?.('ses_r', 'crd_1')).rejects.toThrow('CardReviewEntry[0].gate_id');
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(json({ global: null, stale: 'no', folders: [] }))));
    await expect(createSpec003ApiClient('http://daemon').getGitIdentity?.('prj_r')).rejects.toThrow('IdentityOverview.stale');
  });

  it('TurnView keyboard queue navigates open card gates, guards inputs/dialogs; Board offers Review only; Needs you opens the review drawer', async () => {
    const c1 = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', title: 'Auth', column: 'HumanReview', folder_id: 'fld_api', branch_name: 'b/C-1' });
    const c2 = makeCard({ id: 'crd_2', session_id: 'ses_r', code: 'C-2', title: 'Billing', column: 'HumanReview', folder_id: 'fld_api', branch_name: 'b/C-2' });
    const session = makeFixture([c1, c2]);
    const gates = [makeGate({ gate_id: 'g1', card_id: 'crd_1' }), makeGate({ gate_id: 'g2', card_id: 'crd_2' })];
    installStub({ session, gates });

    render(<TurnView session={session} agents={[]} flows={[]} selectedTurnId="trn_rev" onSelectTurn={() => {}} onOpenView={() => {}} visibleViewIds={['turn', 'board']} onAddTurn={() => {}} />);
    expect((await screen.findByTestId('turn-review-queue')).textContent).toContain('Waiting for your review (2)');
    expect(screen.getByTestId('turn-review-queue-item-C-1').getAttribute('data-selected')).toBe('true');

    fireEvent.keyDown(window, { key: 'j' });
    expect(screen.getByTestId('turn-review-queue-item-C-2').getAttribute('data-selected')).toBe('true');
    // Settings > Keyboard turned single keys off: K stays quiet, the arrow still moves (ACCESS-02).
    localStorage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: false }));
    fireEvent.keyDown(window, { key: 'k' });
    expect(screen.getByTestId('turn-review-queue-item-C-2').getAttribute('data-selected')).toBe('true');
    localStorage.removeItem(KEYBOARD_PREFS_STORAGE_KEY);
    fireEvent.keyDown(window, { key: 'ArrowUp' });
    expect(screen.getByTestId('turn-review-queue-item-C-1').getAttribute('data-selected')).toBe('true');
    fireEvent.keyDown(window, { key: 'ArrowDown' });
    // Editable element and open dialog guard the keys.
    fireEvent.keyDown(screen.getByLabelText('Message to this turn'), { key: 'k' });
    expect(screen.getByTestId('turn-review-queue-item-C-2').getAttribute('data-selected')).toBe('true');
    const dlg = document.createElement('div');
    dlg.setAttribute('role', 'dialog');
    document.body.append(dlg);
    fireEvent.keyDown(window, { key: 'Enter' });
    expect(useSessionStore.getState().cardDiff).toBeNull();
    dlg.remove();
    // Enter on another focused control is that control's own key.
    fireEvent.keyDown(screen.getByTestId('turn-review-queue-item-C-1'), { key: 'Enter' });
    expect(useSessionStore.getState().cardDiff).toBeNull();
    fireEvent.keyDown(window, { key: 'Enter' });
    expect(useSessionStore.getState().cardDiff).toEqual({ sessionId: 'ses_r', cardId: 'crd_2', expanded: false });

    cleanup();
    useSessionStore.getState().closeCardDiff();
    function NavHarness(): ReactElement {
      const [opened, setOpened] = useState<{ readonly tab: SessionViewTab } | null>(null);
      if (opened !== null) {
        return <SessionWorkspace session={session} activeTab={opened.tab} agents={[]} onChangeTab={(tab) => { setOpened({ tab }); }} onBackToHome={() => { setOpened(null); }} />;
      }
      return <HomeOverviewPage sessions={[session]} agents={[]} projects={[]} onOpenSession={(_id, tab) => { setOpened({ tab: tab ?? 'board' }); }} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />;
    }
    render(<NavHarness />);
    fireEvent.click(await screen.findByTestId('attention-open-session-att_gate_g1'));
    expect(await screen.findByTestId('card-diff-drawer')).toBeTruthy();
    expect(await screen.findByTestId('card-review-merge')).toBeTruthy();
    expect(await screen.findByTestId('board-review-C-1')).toBeTruthy();
    expect(screen.queryByTestId('board-approve-C-1')).toBeNull();
  });

  const makeComment = (over: Partial<ReviewComment> = {}): ReviewComment => ({
    id: 'cmt_1', session_id: 'ses_r', card_id: 'crd_1', folder_id: 'fld_api', commit_sha: 'head1',
    path: 'src/a.ts', side: 'New', start_line: 1, end_line: 1, line_text: 'ok',
    body: 'Fix edge case', state: 'Draft', anchor_status: 'Anchored', created_at_ms: 1, updated_at_ms: 1, ...over,
  });

  it('enables Send back with no note when drafts exist, names the draft count, and strictly parses comments', async () => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', column: 'HumanReview', folder_id: 'fld_api', branch_name: 'b/C-1' });
    const session = makeFixture([card]);
    const stub = installStub({
      session, gates: [makeGate({ version: 2 })],
      comments: [makeComment({ id: 'c1', state: 'Draft' }), makeComment({ id: 'c2', state: 'Draft' })],
    });
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);

    const sendBackBtn = await screen.findByTestId('card-review-send-back');
    await waitFor(() => { expect(sendBackBtn.textContent).toContain('2 drafts'); });
    fireEvent.click(sendBackBtn);
    expect(screen.getByTestId('card-review-draft-count').textContent).toContain('2 draft comments');
    const submit = screen.getByTestId<HTMLButtonElement>('card-review-send-back-submit');
    expect(submit.disabled).toBe(false);

    stub.gates = [];
    fireEvent.click(submit);
    await waitFor(() => { expect(stub.decides).toHaveLength(1); });
    expect(stub.decides[0]?.body).toEqual({ expected_version: 2, round: 1, decision: { decision: 'send_back', note: '' } });

    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(json([{ ...makeComment(), side: 'Sideways' }]))));
    await expect(createSpec003ApiClient('http://daemon').listCardComments?.('ses_r', 'crd_1')).rejects.toThrow('ReviewComment[0].side');
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(json({ ...makeComment(), state: 'Unknown' }))));
    await expect(createSpec003ApiClient('http://daemon').updateCardComment?.('ses_r', 'crd_1', 'c1', { state: 'Resolved' })).rejects.toThrow('ReviewComment.state');
  });

  it('opens one AlertDialog when approval is refused for open comments and retries with confirm_open_comments', async () => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', column: 'HumanReview', folder_id: 'fld_api', branch_name: 'b/C-1' });
    const session = makeFixture([card]);
    const stub = installStub({
      session, gates: [makeGate({ version: 2 })],
      comments: [makeComment({ id: 'c1', state: 'Open' }), makeComment({ id: 'c2', state: 'Open' })],
      decideReply: { status: 409, body: { error: 'This card still has 2 open review comments; confirm approval to continue anyway.', reason: 'open_comments', current_version: 2 } },
    });
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);

    const mergeBtn = await screen.findByTestId('card-review-merge');
    fireEvent.click(mergeBtn);
    const dialog = await screen.findByRole('alertdialog');
    expect(screen.getAllByRole('alertdialog')).toHaveLength(1);
    expect(dialog.textContent).toContain('Merge with 2 open comments?');
    expect(screen.queryByTestId('card-review-refusal')).toBeNull();
    const classes = Array.from(dialog.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);

    stub.decideReply = { status: 202, body: {} };
    stub.gates = [];
    fireEvent.click(screen.getByTestId('card-review-open-comments-confirm'));
    await waitFor(() => { expect(stub.decides).toHaveLength(2); });
    expect(stub.decides[0]?.body).toEqual({ expected_version: 2, round: 1, decision: { decision: 'approve' } });
    expect(stub.decides[1]?.body).toEqual({ expected_version: 2, round: 1, decision: { decision: 'approve' }, confirm_open_comments: true });
    await waitFor(() => { expect(screen.queryByRole('alertdialog')).toBeNull(); });
  });

  it('shows ReviewAdvicePanel with approving, rejecting and non-stopping advisers, reloads after a decision, hides when empty, and strictly parses advice', async () => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', column: 'HumanReview', folder_id: 'fld_api', branch_name: 'b/C-1' });
    const session = makeFixture([card]);
    const sampleAdvice: CardAdvice[] = [
      { step_id: 'trn_rev', node_id: 'adv_sec', agent_label: 'Security Adviser', approved: true, finding: 'No auth issues found.', stops_yolo: true, attempt: 1 },
      { step_id: 'trn_rev', node_id: 'adv_perf', agent_label: 'Performance Adviser', approved: false, finding: 'N+1 query in loader.', stops_yolo: true, attempt: 2 },
      { step_id: 'trn_rev', node_id: 'adv_style', agent_label: 'Style Adviser', approved: false, finding: 'Prefer const.', stops_yolo: false, attempt: 2 },
    ];
    const stub = installStub({ session, gates: [makeGate({ version: 2 })], advice: sampleAdvice });
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);

    const panel = await screen.findByTestId('review-advice-panel');
    expect(panel.querySelectorAll('button')).toHaveLength(0);
    expect(panel.className).not.toMatch(/\bborder\b/);
    const classes = Array.from(panel.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);

    const sec = screen.getByTestId('review-advice-item-adv_sec');
    expect(sec.textContent).toContain('Security Adviser');
    expect(sec.textContent).toContain('Approved');
    expect(sec.textContent).toContain('No auth issues found.');
    expect(sec.textContent).not.toContain('does not stop YOLO');
    expect(sec.textContent).toContain('Attempt 1');
    expect(sec.querySelector('.bg-status-success.size-2')).not.toBeNull();
    expect(sec.querySelector('.tabular-nums')?.textContent).toContain('1');

    const perf = screen.getByTestId('review-advice-item-adv_perf');
    expect(perf.textContent).toContain('Performance Adviser');
    expect(perf.textContent).toContain('Rejected');
    expect(perf.textContent).toContain('N+1 query in loader.');
    expect(perf.textContent).not.toContain('does not stop YOLO');
    expect(perf.querySelector('.bg-status-error.size-2')).not.toBeNull();

    const style = screen.getByTestId('review-advice-item-adv_style');
    expect(style.textContent).toContain('Style Adviser');
    expect(style.textContent).toContain('Rejected');
    expect(style.textContent).toContain('does not stop YOLO');
    expect(style.textContent).toContain('Attempt 2');

    // Reloads advice again after a decision.
    const beforeDecision = stub.adviceFetches;
    stub.gates = [];
    fireEvent.click(screen.getByTestId('card-review-merge'));
    await waitFor(() => { expect(stub.adviceFetches).toBeGreaterThan(beforeDecision); });

    // Shows nothing when a card has no adviser.
    cleanup();
    installStub({ session, gates: [], advice: [] });
    render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);
    await screen.findByLabelText('Viewed src/a.ts');
    expect(screen.queryByTestId('review-advice-panel')).toBeNull();

    // Strict client parser checks.
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(json(sampleAdvice))));
    await expect(createSpec003ApiClient('http://daemon').getCardAdvice?.('ses_r', 'crd_1')).resolves.toEqual(sampleAdvice);
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(json([{ ...sampleAdvice[0], approved: 'yes' }]))));
    await expect(createSpec003ApiClient('http://daemon').getCardAdvice?.('ses_r', 'crd_1')).rejects.toThrow('CardAdvice[0].approved');
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(json([{ ...sampleAdvice[0], attempt: 0 }]))));
    await expect(createSpec003ApiClient('http://daemon').getCardAdvice?.('ses_r', 'crd_1')).rejects.toThrow('CardAdvice[0].attempt');
  });
});
