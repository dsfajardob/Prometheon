import { sessionFailure } from '@prometheon/contracts';
import type { Session, SessionTurn, TurnId } from '@prometheon/contracts';

const inStepOrder = (a: SessionTurn, b: SessionTurn): number => a.round - b.round || a.order_index - b.order_index;

/**
 * The turn a session shows: the shared selection, except while the person has picked none, when
 * what needs them comes first: a step that waits for their answer, then a failed step (its agents
 * and why) rather than the step done before it or the step the session would run next (where the
 * daemon points `active_turn_id`, or nowhere, when it falls back on the first step). A step that
 * runs or failed stays shown when no step waits. `picked`: the person chose a turn of this
 * session. Pure.
 */
export function turnToShow(session: Session, selectedTurnId: TurnId | null, picked: boolean): SessionTurn | null {
  const selected = session.turns.find((t) => t.id === selectedTurnId) ?? null;
  if (picked || selected === null || selected.status === 'WaitingForYou') return selected;
  const waiting = session.turns.filter((t) => t.status === 'WaitingForYou').toSorted(inStepOrder)[0];
  if (waiting !== undefined) return waiting;
  if (selected.status === 'Running' || selected.status === 'Failed') return selected;
  // The first failed step in step order, the one the session's banner speaks for (also when the
  // daemon kept no failure record for it).
  const failed = session.turns.filter((t) => t.status === 'Failed').toSorted(inStepOrder);
  return sessionFailure(session)?.turn ?? failed[0] ?? selected;
}
