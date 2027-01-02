import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { IdentityOverview, LinkedFolder, OpenGate, ReviewComment, Session, SessionCard } from '@prometheon/contracts';
import { createSpec003ApiClient, useProjectStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { CardReviewPanel } from './CardReviewPanel';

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

const IDENTITY: IdentityOverview = {
  global: null, stale: false, read: true, commands: [],
  folders: [{
    folder_id: 'fld_api', path: '/repo/api', differs_from_global: true, stale: false, read: true,
    reading: { identity: { name: 'Ada Lovelace', email: 'ada@example.com' }, source: 'local', origin: null },
  }],
};

const makeGate = (version = 2): OpenGate => ({
  gate_id: 'gat_1', session_id: 'ses_r', kind: 'approve_card', version, prompt: 'Review C-1',
  turn_id: 'trn_rev', card_id: 'crd_1', opened_at_utc_ms: 1_760_000_000_000,
});

const makeComment = (id: string, state: ReviewComment['state']): ReviewComment => ({
  id, session_id: 'ses_r', card_id: 'crd_1', folder_id: 'fld_api', commit_sha: 'head1',
  path: 'src/a.ts', side: 'New', start_line: 1, end_line: 1, line_text: 'ok',
  body: `Comment ${id}`, state, anchor_status: 'Anchored', created_at_ms: 1, updated_at_ms: 1,
});

function setup(comments: ReviewComment[], decideReply: { status: number; body: unknown } = { status: 202, body: {} }): {
  readonly card: SessionCard;
  readonly session: Session;
  readonly decides: { url: string; body: unknown }[];
  setReply: (next: { status: number; body: unknown }) => void;
  clearGates: () => void;
} {
  const card = makeCard({ id: 'crd_1', session_id: 'ses_r', code: 'C-1', column: 'HumanReview', folder_id: 'fld_api', branch_name: 'b/C-1' });
  const session = makeSession({
    id: 'ses_r', project_id: 'prj_r', project_name: 'demo', status: 'NeedsYou',
    folder_bindings: [{ folder_id: 'fld_api', target_branch: 'main', session_branch: null }],
    turns: [makeTurn({ id: 'trn_rev', session_id: 'ses_r', title: 'Review', status: 'WaitingForYou' })],
    cards: [card],
  });
  let gates: OpenGate[] = [makeGate(2)];
  let reply = decideReply;
  const decides: { url: string; body: unknown }[] = [];
  vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL, req?: RequestInit): Promise<Response> => {
    const url = urlOf(input);
    if (url.includes('/api/git/identity')) return Promise.resolve(json(IDENTITY));
    if (url.includes('/reviews')) return Promise.resolve(json([]));
    if (url.includes('/comments') && (req?.method === undefined || req.method === 'GET')) return Promise.resolve(json(comments));
    if (url.includes('/diff')) return Promise.resolve(json(DIFF));
    if (url.endsWith('/api/attention')) {
      return Promise.resolve(json({ items: gates.map((g) => ({
        id: `att_gate_${g.gate_id}`, kind: 'HumanReviewGate', session_id: g.session_id, session_title: session.title,
        project_name: 'demo', turn_id: g.turn_id, sentence: g.prompt, action_label: 'Approve', waiting_since_utc_ms: 1, gate: g,
      })), notices: [], activity: [] }));
    }
    if (url.includes('/decide') && req?.method === 'POST') {
      decides.push({ url, body: JSON.parse(typeof req.body === 'string' ? req.body : 'null') });
      return Promise.resolve(json(reply.body, reply.status));
    }
    return Promise.resolve(json(session));
  }));
  const client = { ...createSpec003ApiClient('http://daemon'), connectSessionEvents: () => () => {} };
  useSessionStore.setState({ sessions: [session], gates: [...gates], client });
  return {
    card, session, decides,
    setReply: (next) => { reply = next; },
    clearGates: () => { gates = []; },
  };
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  localStorage.clear();
  useSessionStore.getState().reset();
  useProjectStore.setState({
    projects: [{ id: 'prj_r', name: 'demo', description: '', root_path: '/repo/api', asset_output_subdir: 'a', linked_folders: [FOLDER], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1 }],
  });
});

afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useProjectStore.getState().reset(); });

