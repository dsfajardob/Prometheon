import type { CardMoveReason, FailureInfo, OpenGate, SessionCard } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import type { CardLanding, CardRetestLine } from '../cardLanding';
import { timelineTone } from '../timelineTone';
import type { TimelineTone } from '../timelineTone';
import { cardTakenBack } from './cardFacts';
import type { CardActionId } from './types';

function tr(key: MessageKey, params?: MessageParams): string {
  return translate(getLocale(), key, { backlog: translate(getLocale(), 'board.column.backlog'), ...params });
}

/** Why a card moved, in the words a person uses; a new reason fails the build until it has words. */
export function moveReasonWords(reason: CardMoveReason): string {
  switch (reason) {
    case 'finished': return tr('session.done');
    case 'requeued': return tr('board.move.requeued');
    case 'sent_back_to_fix': return tr('board.move.sentBackToFix');
    case 'merge_blocked': return tr('board.move.mergeBlocked');
    case 'returned': return tr('board.move.returned');
    case 'started': return tr('board.move.started');
    case 'checking': return tr('board.light.checked');
    case 'findings_returned': return tr('board.move.findingsReturned');
    case 'passed_checks': return tr('board.move.passedChecks');
    case 'checks_not_passed': return tr('board.light.qaNotPassed');
    case 'next_round': return tr('board.move.nextRound');
    case 'failed': return tr('board.move.failed');
    case 'sent_back': return tr('board.sendBack.done');
    case 'prerequisite_blocked': return tr('board.move.prerequisiteBlocked');
    default: return reason satisfies never;
  }
}

/**
 * Whether a card's last move earns its own line: always with a comment; without one only when the
 * reason says why the card is where it is, never when it repeats the column or the QA badge.
 */
export function lastMoveAddsSomething(reason: CardMoveReason, comment: string | null): boolean {
  if (comment !== null) return true;
  switch (reason) {
    case 'returned': case 'requeued': case 'sent_back': case 'sent_back_to_fix': case 'findings_returned':
    case 'next_round': case 'merge_blocked': case 'prerequisite_blocked': case 'failed':
      return true;
    case 'started': case 'checking': case 'finished': case 'passed_checks': case 'checks_not_passed':
      return false;
    default: return reason satisfies never;
  }
}

/** The moves whose reason and comment the card keeps showing: it went back for something. */
const SENT_BACK_REASONS: ReadonlySet<CardMoveReason> = new Set<CardMoveReason>(['sent_back', 'findings_returned', 'sent_back_to_fix', 'returned']);

/** Which row of the signal table spoke, highest first. */
export type CardSignalKind =
  | 'question' | 'chat_return' | 'review' | 'draft' | 'failure' | 'move'
  | 'retest' | 'waiting' | 'taken_back' | 'landing' | 'live' | 'last_move';

/** The timeline's tones, and the colour of work that landed. */
export type CardSignalTone = TimelineTone | 'success';

/** The one action a card shows on its face, at the end of its signal line. */
export interface CardSignalAction {
  readonly id: CardActionId;
  readonly label: string;
  readonly testId: string;
  /** Approve keeps its success tint and waits while the app is offline. */
  readonly approve?: boolean;
}

/** The one line a card says about itself now. */
export interface CardSignal {
  readonly kind: CardSignalKind;
  readonly tone: CardSignalTone;
  /** The whole line, for its tooltip and the card's spoken name. */
  readonly text: string;
  /** The test id of the words (the line itself is `board-card-signal-<code>`). */
  readonly testId: string | null;
  readonly action: CardSignalAction | null;
  /** `data-retest` / `data-landing` of rows 7 and 10. */
  readonly state: string | null;
}

/** What the signal needs to know beyond the card. */
export interface CardSignalInput {
  readonly card: SessionCard;
  readonly pendingQuestions: number;
  /** The gate open for this card (a review), if any. */
  readonly gate: OpenGate | null;
  readonly failure: FailureInfo | null;
  /** The last move into the card's own column, if the log has one. */
  readonly move: { readonly reason: CardMoveReason | null; readonly comment: string | null } | null;
  readonly waitingToResume: boolean;
  readonly canRedo: boolean;
  readonly landing: CardLanding | null;
  readonly retest: CardRetestLine | null;
  /** Worked on now, with a run to follow (the live line needs one). */
  readonly live: boolean;
  /** The words of the card's light, said while live and nothing live is known yet. */
  readonly lightLabel: string;
}

