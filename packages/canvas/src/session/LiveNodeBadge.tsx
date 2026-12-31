import { useEffect } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { InvocationRecord, LiveLimitKind, Session, SessionCard, SessionId } from '@prometheon/contracts';
import {
  liveElapsedMs, selectLiveInvocation, selectLiveOverflow, selectLiveText, useRunTelemetryStore,
} from '@prometheon/domain';
import type { LiveInvocationView, RunningInvocation } from '@prometheon/domain';
import type { InvocationInspectorDrawerProps } from '@prometheon/inspectors';
import { LimitRing } from '@prometheon/nodes';
import { useNodeId, useStore } from '@xyflow/react';
import type { ReactFlowState } from '@xyflow/react';
import { useRunningInvocations } from './LiveActivityLine';
import { useSubagentCounts } from './subagents/useSubagents';
import { formatNumber, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { formatLastAction, formatLiveElapsed, formatLiveStateLabel } from './sessionFormatters';
import { useLiveClock } from './useLiveClock';

type LiveActivityView = NonNullable<InvocationInspectorDrawerProps['live']>;

const LIMIT_WORDS: Readonly<Record<LiveLimitKind, MessageKey>> = {
  time: 'watch.limit.time', turns: 'watch.limit.turns', questions: 'watch.limit.questions', plan_window: 'watch.limit.plan_window',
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
  /** The cards the node's own chips show: their code is not written a second time. */
  readonly shownCardIds?: readonly string[] | undefined;
  /** What the row shows while there is no live picture (no frame yet, not followed, or ended); nothing by default. */
  readonly fallback?: ReactNode;
}

const DOT = <span aria-hidden="true">·</span>;

/**
 * One quiet line on a running agent of a graph node: the tightest-limit ring, its state, the
 * elapsed time, what it did last ("Edit src/hero.css") and the card it is on. It exists only while
 * the agent runs and a live picture came: at rest the row keeps its two lines.
 */
export function LiveNodeBadge(props: LiveNodeBadgeProps): ReactElement | null {
  const { sessionId, invocationId, cards, shownCardIds, fallback = null } = props;
  const nodeId = useNodeId();
  const onScreen = useStore(nodeOnScreen(nodeId));
  const view = useLiveView(sessionId, invocationId, onScreen, false);
  const nowMs = useLiveClock(view !== undefined);
  const helpers = useSubagentCounts(invocationId)?.running ?? 0;
  const { t } = useI18n();
  if (view === undefined) return fallback === null ? null : <>{fallback}</>;
  const cardId = view.activeCardId;
  const cardCode = cardId === null || shownCardIds?.includes(cardId) === true ? undefined : cards.find((card) => card.id === cardId)?.code;
  // While its sub-agents work, a CLI that says nothing of its own reads "Working with 2 helpers", not
  // "Starting" (#44); a state that says more (stuck, waiting for an answer, writing) keeps its words.
  const quiet = view.state === null || view.state.kind === 'starting' || view.state.kind === 'thinking' || view.state.kind === 'tool_call';
  const state = helpers > 0 && quiet
    ? t(helpers === 1 ? 'subagents.workingWith.one' : 'subagents.workingWith.other', { n: helpers })
    : view.state === null ? null : formatLiveStateLabel(view.state);
  const action = view.lastAction === null ? null : formatLastAction(view.lastAction);
  return (
    <div data-testid={`graph-live-badge-${invocationId}`} className="mt-0.5 flex min-w-0 max-w-full items-center gap-1 text-4xs text-current/70 tabular-nums">
      {view.limitRatio !== null ? (
        <LimitRing ratio={view.limitRatio} label={t(view.limitKind === null ? 'watch.limit' : LIMIT_WORDS[view.limitKind])} testId={`graph-live-ring-${invocationId}`} />
      ) : null}
      {state !== null ? <span data-testid={`graph-live-state-${invocationId}`} className="shrink-0">{state}</span> : null}
      {state !== null ? DOT : null}
      <span data-testid={`graph-live-elapsed-${invocationId}`} className="shrink-0">{formatLiveElapsed(liveElapsedMs(view, nowMs))}</span>
      {action !== null ? DOT : null}
      {action !== null ? <span data-testid={`graph-live-action-${invocationId}`} title={action} className="min-w-0 flex-1 truncate">{action}</span> : null}
      {cardCode !== undefined ? <span data-testid={`graph-live-card-${invocationId}`} className="ml-auto shrink-0 font-mono">{cardCode}</span> : null}
    </div>
  );
}

/** Running agents on screen past the store's cap of follows: said once, quietly, for the whole graph. */
export function LiveOverflowNote(): ReactElement | null {
  const overflow = useRunTelemetryStore(selectLiveOverflow);
  const { locale, t } = useI18n();
  if (overflow === 0) return null;
  return <span data-testid="graph-live-overflow" className="text-xs tabular-nums text-muted-foreground">{t('live.overflow', { n: formatNumber(overflow, locale) })}</span>;
}

/**
 * What the invocation inspector shows of the invocation it has open while that one runs: a pinned
 * watch, so it always holds a follow, and the store folds its text. `undefined` when it does not
 * run (the running list does not name it, or it has a record), or no frame came yet.
 */
function useLiveActivity(
  session: Session,
  invocationId: string | null,
  records: readonly InvocationRecord[],
): LiveActivityView | undefined {
  const running = useRunningInvocations(session.id);
  const entry = invocationId === null || records.some((record) => record.id === invocationId) ? undefined : running.find((r) => r.invocationId === invocationId);
  const watched = entry === undefined ? null : invocationId;
  const view = useLiveView(session.id, watched, true, true);
  const texts = useRunTelemetryStore(selectLiveText(watched ?? ''));
  const nowMs = useLiveClock(view !== undefined);
  if (view === undefined || entry === undefined) return undefined;
  const cardId = view.activeCardId ?? entry.cardId;
  return {
    stateLabel: view.state === null ? null : formatLiveStateLabel(view.state), state: view.state,
    elapsedLabel: formatLiveElapsed(liveElapsedMs(view, nowMs)),
    tokens: view.tokens, lastAction: view.lastAction === null ? null : formatLastAction(view.lastAction), text: texts?.text ?? '', reasoning: texts?.reasoning ?? '',
    toolCalls: view.toolCalls, toolCallsTotal: view.toolCallsTotal, incomplete: view.telemetry === 'incomplete',
    agentName: runningAgentName(session, entry), cardCode: session.cards.find((card) => card.id === cardId)?.code ?? null,
  };
}

/** The name of the agent a running invocation belongs to, from the session's turns or its round team. */
function runningAgentName(session: Session, running: RunningInvocation): string | null {
  const exec = running.agentId === null ? undefined : session.turns.flatMap((turn) => turn.agents).find((agent) => agent.agent_id === running.agentId);
  return exec?.agent_name ?? session.round_team?.members.find((member) => member.node_id === running.nodeId)?.agent_name ?? null;
}

export interface LiveActivityScopeProps {
  readonly session: Session;
  readonly invocationId: string | null;
  readonly records: readonly InvocationRecord[];
  readonly children: (live: LiveActivityView | undefined) => ReactNode;
}

/** Hands the inspector its live picture: the one place that reads it, so a frame or a streamed word renders only what is inside. */
export function LiveActivityScope(props: LiveActivityScopeProps): ReactElement {
  return <>{props.children(useLiveActivity(props.session, props.invocationId, props.records))}</>;
}