describe('CardReviewPanel merge dialog for drafts and open comments', () => {
  it('opens the dialog before sending approval when drafts exist, warns they stay as drafts, and confirms without confirm_open_comments', async () => {
    const ctx = setup([makeComment('d1', 'Draft'), makeComment('d2', 'Draft')]);
    render(<CardReviewPanel session={ctx.session} card={ctx.card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);

    await waitFor(() => { expect(screen.getByTestId('card-review-send-back').textContent).toContain('2 drafts'); });
    fireEvent.click(screen.getByTestId('card-review-merge'));

    const dialog = await screen.findByRole('alertdialog');
    expect(screen.getAllByRole('alertdialog')).toHaveLength(1);
    expect(ctx.decides).toHaveLength(0);
    expect(dialog.textContent).toContain('Merge with 2 draft comments?');
    expect(dialog.textContent).toContain('2 draft comments were never sent and stay as drafts.');
    const classes = Array.from(dialog.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);

    fireEvent.click(screen.getByTestId('card-review-open-comments-cancel'));
    await waitFor(() => { expect(screen.queryByRole('alertdialog')).toBeNull(); });
    expect(ctx.decides).toHaveLength(0);

    fireEvent.click(screen.getByTestId('card-review-merge'));
    await screen.findByRole('alertdialog');
    ctx.clearGates();
    fireEvent.click(screen.getByTestId('card-review-open-comments-confirm'));
    await waitFor(() => { expect(ctx.decides).toHaveLength(1); });
    expect(ctx.decides[0]?.body).toEqual({ expected_version: 2, round: 1, decision: { decision: 'approve' } });
    await waitFor(() => { expect(screen.queryByRole('alertdialog')).toBeNull(); });
  });

  it('opens the same dialog on 409 when only open comments exist and confirms with confirm_open_comments', async () => {
    const ctx = setup(
      [makeComment('o1', 'Open'), makeComment('o2', 'Open')],
      { status: 409, body: { error: 'This card still has 2 open review comments; confirm approval to continue anyway.', reason: 'open_comments', current_version: 2 } },
    );
    render(<CardReviewPanel session={ctx.session} card={ctx.card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);

    fireEvent.click(await screen.findByTestId('card-review-merge'));
    const dialog = await screen.findByRole('alertdialog');
    expect(screen.getAllByRole('alertdialog')).toHaveLength(1);
    expect(dialog.textContent).toContain('Merge with 2 open comments?');
    expect(dialog.textContent).not.toContain('stay as drafts');

    ctx.setReply({ status: 202, body: {} });
    ctx.clearGates();
    fireEvent.click(screen.getByTestId('card-review-open-comments-confirm'));
    await waitFor(() => { expect(ctx.decides).toHaveLength(2); });
    expect(ctx.decides[0]?.body).toEqual({ expected_version: 2, round: 1, decision: { decision: 'approve' } });
    expect(ctx.decides[1]?.body).toEqual({ expected_version: 2, round: 1, decision: { decision: 'approve' }, confirm_open_comments: true });
  });

  it('counts both open comments and drafts before sending approval and confirms with confirm_open_comments', async () => {
    const ctx = setup([
      makeComment('o1', 'Open'),
      makeComment('o2', 'Open'),
      makeComment('d1', 'Draft'),
      makeComment('d2', 'Draft'),
      makeComment('d3', 'Draft'),
    ]);
    render(<CardReviewPanel session={ctx.session} card={ctx.card} folders={[FOLDER]} client={useSessionStore.getState().client} expanded={false} />);

    await waitFor(() => { expect(screen.getByTestId('card-review-send-back').textContent).toContain('3 drafts'); });
    fireEvent.click(screen.getByTestId('card-review-merge'));

    const dialog = await screen.findByRole('alertdialog');
    expect(screen.getAllByRole('alertdialog')).toHaveLength(1);
    expect(ctx.decides).toHaveLength(0);
    expect(dialog.textContent).toContain('Merge with 2 open comments and 3 draft comments?');
    expect(dialog.textContent).toContain('3 draft comments were never sent and stay as drafts.');

    ctx.clearGates();
    fireEvent.click(screen.getByTestId('card-review-open-comments-confirm'));
    await waitFor(() => { expect(ctx.decides).toHaveLength(1); });
    expect(ctx.decides[0]?.body).toEqual({ expected_version: 2, round: 1, decision: { decision: 'approve' }, confirm_open_comments: true });
    await waitFor(() => { expect(screen.queryByRole('alertdialog')).toBeNull(); });
  });
});
