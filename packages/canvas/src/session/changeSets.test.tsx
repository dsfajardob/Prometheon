import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CardDiffFile, CardDiffResponse, ChangeSetEntry, ChangeSetRecord, OpenGate, Project, Session, SessionTurn } from '@prometheon/contracts';
import { createChangeSetsApiClient, createSpec003ApiClient, useProjectStore, useSessionStore } from '@prometheon/domain';
import { TurnView } from './TurnView';

const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const sha = (c: string): string => c.repeat(40);
const KEPT_OFF = `The diff of this change is no longer kept. Its commits are on prometheon/session-1a2b3c4d: ${sha('a')}..${sha('b')}.`;

const TURN: SessionTurn = {
  id: 'trn_code', session_id: 'ses_c', order_index: 0, round: 2, title: 'Build', requires: '',
  output_spec: { requirement: 'Optional', expected_kind: 'Code', description: '' },
  human_gate: false, loop_label: null, status: 'WaitingForYou', started_at_utc_ms: null, ended_at_utc_ms: null,
  duration_ms: 0, tokens: { input_tokens: 0, output_tokens: 0 }, agents: [], outputs: [], conversation: [], activity: [],
};
const SESSION: Session = {
  id: 'ses_c', project_id: 'prj_1', flow_id: null, project_name: 'demo', title: 'Code', brief: '', status: 'NeedsYou',
  yolo_enabled: false, delivered_round: 0, current_round: 2, delivery_policy: 'AfterEachRoundIntegration',
  commit_author_mode: 'KeepAgentName', active_turn_id: 'trn_code', linked_run_id: null, turns: [TURN],
  cards: [], timeline: [], assets: [], created_at_utc_ms: 1, updated_at_utc_ms: 2,
};
const PROJECT: Project = {
  id: 'prj_1', name: 'demo', description: '', root_path: '/w', asset_output_subdir: 'assets', core_instruction: '',
  created_at_utc_ms: 1, updated_at_utc_ms: 1, linked_folders: [{
    id: 'fld_app', path: '/w/app', label: 'App', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, description: '',
  }],
};

const record = (id: string, over: Partial<ChangeSetRecord> = {}): ChangeSetRecord => ({
  id, session_id: 'ses_c', turn_id: 'trn_code', round: 2, attempt: 1, run_id: 'run_1', folder_id: 'fld_app',
  branch: 'prometheon/session-1a2b3c4d', base_sha: sha('a'), head_sha: sha('b'), review_base_sha: sha('a'), node_ids: ['coder'],
  commits: [], commit_count: 2, diff: 'stored', recorded_at_utc_ms: 1,
  summary: { files: [{ path: 'src/a.ts', status: 'modified', insertions: 3, deletions: 1 }], insertions: 3, deletions: 1 }, ...over,
});
const file = (path: string, over: Partial<CardDiffFile> = {}): CardDiffFile => ({
  path, status: 'modified', insertions: 1, deletions: 1, is_binary: false, is_image: false, is_large_or_generated: false,
  patch_hash: `h-${path}`, viewed: false, ...over,
  hunks: over.is_binary === true ? null : [{ old_start: 30, old_lines: 2, new_start: 30, new_lines: 2, header: '@@ -30,2 +30,2 @@', lines: [
    { kind: 'context', text: 'line 30', old_line: 30, new_line: 30 },
    { kind: 'removed', text: 'old 31', old_line: 31 }, { kind: 'added', text: 'new 31', new_line: 31 },
  ] }],
});
const DIFF: CardDiffResponse = {
  base_sha: sha('a'), head_sha: sha('b'), since_last_review: false, from_saved_artifact: true,
  summary: { files: [], insertions: 1, deletions: 1 },
  files: [file('src/a.ts'), file('data.bin', { is_binary: true }), file('logo.png', { is_binary: true, is_image: true })],
};

let listed: ChangeSetEntry[] = [];
let diffReply: { status: number; body: unknown } = { status: 200, body: DIFF };
let openGates: OpenGate[] = [];
const lists: string[] = [];
const lineReads: string[] = [];
const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

