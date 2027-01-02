import type { ReactElement, ReactNode } from 'react';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, InvocationDetailResponse, InvocationRecord, Session, UserQuestion } from '@prometheon/contracts';
import { createSpec003ApiClient, useQuestionStore, useSessionStore } from '@prometheon/domain';
import type { ConversationsApiClient, ConversationsListing, DurableEventFrame, EventStreamClient, EventStreamListener } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { ConversationsClientContext } from '../ConversationThreadsPanel';
import { TurnView } from '../TurnView';
import { TalkTranscript } from './TalkTranscript';
import { forgetClosingWords } from './useClosingWords';

const FORBIDDEN = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const T0 = 1_765_000_000_000;
const SESSION_ID = 'ses_talk';
const TURN_ID = 'trn_build';

function flow(): FlowConfigFile {
  const at = { x: 0, y: 0 };
  return {
    schema_version: 1, flow_id: 'flw_talk', name: 'Talk', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'start', label: 'Start', position: at }, end_node: { node_id: 'end', label: 'End', position: at },
    turns: [], inputs: [], loops: [], connections: [],
    agents: [
      { node_id: 'agent-dev', label: 'Developer', agent_id: 'agt_dev', position: at },
      { node_id: 'agent-arch', label: 'Architect', agent_id: 'agt_arch', position: at },
      { node_id: 'agent-design', label: 'Designer', agent_id: 'agt_design', position: at },
    ],
  };
}

function session(status: Session['turns'][number]['status'], conversation: Session['turns'][number]['conversation'] = []): Session {
  const agents = [
    makeExec({ agent_id: 'agt_dev', agent_name: 'Developer' }),
    makeExec({ agent_id: 'agt_arch', agent_name: 'Architect' }),
    makeExec({ agent_id: 'agt_design', agent_name: 'Designer' }),
  ];
  return makeSession({
    id: SESSION_ID, status: status === 'Running' ? 'Running' : 'Completed', active_turn_id: TURN_ID,
    launch_snapshot: { flow: flow(), skipped_step_ids: [], launched_at_utc_ms: 1 },
    turns: [makeTurn({ id: TURN_ID, session_id: SESSION_ID, order_index: 0, title: 'Build', status, agents, conversation })],
  });
}

const CONSULT: ConversationsListing = {
  conversations: [{ id: 'talk_1', run_id: 'run_1', session_id: SESSION_ID, talk_line_id: 'tl_1', step_id: TURN_ID, from_node: 'agent-dev', to_node: 'agent-arch', from_agent_id: 'agt_dev', to_agent_id: 'agt_arch', max_messages: 4, used: 2, created_at_utc_ms: T0 }],
  messages: [
    { id: 'm1', conversation_id: 'talk_1', thread_id: 'conv_a', sender: 'agent-dev', recipient: 'agent-arch', kind: 'question', content: 'Queue or cron?', created_at_utc_ms: T0 + 1000 },
    { id: 'm2', conversation_id: 'talk_1', thread_id: 'conv_a', sender: 'agent-arch', recipient: 'agent-dev', kind: 'answer', content: 'Use the queue.', created_at_utc_ms: T0 + 3000 },
  ],
};

const ANSWERED: UserQuestion = {
  id: 'qst_1', session_id: SESSION_ID, turn_id: TURN_ID, node_id: 'agent-design', invocation_id: 'inv_d', round_number: 1, dedup_key: 'k',
  prompt_text: 'Which layout?', rationale: 'Two are named.', choices: [], default_answer: 'Grid', asked_at_utc_ms: T0 + 2000,
  answer: 'Grid, please.', answer_mode: 'free_text', answered_by: 'human', answered_at_utc_ms: T0 + 4000,
};

function fakeStream(): { readonly client: EventStreamClient; readonly emit: (eventType: string, event: Readonly<Record<string, unknown>>, seq: number) => void } {
  const listeners = new Set<EventStreamListener>();
  const client: EventStreamClient = {
    openSessionStream: (sessionId, listener) => {
      listeners.add(listener);
      return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: () => { listeners.delete(listener); } };
    },
    follow: vi.fn(), unfollow: vi.fn(), subscribeGlobal: () => () => {}, subscribeInvocation: () => () => {},
    getSessionLastSeq: () => 0, getGlobalLastSeq: () => 0, closeAll: vi.fn(),
  };
  return {
    client,
    emit: (eventType, event, seq) => {
      const frame: DurableEventFrame = {
        seq, ts_utc_ms: T0 + 10_000 + seq, session_id: SESSION_ID, run_id: 'run_1', turn_id: TURN_ID, card_id: null, node_id: null,
        invocation_id: null, top_session_id: null, session_path: null, stream: 'session', eventType, event,
      };
      act(() => { for (const listener of [...listeners]) listener.onEvent?.(frame); });
    },
  };
}

