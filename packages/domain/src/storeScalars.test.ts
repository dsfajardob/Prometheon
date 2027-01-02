import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  FlowGraph,
  NodeRuntimeState,
  RunDetailsResponse,
  Session,
  ValidationDiagnostic,
} from '@prometheon/contracts';
import { createBlankTurnAwareFlow } from './flowTemplatesLibrary';
import { useFlowGraphStore } from './flowGraphStore';
import {
  selectActiveRunSummary,
  useRunTelemetryStore,
} from './runTelemetryStore';
import { useSessionStore } from './sessionStore';
import { makeCard, makeSession, makeTurn } from './testing/sessionFixtures';

function expectedErrorCount(
  diagnostics: readonly ValidationDiagnostic[],
): number {
  return diagnostics.filter((d) => d.severity === 'error').length;
}

function expectedRunningNodeKey(
  nodesById: Readonly<Record<string, NodeRuntimeState>>,
): string {
  const ids: string[] = [];
  for (const [nodeId, runtime] of Object.entries(nodesById)) {
    if (runtime.status === 'Running') {
      ids.push(nodeId);
    }
  }
  ids.sort();
  return ids.join('\0');
}

function expectedRunningSessionsKey(sessions: readonly Session[]): string {
  return sessions
    .filter((session) => session.status === 'Running')
    .map((session) => session.id)
    .join('\n');
}

function makeDiagnostic(
  severity: ValidationDiagnostic['severity'],
  code: string,
  message: string,
): ValidationDiagnostic {
  return {
    code,
    severity,
    message,
    node_id: null,
    edge_id: null,
  };
}

describe('P7-STORE-SCALARS: flowGraphStore.validationErrorCount', () => {
  beforeEach(() => {
    useFlowGraphStore.getState().loadFlow(createBlankTurnAwareFlow());
  });

  it('stays strictly equal to error-severity validationDiagnostics across graph mutations and undo/redo', () => {
    const initial = useFlowGraphStore.getState();
    expect(initial.validationErrorCount).toBe(
      expectedErrorCount(initial.validationDiagnostics),
    );

    // Load a flow with an unassigned Agent node (produces an AgentNotChosen error).
    const base = createBlankTurnAwareFlow();
    const flowWithUnassignedAgent: FlowGraph = {
      ...base,
      nodes: [
        ...base.nodes,
        {
          id: 'agent-unassigned',
          label: 'Unassigned Agent',
          position: { x: 240, y: 120 },
          kind: {
            Agent: {
              agent_id: null,
              overrides: null,
              output_globs: [],
              required_output: null,
            },
          },
          inputs: [],
          outputs: [],
          ui_meta: null,
        },
      ],
    };

    useFlowGraphStore.getState().loadFlow(flowWithUnassignedAgent);
    const afterLoad = useFlowGraphStore.getState();
    expect(afterLoad.validationErrorCount).toBeGreaterThan(0);
    expect(afterLoad.validationErrorCount).toBe(
      expectedErrorCount(afterLoad.validationDiagnostics),
    );

    // Removing the broken node drops validationErrorCount back in sync.
    useFlowGraphStore.getState().removeNode('agent-unassigned');
    const afterRemove = useFlowGraphStore.getState();
    expect(afterRemove.validationErrorCount).toBe(
      expectedErrorCount(afterRemove.validationDiagnostics),
    );
    expect(afterRemove.validationErrorCount).toBeLessThan(
      afterLoad.validationErrorCount,
    );

    // Undo restores the broken node and error count.
    useFlowGraphStore.getState().undoGraphMutation();
    const afterUndo = useFlowGraphStore.getState();
    expect(afterUndo.validationErrorCount).toBe(afterLoad.validationErrorCount);
    expect(afterUndo.validationErrorCount).toBe(
      expectedErrorCount(afterUndo.validationDiagnostics),
    );

    // Redo removes it again.
    useFlowGraphStore.getState().redoGraphMutation();
    const afterRedo = useFlowGraphStore.getState();
    expect(afterRedo.validationErrorCount).toBe(
      afterRemove.validationErrorCount,
    );
    expect(afterRedo.validationErrorCount).toBe(
      expectedErrorCount(afterRedo.validationDiagnostics),
    );
  });

  it('syncs on setValidationResponse, syncDraftValidation, direct setState, and ignores unrelated updates', async () => {
    const errA = makeDiagnostic('error', 'E_A', 'Error A');
    const errB = makeDiagnostic('error', 'E_B', 'Error B');
    const warnA = makeDiagnostic('warning', 'W_A', 'Warning A');
    const warnB = makeDiagnostic('warning', 'W_B', 'Warning B');

    useFlowGraphStore.getState().setValidationResponse({
      valid: false,
      errors: [errA, errB],
      warnings: [warnA],
    });
    expect(useFlowGraphStore.getState().validationErrorCount).toBe(2);

    // Unrelated updates leave validationErrorCount untouched.
    useFlowGraphStore.getState().selectNode('start');
    useFlowGraphStore.getState().focusFrame('frame-1');
    useFlowGraphStore.getState().clearConnectionError();
    expect(useFlowGraphStore.getState().validationErrorCount).toBe(2);

    // Draft validation from daemon updates validationErrorCount to exact error count.
    const validateFlowDraft = vi.fn().mockResolvedValue({
      valid: false,
      errors: [errA],
      warnings: [warnA, warnB],
    });
    await useFlowGraphStore
      .getState()
      .syncDraftValidation({ validateFlowDraft });
    expect(useFlowGraphStore.getState().validationErrorCount).toBe(1);
    expect(useFlowGraphStore.getState().validationErrorCount).toBe(
      expectedErrorCount(useFlowGraphStore.getState().validationDiagnostics),
    );

    // External setState patching validationDiagnostics keeps scalar strictly synchronized.
    useFlowGraphStore.setState({
      validationDiagnostics: [warnA, errA, errB, warnB],
    });
    expect(useFlowGraphStore.getState().validationErrorCount).toBe(2);

    useFlowGraphStore.setState({ validationDiagnostics: [warnA] });
    expect(useFlowGraphStore.getState().validationErrorCount).toBe(0);
  });
});

