import type { ReactElement, ReactNode } from 'react';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, Session, UserQuestion } from '@prometheon/contracts';
import { useQuestionStore, useSessionStore } from '@prometheon/domain';
import type { ConversationsApiClient, ConversationsListing, DurableEventFrame, EventStreamClient, EventStreamListener } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { ConversationsClientContext } from '../ConversationThreadsPanel';
import { TurnView } from '../TurnView';
import { TalkTranscript } from './TalkTranscript';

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
  useQuestionStore.setState({ sessions: {} });
  useSessionStore.setState({ eventStreamClient: null });
});

describe('Talk in the Turn view (1440x900)', () => {
  it('draws one Talk list in time order: a consult, a question to the person with its answer and a note, each with a face', async () => {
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
      'talk-line-m1', 'talk-line-question-qst_1', 'talk-line-m2', 'talk-line-answer-qst_1', 'talk-line-n1',
    ]);
    expect(lines.map((li) => li.querySelector('[data-part="chat-bubble"]')?.getAttribute('data-kind'))).toEqual(['agent', 'agent', 'agent', 'user', 'user']);
    expect(lines[0]?.textContent).toContain('Developer asked Architect');
    expect(lines[1]?.textContent).toContain('Designer asked you');
    expect(lines[1]?.textContent).toContain('Which layout?');
    expect(lines[3]?.textContent).toContain('You answered Designer');
    expect(screen.getByTestId('turn-person-answers-qst_1').textContent).toContain('Grid, please.');
    // Every line has a face: the agents' seeded by their id, the person's own mark.
    expect(lines.slice(0, 3).map((li) => li.querySelector('[data-part="avatar"]')?.getAttribute('data-seed'))).toEqual(['agt_dev', 'agt_design', 'agt_arch']);
    expect(lines.slice(3).every((li) => li.querySelector('[data-part="avatar"]')?.getAttribute('aria-label') === 'You')).toBe(true);
    // One heading for the talk; the two old lists are gone.
    const talk = screen.getByTestId('turn-talk');
    expect(within(talk).getAllByRole('heading').map((h) => h.textContent)).toEqual(['Talk']);
    expect(screen.queryByText('Consultations')).toBeNull();
    expect(within(talk).getByLabelText('Message to this turn')).toBeTruthy();
    expect(FORBIDDEN.test(talk.outerHTML)).toBe(false);
    expect(container.querySelectorAll('time').length).toBe(5);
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

  it('keeps the thread, group and counter ids: the first line of a thread, and a full talk line\'s limit after its last message', async () => {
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
    expect([...list.children].map((li) => li.getAttribute('data-testid'))).toEqual(['talk-line-m1', 'talk-line-m2', 'talk-line-m3', 'talk-line-m4', 'conversation-group-talk_full']);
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