beforeEach(() => {
  listed = [];
  diffReply = { status: 200, body: DIFF };
  openGates = [];
  lists.length = 0;
  lineReads.length = 0;
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit): Promise<Response> => {
    if (url.endsWith('/api/attention')) {
      return json({ items: openGates.map((g) => ({ id: `att_${g.gate_id}`, kind: 'HumanReviewGate', session_id: 'ses_c', session_title: 'Code',
        project_name: 'demo', turn_id: g.turn_id, sentence: g.prompt, action_label: 'Approve', waiting_since_utc_ms: 1, gate: g })), notices: [], activity: [] });
    }
    if (url.includes('/change-sets?')) { lists.push(url); return json({ change_sets: listed }); }
    if (url.includes('/diff/lines?')) {
      lineReads.push(`${init?.method ?? 'GET'} ${new URL(url).pathname}${new URL(url).search}`);
      if (url.includes('path=data.bin')) return json({ status: 409, detail: "'data.bin' is a binary file; it is not shown as text." }, 409);
      return json({ path: 'src/a.ts', start_line: 1, lines: [{ kind: 'context', text: 'line 1', new_line: 1 }, { kind: 'context', text: 'line 2', new_line: 2 }] });
    }
    if (url.includes('/change-sets/')) return json(diffReply.body, diffReply.status);
    return json(SESSION);
  }));
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client: createSpec003ApiClient('http://daemon') });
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

