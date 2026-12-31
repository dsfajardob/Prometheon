import type { InvocationRecord, Session, TurnId } from '@prometheon/contracts';
import type { RunningInvocation } from '@prometheon/domain';
import type { InvocationContextView } from '@prometheon/inspectors';

/** What the session knows about an inspected invocation: the step it ran in and its agent's words. */
export interface InspectedInvocationFacts {
  /** The turn the invocation belongs to; `null`: not known (yet). */
  readonly turnId: TurnId | null;
  /** Whether that turn is one of this session's own turns now. */
  readonly turnInSession: boolean;
  readonly context: InvocationContextView;
}

/**
 * The step name, the agent's role and its model as the session shows them, for the inspector's
 * header; read from the invocation's record, else from the running list. Pure.
 */
export function inspectedInvocationFacts(
  session: Session,
  invocationId: string,
  records: readonly InvocationRecord[],
  running: readonly RunningInvocation[],
): InspectedInvocationFacts {
  const record = records.find((r) => r.id === invocationId);
  const live = record === undefined ? running.find((r) => r.invocationId === invocationId) : undefined;
  const turnId = record?.turn_id ?? live?.turnId ?? null;
  const agentId = record?.agent_id ?? live?.agentId ?? null;
  const turn = turnId === null ? undefined : session.turns.find((t) => t.id === turnId);
  const exec = turn?.agents.find((a) => a.agent_id != null && a.agent_id === agentId)
    ?? session.turns.flatMap((t) => t.agents).find((a) => a.agent_id != null && a.agent_id === agentId);
  return {
    turnId,
    turnInSession: turn !== undefined,
    context: {
      stepName: turn?.title ?? null,
      role: exec?.agent_role ?? null,
      modelLabel: exec?.model_label ?? null,
      agentName: exec?.agent_name ?? null,
    },
  };
}
