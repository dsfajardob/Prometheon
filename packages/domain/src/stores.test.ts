import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  ApiErrorResponse,
  AssetHandle,
  FlowGraph,
  FlowNode,
  NodeId,
  NodeKind,
  NodeRunStatus,
  RunEvent,
  RunStatus,
  StoredEvent,
} from '@prometheon/contracts';
import {
  createFlowApiClient,
  FlowApiError,
  parseHandoffMode,
  parseRunEvent,
  parseRunStatus,
  parseTalkDirection,
} from './apiClient';
import { createSpec002ApiClient } from './spec002ApiClient';
import { createSpec003ApiClient } from './spec003ApiClient';
import { makeSession } from './testing';
import { useFlowGraphStore } from './flowGraphStore';
import {
  MAX_LOG_LINES_PER_NODE,
  selectActiveRunSummary,
  selectNodeLogs,
  selectNodeRollbackRef,
  selectNodeRuntime,
  useRunTelemetryStore,
} from './runTelemetryStore';
import { findBuiltInFlowGraphTemplate } from './flowTemplatesLibrary';

function makeNode(id: NodeId, label: string, kind: NodeKind): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { x: 100, y: 100 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
  };
}

describe('useFlowGraphStore', () => {
  beforeEach(() => {
    useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_bounded_loop', '/tmp/repo'));
  });

  it('rejects invalid Text -> Workspace edge and populates lastConnectionError', () => {
    const textInput = makeNode('prompt-in', 'Prompt Input', {
      Input: { value: { Text: 'Write unit tests' } },
    });
    const harness = makeNode('worker-1', 'Worker', {
      Harness: {
        cli_bin: 'fake-harness',
        args_template: [],
        prompt_template: 'run',
        output_globs: [],
      },
    });
    const baseFlow: FlowGraph = {
      id: 'flow-store-typecheck',
      name: 'Store Typecheck',
      description: '',
      nodes: [textInput, harness],
      edges: [],
    };

    const store = useFlowGraphStore.getState();
    store.loadFlow(baseFlow);

    const result = useFlowGraphStore.getState().connectEdge({
      sourceNode: textInput.id,
      sourcePort: CANONICAL_PORTS.INPUT_OUT,
      targetNode: harness.id,
      targetPort: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
      kind: 'Forward',
    });

    expect(result.ok).toBe(false);
    expect(result.errors.length).toBe(1);
    expect(useFlowGraphStore.getState().edges.length).toBe(0);
    expect(useFlowGraphStore.getState().lastConnectionError).toContain(
      'Text output to Workspace input',
    );
    expect(useFlowGraphStore.getState().isDirty).toBe(false);

    useFlowGraphStore.getState().clearConnectionError();
    expect(useFlowGraphStore.getState().lastConnectionError).toBeNull();
  });

  it('rejects unguarded Forward cycle edges on connectEdge without mutating edges', () => {
    const harnessA = makeNode('harness-a', 'Harness A', {
      Harness: {
        cli_bin: 'fake-harness',
        args_template: [],
        prompt_template: 'step A',
        output_globs: [],
      },
    });
    const harnessB = makeNode('harness-b', 'Harness B', {
      Harness: {
        cli_bin: 'fake-harness',
        args_template: [],
        prompt_template: 'step B',
        output_globs: [],
      },
    });

    useFlowGraphStore.getState().loadFlow({
      id: 'flow-cycle-guard',
      name: 'Cycle Guard',
      description: '',
      nodes: [harnessA, harnessB],
      edges: [],
    });

    const first = useFlowGraphStore.getState().connectEdge({
      sourceNode: harnessA.id,
      sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      targetNode: harnessB.id,
      targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
      kind: 'Forward',
    });
    expect(first.ok).toBe(true);
    expect(useFlowGraphStore.getState().edges.length).toBe(1);
    expect(useFlowGraphStore.getState().isDirty).toBe(true);

    const second = useFlowGraphStore.getState().connectEdge({
      sourceNode: harnessB.id,
      sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      targetNode: harnessA.id,
      targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
      kind: 'Forward',
    });
    expect(second.ok).toBe(false);
    expect(second.errors).toEqual([
      { UnguardedCycle: { nodes: ['harness-a', 'harness-b'] } },
    ]);
    expect(useFlowGraphStore.getState().edges.length).toBe(1);
    expect(useFlowGraphStore.getState().lastConnectionError).toContain(
      'Unguarded cycle detected',
    );
  });
});

