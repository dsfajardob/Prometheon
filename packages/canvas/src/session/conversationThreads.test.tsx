import type { ReactElement, ReactNode } from 'react';
import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ConversationsApiClient, ConversationsListing } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { ConversationThreadsPanel, ConversationsClientContext, buildConversationLabeler } from './ConversationThreadsPanel';
import { SessionGraphView } from './SessionGraphView';

const FORBIDDEN_TOKEN_RE =
  /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;

const SESSION_ID = 'ses_talk';
const TURN_ID = 'trn_build';

const LISTING: ConversationsListing = {
  conversations: [
    { id: 'talk_open', run_id: 'run_1', session_id: SESSION_ID, talk_line_id: 'tl_1', step_id: TURN_ID, from_node: 'agent-dev', to_node: 'agent-arch', from_agent_id: 'agt_dev', to_agent_id: 'agt_arch', max_messages: 4, used: 2, created_at_utc_ms: 10 },
    { id: 'talk_full', run_id: 'run_1', session_id: SESSION_ID, talk_line_id: 'tl_2', step_id: TURN_ID, from_node: 'agent-dev', to_node: 'agent-qa', from_agent_id: 'agt_dev', to_agent_id: 'agt_qa', max_messages: 2, used: 2, created_at_utc_ms: 20 },
  ],
  messages: [
    { id: 'm2', conversation_id: 'talk_open', thread_id: 'conv_a', sender: 'agent-arch', recipient: 'agent-dev', kind: 'answer', content: 'Use the queue.', created_at_utc_ms: 12 },
    { id: 'm1', conversation_id: 'talk_open', thread_id: 'conv_a', sender: 'agent-dev', recipient: 'agent-arch', kind: 'question', content: 'Queue or cron?', created_at_utc_ms: 11 },
    { id: 'm3', conversation_id: 'talk_full', thread_id: 'conv_b', sender: 'agent-dev', recipient: 'agent-qa', kind: 'question', content: 'Is the suite green?', created_at_utc_ms: 21 },
    { id: 'm4', conversation_id: 'talk_full', thread_id: 'conv_b', sender: 'agent-qa', recipient: 'agent-dev', kind: 'answer', content: 'Yes.', created_at_utc_ms: 22 },
  ],
};

const agents = [
  makeExec({ agent_id: 'agt_dev', agent_name: 'Developer', consult_targets: ['Architect', 'Tester'] }),
  makeExec({ agent_id: 'agt_arch', agent_name: 'Architect' }),
  makeExec({ agent_id: 'agt_qa', agent_name: 'Tester' }),
];
const session = makeSession({
  id: SESSION_ID,
  turns: [makeTurn({ id: TURN_ID, session_id: SESSION_ID, order_index: 0, round: 0, title: 'Build', agents })],
});

function fakeClient(): ConversationsApiClient & { readonly listConversations: ReturnType<typeof vi.fn> } {
  return { listConversations: vi.fn(() => Promise.resolve(LISTING)) };
}

function Viewport(props: { readonly client: ConversationsApiClient; readonly children: ReactNode }): ReactElement {
  return (
    <ConversationsClientContext value={props.client}>
      <div style={{ width: 1440, height: 900 }}>{props.children}</div>
    </ConversationsClientContext>
  );
}

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
});
afterEach(cleanup);

describe('Consultation threads (1440x900)', () => {
  it('groups Q&A threads with labels, used/max counters and limit badges in DESIGN.md tokens', async () => {
    const client = fakeClient();
    const { container } = render(
      <Viewport client={client}>
        <ConversationThreadsPanel sessionId={SESSION_ID} turnId={TURN_ID} labelFor={buildConversationLabeler(agents)} live={false} />
      </Viewport>,
    );
    const panel = await screen.findByTestId('conversation-threads-panel');
    expect(client.listConversations).toHaveBeenCalledWith({ sessionId: SESSION_ID, turnId: TURN_ID, cardId: undefined });

    const rows: readonly [string, string, string, boolean, readonly string[]][] = [
      ['talk_open', 'Developer and Architect', '2/4', false, ['Developer asked Architect', 'Architect answered Developer']],
      ['talk_full', 'Developer and Tester', '2/2', true, ['Developer asked Tester', 'Tester answered Developer']],
    ];
    for (const [id, title, counter, atLimit, lines] of rows) {
      const group = within(panel).getByTestId(`conversation-group-${id}`);
      expect(group.textContent).toContain(title);
      const count = within(group).getByTestId(`conversation-counter-${id}`);
      expect(count.textContent).toBe(counter);
      expect(count.className).toContain('tabular-nums');
      expect(within(group).queryByText('Limit reached') !== null).toBe(atLimit);
      const text = group.textContent ?? '';
      expect(lines.every((line) => text.includes(line))).toBe(true);
      expect(text.indexOf(lines[0] ?? '')).toBeLessThan(text.indexOf(lines[1] ?? ''));
    }
    expect(within(panel).getByTestId('conversation-thread-conv_a').children).toHaveLength(2);
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);
  });

  it('shows live used/max counters on the talk-line chips of the selected turn', async () => {
    const client = fakeClient();
    render(
      <Viewport client={client}>
        <SessionGraphView session={session} selectedTurnId={TURN_ID} onSelectTurn={() => {}} onOpenTurnTab={() => {}} onOpenAddTurn={() => {}} />
      </Viewport>,
    );
    await waitFor(() => {
      expect(screen.getByTestId(`graph-turn-consult-chip-${TURN_ID}-Architect-counter`).textContent).toBe('2/4');
    });
    const full = screen.getByTestId(`graph-turn-consult-chip-${TURN_ID}-Tester-counter`);
    expect(full.textContent).toBe('2/2');
    expect(full.className).toContain('tabular-nums');
    expect(full.className).toContain('text-status-warning');
  });
});
