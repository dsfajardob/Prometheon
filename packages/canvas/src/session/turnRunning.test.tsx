import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FailureInfo, InvocationRecord, Session, SessionTurn, UserQuestion } from '@prometheon/contracts';
import { createFakeQuestionApiClient, useNavigationStore, useQuestionStore, useSessionStore } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { AnswerContext } from './AnswerGatePanel';
import { TurnView, agentNeverRan, turnToShow } from './TurnView';

// UIFIX-TURN (1440x900): a running step shows its agents first and offers completing it by hand
// only as a quiet disclosure; a waiting question is the only way on; after a failure the Turn view
// opens on the failed step and the banner's Try again stays the one filled action; agents that
// never ran in a finished step read "Not run".

const SESSION_ID = 'ses_turn_view';
const VIEW = { agents: [], flows: [], onOpenView: vi.fn(), visibleViewIds: ['turn'] as const, onAddTurn: vi.fn() };

function turn(overrides: Partial<SessionTurn>): SessionTurn {
  return makeTurn({ session_id: SESSION_ID, output_spec: { requirement: 'Optional', expected_kind: 'Text', description: '' }, ...overrides });
}
function session(turns: readonly SessionTurn[], overrides: Partial<Session> = {}): Session {
  return makeSession({ id: SESSION_ID, status: 'Running', turns: [...turns], ...overrides });
}
const filled = (): string[] =>
  [...screen.getByTestId('session-view-turn').querySelectorAll('[data-part="button"][data-variant="primary"]')].map((b) => b.textContent?.trim() ?? '');

beforeEach(() => {
  // The open gates are read (none), so nothing waits on that read.
  useSessionStore.setState({ client: null, gates: [], gatesReadFailed: false });
  useQuestionStore.setState({ sessions: {} });
  useNavigationStore.getState().setActiveTurnId(null);
});
afterEach(() => {
  cleanup();
  useSessionStore.getState().reset();
  useQuestionStore.setState({ sessions: {} });
  useNavigationStore.getState().setActiveTurnId(null);
});

describe('a question that waits holds the step', () => {
  const WRITE = turn({ id: 'trn_write', title: 'Write', status: 'WaitingForYou', agents: [makeExec({ agent_id: 'agt_writer', agent_name: 'Doc Writer', status: 'WaitingForYou' })] });
  const QUESTION: UserQuestion = {
    id: 'qst_1', session_id: SESSION_ID, turn_id: 'trn_write', node_id: 'agent-write', invocation_id: 'inv_1', round_number: 1,
    dedup_key: 'k1', prompt_text: 'Which headline should lead?', rationale: 'The brief names no words.', choices: ['Hop is out now', 'Jump into Hop'],
    default_answer: 'Hop is out now', asked_at_utc_ms: 1,
  };
  const withAnswerPanel = (node: ReactElement): ReactElement => (
    <AnswerContext.Provider value={{ client: createFakeQuestionApiClient({ questions: [QUESTION] }), focusQuestionId: null, focusQuestion: vi.fn() }}>{node}</AnswerContext.Provider>
  );

  it('draws neither Approve & Continue nor any way to complete the step: Send answers is the only filled button', () => {
    useQuestionStore.setState({ sessions: { [SESSION_ID]: { questions: [QUESTION], loaded: true, error: null, refusal: null } } });
    render(withAnswerPanel(<TurnView {...VIEW} session={session([WRITE])} selectedTurnId="trn_write" onSelectTurn={vi.fn()} />));
    expect(screen.getByTestId('answer-panel')).toBeTruthy();
    expect(screen.queryByText('Approve & Continue')).toBeNull();
    expect(screen.queryByTestId('turn-output-label-input')).toBeNull();
    expect(screen.queryByTestId('turn-complete-no-output')).toBeNull();
    expect(screen.queryByTestId('turn-complete-by-hand')).toBeNull();
    expect(filled()).toEqual(['Send answers']);
  });

  it('offers Approve & Continue again once the question is answered, and not while the questions are still read', () => {
    useQuestionStore.setState({ sessions: { [SESSION_ID]: { questions: [], loaded: false, error: null, refusal: null } } });
    const view = render(<TurnView {...VIEW} session={session([WRITE])} selectedTurnId="trn_write" onSelectTurn={vi.fn()} />);
    expect(screen.queryByText('Approve & Continue')).toBeNull();
    act(() => { useQuestionStore.setState({ sessions: { [SESSION_ID]: { questions: [{ ...QUESTION, answered_by: 'human', answered_at_utc_ms: 2 }], loaded: true, error: null, refusal: null } } }); });
    view.rerender(<TurnView {...VIEW} session={session([WRITE])} selectedTurnId="trn_write" onSelectTurn={vi.fn()} />);
    expect(screen.getByText('Approve & Continue')).toBeTruthy();
  });
});

