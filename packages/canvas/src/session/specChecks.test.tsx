import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AttentionKind, Session, SessionTurn } from '@prometheon/contracts';
import { createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { SummaryView } from './SummaryView';
import { TurnView } from './TurnView';

const TURN: SessionTurn = {
  id: 'trn_spec', session_id: 'ses_c', order_index: 0, round: 1, title: 'Spec', requires: '',
  output_spec: { requirement: 'Optional', expected_kind: 'Text', description: '' },
  human_gate: false, loop_label: null, status: 'WaitingForYou', started_at_utc_ms: null, ended_at_utc_ms: null,
  duration_ms: 0, tokens: { input_tokens: 0, output_tokens: 0 }, agents: [], outputs: [], conversation: [], activity: [],
  spec_checks: [
    { attempt: 1, checker_node_id: 'qa', passed: false, checked_at_utc_ms: 1,
      findings: [{ severity: 'error', message: 'Scope: Too vague', path: 'docs/spec.md' }] },
    { attempt: 2, checker_node_id: 'qa', passed: false, checked_at_utc_ms: 2, findings: [
      { severity: 'error', message: 'Acceptance criteria: Not measurable', path: 'docs/spec.md' },
      { severity: 'error', message: 'Goals: Missing', path: 'docs/vision.md' },
      { severity: 'warning', message: 'Glossary: Add terms', path: 'docs/spec.md' },
    ] },
  ],
};

const SESSION: Session = {
  id: 'ses_c', project_id: null, flow_id: null, project_name: 'demo', title: 'Checked', brief: '', status: 'NeedsYou',
  yolo_enabled: false, delivered_round: 0, current_round: 1, delivery_policy: 'AfterEachRoundIntegration',
  commit_author_mode: 'KeepAgentName', active_turn_id: 'trn_spec', linked_run_id: null, turns: [TURN],
  cards: [], timeline: [], assets: [], created_at_utc_ms: 1, updated_at_utc_ms: 2,
};

const posts: { url: string; body: string | undefined }[] = [];
// The turn's row as the daemon lists it; Home words and counts nothing itself.
const ROW_ID = 'att_turn_trn_spec';
let rowKind: AttentionKind = 'FailedTurn';
const attention = (): unknown => ({
  items: [{ id: ROW_ID, kind: rowKind, session_id: 'ses_c', session_title: 'Checked', project_name: 'demo', turn_id: 'trn_spec',
    sentence: "The check of turn 'Spec' failed 2 times", action_label: rowKind === 'FailedTurn' ? 'Decide' : 'Review', waiting_since_utc_ms: 2 }],
  notices: [], activity: [],
});

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  posts.length = 0;
  rowKind = 'FailedTurn';
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit): Promise<Response> => {
    if (init?.method === 'POST') posts.push({ url, body: typeof init.body === 'string' ? init.body : undefined });
    const body = url.endsWith('/api/attention') ? attention() : SESSION;
    return new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } });
  }));
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client: createSpec003ApiClient('http://daemon') });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
});

const VIEW_PROPS = {
  session: SESSION, agents: [], flows: [], selectedTurnId: 'trn_spec', onSelectTurn: (): void => {},
  onOpenView: (): void => {}, visibleViewIds: ['turn'] as const, onAddTurn: (): void => {},
};
const TURN_URL = 'http://daemon/api/sessions/ses_c/turns/trn_spec';