describe('useRunTelemetryStore', () => {
  beforeEach(() => {
    useRunTelemetryStore.getState().reset();
    useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_bounded_loop', '/tmp/repo'));
  });

  it('processes all 7 RunEvent variants without touching useFlowGraphStore', () => {
    let flowStoreUpdates = 0;
    const unsubscribe = useFlowGraphStore.subscribe(() => {
      flowStoreUpdates += 1;
    });

    const runId = 'run-42';
    const nodeId = 'harness-loop-body';
    const sealedLogAsset: AssetHandle = {
      hash: 'blake3-abc123',
      kind: 'Log',
      mime: 'text/plain',
      size_bytes: 512,
      filename: 'harness-loop-body.log',
      producer_node: nodeId,
    };

    try {
      useRunTelemetryStore.getState().beginRun(runId);

      const events: readonly RunEvent[] = [
        {
          RunStateChanged: {
            run_id: runId,
            status: 'Running',
            timestamp_unix_ms: 1_700_000_000_000,
            error: null,
          },
        },
        {
          NodeStateChanged: {
            run_id: runId,
            node_id: nodeId,
            status: 'Running',
            iteration: 1,
            timestamp_unix_ms: 1_700_000_000_100,
            error: null,
          },
        },
        {
          NodeTelemetry: {
            run_id: runId,
            node_id: nodeId,
            iteration: 1,
            token_usage: { input_tokens: 250, output_tokens: 90 },
            run_tokens: { input_tokens: 250, output_tokens: 90 },
            quota_status: { Warning: { message: 'Approaching 5h quota' } },
          },
        },
        {
          NodeLogChunk: {
            run_id: runId,
            node_id: nodeId,
            stream: 'Stdout',
            text: 'Running test suite...\n',
            timestamp_unix_ms: 1_700_000_000_200,
          },
        },
        {
          NodeOutputProduced: {
            run_id: runId,
            node_id: nodeId,
            port_id: CANONICAL_PORTS.HARNESS_OUT_RESULT,
            value: { Json: { tests_passed: false, failing: 2 } },
          },
        },
        {
          LoopBreakTriggered: {
            run_id: runId,
            node_id: nodeId,
            iteration: 2,
            reason: {
              QuotaTriggered: {
                status: {
                  Exhausted: {
                    provider: 'claude',
                    reset_unix_ms: 1_700_003_600_000,
                  },
                },
              },
            },
            rolled_back_to_ref: 'refs/flows/run-42/harness-loop-body/iter_1',
          },
        },
        {
          NodeLogSealed: {
            run_id: runId,
            node_id: nodeId,
            log_asset: sealedLogAsset,
          },
        },
      ];

      for (const event of events) {
        useRunTelemetryStore.getState().applyRunEvent(event);
      }

      const state = useRunTelemetryStore.getState();
      const summary = selectActiveRunSummary(state);
      expect(summary).toEqual({
        runId,
        status: 'Running',
        totalTokens: { input_tokens: 250, output_tokens: 90 },
      });

      const runtime = selectNodeRuntime(nodeId)(state);
      expect(runtime).toBeDefined();
      if (runtime !== undefined) {
        expect(runtime.status).toBe('RolledBack');
        expect(runtime.iteration).toBe(2);
        expect(runtime.tokenUsage).toEqual({
          input_tokens: 250,
          output_tokens: 90,
        });
        expect(runtime.quotaStatus).toEqual({
          Exhausted: {
            provider: 'claude',
            reset_unix_ms: 1_700_003_600_000,
          },
        });
        expect(runtime.breakReason).toEqual({
          QuotaTriggered: {
            status: {
              Exhausted: {
                provider: 'claude',
                reset_unix_ms: 1_700_003_600_000,
              },
            },
          },
        });
        expect(runtime.outputs[CANONICAL_PORTS.HARNESS_OUT_RESULT]).toEqual({
          Json: { tests_passed: false, failing: 2 },
        });
        expect(runtime.logAsset).toEqual(sealedLogAsset);
      }

      expect(selectNodeRollbackRef(nodeId)(state)).toBe(
        'refs/flows/run-42/harness-loop-body/iter_1',
      );

      const logs = selectNodeLogs(nodeId)(state);
      expect(logs.length).toBe(2);
      expect(logs[0]?.stream).toBe('Stdout');
      expect(logs[0]?.text).toBe('Running test suite...\n');
      expect(logs[1]?.stream).toBe('System');
      expect(logs[1]?.text).toContain(
        'refs/flows/run-42/harness-loop-body/iter_1',
      );

      expect(flowStoreUpdates).toBe(0);
    } finally {
      unsubscribe();
    }
  });

  it('accumulates per-node token usage across multiple loop iterations', () => {
    const runId = 'run-loop-tokens';
    const nodeId = 'harness-loop-body';
    useRunTelemetryStore.getState().beginRun(runId);

    useRunTelemetryStore.getState().applyRunEvent({
      NodeTelemetry: {
        run_id: runId,
        node_id: nodeId,
        iteration: 1,
        token_usage: { input_tokens: 100, output_tokens: 40 },
        run_tokens: { input_tokens: 100, output_tokens: 40 },
        quota_status: 'Healthy',
      },
    });
    useRunTelemetryStore.getState().applyRunEvent({
      NodeTelemetry: {
        run_id: runId,
        node_id: nodeId,
        iteration: 2,
        token_usage: { input_tokens: 150, output_tokens: 60 },
        run_tokens: { input_tokens: 250, output_tokens: 100 },
        quota_status: 'Healthy',
      },
    });

    const runtime = selectNodeRuntime(nodeId)(useRunTelemetryStore.getState());
    expect(runtime?.iteration).toBe(2);
    expect(runtime?.tokenUsage).toEqual({
      input_tokens: 250,
      output_tokens: 100,
    });
  });

  it('keeps the invocation named by a node state and drops it when the node runs again without one', () => {
    const runId = 'run-inv';
    const nodeId = 'harness-loop-body';
    useRunTelemetryStore.getState().beginRun(runId);
    const state = (status: NodeRunStatus, iteration: number, invocation?: string): RunEvent => parseRunEvent({
      NodeStateChanged: {
        run_id: runId, node_id: nodeId, status, iteration, timestamp_unix_ms: 1, error: null,
        ...(invocation !== undefined ? { invocation_id: invocation } : {}),
      },
    });
    const current = (): string | null | undefined => selectNodeRuntime(nodeId)(useRunTelemetryStore.getState())?.invocationId;
    const apply = useRunTelemetryStore.getState().applyRunEvent;

    apply(state('Running', 1, 'inv_1'));
    expect(current()).toBe('inv_1');
    apply(state('Succeeded', 1));
    expect(current()).toBe('inv_1');
    apply(state('Running', 2));
    expect(current()).toBeNull();
    apply(state('Running', 3, 'inv_3'));
    expect(current()).toBe('inv_3');
  });

  it('caps per-node log buffers to prevent unbounded memory growth', () => {
    const runId = 'run-logs';
    const nodeId = 'harness-a';
    useRunTelemetryStore.getState().beginRun(runId);

    const totalEntries = MAX_LOG_LINES_PER_NODE + 25;
    for (let i = 0; i < totalEntries; i += 1) {
      useRunTelemetryStore.getState().applyRunEvent({
        NodeLogChunk: {
          run_id: runId,
          node_id: nodeId,
          stream: 'Stdout',
          text: `line-${String(i)}`,
          timestamp_unix_ms: 1_700_000_000_000 + i,
        },
      });
    }

    const logs = selectNodeLogs(nodeId)(useRunTelemetryStore.getState());
    expect(logs.length).toBe(MAX_LOG_LINES_PER_NODE);
    expect(logs[0]?.text).toBe('line-25');
    expect(logs[logs.length - 1]?.text).toBe(`line-${String(totalEntries - 1)}`);
  });
});

