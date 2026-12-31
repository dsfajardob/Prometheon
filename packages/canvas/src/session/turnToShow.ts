import { sessionFailure } from '@prometheon/contracts';
import type { Session, SessionTurn, TurnId } from '@prometheon/contracts';

/**
 * The turn a session shows: the shared selection, except that after a step failed, while the
 * person has picked none, it is the failed step (its agents and why) rather than the step the
 * session would run next (where the daemon points `active_turn_id`). `picked`: the person chose a
 * turn of this session. Pure.
 */
export function turnToShow(session: Session, selectedTurnId: TurnId | null, picked: boolean): SessionTurn | null {
  const selected = session.turns.find((t) => t.id === selectedTurnId) ?? null;
  if (picked || selected === null || selected.status !== 'Pending') return selected;
  // The first failed step in step order, the one the session's banner speaks for (also when the
  // daemon kept no failure record for it).
  const failed = session.turns
    .filter((t) => t.status === 'Failed')
    .toSorted((a, b) => a.round - b.round || a.order_index - b.order_index);
  return sessionFailure(session)?.turn ?? failed[0] ?? selected;
}
