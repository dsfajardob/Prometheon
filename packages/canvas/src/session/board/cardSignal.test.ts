import { describe, expect, it } from 'vitest';
import type { CardMoveReason, FailureInfo, GateKind, OpenGate, SessionCard } from '@prometheon/contracts';
import { makeCard } from '@prometheon/domain/testing';
import { timelineTone } from '../timelineTone';
import { cardSignal } from './cardSignal';
import type { CardSignal, CardSignalInput } from './cardSignal';

const FAILURE: FailureInfo = { kind: 'cli_exit', summary: 'The CLI stopped', retryable: true, at_utc_ms: 1 };

function gate(kind: GateKind): OpenGate {
  return { gate_id: 'gat_1', session_id: 'ses_fixture_1', kind, version: 1, prompt: 'Decide', card_id: 'crd_C-1', opened_at_utc_ms: 1 };
}

function input(card: SessionCard, more: Partial<CardSignalInput> = {}): CardSignalInput {
  return {
    card, pendingQuestions: 0, gate: null, failure: null, move: null, waitingToResume: false, canRedo: true,
    landing: null, retest: null, live: false, lightLabel: 'Working', ...more,
  };
}

/** Kind, tone, test id of the words, the action's id and test id. */
function said(signal: CardSignal | null): readonly (string | null)[] | null {
  return signal === null ? null : [signal.kind, signal.tone, signal.testId, signal.action?.id ?? null, signal.action?.testId ?? null];
}

describe('the signal line (W8-BOARD §5.4)', () => {
  it('says one row of the priority table, each with its tone and its one action', () => {
    const inProgress = makeCard({ column: 'InProgress' });
    const rows: readonly (readonly [string, CardSignalInput, readonly (string | null)[]])[] = [
      ['1 a question', input(inProgress, { pendingQuestions: 2 }), ['question', 'warning', null, 'answer', 'board-card-question-C-1']],
      ['2 a chat return', input(makeCard({ column: 'InProgress', pending_chat_return: 'Split it' })), ['chat_return', 'warning', 'board-chat-return-request-C-1', 'return_to_backlog', 'board-confirm-chat-return-C-1']],
      ['3 a card review', input(makeCard({ column: 'HumanReview' }), { gate: gate('approve_card') }), ['review', 'warning', null, 'review', 'board-review-C-1']],
      ['3 another review', input(makeCard({ column: 'HumanReview' }), { gate: gate('approve_output') }), ['review', 'warning', null, 'approve', 'board-approve-C-1']],
      ['4 a chat draft', input(makeCard({ chat_draft: true })), ['draft', 'warning', 'board-card-chat-draft-C-1', 'accept_draft', 'board-accept-draft-C-1']],
      ['5 a failure', input(inProgress, { failure: FAILURE }), ['failure', 'error', 'board-card-failure-C-1', null, null]],
      ['6 sent back', input(inProgress, { move: { reason: 'sent_back', comment: 'Fix the test' } }), ['move', timelineTone({ kind: 'card', entry: { kind: 'Moved', label: '', column: 'InProgress', reason: 'sent_back' } }), 'board-card-move-C-1', null, null]],
      ['6 a blocked merge', input(makeCard({ column: 'Blocked' }), { move: { reason: 'merge_blocked', comment: null } }), ['move', timelineTone({ kind: 'card', entry: { kind: 'Moved', label: '', column: 'Blocked', reason: 'merge_blocked' } }), 'board-card-move-C-1', 'retry_merge', 'board-retry-merge-C-1']],
      ['7 a failed re-test', input(makeCard({ column: 'Done' }), { retest: { state: 'failed', text: 'Re-test failed' } }), ['retest', 'warning', 'board-card-retest-C-1', null, null]],
      ['7 a running re-test', input(makeCard({ column: 'Done' }), { retest: { state: 'running', text: 'Re-testing' } }), ['retest', 'normal', 'board-card-retest-C-1', null, null]],
      ['8 waiting to resume', input(inProgress, { waitingToResume: true }), ['waiting', 'warning', 'board-card-waiting-C-1', null, null]],
      ['9 taken back', input(makeCard({ column: 'Done', taken_back_delivery_id: 'dlv_1' })), ['taken_back', 'warning', 'board-card-taken-back-C-1', 'back_to_backlog', 'board-backlog-C-1']],
      ['9 taken back, no round left', input(makeCard({ column: 'Done', taken_back_delivery_id: 'dlv_1' }), { canRedo: false }), ['taken_back', 'warning', 'board-card-taken-back-C-1', null, null]],
      ['10 landed', input(makeCard({ column: 'Done' }), { landing: { state: 'on', text: 'on main' } }), ['landing', 'success', 'board-card-landing-C-1', null, null]],
      ['10 held', input(makeCard({ column: 'Done' }), { landing: { state: 'held', text: 'held' } }), ['landing', 'warning', 'board-card-landing-C-1', null, null]],
      ['10 waits', input(makeCard({ column: 'Done' }), { landing: { state: 'waits', text: 'lands after Integration' } }), ['landing', 'normal', 'board-card-landing-C-1', null, null]],
      ['11 worked on now', input(inProgress, { live: true }), ['live', 'normal', null, null, null]],
      ['12 the last move', input(inProgress, { move: { reason: 'started', comment: 'Picked up' } }), ['last_move', 'normal', 'board-card-last-move-C-1', null, null]],
    ];
    for (const [row, given, expected] of rows) expect([row, said(cardSignal(given))]).toEqual([row, expected]);
    // Nothing to say: no line.
    expect(cardSignal(input(inProgress))).toBeNull();
    expect(cardSignal(input(inProgress, { move: { reason: 'started', comment: null } }))).toBeNull();
  });

  it('breaks ties by the table: a question beats a failure, a failure beats live activity', () => {
    const card = makeCard({ column: 'InProgress' });
    expect(cardSignal(input(card, { pendingQuestions: 1, failure: FAILURE }))?.kind).toBe('question');
    expect(cardSignal(input(card, { failure: FAILURE, live: true }))?.kind).toBe('failure');
    expect(cardSignal(input(card, { live: true, move: { reason: 'started', comment: 'x' } }))?.kind).toBe('live');
    // A chat return on the Backlog or in Done is not asked of the person.
    expect(cardSignal(input(makeCard({ column: 'Done', pending_chat_return: 'x' })))).toBeNull();
  });

  it('takes the tone of a move from the timeline rule, and says the words with the comment', () => {
    const reasons: readonly CardMoveReason[] = ['sent_back', 'findings_returned', 'sent_back_to_fix', 'returned'];
    for (const reason of reasons) {
      const signal = cardSignal(input(makeCard({ column: 'InProgress' }), { move: { reason, comment: 'Because' } }));
      expect(signal?.tone).toBe(timelineTone({ kind: 'card', entry: { kind: 'Moved', label: '', column: 'InProgress', reason } }));
      expect(signal?.text.endsWith(' · Because')).toBe(true);
    }
    const blocked = cardSignal(input(makeCard({ column: 'Blocked' }), { move: { reason: 'merge_blocked', comment: 'Conflict in a.ts' } }));
    expect(blocked?.text).toContain('Conflict in a.ts');
    expect(blocked?.text).toContain('tried again when the session goes on');
  });

  it('says the light while live and the chat return with what was asked', () => {
    expect(cardSignal(input(makeCard({ column: 'InProgress' }), { live: true, lightLabel: 'Working' }))?.text).toBe('Working');
    expect(cardSignal(input(makeCard({ column: 'InProgress', pending_chat_return: 'Split it' })))?.text).toBe('Chat asked to return this running card to the Backlog · Split it');
  });
});
