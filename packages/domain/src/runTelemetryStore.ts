import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  BreakReason,
  EphemeralEvent,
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
import { appendLiveText, applyProgressFrame, applyRunningInvocationEvent, chooseLiveFollows } from './liveProgress';
import type { LiveInvocationView, LiveText, RunningInvocation } from './liveProgress';
import { useSessionStore } from './sessionStore';

export type WebSocketConnectionState =
  | 'disconnected'
  | 'connecting'
  | 'connected'
  | 'error';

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
  readonly logsByNodeId: Readonly<Record<string, readonly LogLineEntry[]>>;
  readonly rolledBackRefByNodeId: Readonly<Record<string, string>>;
  readonly wsState: WebSocketConnectionState;
  readonly beginRun: (runId: RunId) => void;
  readonly setWsState: (wsState: WebSocketConnectionState) => void;
  readonly applyRunEvent: (event: RunEvent, seq?: number) => void;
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
    logsByNodeId: {},
    rolledBackRefByNodeId: {},
    wsState: 'disconnected',
  };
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
  if (existing.length < maxLines) {
    return [...existing, entry];
  }
  return [...existing.slice(existing.length - maxLines + 1), entry];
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
    const nextNode: NodeRuntimeState = {
      ...prev,
      status: payload.status,
      iteration: payload.iteration,
      error: payload.error ?? null,
      ...(payload.status !== 'Running' ? { guardWarning: null } : {}),
      // The invocation behind this state; a new run of the node without one drops the old id.
      ...(payload.invocation_id != null
        ? { invocationId: payload.invocation_id }
        : payload.status === 'Running'
          ? { invocationId: null }
          : {}),
    };
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      nodesById: {
        ...state.nodesById,
        [payload.node_id]: nextNode,
      },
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
    return {
      activeRunId: state.activeRunId ?? payload.run_id,
      nodesById: {
        ...state.nodesById,
        [payload.node_id]: nextNode,
      },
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
> = create<RunTelemetryStoreState>((set) => ({
  ...createInitialData(),
  limitHolds: [],
  liveByInvocationId: {},
  liveOverflow: 0,
  liveRunningBySession: {},
  liveTextByInvocationId: {},
  liveUnreachableBySession: {},
  watchLiveSession,
  watchLiveInvocation: watchLive,

  setLimitHolds(holds: readonly LimitHoldSummary[]): void {
    set({ limitHolds: holds });
  },

  beginRun(runId: RunId): void {
    set({
      activeRunId: runId,
      runStatus: 'Queued',
      runError: null,
      lastSeq: 0,
      totalTokens: { ...ZERO_TOKENS },
      nodesById: {},
      logsByNodeId: {},
      rolledBackRefByNodeId: {},
    });
  },

  setWsState(wsState: WebSocketConnectionState): void {
    set({ wsState });
  },

  applyRunEvent(event: RunEvent, seq?: number): void {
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

  hydrateRunDetails(details: RunDetailsResponse): void {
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
        logsByNodeId: sameRun ? state.logsByNodeId : {},
        rolledBackRefByNodeId: sameRun ? state.rolledBackRefByNodeId : {},
      };
    });
  },

  reset(): void {
    set(createInitialData());
  },
}));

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
}

/** A quick reconnect says nothing: the socket is called lost after a failed attempt or this long away. */
export const UNREACHABLE_AFTER_MS = 1_000;

const liveWatches = new Map<string, LiveWatch>();
const liveSessions = new Map<SessionId, LiveSession>();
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
      watch.unfollow = useSessionStore.getState().followInvocation(watch.sessionId, invocationId);
    }
  }
  if (useRunTelemetryStore.getState().liveOverflow !== choice.overflow) useRunTelemetryStore.setState({ liveOverflow: choice.overflow });
}

// Only a followed invocation takes frames: an overflow or finished one holds no running picture.
function receiveLiveEphemeral(event: EphemeralEvent): void {
  const invocationId = event.invocation_id, payload = event.payload;
  const watch = liveWatches.get(invocationId);
  if (watch === undefined || watch.unfollow === null) return;
  if (payload.type === 'progress') {
    const receivedAtMs = Date.now();
    setLiveView(invocationId, (prev) => applyProgressFrame(prev, invocationId, payload, receivedAtMs));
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
  const watch = invocationId === null ? undefined : liveWatches.get(invocationId);
  if (invocationId === null || watch === undefined || watch.ended) return;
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
  const entry: LiveSession = { refs: 1, replayed: false, close: noRelease, pending: null, reach: 'here', awayTimer: null };
  liveSessions.set(sessionId, entry);
  const handle = client.openSessionStream(sessionId, {
    onEphemeral: (event): void => {
      setUnreachable(sessionId, false, entry);
      if (event.payload.type !== 'replay_done') { receiveLiveEphemeral(event); return; }
      // Every socket, first or after a restart or a lag, reads what runs now once its replay is
      // over: the read then covers every start the replay held.
      entry.replayed = true;
      seedLiveRunning(sessionId, entry);
    },
    onEvent: (frame): void => { setUnreachable(sessionId, false, entry); receiveLiveEvent(sessionId, frame); },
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
      // The new socket's follows bring the text so far again: the text kept would be there twice.
      for (const [id, watch] of liveWatches) if (watch.sessionId === sessionId && watch.pinned > 0) dropLiveText(id);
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
    liveWatches.set(invocationId, { sessionId, order: liveWatchOrder, count: 1, pinned: pinned ? 1 : 0, ended: false, unfollow: null });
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
    rebalanceLiveFollows();
    closeLiveSession(watch.sessionId);
  };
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

export function selectActiveRunSummary(
  state: RunTelemetryStoreState,
): ActiveRunSummary {
  return {
    runId: state.activeRunId,
    status: state.runStatus,
    totalTokens: state.totalTokens,
  };
}
