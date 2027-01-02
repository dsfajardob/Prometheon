import { useMemo } from 'react';
import type { CardId, OpenGate, Session } from '@prometheon/contracts';
import { selectPendingByCard, useQuestionStore, useSessionStore } from '@prometheon/domain';
import type { BoardFactsContext } from './types';

/** The first open gate of each card of the session. */
export function cardGatesOf(gates: readonly OpenGate[] | null, sessionId: string): ReadonlyMap<CardId, OpenGate> {
  const byCard = new Map<CardId, OpenGate>();
  for (const gate of gates ?? []) {
    if (gate.session_id === sessionId && gate.card_id != null && !byCard.has(gate.card_id)) byCard.set(gate.card_id, gate);
  }
  return byCard;
}

/**
 * What the card facts (`cardNeedsYou`, `cardIsRunning`…) read about a session: its status, the
 * cards its active nodes work on, the questions pending per card and the gate open for each card.
 * The Board and the session header read them here, so they count the same cards.
 */
export function useCardFacts(session: Session): BoardFactsContext {
  const gates = useSessionStore((state) => state.gates);
  const pendingQuestions = useQuestionStore(selectPendingByCard(session.id));
  const gateByCardId = useMemo(() => cardGatesOf(gates, session.id), [gates, session.id]);
  const workedNow = useMemo<ReadonlySet<CardId> | null>(
    () => (session.active_nodes == null ? null : new Set(session.active_nodes.flatMap((n) => n.card_ids))),
    [session.active_nodes],
  );
  return useMemo<BoardFactsContext>(
    () => ({ sessionStatus: session.status, workedNow, pendingQuestions, gateByCardId }),
    [session.status, workedNow, pendingQuestions, gateByCardId],
  );
}
