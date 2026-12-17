import { createContext, useContext } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { AgentProfile, HarnessId, LimitHoldReason, LimitHoldSummary } from '@prometheon/contracts';
import { Badge } from '@prometheon/ui';

/** The CLIs held on a limit, as the app shell last read them (`GET /api/limits`). */
const LimitHoldsContext = createContext<readonly LimitHoldSummary[]>([]);

export function LimitHoldsProvider(props: { readonly holds: readonly LimitHoldSummary[]; readonly children: ReactNode }): ReactElement {
  return <LimitHoldsContext.Provider value={props.holds}>{props.children}</LimitHoldsContext.Provider>;
}

export function useLimitHolds(): readonly LimitHoldSummary[] {
  return useContext(LimitHoldsContext);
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

export interface NodeFallbackState {
  /** The fallback model the agent runs on now; `null` while it waits for its own CLI. */
  readonly model: string | null;
  readonly why: LimitHoldReason;
}

/** Whether a hold moved the agent to a fallback (its first one on a CLI that is not held) or keeps it waiting. */
export function describeNodeFallback(agent: AgentProfile | undefined, holds: readonly LimitHoldSummary[]): NodeFallbackState | null {
  if (agent === undefined) return null;
  const moved = holds.find((h) => h.moved_agents.includes(agent.id));
  if (moved !== undefined) {
    const entry = (agent.ui_meta?.fallbacks ?? []).find((f) => findHold(holds, f.harness_id) === undefined);
    return { model: entry?.model ?? null, why: moved.why };
  }
  const waiting = holds.find((h) => h.waiting.some((w) => w.agent_id === agent.id));
  return waiting === undefined ? null : { model: null, why: waiting.why };
}

export function NodeFallbackBadge(props: { readonly agent: AgentProfile | undefined; readonly testId: string }): ReactElement | null {
  const state = describeNodeFallback(props.agent, useLimitHolds());
  if (state === null) return null;
  const text = state.model !== null ? `On ${state.model} · ${limitReasonLabel(state.why)}` : `Waiting · ${limitReasonLabel(state.why)}`;
  return (
    <Badge tone="warning" testId={props.testId} title={text} className="max-w-full truncate px-1.5 py-0 text-[11px]">
      {text}
    </Badge>
  );
}
