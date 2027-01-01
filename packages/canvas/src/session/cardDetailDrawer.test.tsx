import type { ReactElement, ReactNode } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ArtifactRecord, CardDiffResponse, CardTimelineResponse, InvocationRecord, OpenGate, SessionCard } from '@prometheon/contracts';
import { createSpec003ApiClient, useConnectionStore, useSessionStore } from '@prometheon/domain';
import type { ArtifactsApiClient, ConversationsListing, Spec003ApiClient } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { CardDetailContext, CardDetailDrawer } from './CardDetailDrawer';
import { ConversationsClientContext } from './ConversationThreadsPanel';

const FORBIDDEN_TOKEN_RE = /\b(?:bg|text|border|ring)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const SESSION_ID = 'ses_card';

const TIMELINE: CardTimelineResponse = {
  card_id: 'crd_1',
  iterations: [
    { iteration: 1, entries: [
      { seq: 1, at_utc_ms: 1_000, kind: 'Moved', label: 'Moved to In progress', column: 'InProgress' },
      { seq: 2, at_utc_ms: 2_000, kind: 'Invocation', label: 'Developer worked', agent_name: 'Developer', invocation_id: 'inv_1', succeeded: false, duration_ms: 4_000, tokens: 1_200 },
    ] },
    { iteration: 2, entries: [{ seq: 5, at_utc_ms: 9_000, kind: 'Invocation', label: 'Developer worked again', agent_name: 'Developer', invocation_id: 'inv_2', succeeded: true }] },
  ],
};
const DIFF: CardDiffResponse = {
  base_sha: 'a'.repeat(40), head_sha: 'b'.repeat(40), since_last_review: false, from_saved_artifact: false,
  summary: { files: [{ path: 'src/app.ts', status: 'modified', insertions: 3, deletions: 1 }], insertions: 3, deletions: 1 },
  files: [{ path: 'src/app.ts', status: 'modified', insertions: 3, deletions: 1, is_binary: false, is_image: false, is_large_or_generated: false, patch_hash: 'c'.repeat(64), viewed: false }],
};
const ARTIFACT: ArtifactRecord = {
  id: 'art_1', session_id: SESSION_ID, turn_id: 'trn_build', card_id: 'crd_1', producer: 'Developer', iteration: 2, name: 'notes.md',
  relative_path: 'notes.md', type: 'document', mime: 'text/markdown', blake3_hash: 'd'.repeat(64), size_bytes: 12, created_at_utc_ms: 3_000,
};
const LISTING: ConversationsListing = {
  conversations: [{ id: 'talk_1', run_id: 'run_1', session_id: SESSION_ID, talk_line_id: 'tl_1', step_id: 'trn_build', from_node: 'agent-dev', to_node: 'agent-qa', from_agent_id: 'agt_dev', to_agent_id: 'agt_qa', max_messages: 4, used: 2, created_at_utc_ms: 10 }],
  messages: [
    { id: 'm1', conversation_id: 'talk_1', thread_id: 'th_1', sender: 'agent-dev', recipient: 'agent-qa', kind: 'question', content: 'Does the form check its input?', created_at_utc_ms: 11 },
    { id: 'm2', conversation_id: 'talk_1', thread_id: 'th_1', sender: 'agent-qa', recipient: 'agent-dev', kind: 'answer', content: 'Only on submit.', invocation_id: 'inv_consult', created_at_utc_ms: 12 },
  ],
};
const run = (id: string, cardId: string | null): InvocationRecord => ({
  id, run_id: 'run_1', node_id: 'agent-dev', agent_id: 'agt_dev', iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: 5_000,
  duration_ms: 2_000, input_tokens: 10, output_tokens: 20, incomplete_metrics: false, card_id: cardId,
});
const gate: OpenGate = { gate_id: 'gat_1', session_id: SESSION_ID, kind: 'approve_card', version: 1, prompt: 'Review C-1', card_id: 'crd_1', opened_at_utc_ms: 1 };

function sessionWith(card: SessionCard): ReturnType<typeof makeSession> {
  const agents = [makeExec({ agent_id: 'agt_dev', agent_name: 'Developer' }), makeExec({ agent_id: 'agt_qa', agent_name: 'Tester' })];
  return makeSession({ id: SESSION_ID, cards: [card], turns: [makeTurn({ id: 'trn_build', session_id: SESSION_ID, title: 'Build', agents })] });
}

function client(): Spec003ApiClient {
  return {
    ...createSpec003ApiClient('http://daemon.test'),
    getCardTimeline: vi.fn(() => Promise.resolve(TIMELINE)),
    getCardDiff: vi.fn(() => Promise.resolve(DIFF)),
    getCardTestResults: vi.fn(() => Promise.resolve({ runs: [] })),
    getCardAdvice: vi.fn(() => Promise.resolve([])),
  };
}
const artifacts: ArtifactsApiClient = { listArtifacts: vi.fn(() => Promise.resolve([ARTIFACT])), contentUrl: (id) => `http://daemon.test/api/artifacts/${id}/content`, loadText: () => Promise.resolve('# Notes') };

