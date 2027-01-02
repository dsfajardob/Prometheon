import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  BreakReason,
  EphemeralEvent,
  InsideChangedEvent,
  LimitHoldSummary,
  LiveRunningInvocation,
  LogLineEntry,
  NodeId,
  NodeRuntimeState,
  RunDetailsResponse,
  RunEvent,
  RunId,
  RunStatus,
  SessionId,
  TokenUsage,
} from '@prometheon/contracts';
import type { DurableEventFrame } from './eventStreamClient';
import { applyInsideChange } from './insideRun';
import type { InsideChange, InsideReadState } from './insideRun';
import { appendLiveText, applyProgressFrame, applyRunningInvocationEvent, chooseLiveFollows, touchLiveView } from './liveProgress';
import type { LiveInvocationView, LiveText, RunningInvocation } from './liveProgress';
import { useSessionStore } from './sessionStore';
import { parseRunProcessRecord, parseSubRunRecord } from './spec003ApiClient';
import type { WebSocketConnectionState } from './wireParsers';

export type { WebSocketConnectionState } from './wireParsers';

export const MAX_LOG_LINES_PER_NODE: number = 2000;

export interface ActiveRunSummary {
  readonly runId: RunId | null;
  readonly status: RunStatus | null;
  readonly totalTokens: TokenUsage;
}

interface RunTelemetryData {
  readonly activeRunId: RunId | null;
  readonly runStatus: RunStatus | null;
  readonly runError: string | null;
  readonly lastSeq: number;
  readonly totalTokens: TokenUsage;
  readonly nodesById: Readonly<Record<string, NodeRuntimeState>>;
  /** Sorted IDs of nodes in `'Running'` status joined by `'\0'`; updated only on running transitions. */
  readonly runningNodeIdsKey: string;
  /** Count of nodes in `'Running'` status; updated only on running transitions. */
  readonly runningNodeCount: number;
  readonly logsByNodeId: Readonly<Record<string, readonly LogLineEntry[]>>;
  readonly rolledBackRefByNodeId: Readonly<Record<string, string>>;
  readonly wsState: WebSocketConnectionState;
}

export interface RunTelemetryStoreState {
  readonly activeRunId: RunId | null;
  readonly runStatus: RunStatus | null;
  readonly runError: string | null;
  readonly lastSeq: number;
  readonly totalTokens: TokenUsage;
  readonly nodesById: Readonly<Record<string, NodeRuntimeState>>;
  /** Sorted IDs of nodes in `'Running'` status joined by `'\0'`; updated only on running transitions. */
  readonly runningNodeIdsKey: string;
  /** Count of nodes in `'Running'` status; updated only on running transitions. */
  readonly runningNodeCount: number;
  readonly logsByNodeId: Readonly<Record<string, readonly LogLineEntry[]>>;
  readonly rolledBackRefByNodeId: Readonly<Record<string, string>>;
  readonly wsState: WebSocketConnectionState;
  readonly beginRun: (runId: RunId) => void;
  readonly setWsState: (wsState: WebSocketConnectionState) => void;
  readonly applyRunEvent: (event: RunEvent, seq?: number) => void;
  /** Folds a batch of ordered run events in a single store update (coalescing log chunks per node). */
  readonly applyRunEvents: (events: ReadonlyArray<{ readonly event: RunEvent; readonly seq?: number | undefined }>) => void;
  /** Coalesces high-frequency `NodeLogChunk` events on animation frames and flushes synchronously on non-log state events. */
  readonly enqueueRunEvent: (event: RunEvent, seq?: number) => void;
  /** Synchronously commits any pending `enqueueRunEvent` log chunks and cancels the scheduled frame. */
  readonly flushPendingRunEvents: () => void;
  readonly hydrateRunDetails: (details: RunDetailsResponse) => void;
  readonly reset: () => void;
  /** CLIs held on a limit, as `GET /api/limits` last answered. Not cleared by `reset`: holds outlive runs. */
  readonly limitHolds: readonly LimitHoldSummary[];
  readonly setLimitHolds: (holds: readonly LimitHoldSummary[]) => void;
  /**
   * Live pictures by invocation id: one per followed running invocation; `invocation_finished`
   * takes it away. Not cleared by `reset`: the watches belong to the views.
   */
  readonly liveByInvocationId: Readonly<Record<string, LiveInvocationView>>;
  /** Watched running invocations past `MAX_LIVE_FOLLOWS`: on screen, not followed live. */
  readonly liveOverflow: number;
  /** Which invocations run now, by session: the one source every live view selects from (`runningInvocationOf`). */
  readonly liveRunningBySession: Readonly<Record<string, readonly RunningInvocation[]>>;
  /** Answer and reasoning of the invocations open in an inspector (pinned watches), the newest part of each. */
  readonly liveTextByInvocationId: Readonly<Record<string, LiveText>>;
  /** The watched sessions whose event socket lost the daemon: set while it tries again or gave up, gone at the next frame. */
  readonly liveUnreachableBySession: Readonly<Record<string, true>>;
  /**
   * A screen wants to know which invocations of a session run now. The first watch of a session
   * asks the daemon which run now (when the client has that route) and listens on its shared
   * socket (`invocation_started` / `invocation_finished`); a lag asks again. The result ends this
   * watch; the last one closes the listener and forgets the session's list.
   */
  readonly watchLiveSession: (sessionId: SessionId) => () => void;
  /**
   * A view on screen wants the live picture of a running invocation. Watches are counted per
   * invocation, so many views share one follow. The result ends this watch: call it when the
   * view leaves the screen or unmounts (a second call does nothing). The follow and the picture
   * end by themselves on `invocation_finished`. A `pinned` watch (the inspector's) always holds
   * one of the follows and folds the answer and reasoning text from the first word (its first pin
   * follows anew, so the daemon sends the text so far), which goes when its last pinned watch ends.
   */
  readonly watchLiveInvocation: (sessionId: SessionId, invocationId: string, pinned?: boolean) => () => void;
  /**
   * The inside of each followed invocation, from its `inside_changed` frames: the count of
   * sub-agents at work and the working ones. Goes on `invocation_finished` and with its last watch.
   */
  readonly liveInsideByInvocationId: Readonly<Record<string, InsideChangedEvent>>;
  /** The inside read of each invocation a view watches with `watchInvocationInside`. Goes with its last watch. */
  readonly insideByInvocationId: Readonly<Record<string, InsideReadState>>;
  /**
   * A view shows the sub-agents and processes of an invocation. Watches are counted per invocation:
   * the first reads `GET /api/invocations/{id}/inside` and the session's events (`subagent_started`,
   * `subagent_ended`, `process_left_running`) keep the answer current; those that come while a read
   * is out are laid over its answer in order. A lag, an event this client cannot read, a live frame
   * that counts more kept processes than the answer holds and the end of the invocation read it again. The result ends this watch (a second call does nothing); an answer
   * that comes after the last watch ended is dropped. Without the route nothing is watched.
   */
  readonly watchInvocationInside: (sessionId: SessionId, invocationId: string) => () => void;
}

