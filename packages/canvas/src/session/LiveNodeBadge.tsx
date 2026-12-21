import { useEffect, useState, useSyncExternalStore } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { InvocationRecord, LiveLimitKind, SessionCard, SessionId } from '@prometheon/contracts';
import {
  liveElapsedMs, liveStateLabel, selectLiveInvocation, selectLiveOverflow, useRunTelemetryStore, useSessionStore,
} from '@prometheon/domain';
import type { LiveInvocationView } from '@prometheon/domain';
import { INLINE_TRUNCATION_THRESHOLD_BYTES } from '@prometheon/inspectors';
import type { InvocationInspectorDrawerProps } from '@prometheon/inspectors';
import { LimitRing } from '@prometheon/nodes';
import { useNodeId, useStore } from '@xyflow/react';
import type { ReactFlowState } from '@xyflow/react';

type LiveActivityView = NonNullable<InvocationInspectorDrawerProps['live']>;

// One ticker for every live time on screen. It runs only while a running invocation is shown.
const tickListeners = new Set<() => void>();
let tickTimer: ReturnType<typeof setInterval> | null = null;
let tickNowMs = Date.now();

function subscribeTick(listener: () => void): () => void {
  tickListeners.add(listener);
  if (tickTimer === null) {
    tickNowMs = Date.now();
    tickTimer = setInterval((): void => { tickNowMs = Date.now(); for (const l of tickListeners) l(); }, 1_000);
  }
  return (): void => {
    tickListeners.delete(listener);
    if (tickListeners.size === 0 && tickTimer !== null) { clearInterval(tickTimer); tickTimer = null; }
  };
}
const subscribeNoTick = (): (() => void) => (): void => {};
const readTick = (): number => tickNowMs;

/** The shared one-second ticker's time, for `liveElapsedMs`. Only a running view keeps it going. */
export function useLiveNow(running: boolean): number {
  return useSyncExternalStore(running ? subscribeTick : subscribeNoTick, readTick);
}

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
 * The live picture of a running invocation. While `shown`, it is watched (one of the store's
 * follows); the watch ends when it is no longer shown, on unmount and when the run ends. An ended
 * picture is not kept: at rest a view reads the invocation's record.
 */
function useLiveView(sessionId: SessionId, invocationId: string | null, shown: boolean): LiveInvocationView | undefined {
  const view = useRunTelemetryStore(selectLiveInvocation(invocationId ?? ''));
  const [endedId, setEndedId] = useState<string | null>(null);
  const ended = invocationId !== null && endedId === invocationId;
  if (!ended && invocationId !== null && view !== undefined && view.end !== null) setEndedId(invocationId);
  useEffect(() => {
    if (invocationId === null || !shown || ended) return undefined;
    return useRunTelemetryStore.getState().watchLiveInvocation(sessionId, invocationId);
  }, [sessionId, invocationId, shown, ended]);
  return ended || invocationId === null ? undefined : view;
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
  const view = useLiveView(sessionId, invocationId, onScreen);
  const nowMs = useLiveNow(view !== undefined);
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

interface LiveText { readonly invocationId: string | null; readonly text: string; readonly reasoning: string }
const NO_TEXT: LiveText = { invocationId: null, text: '', reasoning: '' };

// Appends a streamed piece and keeps the tail only, as the drawer keeps at most 64 KB inline.
function keepTail(prev: string, piece: string): string {
  const next = prev + piece;
  return next.length > INLINE_TRUNCATION_THRESHOLD_BYTES ? `…${next.slice(next.length - INLINE_TRUNCATION_THRESHOLD_BYTES)}` : next;
}

// The answer and reasoning pieces of one followed invocation, read from the session's shared socket.
function useLiveText(sessionId: SessionId, invocationId: string | null): LiveText {
  const client = useSessionStore((state) => state.eventStreamClient);
  const [texts, setTexts] = useState<LiveText>(NO_TEXT);
  useEffect(() => {
    if (client === null || invocationId === null) return undefined;
    const handle = client.openSessionStream(sessionId, {
      onEphemeral: (event): void => {
        const payload = event.payload;
        if (event.invocation_id !== invocationId || (payload.type !== 'text_delta' && payload.type !== 'reasoning_delta')) return;
        const isText = payload.type === 'text_delta', piece = payload.text;
        setTexts((prev) => {
          const base = prev.invocationId === invocationId ? prev : { invocationId, text: '', reasoning: '' };
          return isText ? { ...base, text: keepTail(base.text, piece) } : { ...base, reasoning: keepTail(base.reasoning, piece) };
        });
      },
    });
    return (): void => { handle.close(); };
  }, [client, sessionId, invocationId]);
  return texts.invocationId === invocationId ? texts : NO_TEXT;
}

/**
 * What the invocation inspector shows of the invocation it has open while that one runs.
 * `undefined` when it does not run: it has a record (`records`), it ended, or no frame came yet.
 */
export function useLiveActivity(
  sessionId: SessionId,
  invocationId: string | null,
  records: readonly InvocationRecord[],
): LiveActivityView | undefined {
  const watched = invocationId !== null && !records.some((record) => record.id === invocationId) ? invocationId : null;
  const view = useLiveView(sessionId, watched, true);
  const texts = useLiveText(sessionId, watched);
  const nowMs = useLiveNow(view !== undefined);
  if (view === undefined) return undefined;
  return {
    stateLabel: view.state === null ? null : liveStateLabel(view.state),
    elapsedLabel: formatLiveElapsed(liveElapsedMs(view, nowMs)),
    tokens: view.tokens, lastAction: view.lastAction, text: texts.text, reasoning: texts.reasoning,
    toolCalls: view.toolCalls, toolCallsTotal: view.toolCallsTotal, incomplete: view.telemetry === 'incomplete',
  };
}
