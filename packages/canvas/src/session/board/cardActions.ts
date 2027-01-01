import { gateCanSendBack } from '@prometheon/contracts';
import type { CardMoveReason, OpenGate, SessionCard } from '@prometheon/contracts';
import { cardDeletable, cardHasDiff } from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { cardTakenBack } from './cardFacts';
import type { CardActionGroup, CardActionId, CardActionItem } from './types';

function tr(key: MessageKey, params?: MessageParams): string {
  return translate(getLocale(), key, { backlog: translate(getLocale(), 'board.column.backlog'), ...params });
}

/** What the rules need beyond the card. */
export interface CardActionContext {
  readonly card: SessionCard;
  /** Every card of the session (a card another waits for cannot be deleted). */
  readonly cards: readonly SessionCard[];
  readonly gate: OpenGate | null;
  readonly pendingQuestions: number;
  /** A selection gate is open: Backlog cards can be ticked for the round. */
  readonly selectGateOpen: boolean;
  /** The card is ticked in the open selection (not yet sent). */
  readonly ticked: boolean;
  readonly canRedo: boolean;
  /** The reason of the last move into the card's own column. */
  readonly moveReason: CardMoveReason | null;
  /** The ids of actions that wait for an answer of the daemon. */
  readonly busy?: ReadonlySet<CardActionId> | undefined;
}

export const CARD_ACTION_GROUPS: readonly CardActionGroup[] = ['open', 'decide', 'edit', 'move', 'danger'];

/**
 * Every action of a card, grouped in menu order (W8-BOARD §5.8): the `…` button, right-click, the
 * keys and the panel read this one list. The rules are the Board's own: a person moves a card only
 * back to the Backlog, edits and deletes only Backlog cards, and a held card can only be taken out.
 */
export function cardActionList(ctx: CardActionContext): readonly CardActionItem[] {
  const { card, gate } = ctx;
  const code = card.code;
  const inBacklog = card.column === 'Backlog';
  const held = inBacklog && card.chosen_for_round === true;
  const integration = card.kind === 'integration';
  const items: CardActionItem[] = [];
  const add = (id: CardActionId, group: CardActionGroup, label: string, testId: string, extra: Pick<CardActionItem, 'keys' | 'destructive'> = {}): void => {
    const disabled = ctx.busy?.has(id) === true;
    items.push({ id, group, label, testId, ...extra, ...(disabled ? { disabled } : {}) });
  };

  add('open', 'open', tr('board.menu.open'), `board-open-${code}`, { keys: ['Enter'] });
  if (!held && cardHasDiff(card)) add('view_changes', 'open', tr('board.viewChanges'), `board-view-changes-${code}`, { keys: ['D'] });

  if (ctx.pendingQuestions > 0) add('answer', 'decide', tr('board.answer'), `board-menu-answer-${code}`);
  if (gate !== null && gate.kind === 'approve_card') add('review', 'decide', tr('turn.review'), `board-menu-review-${code}`);
  if (gate !== null && gate.kind !== 'approve_card') {
    add('approve', 'decide', tr('board.approve'), `board-menu-approve-${code}`);
    if (gateCanSendBack(gate)) add('send_back', 'decide', `${tr('board.sendBack')}…`, `board-send-back-${code}`);
  }
  if (inBacklog && card.chat_draft === true) add('accept_draft', 'decide', tr('board.accept'), `board-menu-accept-draft-${code}`);
  if (card.pending_chat_return != null && !inBacklog && card.column !== 'Done') add('keep_running', 'decide', tr('board.keepRunning'), `board-dismiss-chat-return-${code}`);

  // A ticked card waits for the round to start: it is not edited meanwhile.
  if (inBacklog && !held && !ctx.ticked) add('edit', 'edit', tr('board.edit'), `board-edit-${code}`, { keys: ['E'] });
  if (ctx.selectGateOpen && inBacklog && card.chat_draft !== true) {
    add('choose', 'edit', tr(ctx.ticked ? 'board.menu.unchoose' : 'board.menu.choose'), `board-menu-choose-${code}`, { keys: ['X'] });
  }
  add('copy_key', 'edit', tr('board.menu.copyKey'), `board-copy-key-${code}`);
  if (card.branch_name != null && card.branch_name !== '') add('copy_branch', 'edit', tr('board.menu.copyBranch'), `board-copy-branch-${code}`);

  if (!inBacklog && card.column !== 'Done' && !integration) add('return_to_backlog', 'move', `${tr('board.returnTo')}…`, `board-return-${code}`, { keys: ['B'] });
  if (held) add('take_out_of_round', 'move', tr('board.takeOutOfRound'), `board-return-${code}`, { keys: ['B'] });
  if (card.column === 'Blocked' && ctx.moveReason === 'merge_blocked') add('retry_merge', 'move', tr('board.retryMerge'), `board-menu-retry-merge-${code}`);
  if (cardTakenBack(card) && ctx.canRedo) add('back_to_backlog', 'move', tr('board.backTo'), `board-menu-backlog-${code}`);

  if (inBacklog && !held && !ctx.ticked && cardDeletable(card, ctx.cards)) {
    add('delete', 'danger', `${tr('summary.delete')}…`, `board-delete-${code}`, { destructive: true });
  }
  return items;
}

/** The action a key runs on a card, when the card offers it (`B` returns or takes out). */
export function actionForKey(items: readonly CardActionItem[], key: string): CardActionItem | null {
  const upper = key.length === 1 ? key.toUpperCase() : key;
  return items.find((item) => item.keys?.includes(upper) === true) ?? null;
}