const ZERO_TOKENS: TokenUsage = {
  input_tokens: 0,
  output_tokens: 0,
};

const EMPTY_LOGS: readonly LogLineEntry[] = Object.freeze([]);

function createInitialData(): RunTelemetryData {
  return {
    activeRunId: null,
    runStatus: null,
    runError: null,
    lastSeq: 0,
    totalTokens: { ...ZERO_TOKENS },
    nodesById: {},
    runningNodeIdsKey: '',
    runningNodeCount: 0,
    logsByNodeId: {},
    rolledBackRefByNodeId: {},
    wsState: 'disconnected',
  };
}

function computeRunningNodes(
  nodesById: Readonly<Record<string, NodeRuntimeState>>,
): Pick<RunTelemetryData, 'runningNodeIdsKey' | 'runningNodeCount'> {
  const runningIds: string[] = [];
  for (const [nodeId, runtime] of Object.entries(nodesById)) {
    if (runtime.status === 'Running') {
      runningIds.push(nodeId);
    }
  }
  if (runningIds.length === 0) {
    return { runningNodeIdsKey: '', runningNodeCount: 0 };
  }
  runningIds.sort();
  return {
    runningNodeIdsKey: runningIds.join('\0'),
    runningNodeCount: runningIds.length,
  };
}

type RunTelemetrySetStateArgs =
  | readonly [
      partial:
        | RunTelemetryStoreState
        | Partial<RunTelemetryStoreState>
        | ((
            state: RunTelemetryStoreState,
          ) => RunTelemetryStoreState | Partial<RunTelemetryStoreState>),
      replace?: false | undefined,
    ]
  | readonly [
      state:
        | RunTelemetryStoreState
        | ((state: RunTelemetryStoreState) => RunTelemetryStoreState),
      replace: true,
    ];

function withRunningNodesPatch(
  state: RunTelemetryStoreState,
  nextPatch: RunTelemetryStoreState | Partial<RunTelemetryStoreState>,
): RunTelemetryStoreState | Partial<RunTelemetryStoreState> {
  if (Object.is(nextPatch, state)) {
    return state;
  }
  if (
    typeof nextPatch === 'object' &&
    nextPatch !== null &&
    'nodesById' in nextPatch &&
    nextPatch.nodesById !== undefined
  ) {
    const nextRunning = computeRunningNodes(nextPatch.nodesById);
    if (
      nextRunning.runningNodeIdsKey !== state.runningNodeIdsKey ||
      nextRunning.runningNodeCount !== state.runningNodeCount ||
      ('runningNodeIdsKey' in nextPatch &&
        nextPatch.runningNodeIdsKey !== nextRunning.runningNodeIdsKey) ||
      ('runningNodeCount' in nextPatch &&
        nextPatch.runningNodeCount !== nextRunning.runningNodeCount)
    ) {
      return { ...nextPatch, ...nextRunning };
    }
  }
  return nextPatch;
}

function withRunningNodesFull(
  nextState: RunTelemetryStoreState,
): RunTelemetryStoreState {
  const nextRunning = computeRunningNodes(nextState.nodesById);
  return nextState.runningNodeIdsKey === nextRunning.runningNodeIdsKey &&
    nextState.runningNodeCount === nextRunning.runningNodeCount
    ? nextState
    : { ...nextState, ...nextRunning };
}

function createDefaultNodeRuntime(nodeId: NodeId): NodeRuntimeState {
  return {
    nodeId,
    status: 'Pending',
    iteration: 0,
    tokenUsage: { ...ZERO_TOKENS },
    quotaStatus: 'Healthy',
    breakReason: null,
    outputs: {},
    logAsset: null,
    error: null,
  };
}

function appendBoundedLog(
  existing: readonly LogLineEntry[],
  entry: LogLineEntry,
  maxLines: number,
): readonly LogLineEntry[] {
  const next = existing.length < maxLines
    ? existing.slice()
    : existing.slice(existing.length - maxLines + 1);
  next.push(entry);
  return next;
}

function appendBoundedLogs(
  existing: readonly LogLineEntry[],
  entries: readonly LogLineEntry[],
  maxLines: number,
): readonly LogLineEntry[] {
  if (entries.length === 0) return existing;
  if (entries.length >= maxLines) {
    return entries.slice(entries.length - maxLines);
  }
  const drop = existing.length + entries.length - maxLines;
  const next = drop > 0 ? existing.slice(drop) : existing.slice();
  for (let i = 0; i < entries.length; i += 1) {
    const entry = entries[i];
    if (entry !== undefined) next.push(entry);
  }
  return next;
}

type RunFrameHandle =
  | { readonly kind: 'raf'; readonly id: number }
  | { readonly kind: 'timeout'; readonly id: ReturnType<typeof setTimeout> };

function scheduleRunFrame(cb: () => void): RunFrameHandle {
  if (typeof requestAnimationFrame === 'function') {
    return { kind: 'raf', id: requestAnimationFrame(cb) };
  }
  return { kind: 'timeout', id: setTimeout(cb, 16) };
}

function cancelRunFrame(handle: RunFrameHandle): void {
  if (handle.kind === 'raf' && typeof cancelAnimationFrame === 'function') {
    cancelAnimationFrame(handle.id);
    return;
  }
  if (handle.kind === 'timeout') {
    clearTimeout(handle.id);
  }
}

