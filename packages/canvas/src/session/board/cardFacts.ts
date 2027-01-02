import type { CardId, SessionCard, SessionStatus } from '@prometheon/contracts';
import type { MessageKey } from '@prometheon/ui';
import type { BoardFactsContext, BoardTone } from './types';

/** A card's status light: its tone and the words that say it. */
export interface CardLight { readonly tone: BoardTone; readonly label: MessageKey }

/** Session statuses in which the run works on cards: only then is a card's light live. */
const SESSION_RUNS: ReadonlySet<SessionStatus> = new Set<SessionStatus>(['Running', 'NeedsYou', 'Pausing']);

/**
 * The status light, from what the card carries (its column, how its last attempt ended, the QA
 * flags), whether the session runs at all and the cards the daemon reports as worked on now
 * (`worked`: the card ids of the session's active nodes; `null` on an answer without them, where
 * the column decides). The one place that picks a card's tone.
 */
export function cardLight(card: SessionCard, status: SessionStatus, worked: ReadonlySet<CardId> | null): CardLight {
  const runs = SESSION_RUNS.has(status) && card.stopped_by == null;
  if (runs && worked?.has(card.id) === true) return { tone: 'running', label: card.column === 'ToTest' ? 'board.light.checked' : 'board.light.working' };
  if (card.qa_not_passed_flag === true && card.column !== 'Done') return { tone: 'warning', label: 'board.light.qaNotPassed' };
  switch (card.column) {
    case 'Done':
      return { tone: 'success', label: 'session.done' };
    case 'Blocked':
      return { tone: 'error', label: 'board.column.blocked' };
    case 'HumanReview':
      return { tone: 'warning', label: 'board.light.waitsForReview' };
    case 'InProgress':
    case 'ToTest':
      if (card.stopped_by != null) return { tone: 'idle', label: 'board.light.stoppedPartWay' };
      if (!SESSION_RUNS.has(status)) return { tone: 'idle', label: 'board.light.notRunning' };
      if (worked !== null) return { tone: 'idle', label: 'board.light.idle' };
      return { tone: 'running', label: card.column === 'ToTest' ? 'board.light.checked' : 'board.light.working' };
    case 'Backlog':
      return { tone: 'idle', label: 'board.light.waiting' };
    default:
      return card.column satisfies never;
  }
}

/**
 * Whether the card waits for the person: a question of its own is pending, a gate is open for
 * it, it is Blocked (a failed card lands there, and only the person moves it on), it asked (from
 * the chat) to go back to the Backlog while out of Backlog and Done, or it is a chat draft in the
 * Backlog. The one definition the Board's "Needs you" filter and the session header count with.
 */
export function cardNeedsYou(card: SessionCard, ctx: BoardFactsContext): boolean {
  if (card.column === 'Blocked') return true;
  if ((ctx.pendingQuestions[card.id] ?? 0) > 0) return true;
  if (ctx.gateByCardId.has(card.id)) return true;
  if (card.pending_chat_return != null && card.column !== 'Backlog' && card.column !== 'Done') return true;
  return card.column === 'Backlog' && card.chat_draft === true;
}

/** Whether the run works on the card now: its light is live. */
export function cardIsRunning(card: SessionCard, ctx: BoardFactsContext): boolean {
  return cardLight(card, ctx.sessionStatus, ctx.workedNow).tone === 'running';
}

/**
 * Whether the card's checks did not pass: the "QA not passed" flag it carries, or a re-test of
 * its work with what landed meanwhile that failed (to the person that is a failed check too).
 */
export function cardChecksFailed(card: SessionCard): boolean {
  return card.qa_not_passed_flag === true || card.retest?.state === 'Failed';
}

/** Whether a Done card's delivery was taken back. */
export function cardTakenBack(card: SessionCard): boolean {
  return card.column === 'Done' && card.taken_back_delivery_id != null;
}