describe('a running step that agents do', () => {
  const CODE = turn({
    id: 'trn_code', title: 'Code', status: 'Running', started_at_utc_ms: 1,
    agents: [makeExec({ agent_id: 'agt_coder', agent_name: 'Coder', status: 'Running' }), makeExec({ agent_id: 'agt_review', agent_name: 'Reviewer', status: 'Pending' })],
  });

  it('shows its agents first, fills no button and keeps completing it by hand behind one closed disclosure that still works', () => {
    const executeOrAdvanceTurn = vi.fn(async (): Promise<Session | null> => null);
    useSessionStore.setState({ executeOrAdvanceTurn });
    render(<TurnView {...VIEW} session={session([CODE])} selectedTurnId="trn_code" onSelectTurn={vi.fn()} />);
    const view = screen.getByTestId('session-view-turn');
    const agents = screen.getByTestId('turn-agents-section');
    // The first block under the title row: before the step's facts.
    const facts = view.querySelector('dl');
    expect(facts).not.toBeNull();
    if (facts !== null) expect(agents.compareDocumentPosition(facts) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(agents).getByTestId('turn-agent-Coder').textContent).toContain('Running');
    expect(within(agents).getByTestId('turn-agent-Reviewer')).toBeTruthy();
    expect(filled()).toEqual([]);

    const byHand = screen.getByTestId('turn-complete-by-hand');
    expect(byHand.tagName).toBe('DETAILS');
    expect(byHand.hasAttribute('open')).toBe(false);
    expect(within(byHand).getByTestId('turn-complete-with-output').getAttribute('data-variant')).toBe('secondary');
    // Completing without output lives there too, not in the header.
    expect(within(byHand).getByTestId('turn-complete-no-output')).toBeTruthy();
    fireEvent.click(screen.getByTestId('turn-complete-by-hand-toggle'));
    fireEvent.click(within(byHand).getByTestId('turn-complete-no-output'));
    expect(executeOrAdvanceTurn).toHaveBeenLastCalledWith(SESSION_ID, 'trn_code', null);
    fireEvent.change(within(byHand).getByTestId('turn-output-label-input'), { target: { value: 'Level map' } });
    fireEvent.click(within(byHand).getByTestId('turn-complete-with-output'));
    expect(executeOrAdvanceTurn).toHaveBeenLastCalledWith(SESSION_ID, 'trn_code', expect.objectContaining({ label: 'Level map', kind: 'Text' }));
  });

  it('says why Send waits: its title asks for a message until one is written', () => {
    render(<TurnView {...VIEW} session={session([CODE])} selectedTurnId="trn_code" onSelectTurn={vi.fn()} />);
    const send = screen.getByRole('button', { name: 'Send' });
    expect(send.hasAttribute('disabled')).toBe(true);
    expect(send.getAttribute('title')).toBe('Write a message first');
    fireEvent.change(screen.getByLabelText('Message to this turn'), { target: { value: 'Use the blue palette' } });
    expect(send.hasAttribute('disabled')).toBe(false);
    expect(send.getAttribute('title')).toBeNull();
  });

  it('says "No output recorded" only once the step has ended with none', () => {
    const view = render(<TurnView {...VIEW} session={session([CODE])} selectedTurnId="trn_code" onSelectTurn={vi.fn()} />);
    expect(screen.queryByText('No output recorded for this turn.')).toBeNull();
    view.rerender(<TurnView {...VIEW} session={session([{ ...CODE, status: 'Done' }])} selectedTurnId="trn_code" onSelectTurn={vi.fn()} />);
    expect(screen.getByText('No output recorded for this turn.')).toBeTruthy();
  });

  it('a step the person does keeps its open form with the filled Complete with output', () => {
    render(<TurnView {...VIEW} session={session([turn({ id: 'trn_mine', title: 'Mine', status: 'Running' })])} selectedTurnId="trn_mine" onSelectTurn={vi.fn()} />);
    expect(screen.queryByTestId('turn-complete-by-hand')).toBeNull();
    expect(screen.getByText('Record output and complete')).toBeTruthy();
    expect(screen.getByTestId('turn-complete-with-output').getAttribute('data-variant')).toBe('primary');
    expect(screen.getByTestId('turn-complete-no-output')).toBeTruthy();
  });
});