const withClient = (client: ConversationsApiClient, node: ReactNode): ReactElement => (
  <ConversationsClientContext value={client}><div style={{ width: 1440, height: 900 }}>{node}</div></ConversationsClientContext>
);

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
});
afterEach(() => {
  cleanup();
  forgetClosingWords();
  useQuestionStore.setState({ sessions: {} });
  useSessionStore.setState({ eventStreamClient: null, client: null });
});

const record = (id: string, node: string, agent: string, start: number, over: Partial<InvocationRecord> = {}): InvocationRecord => ({
  id, run_id: 'run_1', node_id: node, agent_id: agent, iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: start,
  duration_ms: 60_000, input_tokens: 10, output_tokens: 5, incomplete_metrics: false, kind: 'work', turn_id: TURN_ID, ...over,
});

describe('Talk in the Turn view (1440x900)', () => {
  it('draws one Talk list newest first: a note, a question to the person with its answer and a consult, each with a face', async () => {
    const s = session('Done', [{ id: 'n1', speaker: 'You', role: 'Operator', text: 'Keep the header.', timestamp_utc_ms: T0 + 5000 }]);
    useQuestionStore.setState({ sessions: { [SESSION_ID]: { questions: [ANSWERED], loaded: true, error: null, refusal: null } } });
    const client: ConversationsApiClient = { listConversations: vi.fn(() => Promise.resolve(CONSULT)) };
    const { container } = render(withClient(client, (
      <TurnView session={s} agents={[]} flows={[]} selectedTurnId={TURN_ID} onSelectTurn={vi.fn()} onOpenView={vi.fn()} onAddTurn={vi.fn()} visibleViewIds={['turn']} />
    )));
    const list = await screen.findByTestId('conversation-threads-panel');
    await waitFor(() => { expect(list.children).toHaveLength(5); });
    const lines = [...list.children];
    expect(lines.map((li) => li.getAttribute('data-testid'))).toEqual([
      'talk-line-n1', 'talk-line-answer-qst_1', 'talk-line-m2', 'talk-line-question-qst_1', 'talk-line-m1',
    ]);
    expect(lines.map((li) => li.querySelector('[data-part="chat-bubble"]')?.getAttribute('data-kind'))).toEqual(['user', 'user', 'agent', 'agent', 'agent']);
    expect(lines[4]?.textContent).toContain('Developer asked Architect');
    expect(lines[3]?.textContent).toContain('Designer asked you');
    expect(lines[3]?.textContent).toContain('Which layout?');
    expect(lines[1]?.textContent).toContain('You answered Designer');
    expect(screen.getByTestId('turn-person-answers-qst_1').textContent).toContain('Grid, please.');
    // Every line has a face: the agents' seeded by their id, the person's own mark.
    expect(lines.slice(2).map((li) => li.querySelector('[data-part="avatar"]')?.getAttribute('data-seed'))).toEqual(['agt_arch', 'agt_design', 'agt_dev']);
    expect(lines.slice(0, 2).every((li) => li.querySelector('[data-part="avatar"]')?.getAttribute('aria-label') === 'You')).toBe(true);
    // One heading for the talk; the two old lists are gone.
    const talk = screen.getByTestId('turn-talk');
    expect(within(talk).getAllByRole('heading').map((h) => h.textContent)).toEqual(['Talk']);
    expect(screen.queryByText('Consultations')).toBeNull();
    expect(within(talk).getByLabelText('Message to this turn')).toBeTruthy();
    expect(FORBIDDEN.test(talk.outerHTML)).toBe(false);
    expect(container.querySelectorAll('time').length).toBe(5);
  });

  it('lets each agent of a plain two-agent step say its closing words with its face; the empty sentence only until one ended', async () => {
    const said: Readonly<Record<string, string>> = { inv_dev: 'Built the queue worker and its test.', inv_arch: '{"verdict": "approve"}' };
    const getInvocationDetail = vi.fn((id: string): Promise<InvocationDetailResponse> => Promise.resolve({ ...record(id, '', '', 0), output_text: said[id] ?? null }));
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://127.0.0.1:1'), getInvocationDetail } });
    const s = session('Done');
    const turn = s.turns[0];
    if (turn === undefined) throw new Error('a turn');
    const empty: ConversationsListing = { conversations: [], messages: [] };
    const view = (invocations: readonly InvocationRecord[]): ReactElement => withClient(
      { listConversations: () => Promise.resolve(empty) },
      <TalkTranscript session={s} turn={turn} questions={[]} agents={[]} invocations={invocations} />,
    );
    const { rerender } = render(view([]));
    expect((await screen.findByTestId('turn-talk-empty')).textContent).toBe("Nothing said yet. Each agent's closing words show here when it finishes.");

    rerender(view([record('inv_dev', 'agent-dev', 'agt_dev', T0), record('inv_arch', 'agent-arch', 'agt_arch', T0 + 120_000)]));
    const list = await screen.findByTestId('conversation-threads-panel');
    await waitFor(() => { expect(list.children).toHaveLength(2); });
    expect(screen.queryByTestId('turn-talk-empty')).toBeNull();
    // Newest first: the architect ended after the developer.
    const [arch, dev] = [...list.children];
    expect(dev?.getAttribute('data-talk-kind')).toBe('says');
    expect(dev?.textContent).toContain('Developer');
    expect(dev?.querySelector('[data-part="chat-bubble"]')?.textContent).toBe('Built the queue worker and its test.');
    // A verdict in data is no talk: one muted line says the architect finished, never the raw JSON.
    expect([arch?.getAttribute('data-talk-kind'), arch?.textContent?.includes('Architect finished.'), arch?.textContent?.includes('{')]).toEqual(['ended', true, false]);
    expect(dev?.querySelector('[data-part="avatar"]')?.getAttribute('data-seed')).toBe('agt_dev');
    // Read once each: a stored run never changes.
    rerender(view([record('inv_dev', 'agent-dev', 'agt_dev', T0), record('inv_arch', 'agent-arch', 'agt_arch', T0 + 120_000)]));
    expect(getInvocationDetail.mock.calls.map(([id]) => id).toSorted()).toEqual(['inv_arch', 'inv_dev']);
    expect(FORBIDDEN.test(list.outerHTML)).toBe(false);
  });

  it('draws a failed agent\'s words in the failure tone, with its card and round', async () => {
    const getInvocationDetail = vi.fn((id: string): Promise<InvocationDetailResponse> => Promise.resolve({ ...record(id, '', '', 0), output_text: 'The build cannot reach the store.' }));
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://127.0.0.1:1'), getInvocationDetail } });
    const base = session('Failed');
    const s: Session = { ...base, cards: [makeCard({ id: 'crd_1', session_id: SESSION_ID, code: 'C-1' })] };
    const turn = s.turns[0];
    if (turn === undefined) throw new Error('a turn');
    render(withClient({ listConversations: () => Promise.resolve({ conversations: [], messages: [] }) }, (
      <TalkTranscript session={s} turn={turn} questions={[]} agents={[]} invocations={[
        record('inv_r1', 'agent-dev', 'agt_dev', T0, { card_id: 'crd_1' }),
        record('inv_r2', 'agent-dev', 'agt_dev', T0 + 300_000, { card_id: 'crd_1', iteration: 2, succeeded: false, error_class: 'internal_error' }),
      ]} />
    )));
    const failed = await screen.findByTestId('talk-line-run-inv_r2');
    expect(failed.getAttribute('data-outcome')).toBe('failed');
    expect(failed.textContent).toContain('Developer failed');
    expect(failed.textContent).toContain('C-1 · Round 2');
    expect(failed.querySelector('.text-status-error')?.textContent).toBe(' failed');
  });

  it('shows a question the moment it is asked, the answerer working, then the answer, before any poll', async () => {
    const stream = fakeStream();
    useSessionStore.setState({ eventStreamClient: stream.client });
    const empty: ConversationsListing = { conversations: [], messages: [] };
    const client = { listConversations: vi.fn<ConversationsApiClient['listConversations']>(() => Promise.resolve(empty)) };
    const s = session('Running');
    const turn = s.turns[0];
    if (turn === undefined) throw new Error('a turn');
    render(withClient(client, <TalkTranscript session={s} turn={turn} questions={[]} agents={[]} />));
    await screen.findByTestId('turn-talk-empty');
    const reads = client.listConversations.mock.calls.length;

    stream.emit('consult_asked', { conversation_id: 'talk_1', thread_id: 'conv_a', from_node: 'agent-dev', to_node: 'agent-arch', consult_invocation_id: 'inv_c', preview: 'Queue or cron?' }, 1);
    const asked = screen.getByTestId('talk-line-live-1');
    expect([asked.textContent?.includes('Developer asked Architect'), asked.textContent?.includes('Queue or cron?'), asked.getAttribute('data-live')]).toEqual([true, true, 'true']);
    const waiting = screen.getByTestId('talk-waiting-talk_1|conv_a');
    expect(waiting.textContent).toBe('Architect is answering…');
    expect(waiting.querySelector('[data-part="status-glyph"]')?.getAttribute('data-status')).toBe('running');
    // The frame reads the stored talk again at once, not 4 s later.
    await waitFor(() => { expect(client.listConversations.mock.calls.length).toBeGreaterThan(reads); });

    stream.emit('consult_answered', { conversation_id: 'talk_1', thread_id: 'conv_a', from_node: 'agent-arch', to_node: 'agent-dev', consult_invocation_id: 'inv_c', preview: 'Use the queue.' }, 2);
    expect(screen.getByTestId('talk-line-live-2').textContent).toContain('Architect answered Developer');
    expect(screen.queryByTestId('talk-waiting-talk_1|conv_a')).toBeNull();
  });

  it('keeps the thread, group and counter ids: the first line of a thread, and a full talk line\'s limit above its last message', async () => {
    const full: ConversationsListing = {
      conversations: [...CONSULT.conversations, { id: 'talk_full', run_id: 'run_1', session_id: SESSION_ID, talk_line_id: 'tl_2', step_id: TURN_ID, from_node: 'agent-dev', to_node: 'agent-design', from_agent_id: 'agt_dev', to_agent_id: 'agt_design', max_messages: 2, used: 2, created_at_utc_ms: T0 }],
      messages: [
        ...CONSULT.messages,
        { id: 'm4', conversation_id: 'talk_full', thread_id: 'conv_b', sender: 'agent-design', recipient: 'agent-dev', kind: 'answer', content: 'Yes.', created_at_utc_ms: T0 + 6000 },
        { id: 'm3', conversation_id: 'talk_full', thread_id: 'conv_b', sender: 'agent-dev', recipient: 'agent-design', kind: 'question', content: 'Is the grid final?', created_at_utc_ms: T0 + 5000 },
      ],
    };
    const s = session('Done');
    const turn = s.turns[0];
    if (turn === undefined) throw new Error('a turn');
    render(withClient({ listConversations: () => Promise.resolve(full) }, <TalkTranscript session={s} turn={turn} questions={[]} agents={[]} />));
    const list = await screen.findByTestId('conversation-threads-panel');
    await waitFor(() => { expect(list.children).toHaveLength(5); });
    expect([...list.children].map((li) => li.getAttribute('data-testid'))).toEqual(['conversation-group-talk_full', 'talk-line-m4', 'talk-line-m3', 'talk-line-m2', 'talk-line-m1']);
    expect(screen.getByTestId('conversation-thread-conv_a').textContent).toContain('Developer asked Architect');
    expect(screen.getByTestId('conversation-thread-conv_b').textContent).toContain('Developer asked Designer');
    const group = screen.getByTestId('conversation-group-talk_full');
    expect(group.textContent).toContain('Developer and Designer');
    const counter = within(group).getByTestId('conversation-counter-talk_full');
    expect([counter.textContent, counter.className.includes('tabular-nums'), counter.className.includes('text-status-warning')]).toEqual(['2/2', true, true]);
    expect(within(group).getByTestId('conversation-limit-talk_full').textContent).toBe('Limit reached');
    expect(screen.queryByTestId('conversation-group-talk_1')).toBeNull();
  });
});
