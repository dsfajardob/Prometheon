import { useCallback, useEffect, useRef, useState } from 'react';
import type { InsideChangedEvent, SessionId, SubRunState } from '@prometheon/contracts';
import { subAgentCounts, useRunTelemetryStore } from '@prometheon/domain';
import type { InsideReadState, RecordedSubAgents, SubAgentCounts } from '@prometheon/domain';
import { translate } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';

// What the sub-agent views share: the counts from what the store already holds (no read), the
// watch a panel holds while it is on screen, a clock for the ones at work, and their tone and words.

/** The inside read of an invocation, if a view watches it; `null` id: none. */
export function useInsideRead(invocationId: string | null): InsideReadState | undefined {
  return useRunTelemetryStore((s) => (invocationId === null ? undefined : s.insideByInvocationId[invocationId]));
}

/** The live inside frame of a followed invocation; `null` id: none. */
export function useLiveInside(invocationId: string | null): InsideChangedEvent | undefined {
  return useRunTelemetryStore((s) => (invocationId === null ? undefined : s.liveInsideByInvocationId[invocationId]));
}

/**
 * How many sub-agents a run has, from what the store holds now: a read another view keeps, the
 * live frames of a followed run, or the count its record carries. It starts no read, so a list of
 * many rows costs nothing. `null`: none known, nothing is shown.
 */
export function useSubagentCounts(invocationId: string | null, recorded?: RecordedSubAgents | null): SubAgentCounts | null {
  const read = useInsideRead(invocationId);
  const live = useLiveInside(invocationId);
  return invocationId === null ? null : subAgentCounts(read, live, recorded);
}

/**
 * Holds a watch of the invocation's inside while the view is on screen (`GET` once, then the
 * session's events keep it current), and its live frames while `follow` is set. Returns a retry:
 * it ends the watch and watches anew (a read that failed is tried again).
 */
export function useSubagentWatch(sessionId: SessionId, invocationId: string, follow: boolean): () => void {
  const release = useRef<(() => void) | null>(null);
  useEffect(() => {
    release.current = useRunTelemetryStore.getState().watchInvocationInside(sessionId, invocationId);
    return (): void => { release.current?.(); release.current = null; };
  }, [sessionId, invocationId]);
  useEffect(
    () => (follow ? useRunTelemetryStore.getState().watchLiveInvocation(sessionId, invocationId) : undefined),
    [sessionId, invocationId, follow],
  );
  return useCallback((): void => {
    release.current?.();
    release.current = useRunTelemetryStore.getState().watchInvocationInside(sessionId, invocationId);
  }, [sessionId, invocationId]);
}

/** The time now, ticking each second while `ticking`; still otherwise. */
export function useNow(ticking: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!ticking) return undefined;
    const timer = window.setInterval(() => { setNow(Date.now()); }, 1_000);
    return (): void => { window.clearInterval(timer); };
  }, [ticking]);
  return now;
}

export type SubagentTone = 'running' | 'done' | 'failed' | 'other';

/** The dot of each tone; only the one at work pulses. */
export const SUBAGENT_DOT: Readonly<Record<SubagentTone, string>> = {
  running: 'bg-status-running motion-safe:animate-pulse', done: 'bg-status-success', failed: 'bg-status-error', other: 'bg-status-idle',
};

/** The thin bar of each tone, under a row: where it ran within the others. */
export const SUBAGENT_BAR: Readonly<Record<SubagentTone, string>> = {
  running: 'bg-status-running/60', done: 'bg-status-success/50', failed: 'bg-status-error/60', other: 'bg-status-idle/50',
};

export function subagentTone(state: SubRunState | null): SubagentTone {
  if (state === null) return 'other';
  switch (state) {
    case 'starting': case 'working': return 'running';
    case 'done': return 'done';
    case 'failed': return 'failed';
    case 'stopped_with_run': case 'end_not_reported': return 'other';
    default: return state satisfies never;
  }
}

/** The tone of a badge: at work while one runs, failed when one failed, else done. */
export function countsTone(counts: SubAgentCounts): SubagentTone {
  return counts.running > 0 ? 'running' : counts.failed > 0 ? 'failed' : 'done';
}

export interface SubagentCountPart {
  readonly text: string;
  /** `running` and `failed` are said in their status colour. */
  readonly tone: 'plain' | 'running' | 'failed';
}

/** "3 sub-agents", then "2 running" and "1 failed" when there are any. */
export function subagentCountParts(locale: Locale, counts: SubAgentCounts): readonly SubagentCountPart[] {
  const parts: SubagentCountPart[] = [
    { text: translate(locale, counts.total === 1 ? 'subagents.count.one' : 'subagents.count.other', { n: counts.total }), tone: 'plain' },
  ];
  if (counts.running > 0) parts.push({ text: translate(locale, 'subagents.running', { n: counts.running }), tone: 'running' });
  if (counts.failed > 0) parts.push({ text: translate(locale, 'subagents.failed', { n: counts.failed }), tone: 'failed' });
  return parts;
}

/** The colour of a count part. */
export const COUNT_PART_TEXT: Readonly<Record<SubagentCountPart['tone'], string>> = {
  plain: '', running: 'text-status-running', failed: 'text-status-error',
};