function signal(kind: CardSignalKind, tone: CardSignalTone, text: string, testId: string | null, action: CardSignalAction | null = null, state: string | null = null): CardSignal {
  return { kind, tone, text, testId, action, state };
}

/**
 * The first line of the priority table that applies (W8-BOARD §5.4), or `null` when the card has
 * nothing to say. Its tone is the timeline's rule, so a card and its timeline never disagree.
 */
export function cardSignal(input: CardSignalInput): CardSignal | null {
  const { card, gate } = input;
  const code = card.code;
  if (input.pendingQuestions > 0) {
    return signal('question', 'warning', tr('board.waitsForAnswer'), null, { id: 'answer', label: tr('board.answer'), testId: `board-card-question-${code}` });
  }
  if (card.pending_chat_return != null && card.column !== 'Backlog' && card.column !== 'Done') {
    const said = card.pending_chat_return.trim();
    const text = said.length > 0 ? `${tr('board.chatReturn')} · ${said}` : tr('board.chatReturn');
    return signal('chat_return', 'warning', text, `board-chat-return-request-${code}`, { id: 'return_to_backlog', label: `${tr('board.return')}…`, testId: `board-confirm-chat-return-${code}` });
  }
  if (gate !== null) {
    const action: CardSignalAction = gate.kind === 'approve_card'
      ? { id: 'review', label: tr('turn.review'), testId: `board-review-${code}` }
      : { id: 'approve', label: tr('board.approve'), testId: `board-approve-${code}`, approve: true };
    return signal('review', 'warning', tr('board.signal.review'), null, action);
  }
  if (card.column === 'Backlog' && card.chat_draft === true) {
    return signal('draft', 'warning', tr('board.chatDraft'), `board-card-chat-draft-${code}`, { id: 'accept_draft', label: tr('board.accept'), testId: `board-accept-draft-${code}` });
  }
  if (input.failure !== null) {
    return signal('failure', 'error', tr('timeline.tone.error'), `board-card-failure-${code}`);
  }
  const reason = input.move?.reason ?? null;
  const comment = input.move?.comment ?? null;
  if (reason !== null && (card.column === 'Blocked' || SENT_BACK_REASONS.has(reason))) {
    const tone = timelineTone({ kind: 'card', entry: { kind: 'Moved', label: '', column: card.column, reason } });
    const text = comment !== null ? `${moveReasonWords(reason)} · ${comment}` : moveReasonWords(reason);
    const retry = card.column === 'Blocked' && reason === 'merge_blocked';
    return signal('move', tone, retry ? `${text}. ${tr('board.mergeRetried')}` : text, `board-card-move-${code}`, retry ? { id: 'retry_merge', label: tr('board.retryMerge'), testId: `board-retry-merge-${code}` } : null);
  }
  if (input.retest !== null) {
    return signal('retest', input.retest.state === 'failed' ? 'warning' : 'normal', input.retest.text, `board-card-retest-${code}`, null, input.retest.state);
  }
  if (input.waitingToResume) {
    return signal('waiting', 'warning', tr('board.waitingToResume'), `board-card-waiting-${code}`);
  }
  if (cardTakenBack(card)) {
    return signal('taken_back', 'warning', tr('board.takenBackOne'), `board-card-taken-back-${code}`,
      input.canRedo ? { id: 'back_to_backlog', label: tr('board.backTo'), testId: `board-backlog-${code}` } : null);
  }
  if (input.landing !== null) {
    const tone: CardSignalTone = input.landing.state === 'on' ? 'success' : input.landing.state === 'held' ? 'warning' : 'normal';
    return signal('landing', tone, input.landing.text, `board-card-landing-${code}`, null, input.landing.state);
  }
  if (input.live) {
    return signal('live', 'normal', input.lightLabel, null);
  }
  if (reason !== null && lastMoveAddsSomething(reason, comment)) {
    return signal('last_move', 'normal', comment !== null ? `${moveReasonWords(reason)} · ${comment}` : moveReasonWords(reason), `board-card-last-move-${code}`);
  }
  return null;
}