function computeRunEventBatchPatch(
  initial: RunTelemetryData,
  batch: ReadonlyArray<{ readonly event: RunEvent; readonly seq?: number | undefined }>,
): Partial<RunTelemetryData> | null {
  if (batch.length === 0) return null;
  let current: RunTelemetryData = initial;
  let changed = false;
  let stagedLogsByNode: Map<string, LogLineEntry[]> | null = null;

  const commitStagedLogs = (): void => {
    if (stagedLogsByNode === null || stagedLogsByNode.size === 0) return;
    const nextLogsByNodeId: Record<string, readonly LogLineEntry[]> = { ...current.logsByNodeId };
    for (const [nodeId, entries] of stagedLogsByNode) {
      nextLogsByNodeId[nodeId] = appendBoundedLogs(
        current.logsByNodeId[nodeId] ?? EMPTY_LOGS,
        entries,
        MAX_LOG_LINES_PER_NODE,
      );
    }
    stagedLogsByNode = null;
    current = { ...current, logsByNodeId: nextLogsByNodeId };
  };

  for (const item of batch) {
    const { event, seq } = item;
    if (
      seq !== undefined &&
      Number.isInteger(seq) &&
      seq > 0 &&
      seq <= current.lastSeq
    ) {
      continue;
    }

    if ('NodeLogChunk' in event) {
      const payload = event.NodeLogChunk;
      if (current.activeRunId !== null && current.activeRunId !== payload.run_id) {
        continue;
      }
      changed = true;
      stagedLogsByNode ??= new Map<string, LogLineEntry[]>();
      const bucket = stagedLogsByNode.get(payload.node_id);
      const entry: LogLineEntry = {
        stream: payload.stream,
        text: payload.text,
        timestampUnixMs: payload.timestamp_unix_ms,
      };
      if (bucket === undefined) stagedLogsByNode.set(payload.node_id, [entry]);
      else bucket.push(entry);

      const quietNode = current.nodesById[payload.node_id];
      const nextActiveRunId = current.activeRunId ?? payload.run_id;
      const nextSeq = seq !== undefined && Number.isInteger(seq) && seq > current.lastSeq ? seq : current.lastSeq;
      if (
        quietNode?.guardWarning?.reason === 'silence' ||
        nextActiveRunId !== current.activeRunId ||
        nextSeq !== current.lastSeq
      ) {
        current = {
          ...current,
          activeRunId: nextActiveRunId,
          lastSeq: nextSeq,
          ...(quietNode?.guardWarning?.reason === 'silence'
            ? { nodesById: { ...current.nodesById, [payload.node_id]: { ...quietNode, guardWarning: null } } }
            : {}),
        };
      }
      continue;
    }

    commitStagedLogs();
    const patch = computeRunEventPatch(current, event);
    if (patch === null) continue;
    changed = true;
    const nextSeq = seq !== undefined && Number.isInteger(seq) && seq > current.lastSeq ? seq : current.lastSeq;
    current = { ...current, ...patch, lastSeq: nextSeq };
  }

  commitStagedLogs();
  if (!changed) return null;
  return {
    activeRunId: current.activeRunId,
    runStatus: current.runStatus,
    runError: current.runError,
    lastSeq: current.lastSeq,
    totalTokens: current.totalTokens,
    nodesById: current.nodesById,
    runningNodeIdsKey: current.runningNodeIdsKey,
    runningNodeCount: current.runningNodeCount,
    logsByNodeId: current.logsByNodeId,
    rolledBackRefByNodeId: current.rolledBackRefByNodeId,
  };
}

export function formatBreakReason(reason: BreakReason): string {
  if (typeof reason === 'string') {
    switch (reason) {
      case 'MaxIterationsReached':
        return 'Max iterations reached';
      case 'TimeoutReached':
        return 'Timeout reached';
      case 'LoopTokenBudgetReached':
        return 'Loop token budget reached';
      case 'RunTokenBudgetReached':
        return 'Run token budget reached';
      default:
        return reason satisfies never;
    }
  }
  if ('DataConditionMet' in reason) {
    return `Data condition #${String(reason.DataConditionMet.predicate_index)} met`;
  }
  if ('QuotaTriggered' in reason) {
    const status = reason.QuotaTriggered.status;
    if (status === 'Healthy') {
      return 'Quota triggered (healthy)';
    }
    if ('Warning' in status) {
      return `Quota warning: ${status.Warning.message}`;
    }
    if ('Exhausted' in status) {
      return `Quota exhausted (${status.Exhausted.provider})`;
    }
    return status satisfies never;
  }
  return reason satisfies never;
}

