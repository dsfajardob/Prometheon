import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  BreakReason,
  LimitHoldSummary,
  LogLineEntry,
  NodeId,
  NodeRuntimeState,
  RunDetailsResponse,
  RunEvent,
  RunId,
  RunStatus,
  TokenUsage,
} from '@prometheon/contracts';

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
