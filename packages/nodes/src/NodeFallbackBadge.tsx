import { createContext, useContext } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type {
  AgentProfile, HarnessId, InvocationMove, InvocationRecord, LimitHoldReason, LimitHoldSummary, NodeRunStatus,
} from '@prometheon/contracts';
import { Badge, useInvocationRecord } from '@prometheon/ui';

type LoadInvocation = (invocationId: string) => Promise<InvocationRecord>;

interface LimitHoldsValue {
  readonly holds: readonly LimitHoldSummary[];
  readonly loadInvocation: LoadInvocation | null;
}

/** The CLIs held on a limit, as the app shell last read them (`GET /api/limits`). */
const LimitHoldsContext = createContext<LimitHoldsValue>({ holds: [], loadInvocation: null });

export function LimitHoldsProvider(props: {
  readonly holds: readonly LimitHoldSummary[];
  /** Reads an invocation's recorded move (`GET /api/invocations/{id}`); null fetches nothing. */
  readonly loadInvocation?: LoadInvocation | null | undefined;
  readonly children: ReactNode;
}): ReactElement {
  const { holds, loadInvocation = null } = props;
  return <LimitHoldsContext.Provider value={{ holds, loadInvocation }}>{props.children}</LimitHoldsContext.Provider>;
}

export function useLimitHolds(): readonly LimitHoldSummary[] {
  return useContext(LimitHoldsContext).holds;
}

export function limitReasonLabel(why: LimitHoldReason): string {
  switch (why) {
    case 'quota': return 'out of quota';
    case 'outage': return 'CLI outage';
    case 'login_gone': return 'signed out';
    default: return why satisfies never;
  }
}

export function findHold(holds: readonly LimitHoldSummary[], harnessId: HarnessId): LimitHoldSummary | undefined {
  return holds.find((h) => h.harness_id === harnessId);
}

/** Why an invocation moved, as the engine's `limit_why_for` maps its error class. */
function moveReason(reason: InvocationMove['reason']): LimitHoldReason | null {
  if (reason === 'rate_limit') return 'quota';
  return reason === 'local_server_unreachable' ? 'outage' : null;
}

export interface NodeFallbackState {
  /** The model the run moved to, as its invocation recorded it; `null` when not known yet. */
  readonly model: string | null;
  /** On a fallback, or waiting for its own CLI. */
  readonly moved: boolean;
  readonly why: LimitHoldReason | null;
}

/**
 * Whether the agent runs on a fallback or waits for its own CLI. The model comes from the
 * invocation's recorded move only, never from a guess at the agent's fallback list.
 */
export function describeNodeFallback(
  agent: AgentProfile | undefined,
  holds: readonly LimitHoldSummary[],
  move: InvocationMove | null = null,
): NodeFallbackState | null {
  const movedBy = agent === undefined ? undefined : holds.find((h) => h.moved_agents.includes(agent.id));
  if (move !== null) {
    const why = movedBy?.why ?? moveReason(move.reason);
    return { model: move.model.length > 0 ? move.model : move.harness_id, moved: true, why };
  }
  if (agent === undefined) return null;
  if (movedBy !== undefined) return { model: null, moved: true, why: movedBy.why };
  const waiting = holds.find((h) => h.waiting.some((w) => w.agent_id === agent.id));
  return waiting === undefined ? null : { model: null, moved: false, why: waiting.why };
}

export function NodeFallbackBadge(props: {
  readonly agent: AgentProfile | undefined;
  readonly testId: string;
  /** The node's latest invocation; its stored record names the model it moved to. */
  readonly invocationId?: string | null | undefined;
  /** The node's status: the record is read once it ends, and again at each later status. */
  readonly status?: NodeRunStatus | undefined;
}): ReactElement | null {
  const { holds, loadInvocation } = useContext(LimitHoldsContext);
  const record = useInvocationRecord(props.invocationId ?? null, loadInvocation, props.status);
  const state = describeNodeFallback(props.agent, holds, record?.moved ?? null);
  if (state === null) return null;
  const why = state.why !== null ? ` · ${limitReasonLabel(state.why)}` : '';
  const text = !state.moved ? `Waiting${why}` : `On ${state.model ?? 'a fallback'}${why}`;
  const from = record?.moved != null ? ` (meant for ${record.moved.meant_model || record.moved.meant_harness_id})` : '';
  return (
    <Badge tone="warning" testId={props.testId} title={`${text}${from}`} className="max-w-full truncate px-1.5 py-0 text-[11px]">
      {text}
    </Badge>
  );
}