function computeRunEventPatch(
  state: RunTelemetryData,
  event: RunEvent,
): Partial<RunTelemetryData> | null {
  if ('RunStateChanged' in event) {
    const payload = event.RunStateChanged;
    if (state.activeRunId !== null && state.activeRunId !== payload.run_id) {
      return null;
    }
    return {
      activeRunId: payload.run_id,
      runStatus: payload.status,
      runError: payload.error ?? null,
    };
  }

  if ('NodeStateChanged' in event) {
    const payload = event.NodeStateChanged;
    if (state.activeRunId !== null && state.activeRunId !== payload.run_id) {
      return null;
    }
    const prev =
      state.nodesById[payload.node_id] ??
      createDefaultNodeRuntime(payload.node_id);
    const wasRunning = state.nodesById[payload.node_id]?.status === 'Running';
    const isRunning = payload.status === 'Running';
    // A round's time is the gap between its Running state and the state that ends it (as the
    // daemon pairs them for the Code node's usual time); a repeated Running of the same round keeps
    // its start, and a Running of the next round ends the one before.
    const nextRound = wasRunning && isRunning && payload.iteration !== prev.iteration;
    const startedAtMs = isRunning
      ? (wasRunning && !nextRound ? (prev.startedAtMs ?? payload.timestamp_unix_ms) : payload.timestamp_unix_ms)
      : (prev.startedAtMs ?? null);
    const endsRound = wasRunning && (!isRunning || nextRound) && prev.startedAtMs != null;
    const nextNode: NodeRuntimeState = {
      ...prev,
      status: payload.status,
      iteration: payload.iteration,
      error: payload.error ?? null,
      startedAtMs,
      ...(endsRound ? { lastMs: Math.max(0, payload.timestamp_unix_ms - (prev.startedAtMs ?? payload.timestamp_unix_ms)) } : {}),
      ...(payload.status !== 'Running' ? { guardWarning: null } : {}),
      // The invocation behind this state; a new run of the node without one drops the old id.
      ...(payload.invocation_id != null
        ? { invocationId: payload.invocation_id }
        : payload.status === 'Running'
          ? { invocationId: null }
          : {}),
    };
    const nextNodesById: Readonly<Record<string, NodeRuntimeState>> = {
      ...state.nodesById,
      [payload.node_id]: nextNode,
    };
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      nodesById: nextNodesById,
      ...(wasRunning !== isRunning ? computeRunningNodes(nextNodesById) : {}),
    };
  }

  if ('NodeTelemetry' in event) {
    const payload = event.NodeTelemetry;
    if (state.activeRunId !== null && state.activeRunId !== payload.run_id) {
      return null;
    }
    const prev =
      state.nodesById[payload.node_id] ??
      createDefaultNodeRuntime(payload.node_id);
    const nextNode: NodeRuntimeState = {
      ...prev,
      iteration: payload.iteration,
      tokenUsage: {
        input_tokens:
          prev.tokenUsage.input_tokens + payload.token_usage.input_tokens,
        output_tokens:
          prev.tokenUsage.output_tokens + payload.token_usage.output_tokens,
      },
      quotaStatus: payload.quota_status,
    };
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      totalTokens: {
        input_tokens: payload.run_tokens.input_tokens,
        output_tokens: payload.run_tokens.output_tokens,
      },
      nodesById: {
        ...state.nodesById,
        [payload.node_id]: nextNode,
      },
    };
  }

  if ('NodeLogChunk' in event) {
    const payload = event.NodeLogChunk;
    if (state.activeRunId !== null && state.activeRunId !== payload.run_id) {
      return null;
    }
    const existing = state.logsByNodeId[payload.node_id] ?? EMPTY_LOGS;
    const nextLogs = appendBoundedLog(
      existing,
      {
        stream: payload.stream,
        text: payload.text,
        timestampUnixMs: payload.timestamp_unix_ms,
      },
      MAX_LOG_LINES_PER_NODE,
    );
    const quietNode = state.nodesById[payload.node_id];
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      logsByNodeId: {
        ...state.logsByNodeId,
        [payload.node_id]: nextLogs,
      },
      ...(quietNode?.guardWarning?.reason === 'silence'
        ? { nodesById: { ...state.nodesById, [payload.node_id]: { ...quietNode, guardWarning: null } } }
        : {}),
    };
  }

  if ('NodeOutputProduced' in event) {
    const payload = event.NodeOutputProduced;
    if (state.activeRunId !== null && state.activeRunId !== payload.run_id) {
      return null;
    }
    const prev =
      state.nodesById[payload.node_id] ??
      createDefaultNodeRuntime(payload.node_id);
    // An output is progress: a pending guard warning is over.
    const nextNode: NodeRuntimeState = {
      ...prev,
      outputs: {
        ...prev.outputs,
        [payload.port_id]: payload.value,
      },
      guardWarning: null,
    };
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      nodesById: {
        ...state.nodesById,
        [payload.node_id]: nextNode,
      },
    };
  }

  if ('LoopBreakTriggered' in event) {
    const payload = event.LoopBreakTriggered;
    if (state.activeRunId !== null && state.activeRunId !== payload.run_id) {
      return null;
    }
    const prev =
      state.nodesById[payload.node_id] ??
      createDefaultNodeRuntime(payload.node_id);
    const rollbackRef =
      typeof payload.rolled_back_to_ref === 'string' &&
      payload.rolled_back_to_ref.length > 0
        ? payload.rolled_back_to_ref
        : null;
    const nextQuotaStatus =
      typeof payload.reason !== 'string' && 'QuotaTriggered' in payload.reason
        ? payload.reason.QuotaTriggered.status
        : prev.quotaStatus;
    const nextNode: NodeRuntimeState = {
      ...prev,
      iteration: payload.iteration,
      status: rollbackRef !== null ? 'RolledBack' : prev.status,
      breakReason: payload.reason,
      quotaStatus: nextQuotaStatus,
    };
    const nextRolledBackRefByNodeId =
      rollbackRef !== null
        ? {
            ...state.rolledBackRefByNodeId,
            [payload.node_id]: rollbackRef,
          }
        : state.rolledBackRefByNodeId;
    const summaryText =
      rollbackRef !== null
        ? `Loop break at iteration ${String(payload.iteration)}: ${formatBreakReason(payload.reason)} (rolled back to ${rollbackRef})`
        : `Loop break at iteration ${String(payload.iteration)}: ${formatBreakReason(payload.reason)}`;
    const existingLogs = state.logsByNodeId[payload.node_id] ?? EMPTY_LOGS;
    const nextLogs = appendBoundedLog(
      existingLogs,
      {
        stream: 'System',
        text: summaryText,
        timestampUnixMs: Date.now(),
      },
      MAX_LOG_LINES_PER_NODE,
    );
    const wasRunning = prev.status === 'Running';
    const isRunning = nextNode.status === 'Running';
    const nextNodesById: Readonly<Record<string, NodeRuntimeState>> = {
      ...state.nodesById,
      [payload.node_id]: nextNode,
    };
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      nodesById: nextNodesById,
      ...(wasRunning !== isRunning ? computeRunningNodes(nextNodesById) : {}),
      rolledBackRefByNodeId: nextRolledBackRefByNodeId,
      logsByNodeId: {
        ...state.logsByNodeId,
        [payload.node_id]: nextLogs,
      },
    };
  }

  if ('NodeLogSealed' in event) {
    const payload = event.NodeLogSealed;
    if (state.activeRunId !== null && state.activeRunId !== payload.run_id) {
      return null;
    }
    const prev =
      state.nodesById[payload.node_id] ??
      createDefaultNodeRuntime(payload.node_id);
    const nextNode: NodeRuntimeState = {
      ...prev,
      logAsset: payload.log_asset,
    };
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      nodesById: {
        ...state.nodesById,
        [payload.node_id]: nextNode,
      },
    };
  }

  if ('GuardWarning' in event) {
    // The live pre-trip counter of a running node: repeats so far, or silent minutes.
    const payload = event.GuardWarning;
    if (state.activeRunId !== null && state.activeRunId !== payload.run_id) {
      return null;
    }
    const prev =
      state.nodesById[payload.node_id] ??
      createDefaultNodeRuntime(payload.node_id);
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      nodesById: {
        ...state.nodesById,
        // `count: 0`: the warning is over.
        [payload.node_id]: {
          ...prev,
          // A fallback: a node whose states name no invocation learns it from its warning.
          invocationId: prev.invocationId ?? payload.invocation_id,
          guardWarning: payload.count === 0 ? null : payload,
        },
      },
    };
  }

  return event satisfies never;
}

export const useRunTelemetryStore: UseBoundStore<
  StoreApi<RunTelemetryStoreState>