describe('a step\'s change set in its turn', () => {
  it('the client reads the list and the diff, and refuses a malformed answer naming the field', async () => {
    const client = createChangeSetsApiClient('http://daemon/');
    listed = [{ record: record('chs_1', { secrets_removed: 2 }), delivery_id: 'dlv_1' }];
    const [entry] = await client.listChangeSets('ses_c', 'trn_code', 2);
    expect(entry?.record.secrets_removed).toBe(2);
    expect(entry?.delivery_id).toBe('dlv_1');
    expect(lists).toEqual(['http://daemon/api/sessions/ses_c/change-sets?turn_id=trn_code&round=2']);
    expect((await client.getChangeSetDiff('ses_c', 'chs_1')).files.map((f) => f.path)).toEqual(['src/a.ts', 'data.bin', 'logo.png']);
    const { head_sha: _gone, ...headless } = record('chs_1');
    for (const [reply, field] of [
      [{ change_sets: [{ record: headless }] }, 'ChangeSetsResponse.change_sets[0].record.head_sha'],
      [{ change_sets: [{ record: { ...record('chs_1'), diff: 'lost' } }] }, 'ChangeSetsResponse.change_sets[0].record.diff'],
    ] as const) {
      listed = [];
      vi.mocked(fetch).mockResolvedValueOnce(json(reply));
      await expect(client.listChangeSets('ses_c', 'trn_code', 2)).rejects.toThrow(field);
    }
    diffReply = { status: 200, body: { ...DIFF, files: [{ ...file('a'), path: 7 }] } };
    await expect(client.getChangeSetDiff('ses_c', 'chs_1')).rejects.toThrow('CardDiffResponse.files[0].path');
  });

  it.each([['without a gate', false], ['with an open gate', true]])('a turn %s shows one calm line with Review changes', async (_name, gated) => {
    if (gated) openGates = [{ gate_id: 'gate_1', session_id: 'ses_c', kind: 'approve_output', version: 1, prompt: 'Approve the build', turn_id: 'trn_code', card_id: null, opened_at_utc_ms: 1 }];
    listed = [{ record: record('chs_1', { files_left_out: 4 }) }];
    mount();
    const line = await screen.findByTestId('change-set-chs_1');
    expect(line.textContent).toBe('App5 files+3 -12 commitsReview changes');
    expect(within(line).queryByTestId('change-set-secrets-chs_1')).toBeNull();
    if (gated) expect(await screen.findByText('Approve the build')).toBeTruthy();
    expect(lists.map((u) => new URL(u).pathname + new URL(u).search)).toEqual(['/api/sessions/ses_c/change-sets?turn_id=trn_code&round=2']);
  });

  it('a turn with no change set shows nothing', async () => {
    mount();
    await waitFor(() => { expect(lists).toHaveLength(1); });
    expect(screen.queryByTestId('turn-change-sets')).toBeNull();
  });

  it('Review changes opens the stored diff in the reviewer, reads the whole file at the change set\'s head; a cut diff its note, one no longer kept its sentence', async () => {
    listed = [{ record: record('chs_1', { diff: 'cut', diff_note: 'This change is too large to show whole: 2 files are listed without their lines.' }) }];
    mount();
    fireEvent.click(await screen.findByTestId('change-set-review-chs_1'));
    const dialog = await screen.findByTestId('change-set-diff');
    expect(dialog.getAttribute('role')).toBe('dialog');
    expect(await within(dialog).findAllByText('Binary file, not shown')).toHaveLength(2);
    expect(within(dialog).getByTestId('change-set-diff-note').textContent).toContain('too large to show whole');
    // No viewed marks and no pictures: those belong to a card's diff.
    expect(within(dialog).queryByRole('checkbox', { name: /viewed/i })).toBeNull();
    expect(within(dialog).queryByText(/viewed/i)).toBeNull();
    expect(dialog.querySelector('img')).toBeNull();
    // A binary file offers no whole-file view; a text file reads its lines at the change set's head.
    expect(within(dialog).queryByTestId('card-diff-view-data.bin')).toBeNull();
    fireEvent.click(within(within(dialog).getByTestId('card-diff-view-src/a.ts')).getByText('Whole file'));
    const whole = await within(dialog).findByTestId('card-diff-whole-src/a.ts');
    expect((await within(whole).findByText('All 2 lines')).textContent).toBe('All 2 lines');
    expect(lineReads).toEqual([`POST /api/sessions/ses_c/change-sets/chs_1/diff/lines?path=src%2Fa.ts&commit=${sha('b')}&start=1&count=500`]);
    expect(forbiddenIn()).toEqual([]);
    fireEvent.keyDown(window, { key: 'Escape' });
    diffReply = { status: 404, body: { status: 404, detail: KEPT_OFF } };
    fireEvent.click(screen.getByTestId('change-set-review-chs_1'));
    expect((await screen.findByTestId('change-set-diff-error')).textContent).toBe(KEPT_OFF);
  });

  it('a change set that hid secrets warns once, and earlier change sets of its chain fold under one line', async () => {
    listed = [
      { record: record('chs_1', { head_sha: sha('c') }) },
      { record: record('chs_other', { review_base_sha: sha('d'), base_sha: sha('d'), head_sha: sha('e') }) },
      { record: record('chs_2', { base_sha: sha('c'), secrets_removed: 1 }) },
    ];
    mount();
    const warning = await screen.findByTestId('change-set-secrets-chs_2');
    expect(warning.textContent).toBe('1 secret hidden here. The commits on prometheon/session-1a2b3c4d still hold it.');
    expect(screen.getAllByText(/hidden here/)).toHaveLength(1);
    expect(screen.queryByTestId('change-set-chs_1')).toBeNull();
    expect(screen.getByTestId('change-set-chs_other')).toBeTruthy();
    const fold = screen.getByTestId('change-set-earlier-chs_1');
    expect(fold.textContent).toBe('1 earlier change');
    fireEvent.click(fold);
    expect(fold.getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByTestId('change-set-chs_1')).toBeTruthy();
  });

  it('the block and the viewer open, move and close by keyboard', async () => {
    listed = [{ record: record('chs_1') }];
    mount();
    const review = await screen.findByTestId('change-set-review-chs_1');
    expect(review.tagName).toBe('BUTTON');
    review.focus();
    fireEvent.click(review);
    const dialog = await screen.findByTestId('change-set-diff');
    await within(dialog).findAllByText('Binary file, not shown');
    expect(dialog.contains(document.activeElement)).toBe(true);
    const current = (): string[] => within(dialog).getAllByTitle(/./).filter((b) => b.tagName === 'BUTTON' && b.classList.contains('bg-accent')).map((b) => b.title);
    act(() => { fireEvent.keyDown(window, { key: 'j' }); });
    act(() => { fireEvent.keyDown(window, { key: 'j' }); });
    expect(current()).toEqual(['src/a.ts']);
    act(() => { fireEvent.keyDown(window, { key: 'k' }); });
    expect(current()).toEqual(['logo.png']);
    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => { expect(screen.queryByTestId('change-set-diff')).toBeNull(); });
    expect(document.activeElement).toBe(review);
  });
});
