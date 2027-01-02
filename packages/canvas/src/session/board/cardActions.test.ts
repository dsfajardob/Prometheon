import { describe, expect, it } from 'vitest';
import type { GateKind, OpenGate, SessionCard } from '@prometheon/contracts';
import { makeCard } from '@prometheon/domain/testing';
import { actionForKey, CARD_ACTION_GROUPS, cardActionList } from './cardActions';
import type { CardActionContext } from './cardActions';
import type { CardActionId } from './types';

function gate(kind: GateKind, more: Partial<OpenGate> = {}): OpenGate {
  return { gate_id: 'gat_1', session_id: 'ses_fixture_1', kind, version: 1, prompt: 'Decide', card_id: 'crd_C-1', opened_at_utc_ms: 1, ...more };
}

function ctx(card: SessionCard, more: Partial<CardActionContext> = {}): CardActionContext {
  return { card, cards: [card], gate: null, pendingQuestions: 0, selectGateOpen: false, ticked: false, canRedo: true, moveReason: null, ...more };
}

function offered(context: CardActionContext): readonly CardActionId[] {
  return cardActionList(context).map((item) => item.id);
}

describe('the card menu (W8-BOARD §5.8)', () => {
  it('offers, for each stage and flag, what the Board allows', () => {
    const rows: readonly (readonly [string, CardActionContext, readonly CardActionId[]])[] = [
      ['Backlog', ctx(makeCard()), ['open', 'edit', 'copy_key', 'delete']],
      ['Backlog, another waits for it', ctx(makeCard(), { cards: [makeCard(), makeCard({ code: 'C-2', depends_on_codes: ['C-1'] })] }), ['open', 'edit', 'copy_key']],
      ['Backlog, held for the round', ctx(makeCard({ chosen_for_round: true })), ['open', 'copy_key', 'take_out_of_round']],
      ['Backlog, ticked in an open selection', ctx(makeCard(), { selectGateOpen: true, ticked: true }), ['open', 'choose', 'copy_key']],
      ['Backlog, a selection is open', ctx(makeCard(), { selectGateOpen: true }), ['open', 'edit', 'choose', 'copy_key', 'delete']],
      ['Backlog, a chat draft', ctx(makeCard({ chat_draft: true }), { selectGateOpen: true }), ['open', 'accept_draft', 'edit', 'copy_key', 'delete']],
      ['In progress with a branch', ctx(makeCard({ column: 'InProgress', branch_name: 'b' })), ['open', 'view_changes', 'copy_key', 'copy_branch', 'return_to_backlog']],
      ['In progress, a chat return asked', ctx(makeCard({ column: 'InProgress', pending_chat_return: 'x' })), ['open', 'keep_running', 'copy_key', 'return_to_backlog']],
      ['In progress, a question waits', ctx(makeCard({ column: 'InProgress' }), { pendingQuestions: 1 }), ['open', 'answer', 'copy_key', 'return_to_backlog']],
      ['Integration card', ctx(makeCard({ column: 'InProgress', kind: 'integration' })), ['open', 'copy_key']],
      ['Review, a card gate', ctx(makeCard({ column: 'HumanReview' }), { gate: gate('approve_card') }), ['open', 'review', 'copy_key', 'return_to_backlog']],
      ['Review, an output gate', ctx(makeCard({ column: 'HumanReview' }), { gate: gate('approve_output') }), ['open', 'approve', 'send_back', 'copy_key', 'return_to_backlog']],
      ['Review, a gate that cannot send back', ctx(makeCard({ column: 'HumanReview' }), { gate: gate('approve_output', { sends_back: false }) }), ['open', 'approve', 'copy_key', 'return_to_backlog']],
      ['Blocked on a merge', ctx(makeCard({ column: 'Blocked' }), { moveReason: 'merge_blocked' }), ['open', 'copy_key', 'return_to_backlog', 'retry_merge']],
      ['Done without a merged diff', ctx(makeCard({ column: 'Done', branch_name: 'b' })), ['open', 'copy_key', 'copy_branch']],
      ['Done, taken back', ctx(makeCard({ column: 'Done', taken_back_delivery_id: 'dlv_1' })), ['open', 'copy_key', 'back_to_backlog']],
      ['Done, taken back, no round left', ctx(makeCard({ column: 'Done', taken_back_delivery_id: 'dlv_1' }), { canRedo: false }), ['open', 'copy_key']],
    ];
    for (const [row, context, expected] of rows) expect([row, offered(context)]).toEqual([row, expected]);
  });

  it('keeps the groups in menu order, names the keys and marks Delete as destructive and last', () => {
    const items = cardActionList(ctx(makeCard(), { selectGateOpen: true }));
    const groups = items.map((item) => CARD_ACTION_GROUPS.indexOf(item.group));
    expect(groups).toEqual([...groups].sort((a, b) => a - b));
    expect(items.map((item) => [item.id, item.keys ?? []])).toEqual([['open', ['Enter']], ['edit', ['E']], ['choose', ['X']], ['copy_key', []], ['delete', []]]);
    expect(items.at(-1)).toMatchObject({ id: 'delete', destructive: true, testId: 'board-delete-C-1' });
    expect(items.map((item) => item.label)).toEqual(['Open card', 'Edit', 'Choose for this round', 'Copy card key', 'Delete…']);
    expect(cardActionList(ctx(makeCard(), { selectGateOpen: true, ticked: true })).find((item) => item.id === 'choose')?.label).toBe('Take the tick off');
  });

  it('keeps the test ids the Board used, and disables what waits for the daemon', () => {
    const review = cardActionList(ctx(makeCard({ column: 'HumanReview', pending_chat_return: 'x' }), { gate: gate('approve_output'), busy: new Set<CardActionId>(['approve', 'send_back']) }));
    expect(review.map((item) => [item.testId, item.disabled === true])).toEqual([
      ['board-open-C-1', false], ['board-menu-approve-C-1', true], ['board-send-back-C-1', true], ['board-dismiss-chat-return-C-1', false],
      ['board-copy-key-C-1', false], ['board-return-C-1', false],
    ]);
  });

  it('finds the action of a key among the items offered', () => {
    const held = cardActionList(ctx(makeCard({ chosen_for_round: true })));
    expect(actionForKey(held, 'b')?.id).toBe('take_out_of_round');
    expect(actionForKey(held, 'e')).toBeNull();
    expect(actionForKey(cardActionList(ctx(makeCard({ column: 'InProgress' }))), 'B')?.id).toBe('return_to_backlog');
    expect(actionForKey(cardActionList(ctx(makeCard())), 'Enter')?.id).toBe('open');
  });
});