describe('FlowApiClient', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('parses the brief and pass_through handoff modes', () => {
    expect(parseHandoffMode('brief', 'edge.handoff_mode')).toBe('brief');
    expect(parseHandoffMode('pass_through', 'edge.handoff_mode')).toBe('pass_through');
    expect(parseTalkDirection('reverse', 'talk_line.direction')).toBe('reverse');
    expect(() => parseTalkDirection('sideways', 'talk_line.direction')).toThrow();
    expect(() => parseHandoffMode('verbatim', 'edge.handoff_mode')).toThrow('Invalid HandoffMode');
  });

  it('throws typed FlowApiError with validationErrors on 422 saveFlow response', async () => {
    const errorPayload: ApiErrorResponse = {
      code: 'validation_failed',
      message: 'Graph contains incompatible port types',
      validation_errors: [
        {
          IncompatiblePortTypes: {
            edge_id: 'bad-edge',
            source_type: 'Text',
            target_type: 'Workspace',
          },
        },
      ],
    };

    vi.stubGlobal(
      'fetch',
      (): Promise<Response> =>
        Promise.resolve(
          new Response(JSON.stringify(errorPayload), {
            status: 422,
            headers: { 'Content-Type': 'application/json' },
          }),
        ),
    );

    const client = createFlowApiClient('http://127.0.0.1:4321/');
    expect(client.assetUrl('abc123')).toBe(
      'http://127.0.0.1:4321/api/assets/abc123',
    );

    let caught: unknown = null;
    try {
      await client.saveFlow(findBuiltInFlowGraphTemplate('tpl_bounded_loop', '/tmp/repo'));
    } catch (err: unknown) {
      caught = err;
    }

    expect(caught).toBeInstanceOf(FlowApiError);
    if (caught instanceof FlowApiError) {
      expect(caught.status).toBe(422);
      expect(caught.code).toBe('validation_failed');
      expect(caught.validationErrors).toEqual(errorPayload.validation_errors);
    }

    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({
            summary: {
              run_id: 'run-branches',
              flow_id: 'flw_1',
              status: 'Succeeded',
              started_at_ms: 100,
              finished_at_ms: 200,
              total_tokens: { input_tokens: 1, output_tokens: 2 },
            },
            nodes: [],
            result_branches: [
              {
                node_id: 'worker',
                branch: 'prometheon/run-run-bran',
                commit: 'deadbeef',
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      ),
    );
    const details = await client.getRun('run-branches');
    expect(details.result_branches).toEqual([
      {
        node_id: 'worker',
        branch: 'prometheon/run-run-bran',
        commit: 'deadbeef',
      },
    ]);
  });

  it('runtime-validates RunEvent payloads without unsafe casts', () => {
    const parsed = parseRunEvent({
      NodeTelemetry: {
        run_id: 'run-1',
        node_id: 'node-1',
        iteration: 1,
        token_usage: { input_tokens: 10, output_tokens: 20 },
        run_tokens: { input_tokens: 10, output_tokens: 20 },
        quota_status: 'Healthy',
      },
    });
    expect(parsed).toEqual({
      NodeTelemetry: {
        run_id: 'run-1',
        node_id: 'node-1',
        iteration: 1,
        token_usage: { input_tokens: 10, output_tokens: 20 },
        run_tokens: { input_tokens: 10, output_tokens: 20 },
        quota_status: 'Healthy',
      },
    });
  });

  it('reconnects with since_seq after a forced socket drop and deduplicates applied seqs', () => {
    vi.useFakeTimers();
    useRunTelemetryStore.getState().reset();

    type Listener = (ev?: unknown) => void;
    class FakeWebSocket {
      static readonly CONNECTING = 0;
      static readonly OPEN = 1;
      static readonly CLOSING = 2;
      static readonly CLOSED = 3;
      static readonly instances: FakeWebSocket[] = [];

      readonly url: string;
      readyState: number = FakeWebSocket.CONNECTING;
      private readonly listeners = new Map<string, Listener[]>();

      constructor(url: string) {
        this.url = url;
        FakeWebSocket.instances.push(this);
      }

      addEventListener(type: string, listener: Listener): void {
        const list = this.listeners.get(type) ?? [];
        list.push(listener);
        this.listeners.set(type, list);
      }

      close(code = 1006): void {
        this.readyState = FakeWebSocket.CLOSED;
        this.emit('close', { code });
      }

      emitOpen(): void {
        this.readyState = FakeWebSocket.OPEN;
        this.emit('open');
      }

      emitStored(frame: StoredEvent): void {
        this.emit('message', { data: JSON.stringify(frame) });
      }

      private emit(type: string, payload?: unknown): void {
        for (const fn of this.listeners.get(type) ?? []) {
          fn(payload);
        }
      }
    }

    vi.stubGlobal('WebSocket', FakeWebSocket);

    const runId = 'run-reconnect';
    const nodeId = 'worker-1';
    const mkStored = (seq: number, event: RunEvent): StoredEvent => ({
      seq,
      ts_utc_ms: 1_700_000_000_000 + seq,
      run_id: runId,
      payload: { stream: 'run', event },
    });

    useRunTelemetryStore.getState().beginRun(runId);
    const client = createFlowApiClient('http://127.0.0.1:4321');
    const seenSeqs: number[] = [];

    const unsubscribe = client.connectRunEvents(runId, {
      onEvent: (event, seq): void => {
        if (seq !== undefined) {
          seenSeqs.push(seq);
        }
        useRunTelemetryStore.getState().applyRunEvent(event, seq);
      },
    });

    expect(FakeWebSocket.instances.map((s) => s.url)).toEqual([
      'ws://127.0.0.1:4321/api/runs/run-reconnect/ws',
    ]);
    const first = FakeWebSocket.instances[0];
    expect(first).toBeDefined();
    first?.emitOpen();
    first?.emitStored(
      mkStored(1, {
        RunStateChanged: {
          run_id: runId,
          status: 'Running',
          timestamp_unix_ms: 1_700_000_000_001,
          error: null,
        },
      }),
    );
    first?.emitStored(
      mkStored(2, {
        NodeLogChunk: {
          run_id: runId,
          node_id: nodeId,
          stream: 'Stdout',
          text: 'before-gap\n',
          timestamp_unix_ms: 1_700_000_000_002,
        },
      }),
    );

    // Force an unexpected disconnect mid-run.
    first?.close();
    vi.advanceTimersByTime(30);

    expect(FakeWebSocket.instances.map((s) => s.url)).toEqual([
      'ws://127.0.0.1:4321/api/runs/run-reconnect/ws',
      'ws://127.0.0.1:4321/api/runs/run-reconnect/ws?since_seq=2',
    ]);

    const second = FakeWebSocket.instances[1];
    expect(second).toBeDefined();
    second?.emitOpen();
    // Duplicate seq 2 is ignored; seq 3 (emitted during gap) and seq 4 (after reconnect) arrive once.
    second?.emitStored(
      mkStored(2, {
        NodeLogChunk: {
          run_id: runId,
          node_id: nodeId,
          stream: 'Stdout',
          text: 'duplicate-before-gap\n',
          timestamp_unix_ms: 1_700_000_000_002,
        },
      }),
    );
    const duringGapEvent: RunEvent = {
      NodeLogChunk: {
        run_id: runId,
        node_id: nodeId,
        stream: 'Stdout',
        text: 'during-gap\n',
        timestamp_unix_ms: 1_700_000_000_003,
      },
    };
    second?.emitStored(mkStored(3, duringGapEvent));
    // Direct duplicate seq application against telemetry store is also ignored.
    useRunTelemetryStore.getState().applyRunEvent(duringGapEvent, 3);
    second?.emitStored(
      mkStored(4, {
        RunStateChanged: {
          run_id: runId,
          status: 'Succeeded',
          timestamp_unix_ms: 1_700_000_000_004,
          error: null,
        },
      }),
    );
    second?.close(1000);
    vi.advanceTimersByTime(100);

    expect(FakeWebSocket.instances.length).toBe(2);
    expect(seenSeqs).toEqual([1, 2, 3, 4]);
    const state = useRunTelemetryStore.getState();
    expect(state.lastSeq).toBe(4);
    expect(state.runStatus).toBe('Succeeded');
    expect(selectNodeLogs(nodeId)(state).map((l) => l.text)).toEqual([
      'before-gap\n',
      'during-gap\n',
    ]);

    unsubscribe();

    // A second subscription to the same run starts fresh (no stale since_seq), and a clean
    // close (1000) without a terminal event opens no second socket.
    const countBeforeSecondSub = FakeWebSocket.instances.length;
    const secondSubStates: string[] = [];
    const unsubscribeSecond = client.connectRunEvents(runId, {
      onEvent: (): void => undefined,
      onStateChange: (next): void => {
        secondSubStates.push(next);
      },
    });
    const reopened = FakeWebSocket.instances[countBeforeSecondSub];
    expect(reopened?.url).toBe(
      'ws://127.0.0.1:4321/api/runs/run-reconnect/ws',
    );
    reopened?.emitOpen();
    reopened?.emitStored(
      mkStored(1, {
        RunStateChanged: {
          run_id: runId,
          status: 'Running',
          timestamp_unix_ms: 1_700_000_000_001,
          error: null,
        },
      }),
    );
    reopened?.close(1000);
    vi.advanceTimersByTime(5_000);
    expect(FakeWebSocket.instances.length).toBe(countBeforeSecondSub + 1);
    expect(secondSubStates.at(-1)).toBe('disconnected');
    unsubscribeSecond();

    // Repeated abnormal closes back off and give up after 10 reconnect attempts with 'error'.
    const countBeforeRetryCap = FakeWebSocket.instances.length;
    const retryCapStates: string[] = [];
    const unsubscribeCap = client.connectRunEvents('run-missing', {
      onEvent: (): void => undefined,
      onStateChange: (next): void => {
        retryCapStates.push(next);
      },
    });
    for (let attempt = 0; attempt <= 12; attempt += 1) {
      const latest = FakeWebSocket.instances.at(-1);
      if (latest !== undefined && latest.readyState !== FakeWebSocket.CLOSED) {
        latest.close(1006);
      }
      vi.advanceTimersByTime(1_000);
    }
    expect(FakeWebSocket.instances.length - countBeforeRetryCap).toBe(11);
    expect(retryCapStates.at(-1)).toBe('error');
    unsubscribeCap();
  });

  it('parses composed_prompt on NodeExecutionSnapshot, serializes project_id on startRun, and parses InstructionUpdated spans', async () => {
    const fetchMock = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({ run_id: 'run_proj', flow_id: 'flw_1', status: 'Queued' }),
          { status: 202, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            summary: {
              run_id: 'run_proj',
              flow_id: 'flw_1',
              status: 'Succeeded',
              started_at_ms: 100,
              finished_at_ms: 200,
              total_tokens: { input_tokens: 10, output_tokens: 20 },
            },
            nodes: [
              {
                node_id: 'worker',
                status: 'Succeeded',
                iteration: 1,
                token_usage: { input_tokens: 10, output_tokens: 20 },
                quota_status: 'Healthy',
                break_reason: null,
                outputs: {},
                log_asset: null,
                error: null,
                composed_prompt: {
                  parts: [
                    { origin: 'AgentSystem', source: 'Architect', content: 'Verify invariants.' },
                    { origin: 'SkillsAndRules', source: 'rust-style', content: 'Use pure core.' },
                  ],
                  rendered: 'Verify invariants.\n\nUse pure core.',
                },
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify(
            makeSession({
              id: 'ses_1',
              timeline: [
                {
                  id: 'spn_inst',
                  agent_name: 'Architect',
                  turn_id: null,
                  card_code: null,
                  kind: 'InstructionUpdated',
                  label: 'Instruction updated mid-run',
                  start_utc_ms: 100,
                  end_utc_ms: 120,
                },
              ],
            }),
          ),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      );
    vi.stubGlobal('fetch', fetchMock);

    const client = createFlowApiClient('http://127.0.0.1:4321');
    await client.startRun('flw_1', { project_id: 'prj_1', workspace_root: '/repo' });
    const startInit = fetchMock.mock.calls[0]?.[1];
    expect(startInit?.body).toBe(JSON.stringify({ workspace_root: '/repo', project_id: 'prj_1' }));

    const run = await client.getRun('run_proj');
    expect(run.nodes[0]?.composed_prompt?.parts).toEqual([
      { origin: 'AgentSystem', source: 'Architect', content: 'Verify invariants.' },
      { origin: 'SkillsAndRules', source: 'rust-style', content: 'Use pure core.' },
    ]);

    const spec003Client = createSpec003ApiClient('http://127.0.0.1:4321');
    const session = await spec003Client.getSession('ses_1');
    expect(session.timeline[0]?.kind).toBe('InstructionUpdated');
  });

  it('parses Interrupted RunStatus across apiClient and spec002ApiClient', async () => {
    const statuses: readonly RunStatus[] = [
      'Queued',
      'Running',
      'Succeeded',
      'Failed',
      'Cancelled',
      'Interrupted',
    ];
    for (const status of statuses) {
      expect(parseRunStatus(status, 'status')).toBe(status);
      const evt = parseRunEvent({
        RunStateChanged: {
          run_id: 'run_1',
          status,
          timestamp_unix_ms: 100,
          error: status === 'Interrupted' ? 'daemon crashed' : null,
        },
      });
      expect(evt).toEqual({
        RunStateChanged: {
          run_id: 'run_1',
          status,
          timestamp_unix_ms: 100,
          error: status === 'Interrupted' ? 'daemon crashed' : null,
        },
      });
    }

    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        new Response(
          JSON.stringify({ run_id: 'run_int', flow_id: 'flw_1', status: 'Interrupted' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      ),
    );
    const spec002 = createSpec002ApiClient('http://127.0.0.1:4321');
    const started = await spec002.runSingleAgentFlow('prj_1', { brief: 'check' }, 'flw_1');
    expect(started.status).toBe('Interrupted');
  });
});