describe('spec checks', () => {
  it('the turn lists each check with its findings by document and its follow-ups', async () => {
    render(<TurnView {...VIEW_PROPS} />);
    const panel = await screen.findByTestId('spec-checks-panel');
    expect(within(panel).getByTestId('spec-check-1').textContent).toContain('Failed');
    const findings = within(panel).getByTestId('spec-check-2-findings');
    expect(Array.from(findings.querySelectorAll('p'), (p) => p.textContent)).toEqual(['docs/spec.md', 'docs/vision.md']);
    expect(findings.textContent).toContain('Acceptance criteria: Not measurable');
    expect(within(panel).getByTestId('spec-check-2-follow-ups').textContent).toContain('Glossary: Add terms');
    // Retry is the one filled action: Approve & Continue does not pass a failed check by.
    expect(screen.queryByText('Approve & Continue')).toBeNull();
    fireEvent.click(within(panel).getByTestId('spec-check-retry'));
    await waitFor(() => { expect(posts).toEqual([{ url: `${TURN_URL}/revise`, body: undefined }]); });
  });

  it.each([
    ['the turn', 'spec-check', (): void => { render(<TurnView {...VIEW_PROPS} />); }],
  ])('%s offers Retry with a comment and Go on anyway in its menu', async (_where, id, mount) => {
    mount();
    fireEvent.click(await screen.findByTestId(`${id}-menu`));
    fireEvent.click(screen.getByTestId(`${id}-comment`));
    fireEvent.change(screen.getByTestId(`${id}-comment-text`), { target: { value: ' Name the users ' } });
    fireEvent.click(screen.getByTestId(`${id}-comment-send`));
    await waitFor(() => { expect(posts).toHaveLength(1); });
    // The session the daemon answers with is kept, its checks read from the wire.
    await waitFor(() => { expect(useSessionStore.getState().sessions[0]?.turns[0]?.spec_checks).toEqual(TURN.spec_checks); });
    fireEvent.click(screen.getByTestId(`${id}-menu`));
    fireEvent.click(screen.getByTestId(`${id}-go-on`));
    await waitFor(() => { expect(posts).toHaveLength(2); });
    expect(posts).toEqual([
      { url: `${TURN_URL}/retry-with-comment`, body: JSON.stringify({ comment: 'Name the users' }) },
      { url: `${TURN_URL}/go-on-anyway`, body: undefined },
    ]);
  });

  it('numbers checks by their place, as attempts start again after a revise', async () => {
    const [first] = TURN.spec_checks ?? [];
    if (first === undefined) throw new Error('no check');
    const again: Session = { ...SESSION, turns: [{ ...TURN, spec_checks: [first, { ...first, checked_at_utc_ms: 5 }] }] };
    render(<TurnView {...VIEW_PROPS} session={again} />);
    const panel = await screen.findByTestId('spec-checks-panel');
    expect(within(panel).getByTestId('spec-check-1').textContent).toContain('Check 1');
    expect(within(panel).getByTestId('spec-check-2').textContent).toContain('Check 2');
  });

  it.each([
    ['the turn', (session: Session): void => { render(<TurnView {...VIEW_PROPS} session={session} />); }, 'Approve & Continue'],
    ['Home', (session: Session): void => {
      render(<HomeOverviewPage sessions={[session]} agents={[]} projects={[]} onOpenSession={vi.fn()}
        onResolveAttention={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn()} onDeleteProject={vi.fn()} />);
    }, 'Review'],
  ])('%s offers its normal action to a turn that went on unchecked in an earlier round', async (_where, mount, label) => {
    // Went on without a passing check in round 1; in round 2 it waits at its step gate.
    const gated: Session = { ...SESSION, current_round: 2, turns: [{ ...TURN, round: 2, human_gate: true,
      activity: [{ id: 'act_1', text: 'Went on without a passing check', timestamp_utc_ms: 3 }] }] };
    useSessionStore.setState({ sessions: [gated] });
    rowKind = 'HumanReviewGate';
    mount(gated);
    expect(await screen.findByRole('button', { name: label })).toBeTruthy();
    expect(screen.queryByTestId('spec-check-retry')).toBeNull();
    expect(document.querySelector('[data-testid^="attention-check-"]')).toBeNull();
  });

  it.each([
    ['failed', SESSION],
    ['could not run', { ...SESSION, turns: [{ ...TURN, spec_checks: [], activity: [{ id: 'act_1', text: 'The check could not run: the checker crashed', timestamp_utc_ms: 3 }] }] }],
  ])('Home answers a check that %s in the turn: its one button opens it', async (_name, session: Session) => {
    useSessionStore.setState({ sessions: [session] });
    const onOpenSession = vi.fn();
    render(<HomeOverviewPage sessions={[session]} agents={[]} projects={[]} onOpenSession={onOpenSession}
      onResolveAttention={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn()} onDeleteProject={vi.fn()} />);
    const row = await screen.findByTestId(`attention-item-${ROW_ID}`);
    expect(within(row).getAllByRole('button').map((b) => b.textContent)).toEqual(['Decide']);
    fireEvent.click(within(row).getByText('Decide'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_c', 'turn');
    expect(posts).toEqual([]);
  });

  it.each([
    ['the turn', 'spec-check', (session: Session): void => { render(<TurnView {...VIEW_PROPS} session={session} />); }],
  ])('%s answers a check that could not run with the check actions, not Approve', async (_where, id, mount) => {
    const held: Session = { ...SESSION, turns: [{ ...TURN, spec_checks: [],
      activity: [{ id: 'act_1', text: 'The check could not run: the checker crashed', timestamp_utc_ms: 3 }] }] };
    useSessionStore.setState({ sessions: [held] });
    mount(held);
    fireEvent.click(await screen.findByTestId(`${id}-retry`));
    await waitFor(() => { expect(posts).toEqual([{ url: `${TURN_URL}/revise`, body: undefined }]); });
    expect(screen.getByTestId(`${id}-menu`)).toBeTruthy();
    expect(screen.queryByText('Approve & Continue')).toBeNull();
    expect(document.querySelector('[data-testid^="attention-resolve-"]')).toBeNull();
  });

  it('Summary marks a turn that went on without a passing check in one warning line', () => {
    const passed: Session = { ...SESSION, turns: [{ ...TURN, status: 'Done' }] };
    render(<SummaryView {...VIEW_PROPS} session={passed} />);
    expect(screen.queryByTestId('summary-spec-unchecked')).toBeNull();
    cleanup();
    const unchecked: Session = { ...SESSION, spec_unchecked: true, turns: [{ ...TURN, status: 'Done', spec_unchecked: true }] };
    render(<SummaryView {...VIEW_PROPS} session={unchecked} />);
    const line = screen.getByTestId('summary-spec-unchecked');
    expect(line.className).toContain('text-status-warning');
    expect(line.textContent).toBe('Went on without a passing spec check: Spec.');
  });

  it('draws with design tokens only', async () => {
    const unchecked: Session = { ...SESSION, spec_unchecked: true, turns: [{ ...TURN, spec_unchecked: true }] };
    const { container } = render(<><TurnView {...VIEW_PROPS} /><SummaryView {...VIEW_PROPS} session={unchecked} /></>);
    fireEvent.click(await screen.findByTestId('spec-check-menu'));
    fireEvent.click(screen.getByTestId('spec-check-comment'));
    expect(container.innerHTML).not.toMatch(/#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i);
  });
});
