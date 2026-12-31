import type { Session, SessionTurn } from '@prometheon/contracts';
import type { RunningInvocation } from '@prometheon/domain';

import { launchedStep } from './SessionTurnLine';

/** Where a step's conversation is while it runs: turn `now` of `total`. */
export interface ConversationTurnNow {
  readonly now: number;
  readonly total: number;
}

const COPY = /^(.+)__turn(\d+)$/;

/**
 * The turn a step's conversation (`conversation_turns` of two or more, its agents joined by talk
 * lines or Conversation edges) is on while one of its agents runs, read from the running agent's
 * node: a later turn's own node names its turn (`<node>__turn<t>`), and the agents' first turns
 * follow their lines', then their edges', order. The same rules as the engine's `session_engine/conversation.rs`. `null` when the step
 * talks for fewer than two turns or none of its turns runs now.
 */
export function conversationTurnNow(
  session: Session,
  turn: SessionTurn,
  running: readonly RunningInvocation[],
): ConversationTurnNow | null {
  const step = launchedStep(session, turn);
  const total = step?.conversation_turns ?? 0;
  const flow = session.launch_snapshot?.flow;
  if (step === undefined || flow === undefined || total < 2 || step.conversations_allowed === false) return null;
  const agents = new Set(
    flow.agents.filter((a) => a.turn_id === step.id && a.enabled !== false).map((a) => a.node_id),
  );
  const speakers: string[] = [];
  const lines = (flow.talk_lines ?? [])
    .filter((line) => (line.turn_id == null || line.turn_id === step.id) && line.enabled !== false)
    .map((line) => [line.from_node, line.to_node] as const);
  const edges = flow.connections
    .filter((c) => c.interaction === 'Conversation')
    .map((c) => [c.from_node, c.to_node] as const);
  for (const [from, to] of [...lines, ...edges]) {
    if (from === to || !agents.has(from) || !agents.has(to)) continue;
    for (const id of [from, to]) if (!speakers.includes(id)) speakers.push(id);
  }
  if (speakers.length < 2) return null;
  let now = 0;
  for (const r of running) {
    if (r.turnId !== turn.id || r.kind === 'consult' || r.nodeId === null) continue;
    const copy = COPY.exec(r.nodeId);
    const at = copy === null ? speakers.indexOf(r.nodeId) + 1 : Number(copy[2]);
    if (at > 0 && at <= total) now = Math.max(now, at);
  }
  return now === 0 ? null : { now, total };
}