> = create<RunTelemetryStoreState>((set, _get, api) => {
  function setState(
    partial:
      | RunTelemetryStoreState
      | Partial<RunTelemetryStoreState>
      | ((
          state: RunTelemetryStoreState,
        ) => RunTelemetryStoreState | Partial<RunTelemetryStoreState>),
    replace?: false,
  ): void;
  function setState(
    state:
      | RunTelemetryStoreState
      | ((state: RunTelemetryStoreState) => RunTelemetryStoreState),
    replace: true,
  ): void;
  function setState(...args: RunTelemetrySetStateArgs): void {
    if (args[1] === true) {
      const [nextOrFn] = args;
      set((state) => {
        const next =
          typeof nextOrFn === 'function' ? nextOrFn(state) : nextOrFn;
        return withRunningNodesFull(next);
      }, true);
      return;
    }
    const [partial] = args;
    set((state) => {
      const nextPatch =
        typeof partial === 'function' ? partial(state) : partial;
      return withRunningNodesPatch(state, nextPatch);
    });
  }
  api.setState = setState;

  let pendingRunEvents: Array<{ readonly event: RunEvent; readonly seq?: number | undefined }> = [];
  let pendingRunFrame: RunFrameHandle | null = null;

  const cancelPendingRunEvents = (): void => {
    if (pendingRunFrame !== null) {
      cancelRunFrame(pendingRunFrame);
      pendingRunFrame = null;
    }
    pendingRunEvents = [];
  };

  const applyRunEventsBatch = (
    events: ReadonlyArray<{ readonly event: RunEvent; readonly seq?: number | undefined }>,
  ): void => {
    if (events.length === 0) return;
    set((state) => {
      const patch = computeRunEventBatchPatch(state, events);
      return patch === null ? state : patch;
    });
  };

  const flushPendingRunEvents = (): void => {
    if (pendingRunFrame !== null) {
      cancelRunFrame(pendingRunFrame);
      pendingRunFrame = null;
    }
    if (pendingRunEvents.length === 0) return;
    const batch = pendingRunEvents;
    pendingRunEvents = [];
    applyRunEventsBatch(batch);
  };

  return {
    ...createInitialData(),
    limitHolds: [],
    liveByInvocationId: {},
    liveOverflow: 0,
    liveRunningBySession: {},
    liveTextByInvocationId: {},
    liveInsideByInvocationId: {},
    insideByInvocationId: {},
    liveUnreachableBySession: {},
    watchLiveSession,
    watchLiveInvocation: watchLive,
    watchInvocationInside: watchInside,

    setLimitHolds(holds: readonly LimitHoldSummary[]): void {
      set({ limitHolds: holds });
    },

    beginRun(runId: RunId): void {
      cancelPendingRunEvents();
      set({
        activeRunId: runId,
        runStatus: 'Queued',
        runError: null,
        lastSeq: 0,
        totalTokens: { ...ZERO_TOKENS },
        nodesById: {},
        runningNodeIdsKey: '',
        runningNodeCount: 0,
        logsByNodeId: {},
        rolledBackRefByNodeId: {},
      });
    },

    setWsState(wsState: WebSocketConnectionState): void {
      set({ wsState });
    },

    applyRunEvent(event: RunEvent, seq?: number): void {
      if (pendingRunEvents.length > 0) {
        flushPendingRunEvents();
      }
      set((state) => {
        if (
          seq !== undefined &&
          Number.isInteger(seq) &&
          seq > 0 &&
          seq <= state.lastSeq
        ) {
          return state;
        }
        const patch = computeRunEventPatch(state, event);
        if (patch === null) {
          return state;
        }
        if (seq !== undefined && Number.isInteger(seq) && seq > state.lastSeq) {
          return { ...patch, lastSeq: seq };
        }
        return patch;
      });
    },

    applyRunEvents(
      events: ReadonlyArray<{ readonly event: RunEvent; readonly seq?: number | undefined }>,
    ): void {
      if (pendingRunEvents.length > 0) {
        flushPendingRunEvents();
      }
      applyRunEventsBatch(events);
    },

    enqueueRunEvent(event: RunEvent, seq?: number): void {
      const item = seq !== undefined ? { event, seq } : { event };
      if ('NodeLogChunk' in event) {
        pendingRunEvents.push(item);
        if (pendingRunFrame === null) {
          pendingRunFrame = scheduleRunFrame((): void => {
            pendingRunFrame = null;
            flushPendingRunEvents();
          });
        }
        return;
      }
      if (pendingRunFrame !== null) {
        cancelRunFrame(pendingRunFrame);
        pendingRunFrame = null;
      }
      if (pendingRunEvents.length > 0) {
        const batch = pendingRunEvents;
        pendingRunEvents = [];
        batch.push(item);
        applyRunEventsBatch(batch);
        return;
      }
      applyRunEventsBatch([item]);
    },

    flushPendingRunEvents,

    hydrateRunDetails(details: RunDetailsResponse): void {
      if (pendingRunEvents.length > 0) {
        if (_get().activeRunId === details.summary.run_id) {
          flushPendingRunEvents();
        } else {
          cancelPendingRunEvents();
        }
      }
      set((state) => {
        const nextNodesById: Record<string, NodeRuntimeState> = {};
        for (const snapshot of details.nodes) {
          nextNodesById[snapshot.node_id] = {
            nodeId: snapshot.node_id,
            status: snapshot.status,
            iteration: snapshot.iteration,
            tokenUsage: {
              input_tokens: snapshot.token_usage.input_tokens,
              output_tokens: snapshot.token_usage.output_tokens,
            },
            quotaStatus: snapshot.quota_status,
            breakReason: snapshot.break_reason ?? null,
            outputs: { ...snapshot.outputs },
            logAsset: snapshot.log_asset ?? null,
            error: snapshot.error ?? null,
          };
        }

        const sameRun = state.activeRunId === details.summary.run_id;
        return {
          activeRunId: details.summary.run_id,
          runStatus: details.summary.status,
          runError: sameRun ? state.runError : null,
          lastSeq: sameRun ? state.lastSeq : 0,
          totalTokens: {
            input_tokens: details.summary.total_tokens.input_tokens,
            output_tokens: details.summary.total_tokens.output_tokens,
          },
          nodesById: nextNodesById,
          ...computeRunningNodes(nextNodesById),
          logsByNodeId: sameRun ? state.logsByNodeId : {},
          rolledBackRefByNodeId: sameRun ? state.rolledBackRefByNodeId : {},
        };
      });
    },

    reset(): void {
      cancelPendingRunEvents();
      set(createInitialData());
    },
  };
});

// Live activity: views watch sessions (which invocations run) and invocations (their pictures);
// at most MAX_LIVE_FOLLOWS invocations are followed. One listener per session on its shared socket.
interface LiveWatch {
  readonly sessionId: SessionId;
  readonly order: number;
  count: number;
  /** Watches of it that are pinned (an inspector): they fold its text and keep it followed. */
  pinned: number;
  ended: boolean;
  unfollow: (() => void) | null;
  /**
   * A follow was sent and its catch-up is coming: what it brings again (thinking and text so far,
   * the sub-agents at work) is no sign of life. Its progress frame comes last and ends it.
   */
  catchingUp: boolean;
}

interface LiveSession {
  /** Session watches plus invocation watches of the session. */
  refs: number;
  /** The socket's replay is over: a start from here on is one the read of what runs now did not cover. */
  replayed: boolean;
  close: () => void;
  /** Starts and ends that came while the daemon was asked what runs now, in order; `null`: not asked. */
  pending: DurableEventFrame[] | null;
  /** Since the last frame the socket: is not lost (`here`), was lost (`away`), tries again after a loss (`retrying`). */
  reach: 'here' | 'away' | 'retrying';
  /** Says the daemon is away once the socket has been away for `UNREACHABLE_AFTER_MS`. */
  awayTimer: ReturnType<typeof setTimeout> | null;
  /** Events were lost on the socket: re-read watched invocation insides once connected again. */
  lagged: boolean;
}

/** A quick reconnect says nothing: the socket is called lost after a failed attempt or this long away. */
export const UNREACHABLE_AFTER_MS = 1_000;

/** A view's watch of the inside of one invocation. */
interface InsideWatch {
  readonly sessionId: SessionId;
  /** It holds a place on the session's listener; `false`: no stream client, the read alone. */
  readonly live: boolean;
  count: number;
  /** Reads sent so far: only the newest one's answer is taken. */
  reads: number;
  /** Changes that came while a read is out, in order; `null`: none is out. */
  pending: InsideChange[] | null;
}

// Each map loses its entry with the last watch of its key: nothing here grows for the life of the app.
const liveWatches = new Map<string, LiveWatch>();
const liveSessions = new Map<SessionId, LiveSession>();
const insideWatches = new Map<string, InsideWatch>();
const INSIDE_EVENT_TYPES: ReadonlySet<string> = new Set(['subagent_started', 'subagent_ended', 'process_left_running']);
let liveWatchOrder = 0;
const noRelease = (): void => {};
const NO_RUNNING: readonly RunningInvocation[] = Object.freeze([]);

// One entry of a record set, or taken out (`undefined`); the record itself when nothing changes.
function putEntry<T>(record: Readonly<Record<string, T>>, key: string, value: T | undefined): Readonly<Record<string, T>> {
  if (value === record[key]) return record;
  if (value !== undefined) return { ...record, [key]: value };
  return Object.fromEntries(Object.entries(record).filter(([k]) => k !== key));
}