describe('P7-STORE-SCALARS: runTelemetryStore running scalars & selectActiveRunSummary', () => {
  beforeEach(() => {
    useRunTelemetryStore.getState().reset();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('maintains sorted runningNodeIdsKey and runningNodeCount only on running status transitions', () => {
    const store = useRunTelemetryStore.getState();
    expect(store.runningNodeIdsKey).toBe('');
    expect(store.runningNodeCount).toBe(0);

    store.beginRun('run-1');
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe('');
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(0);

    // Nodes enter Running in reverse lexicographical order; key stays sorted.
    store.applyRunEvent({
      NodeStateChanged: {
        run_id: 'run-1',
        node_id: 'node-z',
        status: 'Running',
        iteration: 1,
        timestamp_unix_ms: 10,
        error: null,
      },
    });
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe('node-z');
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(1);

    store.applyRunEvent({
      NodeStateChanged: {
        run_id: 'run-1',
        node_id: 'node-a',
        status: 'Running',
        iteration: 1,
        timestamp_unix_ms: 20,
        error: null,
      },
    });
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe(
      'node-a\0node-z',
    );
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(2);

    // Non-running transition and staying-Running transition do not scan nodesById.
    const entriesSpy = vi.spyOn(Object, 'entries');
    store.applyRunEvent({
      NodeStateChanged: {
        run_id: 'run-1',
        node_id: 'node-m',
        status: 'Pending',
        iteration: 0,
        timestamp_unix_ms: 25,
        error: null,
      },
    });
    store.applyRunEvent({
      NodeStateChanged: {
        run_id: 'run-1',
        node_id: 'node-a',
        status: 'Running',
        iteration: 2,
        timestamp_unix_ms: 30,
        error: null,
      },
    });

    // High-frequency log & telemetry chunks NEVER scan nodesById or alter running scalars.
    for (let i = 0; i < 100; i += 1) {
      store.applyRunEvent({
        NodeLogChunk: {
          run_id: 'run-1',
          node_id: 'node-a',
          stream: 'Stdout',
          text: `chunk-${String(i)}\n`,
          timestamp_unix_ms: 100 + i,
        },
      });
      store.applyRunEvent({
        NodeTelemetry: {
          run_id: 'run-1',
          node_id: 'node-a',
          iteration: 2,
          token_usage: { input_tokens: 1, output_tokens: 1 },
          run_tokens: { input_tokens: i + 1, output_tokens: i + 1 },
          quota_status: 'Healthy',
        },
      });
    }
    expect(entriesSpy).not.toHaveBeenCalled();
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe(
      'node-a\0node-z',
    );
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(2);

    // Leaving Running via NodeStateChanged updates both scalars.
    store.applyRunEvent({
      NodeStateChanged: {
        run_id: 'run-1',
        node_id: 'node-z',
        status: 'Succeeded',
        iteration: 1,
        timestamp_unix_ms: 300,
        error: null,
      },
    });
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe('node-a');
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(1);

    // Leaving Running via LoopBreakTriggered rollback updates both scalars.
    store.applyRunEvent({
      LoopBreakTriggered: {
        run_id: 'run-1',
        node_id: 'node-a',
        iteration: 2,
        reason: 'MaxIterationsReached',
        rolled_back_to_ref: 'refs/flows/run-1/node-a/iter_1',
      },
    });
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe('');
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(0);
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe(
      expectedRunningNodeKey(useRunTelemetryStore.getState().nodesById),
    );
  });

  it('syncs runningNodeIdsKey and runningNodeCount on hydrateRunDetails, external setState, and reset', () => {
    const details: RunDetailsResponse = {
      summary: {
        run_id: 'run-hydrate',
        flow_id: 'flw_1',
        status: 'Running',
        started_at_ms: 1,
        finished_at_ms: null,
        total_tokens: { input_tokens: 10, output_tokens: 5 },
      },
      nodes: [
        {
          node_id: 'n-c',
          status: 'Running',
          iteration: 1,
          token_usage: { input_tokens: 5, output_tokens: 2 },
          quota_status: 'Healthy',
          break_reason: null,
          outputs: {},
          log_asset: null,
          error: null,
        },
        {
          node_id: 'n-b',
          status: 'Succeeded',
          iteration: 1,
          token_usage: { input_tokens: 3, output_tokens: 2 },
          quota_status: 'Healthy',
          break_reason: null,
          outputs: {},
          log_asset: null,
          error: null,
        },
        {
          node_id: 'n-a',
          status: 'Running',
          iteration: 1,
          token_usage: { input_tokens: 2, output_tokens: 1 },
          quota_status: 'Healthy',
          break_reason: null,
          outputs: {},
          log_asset: null,
          error: null,
        },
      ],
      result_branches: [],
    };

    useRunTelemetryStore.getState().hydrateRunDetails(details);
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe('n-a\0n-c');
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(2);

    // Direct setState maintains parity.
    const existingA = useRunTelemetryStore.getState().nodesById['n-a'];
    expect(existingA).toBeDefined();
    if (existingA !== undefined) {
      useRunTelemetryStore.setState({
        nodesById: { 'n-a': { ...existingA, status: 'Succeeded' } },
      });
    }
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe('');
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(0);

    // Hydrate again then reset clears both scalars.
    useRunTelemetryStore.getState().hydrateRunDetails(details);
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(2);
    useRunTelemetryStore.getState().reset();
    expect(useRunTelemetryStore.getState().runningNodeIdsKey).toBe('');
    expect(useRunTelemetryStore.getState().runningNodeCount).toBe(0);
  });

  it('stabilizes selectActiveRunSummary across repeated reads, unrelated events, and alternating initial snapshots', () => {
    const store = useRunTelemetryStore.getState();

    // Stable across repeated calls on initial state.
    const initA = selectActiveRunSummary(useRunTelemetryStore.getState());
    const initB = selectActiveRunSummary(useRunTelemetryStore.getState());
    expect(initA).toBe(initB);
    expect(initA).toEqual({
      runId: null,
      status: null,
      totalTokens: { input_tokens: 0, output_tokens: 0 },
    });

    store.beginRun('run-stable');
    store.applyRunEvent({
      RunStateChanged: {
        run_id: 'run-stable',
        status: 'Running',
        timestamp_unix_ms: 1,
        error: null,
      },
    });
    store.applyRunEvent({
      NodeTelemetry: {
        run_id: 'run-stable',
        node_id: 'n1',
        iteration: 1,
        token_usage: { input_tokens: 40, output_tokens: 15 },
        run_tokens: { input_tokens: 40, output_tokens: 15 },
        quota_status: 'Healthy',
      },
    });

    const active1 = selectActiveRunSummary(useRunTelemetryStore.getState());
    expect(active1).not.toBe(initA);
    expect(active1).toEqual({
      runId: 'run-stable',
      status: 'Running',
      totalTokens: { input_tokens: 40, output_tokens: 15 },
    });

    // Unrelated mutations MUST return the exact same object reference (Zustand v5 Object.is safe).
    store.setWsState('connected');
    store.applyRunEvent({
      NodeLogChunk: {
        run_id: 'run-stable',
        node_id: 'n1',
        stream: 'Stdout',
        text: 'working...',
        timestamp_unix_ms: 2,
      },
    });
    store.applyRunEvent({
      NodeStateChanged: {
        run_id: 'run-stable',
        node_id: 'n1',
        status: 'Running',
        iteration: 1,
        timestamp_unix_ms: 3,
        error: null,
      },
    });
    const activeAfterLogs = selectActiveRunSummary(
      useRunTelemetryStore.getState(),
    );
    expect(activeAfterLogs).toBe(active1);

    // Telemetry event with identical total run_tokens keeps the exact same cached reference.
    store.applyRunEvent({
      NodeTelemetry: {
        run_id: 'run-stable',
        node_id: 'n1',
        iteration: 1,
        token_usage: { input_tokens: 0, output_tokens: 0 },
        run_tokens: { input_tokens: 40, output_tokens: 15 },
        quota_status: 'Healthy',
      },
    });
    expect(selectActiveRunSummary(useRunTelemetryStore.getState())).toBe(
      active1,
    );

    // Alternating getState() and getInitialState() (useSyncExternalStore SSR/dev check) never oscillates.
    const liveSnap = useRunTelemetryStore.getState();
    const initialSnap = useRunTelemetryStore.getInitialState();
    const initialFromSnap = selectActiveRunSummary(initialSnap);
    expect(selectActiveRunSummary(liveSnap)).toBe(active1);
    expect(selectActiveRunSummary(initialSnap)).toBe(initialFromSnap);
    expect(selectActiveRunSummary(liveSnap)).toBe(active1);

    // When tokens or status actually change, a new reference is returned and then stabilized.
    store.applyRunEvent({
      NodeTelemetry: {
        run_id: 'run-stable',
        node_id: 'n1',
        iteration: 1,
        token_usage: { input_tokens: 10, output_tokens: 5 },
        run_tokens: { input_tokens: 50, output_tokens: 20 },
        quota_status: 'Healthy',
      },
    });
    const activeUpdated = selectActiveRunSummary(
      useRunTelemetryStore.getState(),
    );
    expect(activeUpdated).not.toBe(active1);
    expect(activeUpdated).toEqual({
      runId: 'run-stable',
      status: 'Running',
      totalTokens: { input_tokens: 50, output_tokens: 20 },
    });
    expect(selectActiveRunSummary(useRunTelemetryStore.getState())).toBe(
      activeUpdated,
    );
  });
});

describe('P7-STORE-SCALARS: sessionStore.runningSessionsKey', () => {
  beforeEach(() => {
    useSessionStore.getState().reset();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('matches NotificationPrompt running-session key semantics across list, status, and reset changes', async () => {
    expect(useSessionStore.getState().runningSessionsKey).toBe('');

    const s1 = makeSession({
      id: 'ses_1',
      status: 'Running',
      turns: [makeTurn({ id: 'trn_1', session_id: 'ses_1', status: 'Running' })],
      cards: [makeCard({ id: 'crd_1', session_id: 'ses_1', code: 'C-1' })],
    });
    const s2 = makeSession({ id: 'ses_2', status: 'Paused' });
    const s3 = makeSession({ id: 'ses_3', status: 'Running' });
    const s4 = makeSession({ id: 'ses_4', status: 'NeedsYou' });

    useSessionStore.getState().setSessions([s1, s2, s3, s4]);
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_1\nses_3');
    expect(useSessionStore.getState().runningSessionsKey).toBe(
      expectedRunningSessionsKey(useSessionStore.getState().sessions),
    );

    // Reordering sessions preserves exact list order.
    useSessionStore.getState().setSessions([s3, s4, s1, s2]);
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_3\nses_1');

    // Pausing a running session removes it from runningSessionsKey.
    await useSessionStore.getState().controlSession('ses_3', 'pause');
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_1');

    // Resuming a paused session adds it back in list order.
    await useSessionStore.getState().controlSession('ses_2', 'resume');
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_1\nses_2');

    // Deleting a running session removes it.
    await useSessionStore.getState().deleteSession('ses_1');
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_2');

    // Direct setState maintains parity.
    useSessionStore.setState({ sessions: [s1, s3] });
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_1\nses_3');

    // Reset clears runningSessionsKey.
    useSessionStore.getState().reset();
    expect(useSessionStore.getState().runningSessionsKey).toBe('');
  });

  it('does not recompute runningSessionsKey on unrelated card, delivery, gate, or same-status turn updates', async () => {
    const s1 = makeSession({
      id: 'ses_1',
      status: 'Running',
      turns: [makeTurn({ id: 'trn_1', session_id: 'ses_1', status: 'Running' })],
      cards: [makeCard({ id: 'crd_1', session_id: 'ses_1', code: 'C-1' })],
    });
    const s2 = makeSession({ id: 'ses_2', status: 'Paused' });
    useSessionStore.getState().setSessions([s1, s2]);
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_1');

    const joinSpy = vi.spyOn(Array.prototype, 'join');

    // Non-session store updates (deliveries, card focus, card diff, error clearing).
    useSessionStore.getState().focusBoardCard('ses_1', 'C-1');
    useSessionStore.getState().openCardDiff('ses_1', 'crd_1');
    useSessionStore.getState().expandCardDiff(true);
    useSessionStore.getState().closeCardDiff();
    useSessionStore.setState({
      deliveries: {
        ses_1: { folders: [], error: null, notice: null, busy: false },
      },
      gates: [],
    });

    // Same-status card and breakpoint mutations on a running session.
    await useSessionStore.getState().addCard('ses_1', {
      title: 'Extra card',
      brief: 'Does not change session status',
      column: 'Backlog',
      tags: [],
      depends_on_codes: [],
    });
    await useSessionStore.getState().updateCard('ses_1', 'crd_1', {
      title: 'Renamed card',
    });
    await useSessionStore
      .getState()
      .setBreakpoints('ses_1', [{ target: 'card', card_id: 'crd_1' }], true);

    expect(joinSpy).not.toHaveBeenCalled();
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_1');
    expect(useSessionStore.getState().runningSessionsKey).toBe(
      expectedRunningSessionsKey(useSessionStore.getState().sessions),
    );
  });
});
