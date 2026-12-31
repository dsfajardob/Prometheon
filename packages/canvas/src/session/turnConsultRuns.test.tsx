import { cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { InvocationRecord } from '@prometheon/contracts';
import { createStarterAgents } from '@prometheon/domain';
import type { ConversationsListing } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { ConversationsClientContext } from './ConversationThreadsPanel';
import { TurnView } from './TurnView';

const SESSION_ID = 'ses_consult';
const LISTING: ConversationsListing = {
  conversations: [{ id: 'talk_1', run_id: 'run_1', session_id: SESSION_ID, talk_line_id: 'tl_1', step_id: 'trn_build', from_node: 'agent-dev', to_node: 'agent-qa', from_agent_id: 'agt_dev', to_agent_id: 'agt_qa', max_messages: 4, used: 2, created_at_utc_ms: 10 }],
  messages: [
    { id: 'm1', conversation_id: 'talk_1', thread_id: 'th_1', sender: 'agent-dev', recipient: 'agent-qa', kind: 'question', content: 'Does the form check its input?', created_at_utc_ms: 11 },
    { id: 'm2', conversation_id: 'talk_1', thread_id: 'th_1', sender: 'agent-qa', recipient: 'agent-dev', kind: 'answer', content: 'Only on submit.', invocation_id: 'inv_consult', created_at_utc_ms: 12 },
  ],
};

function run(id: string, over: Partial<InvocationRecord> = {}): InvocationRecord {
  return {
    id, run_id: 'run_1', node_id: 'agent-dev', agent_id: 'agt_dev', iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: 5_000,
    duration_ms: 2_000, input_tokens: 10, output_tokens: 20, incomplete_metrics: false, kind: 'work', session_id: SESSION_ID, turn_id: 'trn_build', ...over,
  };
}

const session = makeSession({
  id: SESSION_ID,
  turns: [makeTurn({
    id: 'trn_build', session_id: SESSION_ID, title: 'Build', status: 'Done',
    agents: [makeExec({ agent_id: 'agt_dev', agent_name: 'Developer' }), makeExec({ agent_id: 'agt_qa', agent_name: 'Tester' })],
  })],
});

function renderTurn(invocations: readonly InvocationRecord[], listing: ConversationsListing): void {
  render(
    <ConversationsClientContext value={{ listConversations: vi.fn(() => Promise.resolve(listing)) }}>
      <TurnView session={session} selectedTurnId="trn_build" agents={createStarterAgents()} flows={[]} visibleViewIds={['turn']} invocations={invocations}
        onOpenView={vi.fn()} onSelectTurn={vi.fn()} onAddTurn={vi.fn()} onInspectInvocation={vi.fn()} />
    </ConversationsClientContext>,
  );
}

describe('the Turn view\'s runs say what a consultation did, as the card drawer does', () => {
  afterEach(cleanup);

  it('names whose question a consultation answered, else "Answered a question"; a work run keeps its round', async () => {
    renderTurn([run('inv_work'), run('inv_consult', { kind: 'consult', node_id: 'agent-qa', agent_id: 'agt_qa' }), run('inv_other', { kind: 'consult', node_id: 'agent-qa', agent_id: 'agt_qa', started_at_utc_ms: 9_000 })], LISTING);
    await waitFor(() => { expect(screen.getByTestId('turn-invocation-row-inv_consult').textContent).toContain('Answered Developer\'s question'); });
    expect(screen.getByTestId('turn-invocation-row-inv_consult').textContent).not.toContain('Iteration');
    expect(screen.getByTestId('turn-invocation-row-inv_other').textContent).toContain('Answered a question');
    expect(screen.getByTestId('turn-invocation-row-inv_work').textContent).toContain('Iteration 1');
  });
});