function setLiveView(
  invocationId: string,
  next: (prev: LiveInvocationView | undefined) => LiveInvocationView | undefined,
): void {
  useRunTelemetryStore.setState((state) => {
    const liveByInvocationId = putEntry(state.liveByInvocationId, invocationId, next(state.liveByInvocationId[invocationId]));
    return liveByInvocationId === state.liveByInvocationId ? state : { liveByInvocationId };
  });
}

function setRunning(
  sessionId: SessionId,
  next: (prev: readonly RunningInvocation[]) => readonly RunningInvocation[] | undefined,
): void {
  useRunTelemetryStore.setState((state) => {
    const prev = state.liveRunningBySession[sessionId] ?? NO_RUNNING;
    const value = next(prev);
    return value === prev ? state : { liveRunningBySession: putEntry(state.liveRunningBySession, sessionId, value) };
  });
}

function setLiveInside(invocationId: string, value: InsideChangedEvent | undefined): void {
  useRunTelemetryStore.setState((state) => {
    const liveInsideByInvocationId = putEntry(state.liveInsideByInvocationId, invocationId, value);
    return liveInsideByInvocationId === state.liveInsideByInvocationId ? state : { liveInsideByInvocationId };
  });
}

function setInsideRead(invocationId: string, next: (prev: InsideReadState | undefined) => InsideReadState | undefined): void {
  useRunTelemetryStore.setState((state) => {
    const insideByInvocationId = putEntry(state.insideByInvocationId, invocationId, next(state.insideByInvocationId[invocationId]));
    return insideByInvocationId === state.insideByInvocationId ? state : { insideByInvocationId };
  });
}

function dropLiveText(invocationId: string): void {
  useRunTelemetryStore.setState((state) => {
    const liveTextByInvocationId = putEntry(state.liveTextByInvocationId, invocationId, undefined);
    return liveTextByInvocationId === state.liveTextByInvocationId ? state : { liveTextByInvocationId };
  });
}

// Ends the follows that lost their place before it opens new ones, so never more than the cap are open.
function rebalanceLiveFollows(): void {
  const choice = chooseLiveFollows(
    [...liveWatches].map(([invocationId, watch]) => ({ invocationId, order: watch.order, ended: watch.ended, pinned: watch.pinned > 0 })),
  );
  const followed = new Set(choice.followed);
  for (const [invocationId, watch] of liveWatches) {
    if (!followed.has(invocationId) && watch.unfollow !== null) { watch.unfollow(); watch.unfollow = null; }
  }
  for (const [invocationId, watch] of liveWatches) {
    if (followed.has(invocationId) && watch.unfollow === null) {
      watch.catchingUp = true;
      watch.unfollow = useSessionStore.getState().followInvocation(watch.sessionId, invocationId);
    }
  }
  if (useRunTelemetryStore.getState().liveOverflow !== choice.overflow) useRunTelemetryStore.setState({ liveOverflow: choice.overflow });
}

// Only a followed invocation takes frames, on its own session's socket: an overflow or finished one holds no running picture.
function receiveLiveEphemeral(sessionId: SessionId, event: EphemeralEvent): void {
  const invocationId = event.invocation_id, payload = event.payload;
  const watch = liveWatches.get(invocationId);
  if (watch === undefined || watch.unfollow === null || watch.sessionId !== sessionId) return;
  if (payload.type === 'progress') {
    watch.catchingUp = false;
    const receivedAtMs = Date.now();
    setLiveView(invocationId, (prev) => applyProgressFrame(prev, invocationId, payload, receivedAtMs));
    return;
  }
  // Any other live frame is a sign of life, though it changes no picture: a sub-agent's raw lines,
  // text, thinking. What a follow's catch-up brings again is none: its progress frame, last, says
  // how long the run had been still.
  const lively = payload.type === 'text_delta' || payload.type === 'reasoning_delta' || payload.type === 'log' || payload.type === 'inside_changed';
  if (lively && !watch.catchingUp) {
    const atMs = Date.now();
    setLiveView(invocationId, (prev) => (prev === undefined ? prev : touchLiveView(prev, atMs)));
  }
  if (payload.type === 'inside_changed') {
    const kept = payload.processes_kept ?? 0;
    setLiveInside(invocationId, {
      active_subagents: payload.active_subagents, working: payload.working ?? [], ...(kept > 0 ? { processes_kept: kept } : {}),
      ...(payload.total_subagents != null ? { total_subagents: payload.total_subagents } : {}),
      ...(payload.failed_subagents != null ? { failed_subagents: payload.failed_subagents } : {}),
    });
    // A process kept since the inside was read: a watched inside is read again (its rows are stored first).
    const inside = insideWatches.get(invocationId), read = useRunTelemetryStore.getState().insideByInvocationId[invocationId];
    const held = read?.status === 'ready' ? (read.inside.processes ?? []).length : 0;
    if (inside?.sessionId === sessionId && kept > held) readInside(invocationId, inside);
    return;
  }
  const textual = payload.type === 'text_delta' || payload.type === 'reasoning_delta' || payload.type === 'text_so_far' || payload.type === 'reasoning_so_far';
  if (!textual || watch.pinned === 0) return;
  const whole = payload.type === 'text_so_far' || payload.type === 'reasoning_so_far';
  // The answer to a follow is the whole text so far: it replaces what is held, a delta adds to it.
  const piece = payload.text, isText = payload.type === 'text_delta' || payload.type === 'text_so_far';
  useRunTelemetryStore.setState((state) => {
    const prev = state.liveTextByInvocationId[invocationId] ?? { text: '', reasoning: '' };
    const add = (held: string): string => appendLiveText(whole ? '' : held, piece);
    const next: LiveText = isText ? { ...prev, text: add(prev.text) } : { ...prev, reasoning: add(prev.reasoning) };
    return { liveTextByInvocationId: { ...state.liveTextByInvocationId, [invocationId]: next } };
  });
}

function receiveLiveEvent(sessionId: SessionId, frame: DurableEventFrame): void {
  if (frame.stream === 'session' && INSIDE_EVENT_TYPES.has(frame.eventType)) { receiveInsideEvent(sessionId, frame); return; }
  if (frame.stream !== 'session' || (frame.eventType !== 'invocation_started' && frame.eventType !== 'invocation_finished')) return;
  const entry = liveSessions.get(sessionId);
  // A replayed start is covered by the read: its run may have died with a daemon that stopped.
  if (frame.eventType === 'invocation_finished' || entry?.replayed === true) {
    entry?.pending?.push(frame);
    setRunning(sessionId, (prev) => applyRunningInvocationEvent(prev, frame));
  }
  if (frame.eventType !== 'invocation_finished') return;
  const named = frame.event['invocation_id'];
  const invocationId = typeof named === 'string' ? named : frame.invocation_id;
  if (invocationId === null) return;
  setLiveInside(invocationId, undefined);
  // Its end writes the run's sub-agent figures: a watched inside is read again.
  const inside = insideWatches.get(invocationId);
  if (inside?.sessionId === sessionId) readInside(invocationId, inside);
  const watch = liveWatches.get(invocationId);
  if (watch === undefined || watch.ended) return;
  watch.ended = true;
  setLiveView(invocationId, () => undefined);
  rebalanceLiveFollows();
}

