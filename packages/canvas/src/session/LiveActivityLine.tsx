import { useEffect, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { AgentId, CardId, SessionId, TurnId } from '@prometheon/contracts';
import { liveElapsedMs, liveStateLabel, selectLiveInvocation, useRunTelemetryStore, useSessionStore } from '@prometheon/domain';
import type { DurableEventFrame } from '@prometheon/domain';
import { formatDurationCompact, formatTokensCompact } from './sessionFormatters';
import { useLiveClock } from './useLiveClock';

/** An invocation of the session that started and has not finished yet. */
export interface RunningInvocation {
  readonly invocationId: string;
  readonly turnId: TurnId | null;
  readonly cardId: CardId | null;
  readonly agentId: AgentId | null;
}

const NO_RUNNING: readonly RunningInvocation[] = [];

function textOf(event: Readonly<Record<string, unknown>>, key: string): string | null {
  const value = event[key];
  return typeof value === 'string' && value.length > 0 ? value : null;
}

/** `invocation_started` adds the invocation, `invocation_finished` takes it away; any other event changes nothing. */
export function applyRunningInvocationFrame(
  running: readonly RunningInvocation[],
  frame: DurableEventFrame,
): readonly RunningInvocation[] {
  const started = frame.eventType === 'invocation_started';
  if (frame.stream !== 'session' || (!started && frame.eventType !== 'invocation_finished')) return running;
  const invocationId = textOf(frame.event, 'invocation_id') ?? frame.invocation_id;
  if (invocationId === null) return running;
  const rest = running.filter((r) => r.invocationId !== invocationId);
  if (!started) return rest.length === running.length ? running : rest;
  return [...rest, {
    invocationId,
    turnId: textOf(frame.event, 'turn_id') ?? frame.turn_id,
    cardId: textOf(frame.event, 'card_id') ?? frame.card_id,
    agentId: textOf(frame.event, 'agent_id'),
  }];
}

/**
 * The session's running invocations, from its shared socket: the session read names none, so
 * the start and end events are the one source. Call it once per screen, not per row.
 */
export function useRunningInvocations(sessionId: SessionId): readonly RunningInvocation[] {
  const client = useSessionStore((state) => state.eventStreamClient);
  const [held, setHeld] = useState<{ readonly sessionId: SessionId; readonly running: readonly RunningInvocation[] }>(
    () => ({ sessionId, running: NO_RUNNING }),
  );
  useEffect(() => {
    if (client === null) return undefined;
    const handle = client.openSessionStream(sessionId, {
      onEvent: (frame): void => {
        setHeld((prev) => {
          const running = prev.sessionId === sessionId ? prev.running : NO_RUNNING;
          const next = applyRunningInvocationFrame(running, frame);
          return next === running && prev.sessionId === sessionId ? prev : { sessionId, running: next };
        });
      },
      // Events were lost: one that ended in the gap would keep its line, so all are forgotten.
      onLagged: (): void => { setHeld({ sessionId, running: NO_RUNNING }); },
    });
    return (): void => { handle.close(); };
  }, [client, sessionId]);
  return held.sessionId === sessionId ? held.running : NO_RUNNING;
}

/** The newest running invocation of one agent in one turn, or of one card; `null`: none runs. */
export function runningInvocationOf(
  running: readonly RunningInvocation[],
  match: { readonly turnId: TurnId; readonly agentId: AgentId | null | undefined } | { readonly cardId: CardId },
): string | null {
  const found = running.findLast((r) => ('cardId' in match
    ? r.cardId === match.cardId
    : match.agentId != null && r.turnId === match.turnId && r.agentId === match.agentId));
  return found?.invocationId ?? null;
}

// Whole seconds: the time moves once a second, so a part of one would only flicker.
const elapsedText = (ms: number): string => formatDurationCompact(Math.floor(ms / 1_000) * 1_000);

export interface LiveActivityLineProps {
  readonly sessionId: SessionId;
  /** The running invocation of this row or card; `null` when none runs. */
  readonly invocationId: string | null;
  /** What the slot shows while nothing live is known: the row's or card's usual facts. */
  readonly children?: ReactNode;
}

/**
 * One quiet line of what a running agent does: its state in words, how long it has run, the
 * tokens only once it reported some, then its last action, cut to one line. It takes the slot of
 * `children` while it shows, so the row or card keeps its height when it comes and goes.
 */
export function LiveActivityLine(props: LiveActivityLineProps): ReactElement {
  const { sessionId, invocationId, children } = props;
  // A follow only while the invocation runs and this line is on screen; released on unmount and at the end.
  useEffect(
    () => (invocationId === null ? undefined : useRunTelemetryStore.getState().watchLiveInvocation(sessionId, invocationId)),
    [sessionId, invocationId],
  );
  const view = useRunTelemetryStore(selectLiveInvocation(invocationId ?? ''));
  const live = invocationId !== null && view !== undefined && view.end === null ? view : null;
  const nowMs = useLiveClock(live !== null);
  if (live === null) return <>{children}</>;
  const tokens = live.tokens === null ? null : `${formatTokensCompact(live.tokens.input_tokens + live.tokens.output_tokens)} tok`;
  const action = live.lastAction !== null && live.lastAction.length > 0 ? live.lastAction : null;
  const parts = [live.state === null ? null : liveStateLabel(live.state), elapsedText(liveElapsedMs(live, nowMs)), tokens, action];
  return (
    <span
      data-testid={`live-activity-${live.invocationId}`}
      className="min-w-0 max-w-80 truncate text-[11px] tabular-nums text-muted-foreground"
      {...(action === null ? {} : { title: action })}
    >
      {parts.filter((part) => part !== null).join(' · ')}
    </span>
  );
}