function Viewport(props: { readonly children: ReactNode }): ReactElement {
  return (
    <ConversationsClientContext value={{ listConversations: vi.fn(() => Promise.resolve(LISTING)) }}>
      <div style={{ width: 1440, height: 900 }}>{props.children}</div>
    </ConversationsClientContext>
  );
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
  useSessionStore.setState({ gates: [] });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

describe('Card detail drawer (1440x900)', () => {
  it('opens from a Board card and shows all five tabs in DESIGN.md tokens', async () => {
    const card = makeCard({ id: 'crd_1', code: 'C-1', session_id: SESSION_ID, column: 'InProgress' });
    const session = sessionWith(card);
    const onInspect = vi.fn();
    const opened: string[] = [];
    const noop = (): void => undefined;
    render(
      <Viewport>
        <CardDetailContext value={(id) => { opened.push(id); }}>
          <BoardView session={session} agents={[]} flows={[]} selectedTurnId={null} visibleViewIds={['board']} onSelectTurn={noop} onOpenView={noop} onAddTurn={noop} />
        </CardDetailContext>
      </Viewport>,
    );
    fireEvent.click(screen.getByTestId('board-card-C-1'));
    expect(opened).toEqual(['crd_1']);
    cleanup();

    const { container } = render(
      <Viewport>
        <CardDetailDrawer session={session} card={card} client={client()} artifactsClient={artifacts} invocations={[run('inv_1', 'crd_1'), run('inv_other', 'crd_9'), { ...run('inv_consult', 'crd_1'), kind: 'consult', started_at_utc_ms: 6_000 }]} onInspectInvocation={onInspect} onClose={noop} />
      </Viewport>,
    );
    const drawer = screen.getByTestId('card-detail-drawer');
    await waitFor(() => { expect(screen.getByTestId('card-timeline-iteration-2')).toBeTruthy(); });
    expect(within(screen.getByTestId('card-timeline-iteration-1')).getAllByRole('listitem').map((li) => li.getAttribute('data-kind'))).toEqual(['Invocation', 'Moved']);
    fireEvent.click(within(screen.getByTestId('card-timeline-entry-2')).getByRole('button'));
    expect(onInspect).toHaveBeenLastCalledWith('inv_1');

    fireEvent.click(screen.getByTestId('card-detail-tab-review'));
    await waitFor(() => { expect(screen.getByTestId('card-detail-diff-files').textContent).toContain('src/app.ts'); });
    // A file opens the reviewer at that file.
    fireEvent.click(screen.getByRole('button', { name: 'Open src/app.ts in the review' }));
    expect(useSessionStore.getState().cardDiff).toEqual({ sessionId: SESSION_ID, cardId: 'crd_1', expanded: false, path: 'src/app.ts' });
    fireEvent.click(screen.getByTestId('card-detail-tab-artifacts'));
    await waitFor(() => { expect(screen.getByTestId('artifact-row-art_1')).toBeTruthy(); });
    fireEvent.click(screen.getByTestId('card-detail-tab-conversation'));
    await waitFor(() => { expect(screen.getByTestId('card-detail-message-m2').textContent).toContain('Only on submit.'); });
    expect(screen.getByTestId('card-detail-message-m1').textContent).toContain('Developer asked Tester');
    // Newest first: the answer above its question.
    expect(within(screen.getByTestId('card-detail-conversation')).getAllByRole('listitem').map((li) => li.dataset['testid'])).toEqual(['card-detail-message-m2', 'card-detail-message-m1']);
    fireEvent.click(screen.getByTestId('card-detail-tab-invocations'));
    expect(screen.queryByTestId('card-detail-invocation-inv_other')).toBeNull();
    // A consultation says so instead of looking like a work run (night 2026-12-30 notes).
    await waitFor(() => { expect(screen.getByTestId('card-detail-invocation-inv_consult').textContent).toContain('Answered Developer\'s question'); });
    expect(screen.getByTestId('card-detail-invocation-inv_1').textContent).toContain('round 1');
    fireEvent.click(screen.getByTestId('card-detail-invocation-inv_1'));
    expect(onInspect).toHaveBeenLastCalledWith('inv_1');
    expect(drawer.isConnected).toBe(true);
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);
  });

  it('enables Approve and Send back only while the card waits in human review at an open gate', async () => {
    useSessionStore.setState({ gates: [gate] });
    const noop = (): void => undefined;
    const waiting = makeCard({ id: 'crd_1', code: 'C-1', session_id: SESSION_ID, column: 'InProgress' });
    const first = render(
      <Viewport><CardDetailDrawer session={sessionWith(waiting)} card={waiting} client={client()} artifactsClient={null} invocations={[]} onInspectInvocation={noop} onClose={noop} initialTab="review" /></Viewport>,
    );
    await waitFor(() => { expect(screen.getByTestId('card-detail-diff-files')).toBeTruthy(); });
    expect(screen.getByTestId('card-detail-approve').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('card-detail-send-back').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('card-detail-review-closed')).toBeTruthy();
    first.unmount();

    const inReview = makeCard({ id: 'crd_1', code: 'C-1', session_id: SESSION_ID, column: 'HumanReview' });
    render(
      <Viewport><CardDetailDrawer session={sessionWith(inReview)} card={inReview} client={client()} artifactsClient={null} invocations={[]} onInspectInvocation={noop} onClose={noop} initialTab="review" /></Viewport>,
    );
    expect(screen.getByTestId('card-detail-approve').hasAttribute('disabled')).toBe(false);
    // Offline, Approve is off behind the guard, as the Board's is (fix check 16).
    act(() => { useConnectionStore.setState({ reach: 'offline' }); });
    expect(screen.getByTestId('card-detail-approve').hasAttribute('disabled')).toBe(true);
    act(() => { useConnectionStore.setState({ reach: 'online' }); });
    fireEvent.click(screen.getByTestId('card-detail-send-back'));
    expect(screen.getByTestId('card-detail-send-back-submit').hasAttribute('disabled')).toBe(true);
    fireEvent.change(screen.getByTestId('card-detail-send-back-note'), { target: { value: 'Check the input on change' } });
    expect(screen.getByTestId('card-detail-send-back-submit').hasAttribute('disabled')).toBe(false);
  });
});