describe('after a step failed', () => {
  const FAILURE: FailureInfo = { kind: 'cli_exit', summary: 'The CLI exited with status 1.', retryable: true, at_utc_ms: 5 };
  const PLAN = turn({ id: 'trn_plan', order_index: 0, title: '1 Plan', status: 'Done' });
  const BUILD = turn({ id: 'trn_build', order_index: 1, title: '2 Build', status: 'Failed', failure: FAILURE, agents: [makeExec({ agent_id: 'agt_coder', agent_name: 'Coder', status: 'Failed', failure: FAILURE })] });
  const SUM = turn({ id: 'trn_sum', order_index: 2, title: '3 Summary', status: 'Pending', agents: [makeExec({ agent_id: 'agt_writer', agent_name: 'Writer', status: 'Pending' })] });
  const FAILED = session([PLAN, BUILD, SUM], { status: 'Failed', active_turn_id: 'trn_sum' });

  it('opens on a step that waits for the person first, and keeps a running step shown', () => {
    const ASK = turn({ id: 'trn_ask', order_index: 1, title: '2 Ask', status: 'WaitingForYou' });
    expect(turnToShow(session([PLAN, ASK, SUM], { status: 'NeedsYou' }), 'trn_plan', false)?.id).toBe('trn_ask');
    expect(turnToShow(session([PLAN, ASK, SUM], { status: 'NeedsYou' }), 'trn_plan', true)?.id).toBe('trn_plan');
    const RUN = { ...SUM, status: 'Running' as const };
    expect(turnToShow(session([PLAN, BUILD, RUN]), 'trn_sum', false)?.id).toBe('trn_sum');
  });

  it('opens on the failed step rather than the next pending one while nothing was picked', () => {
    expect(turnToShow(FAILED, 'trn_sum', false)?.id).toBe('trn_build');
    expect(turnToShow(FAILED, 'trn_sum', true)?.id).toBe('trn_sum');
    // Also from the step done before it, where a session opens when the daemon points nowhere.
    expect(turnToShow(FAILED, 'trn_plan', false)?.id).toBe('trn_build');
    expect(turnToShow({ ...FAILED, active_turn_id: null }, 'trn_plan', true)?.id).toBe('trn_plan');
    expect(turnToShow(session([PLAN, SUM]), 'trn_sum', false)?.id).toBe('trn_sum');
    // Also when the daemon kept no failure record for the failed step.
    expect(turnToShow(session([PLAN, { ...BUILD, failure: null }, SUM]), 'trn_sum', false)?.id).toBe('trn_build');
    const onSelectTurn = vi.fn();
    render(<TurnView {...VIEW} session={FAILED} selectedTurnId="trn_sum" onSelectTurn={onSelectTurn} />);
    expect(screen.getByRole('heading', { name: '2 Build' })).toBeTruthy();
    expect(onSelectTurn).toHaveBeenCalledWith('trn_build');
    // Its agents (which one failed, and why) come first, before the step's facts.
    const facts = screen.getByTestId('session-view-turn').querySelector('dl');
    expect(facts).not.toBeNull();
    if (facts !== null) expect(screen.getByTestId('turn-agents-section').compareDocumentPosition(facts) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByTestId('turn-agent-reason-Coder').textContent).toContain('exited');
    // The banner names this step and offers its Try again: the Turn view does not offer it twice.
    expect(screen.queryByTestId('turn-retry-button')).toBeNull();
    expect(filled()).toEqual([]);
  });

  it('a pending step the person picked is shown, and Start turn is not the filled action while the failure stands', () => {
    useNavigationStore.getState().setActiveTurnId('trn_sum');
    render(<TurnView {...VIEW} session={FAILED} selectedTurnId="trn_sum" onSelectTurn={vi.fn()} />);
    expect(screen.getByRole('heading', { name: '3 Summary' })).toBeTruthy();
    expect(screen.getByTestId('turn-start-button').getAttribute('data-variant')).toBe('secondary');
    expect(filled()).toEqual([]);
  });
});

describe('agents that never ran in a finished step', () => {
  const record = (agentId: string): InvocationRecord => ({
    id: `inv_${agentId}`, run_id: 'run_1', node_id: `node_${agentId}`, agent_id: agentId, iteration: 1, is_demo: false, succeeded: true,
    started_at_utc_ms: 1, duration_ms: 40_000, input_tokens: 900, output_tokens: 300, incomplete_metrics: false, turn_id: 'trn_impl',
  });
  const FRONT = makeExec({ agent_id: 'agt_front', agent_name: 'Frontend Dev', status: 'Done', duration_ms: 87_000, tokens: { input_tokens: 900, output_tokens: 300 } });
  const BACK = makeExec({ agent_id: 'agt_back', agent_name: 'Backend Dev', status: 'Done', duration_ms: 87_000 });
  const IMPL = turn({ id: 'trn_impl', title: 'Implementation', status: 'Done', duration_ms: 87_000, agents: [FRONT, BACK] });

  it('read "Not run" with no time, while the ones that ran read Done', () => {
    expect(agentNeverRan(IMPL, BACK, [record('agt_front')], null)).toBe(true);
    // Until the step's runs are read nothing is claimed; a running step is never judged.
    expect(agentNeverRan(IMPL, BACK, [], null)).toBe(false);
    expect(agentNeverRan({ ...IMPL, status: 'Running' }, BACK, [record('agt_front')], null)).toBe(false);
    render(<TurnView {...VIEW} session={session([IMPL])} selectedTurnId="trn_impl" onSelectTurn={vi.fn()} invocations={[record('agt_front')]} />);
    const back = screen.getByTestId('turn-agent-Backend Dev');
    expect(back.getAttribute('data-not-run')).toBe('true');
    expect(back.textContent).toContain('Not run');
    expect(back.textContent).not.toContain('Done');
    expect(back.textContent).not.toContain('1m 27s');
    const front = screen.getByTestId('turn-agent-Frontend Dev');
    expect(front.getAttribute('data-not-run')).toBeNull();
    expect(front.textContent).toContain('Done');
  });
});
