import { useEffect } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { SessionId } from '@prometheon/contracts';
import { liveElapsedMs, selectLiveInvocation, selectRunningInvocations, useRunTelemetryStore } from '@prometheon/domain';
import type { RunningInvocation } from '@prometheon/domain';
import { formatLastAction, formatLiveElapsed, formatLiveStateLabel, formatTokensCompact } from './sessionFormatters';
import { useLiveClock } from './useLiveClock';

/**
 * The session's running invocations, selected from the store's one source; the screen watches the
 * session while it is mounted. Call it once per screen and pick rows with `runningInvocationOf`.
 */
export function useRunningInvocations(sessionId: SessionId): readonly RunningInvocation[] {
  useEffect(() => useRunTelemetryStore.getState().watchLiveSession(sessionId), [sessionId]);
  return useRunTelemetryStore(selectRunningInvocations(sessionId));
}

export interface LiveActivityLineProps {
  readonly sessionId: SessionId;
  /** The running invocation of this row or card; `null` when none runs. */
  readonly invocationId: string | null;
  /** What the slot shows while nothing live is known: the row's or card's usual facts. */
  readonly children?: ReactNode;
  /** How wide the line may be in its slot; default at most 20 rem, `''` for the free width of the slot. */
  readonly widthClassName?: string;
  /** `false` where the slot never has room for a readable piece of the last action: never a lone `…`; it stays in the tooltip. */
  readonly withAction?: boolean;
}

/**
 * One quiet line of what a running agent does: its state in words, how long it has run, the
 * tokens only once it reported some, then its last action, cut to one line. It takes the slot of
 * `children` while it shows, so the row or card keeps its height when it comes and goes.
 */
export function LiveActivityLine(props: LiveActivityLineProps): ReactElement {
  const { sessionId, invocationId, children, widthClassName = 'max-w-80', withAction = true } = props;
  // A follow only while the invocation runs and this line is on screen; released on unmount and at the end.
  useEffect(
    () => (invocationId === null ? undefined : useRunTelemetryStore.getState().watchLiveInvocation(sessionId, invocationId)),
    [sessionId, invocationId],
  );
  const view = useRunTelemetryStore(selectLiveInvocation(invocationId ?? ''));
  const live = invocationId !== null && view !== undefined ? view : null;
  const nowMs = useLiveClock(live !== null);
  if (live === null) return <>{children}</>;
  const tokens = live.tokens === null ? null : `${formatTokensCompact(live.tokens.input_tokens + live.tokens.output_tokens)} tok`;
  const action = live.lastAction !== null && live.lastAction.length > 0 ? formatLastAction(live.lastAction) : null;
  const parts = [live.state === null ? null : formatLiveStateLabel(live.state), formatLiveElapsed(liveElapsedMs(live, nowMs)), tokens, withAction ? action : null];
  return (
    <span
      data-testid={`live-activity-${live.invocationId}`}
      className={`min-w-0 ${widthClassName} truncate text-[11px] tabular-nums text-muted-foreground`}
      {...(action === null ? {} : { title: action })}
    >
      {parts.filter((part) => part !== null).join(' · ')}
    </span>
  );
}