const runningFromRead = (r: LiveRunningInvocation): RunningInvocation =>
  ({ invocationId: r.invocation_id, turnId: r.turn_id ?? null, cardId: r.card_id ?? null, agentId: r.agent_id, nodeId: r.node_id, kind: r.kind ?? null });

// The daemon's answer becomes the running list, then the starts and ends that came while it was
// asked go over it in order, so the answer neither loses nor undoes them; only the newest ask
// counts. Without the route the events alone keep the list.
function seedLiveRunning(sessionId: SessionId, entry: LiveSession, retry: boolean = true): void {
  const client = useSessionStore.getState().client;
  if (client?.listRunningInvocations === undefined) return;
  const pending: DurableEventFrame[] = [];
  entry.pending = pending;
  client.listRunningInvocations(sessionId).then(
    (now): void => {
      if (liveSessions.get(sessionId) !== entry || entry.pending !== pending) return;
      entry.pending = null;
      let running: readonly RunningInvocation[] = now.map(runningFromRead);
      for (const frame of pending) running = applyRunningInvocationEvent(running, frame);
      setRunning(sessionId, () => running);
    },
    // A failed read is asked once more: it is the one source of the runs older than the socket.
    (): void => {
      if (entry.pending !== pending) return;
      entry.pending = null;
      if (retry && liveSessions.get(sessionId) === entry) seedLiveRunning(sessionId, entry, false);
    },
  );
}

function setUnreachable(sessionId: SessionId, lost: boolean, entry?: LiveSession): void {
  if (entry !== undefined && !lost) {
    entry.reach = 'here';
    if (entry.awayTimer !== null) clearTimeout(entry.awayTimer);
    entry.awayTimer = null;
  }
  useRunTelemetryStore.setState((state) => {
    if ((state.liveUnreachableBySession[sessionId] === true) === lost) return state;
    return { liveUnreachableBySession: putEntry(state.liveUnreachableBySession, sessionId, lost ? true : undefined) };
  });
}

function openLiveSession(sessionId: SessionId): boolean {
  const open = liveSessions.get(sessionId);
  if (open !== undefined) { open.refs += 1; return true; }
  const client = useSessionStore.getState().eventStreamClient;
  if (client === null) return false;
  const entry: LiveSession = { refs: 1, replayed: false, close: noRelease, pending: null, reach: 'here', awayTimer: null, lagged: false };
  liveSessions.set(sessionId, entry);
  const handle = client.openSessionStream(sessionId, {
    onEphemeral: (event): void => {
      setUnreachable(sessionId, false, entry);
      if (event.payload.type !== 'replay_done') { receiveLiveEphemeral(sessionId, event); return; }
      // Every socket, first or after a restart or a lag, reads what runs now once its replay is
      // over: the read then covers every start the replay held.
      entry.replayed = true;
      seedLiveRunning(sessionId, entry);
    },
    onEvent: (frame): void => { setUnreachable(sessionId, false, entry); receiveLiveEvent(sessionId, frame); },
    onLagged: (): void => { entry.lagged = true; },
    onStateChange: (state): void => {
      // The daemon is called away after a failed attempt or a second without the socket, until a frame comes again.
      if (state === 'connecting' && entry.reach === 'away') entry.reach = 'retrying';
      if ((state === 'disconnected' || state === 'error') && liveSessions.get(sessionId) === entry) {
        if (entry.reach === 'retrying') setUnreachable(sessionId, true);
        else if (entry.reach === 'here') {
          entry.reach = 'away';
          entry.awayTimer = setTimeout((): void => { entry.awayTimer = null; setUnreachable(sessionId, true); }, UNREACHABLE_AFTER_MS);
        }
      }
      // A read still asked belongs to a connection that ended: its answer is dropped.
      if (state !== 'connected') entry.pending = null;
      // A new socket replays again: a start counts only after its own end of the replay.
      if (state === 'connecting' || state === 'disconnected') entry.replayed = false;
      // The daemon cannot be reached: nothing is known to run.
      if (state === 'error') setRunning(sessionId, () => undefined);
      if (state !== 'connected') return;
      // The new socket's follows bring the text so far again: the text kept would be there twice,
      // and none of it is a sign of life.
      for (const [id, watch] of liveWatches) {
        if (watch.sessionId !== sessionId) continue;
        if (watch.unfollow !== null) watch.catchingUp = true;
        if (watch.pinned > 0) dropLiveText(id);
      }
      if (!entry.lagged) return;
      entry.lagged = false;
      for (const [invocationId, watch] of insideWatches) if (watch.sessionId === sessionId) readInside(invocationId, watch);
    },
  });
  entry.close = (): void => { handle.close(); };
  return true;
}

function closeLiveSession(sessionId: SessionId): void {
  const open = liveSessions.get(sessionId);
  if (open === undefined) return;
  open.refs -= 1;
  if (open.refs > 0) return;
  liveSessions.delete(sessionId);
  open.close();
  setRunning(sessionId, () => undefined);
  setUnreachable(sessionId, false, open);
}

function watchLiveSession(sessionId: SessionId): () => void {
  if (!openLiveSession(sessionId)) return noRelease;
  let released = false;
  return (): void => {
    if (released) return;
    released = true;
    closeLiveSession(sessionId);
  };
}

function watchLive(sessionId: SessionId, invocationId: string, pinned: boolean = false): () => void {
  const existing = liveWatches.get(invocationId);
  if (existing !== undefined) {
    existing.count += 1;
    if (pinned) {
      existing.pinned += 1;
      // The first pin follows anew, so the daemon's catch-up brings the text from the first word.
      if (existing.pinned === 1) { dropLiveText(invocationId); existing.unfollow?.(); existing.unfollow = null; }
      rebalanceLiveFollows();
    }
  } else {
    if (!openLiveSession(sessionId)) return noRelease;
    liveWatchOrder += 1;
    liveWatches.set(invocationId, { sessionId, order: liveWatchOrder, count: 1, pinned: pinned ? 1 : 0, ended: false, unfollow: null, catchingUp: false });
    rebalanceLiveFollows();
  }
  let released = false;
  return (): void => {
    if (released) return;
    released = true;
    const watch = liveWatches.get(invocationId);
    if (watch === undefined) return;
    watch.count -= 1;
    if (pinned) { watch.pinned -= 1; if (watch.pinned === 0) dropLiveText(invocationId); }
    if (watch.count > 0) { if (pinned) rebalanceLiveFollows(); return; }
    liveWatches.delete(invocationId);
    watch.unfollow?.();
    setLiveView(invocationId, () => undefined);
    setLiveInside(invocationId, undefined);
    rebalanceLiveFollows();
    closeLiveSession(watch.sessionId);
  };
}

