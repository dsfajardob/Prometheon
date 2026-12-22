import { useEffect } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { InvocationRecord, LiveLimitKind, SessionCard, SessionId } from '@prometheon/contracts';
import {
  liveElapsedMs, liveStateLabel, selectLiveInvocation, selectLiveOverflow, selectLiveText, useRunTelemetryStore,
} from '@prometheon/domain';
import type { LiveInvocationView } from '@prometheon/domain';
import type { InvocationInspectorDrawerProps } from '@prometheon/inspectors';
import { LimitRing } from '@prometheon/nodes';
import { useNodeId, useStore } from '@xyflow/react';
import type { ReactFlowState } from '@xyflow/react';
import { useRunningInvocations } from './LiveActivityLine';
import { useLiveClock } from './useLiveClock';

type LiveActivityView = NonNullable<InvocationInspectorDrawerProps['live']>;

/** Elapsed time as a clock (`m:ss`, `h:mm:ss`), so a ticking count keeps its width. */
export function formatLiveElapsed(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1_000));
  const hours = Math.floor(total / 3_600), minutes = Math.floor((total % 3_600) / 60);
  const seconds = String(total % 60).padStart(2, '0');
  return hours > 0 ? `${String(hours)}:${String(minutes).padStart(2, '0')}:${seconds}` : `${String(minutes)}:${seconds}`;
}

const LIMIT_WORDS: Readonly<Record<LiveLimitKind, string>> = {
  time: 'Time limit', turns: 'Turn limit', questions: 'Question limit', plan_window: 'Plan window',
};

/**
 * The live picture of a running invocation (one the store's running list names). While `shown`,
 * it is watched (one of the store's follows; `pinned` for the inspector); the watch ends when it is
 * no longer shown, on unmount and when the run leaves the running list. The store drops the
 * picture at the end: at rest a view reads the invocation's record.
 */
function useLiveView(sessionId: SessionId, invocationId: string | null, shown: boolean, pinned: boolean): LiveInvocationView | undefined {
  const view = useRunTelemetryStore(selectLiveInvocation(invocationId ?? ''));
  useEffect(() => {
    if (invocationId === null || !shown) return undefined;
    return useRunTelemetryStore.getState().watchLiveInvocation(sessionId, invocationId, pinned);
  }, [sessionId, invocationId, shown, pinned]);
  return invocationId === null ? undefined : view;
}

// Whether a node of the graph lies in the viewport. Before the pane or the node is measured it counts as shown.
function nodeOnScreen(nodeId: string | null): (state: ReactFlowState) => boolean {
  return (state: ReactFlowState): boolean => {
    const node = nodeId === null ? undefined : state.nodeLookup.get(nodeId);
    if (node === undefined || state.width === 0 || state.height === 0) return true;
    const [tx, ty, zoom] = state.transform;
    const x = node.internals.positionAbsolute.x * zoom + tx, y = node.internals.positionAbsolute.y * zoom + ty;
    return x + (node.measured.width ?? 0) * zoom > 0 && y + (node.measured.height ?? 0) * zoom > 0 && x < state.width && y < state.height;
  };
}

export interface LiveNodeBadgeProps {
  readonly sessionId: SessionId;
  readonly invocationId: string;
  /** The session's cards, to name the card the worker is on. */
  readonly cards: readonly SessionCard[];
  /** What the row shows while there is no live picture (no frame yet, not followed, or ended). */
  readonly fallback: ReactNode;
}

/** One quiet row on an agent of a graph node: the tightest-limit ring, its state, the elapsed time and the card it is on. */
export function LiveNodeBadge(props: LiveNodeBadgeProps): ReactElement {
  const { sessionId, invocationId, cards, fallback } = props;
  const nodeId = useNodeId();
  const onScreen = useStore(nodeOnScreen(nodeId));
  const view = useLiveView(sessionId, invocationId, onScreen, false);
  const nowMs = useLiveClock(view !== undefined);
  if (view === undefined) return <>{fallback}</>;
  const cardCode = view.activeCardId === null ? undefined : cards.find((card) => card.id === view.activeCardId)?.code;
  return (
    <span data-testid={`graph-live-badge-${invocationId}`} className="inline-flex max-w-full min-w-0 items-center gap-1 align-top tabular-nums">
      {view.limitRatio !== null ? (
        <LimitRing ratio={view.limitRatio} label={view.limitKind === null ? 'Limit' : LIMIT_WORDS[view.limitKind]} testId={`graph-live-ring-${invocationId}`} />
      ) : null}
      {view.state !== null ? <span data-testid={`graph-live-state-${invocationId}`} className="min-w-0 truncate">{liveStateLabel(view.state)}</span> : null}
      <span data-testid={`graph-live-elapsed-${invocationId}`} className="shrink-0">{formatLiveElapsed(liveElapsedMs(view, nowMs))}</span>
      {cardCode !== undefined ? <span data-testid={`graph-live-card-${invocationId}`} className="shrink-0 font-mono">{cardCode}</span> : null}
    </span>
  );
}

/** Running agents on screen past the store's cap of follows: said once, quietly, for the whole graph. */
export function LiveOverflowNote(): ReactElement | null {
  const overflow = useRunTelemetryStore(selectLiveOverflow);
  if (overflow === 0) return null;
  return <span data-testid="graph-live-overflow" className="text-xs tabular-nums text-muted-foreground">{`${String(overflow)} more running without live detail`}</span>;
}

/**
 * What the invocation inspector shows of the invocation it has open while that one runs: a pinned
 * watch, so it always holds a follow, and the store folds its text. `undefined` when it does not
 * run (the running list does not name it, or it has a record), or no frame came yet.
 */
function useLiveActivity(
  sessionId: SessionId,
  invocationId: string | null,
  records: readonly InvocationRecord[],
): LiveActivityView | undefined {
  const running = useRunningInvocations(sessionId);
  const runs = invocationId !== null && running.some((r) => r.invocationId === invocationId) && !records.some((record) => record.id === invocationId);
  const watched = runs ? invocationId : null;
  const view = useLiveView(sessionId, watched, true, true);
  const texts = useRunTelemetryStore(selectLiveText(watched ?? ''));
  const nowMs = useLiveClock(view !== undefined);
  if (view === undefined) return undefined;
  return {
    stateLabel: view.state === null ? null : liveStateLabel(view.state),
    elapsedLabel: formatLiveElapsed(liveElapsedMs(view, nowMs)),
    tokens: view.tokens, lastAction: view.lastAction, text: texts?.text ?? '', reasoning: texts?.reasoning ?? '',
    toolCalls: view.toolCalls, toolCallsTotal: view.toolCallsTotal, incomplete: view.telemetry === 'incomplete',
  };
}

export interface LiveActivityScopeProps {
  readonly sessionId: SessionId;
  readonly invocationId: string | null;
  readonly records: readonly InvocationRecord[];
  readonly children: (live: LiveActivityView | undefined) => ReactNode;
}

/** Hands the inspector its live picture: the one place that reads it, so a frame or a streamed word renders only what is inside. */
export function LiveActivityScope(props: LiveActivityScopeProps): ReactElement {
  return <>{props.children(useLiveActivity(props.sessionId, props.invocationId, props.records))}</>;
}