// `null`: the event holds no record this client can read; the inside is then read again.
function readInsideChange(frame: DurableEventFrame): InsideChange | null {
  try {
    if (frame.eventType === 'process_left_running') return { process: parseRunProcessRecord(frame.event['process'], 'process_left_running.process') };
    const subRun = frame.event['sub_run'];
    return subRun === undefined || subRun === null ? null : { subRun: parseSubRunRecord(subRun, `${frame.eventType}.sub_run`) };
  } catch {
    return null;
  }
}

// A sub-agent's events name the invocation it ran inside; a process's names its own.
function receiveInsideEvent(sessionId: SessionId, frame: DurableEventFrame): void {
  const named = frame.event['parent_invocation_id'] ?? frame.event['invocation_id'];
  const watch = typeof named === 'string' ? insideWatches.get(named) : undefined;
  if (typeof named !== 'string' || watch === undefined || watch.sessionId !== sessionId) return;
  const change = readInsideChange(frame);
  if (change === null) { readInside(named, watch); return; }
  if (watch.pending !== null) { watch.pending.push(change); return; }
  setInsideRead(named, (prev) => (prev?.status === 'ready' ? { status: 'ready', inside: applyInsideChange(prev.inside, change) } : prev));
}

function readInside(invocationId: string, watch: InsideWatch): void {
  const client = useSessionStore.getState().client;
  if (client?.getInvocationInside === undefined) return;
  watch.reads += 1;
  watch.pending = [];
  const ticket = watch.reads;
  const current = (): boolean => insideWatches.get(invocationId) === watch && watch.reads === ticket;
  client.getInvocationInside(invocationId).then(
    (answer): void => {
      if (!current()) return;
      const changes = watch.pending ?? [];
      watch.pending = null;
      setInsideRead(invocationId, () => ({ status: 'ready', inside: changes.reduce(applyInsideChange, answer) }));
    },
    (err: unknown): void => {
      if (!current()) return;
      watch.pending = null;
      const message = err instanceof Error ? err.message : String(err);
      setInsideRead(invocationId, (prev) => (prev?.status === 'ready' ? prev : { status: 'failed', message }));
    },
  );
}

function watchInside(sessionId: SessionId, invocationId: string): () => void {
  const existing = insideWatches.get(invocationId);
  if (existing !== undefined) existing.count += 1;
  else {
    if (useSessionStore.getState().client?.getInvocationInside === undefined) return noRelease;
    const watch: InsideWatch = { sessionId, live: openLiveSession(sessionId), count: 1, reads: 0, pending: null };
    insideWatches.set(invocationId, watch);
    setInsideRead(invocationId, () => ({ status: 'loading' }));
    readInside(invocationId, watch);
  }
  let released = false;
  return (): void => {
    if (released) return;
    released = true;
    const watch = insideWatches.get(invocationId);
    if (watch === undefined) return;
    watch.count -= 1;
    if (watch.count > 0) return;
    insideWatches.delete(invocationId);
    setInsideRead(invocationId, () => undefined);
    if (watch.live) closeLiveSession(watch.sessionId);
  };
}

export function selectLiveInside(invocationId: string): (state: RunTelemetryStoreState) => InsideChangedEvent | undefined {
  return (state: RunTelemetryStoreState): InsideChangedEvent | undefined => state.liveInsideByInvocationId[invocationId];
}

export function selectInvocationInside(invocationId: string): (state: RunTelemetryStoreState) => InsideReadState | undefined {
  return (state: RunTelemetryStoreState): InsideReadState | undefined => state.insideByInvocationId[invocationId];
}

export function selectRunningInvocations(
  sessionId: SessionId,
): (state: RunTelemetryStoreState) => readonly RunningInvocation[] {
  return (state: RunTelemetryStoreState): readonly RunningInvocation[] =>
    state.liveRunningBySession[sessionId] ?? NO_RUNNING;
}

export function selectLiveText(
  invocationId: string,
): (state: RunTelemetryStoreState) => LiveText | undefined {
  return (state: RunTelemetryStoreState): LiveText | undefined =>
    state.liveTextByInvocationId[invocationId];
}

export function selectLiveInvocation(
  invocationId: string,
): (state: RunTelemetryStoreState) => LiveInvocationView | undefined {
  return (state: RunTelemetryStoreState): LiveInvocationView | undefined =>
    state.liveByInvocationId[invocationId];
}

/** Whether the session's event socket lost the daemon (see `liveUnreachableBySession`). */
export function selectLiveUnreachable(sessionId: SessionId): (state: RunTelemetryStoreState) => boolean {
  return (state: RunTelemetryStoreState): boolean => state.liveUnreachableBySession[sessionId] === true;
}

export function selectLiveOverflow(state: RunTelemetryStoreState): number {
  return state.liveOverflow;
}

export function selectNodeRuntime(
  nodeId: NodeId,
): (state: RunTelemetryStoreState) => NodeRuntimeState | undefined {
  return (state: RunTelemetryStoreState): NodeRuntimeState | undefined =>
    state.nodesById[nodeId];
}

export function selectNodeLogs(
  nodeId: NodeId,
): (state: RunTelemetryStoreState) => readonly LogLineEntry[] {
  return (state: RunTelemetryStoreState): readonly LogLineEntry[] =>
    state.logsByNodeId[nodeId] ?? EMPTY_LOGS;
}

export function selectNodeRollbackRef(
  nodeId: NodeId,
): (state: RunTelemetryStoreState) => string | undefined {
  return (state: RunTelemetryStoreState): string | undefined =>
    state.rolledBackRefByNodeId[nodeId];
}

const activeRunSummaryByState = new WeakMap<
  RunTelemetryStoreState,
  ActiveRunSummary
>();
let lastActiveRunSummary: ActiveRunSummary | null = null;

function isSameActiveRunSummary(
  summary: ActiveRunSummary,
  state: RunTelemetryStoreState,
): boolean {
  return (
    summary.runId === state.activeRunId &&
    summary.status === state.runStatus &&
    summary.totalTokens.input_tokens === state.totalTokens.input_tokens &&
    summary.totalTokens.output_tokens === state.totalTokens.output_tokens
  );
}

export function selectActiveRunSummary(
  state: RunTelemetryStoreState,
): ActiveRunSummary {
  const cachedForState = activeRunSummaryByState.get(state);
  if (
    cachedForState !== undefined &&
    isSameActiveRunSummary(cachedForState, state)
  ) {
    return cachedForState;
  }
  if (
    lastActiveRunSummary !== null &&
    isSameActiveRunSummary(lastActiveRunSummary, state)
  ) {
    activeRunSummaryByState.set(state, lastActiveRunSummary);
    return lastActiveRunSummary;
  }
  const next: ActiveRunSummary = Object.freeze({
    runId: state.activeRunId,
    status: state.runStatus,
    totalTokens: Object.freeze({
      input_tokens: state.totalTokens.input_tokens,
      output_tokens: state.totalTokens.output_tokens,
    }),
  });
  lastActiveRunSummary = next;
  activeRunSummaryByState.set(state, next);
  return next;
}
