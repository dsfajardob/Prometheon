import { act, cleanup, render, screen } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  DefinitionUpdates,
  FlowConfigFile,
  FlowGraph,
  InvocationRecord,
  Session,
  SessionId,
  SessionPipelineResponse,
  SessionStatus,
} from '@prometheon/contracts';
import {
  createSpec003ApiClient,
  findBuiltInFlowGraphTemplate,
  turnRoundFlowEngine,
  useSessionStore,
} from '@prometheon/domain';
import type { FlowApiClient, HarnessConfigApiClient, VersionsApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { useDefinitionUpdates } from '../../flows/useDefinitionUpdates';
import { useExpandedPipeline } from '../../flows/useExpandedPipeline';
import { useRunInvocations } from '../../session/SessionWorkspace';
import { useLiveClock } from '../../session/useLiveClock';
import {
  PIPELINE_POLL_MS,
  PIPELINE_READ_GAP_MS,
  throttledReads,
  useLiveNestedPipeline,
} from '../../session/useLiveNestedPipeline';

function makeInvocation(id: string, runId: string): InvocationRecord {
  return {
    id,
    run_id: runId,
    node_id: 'n1',
    agent_id: 'agt_1',
    iteration: 1,
    is_demo: false,
    succeeded: true,
    started_at_utc_ms: 1_000,
    duration_ms: 500,
    input_tokens: 100,
    output_tokens: 50,
    incomplete_metrics: false,
  };
}

function makeSubflowParentSession(sessionId: SessionId): Session {
  const baseFlow = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
  const extracted = turnRoundFlowEngine.extractConfigFile(baseFlow, { isTemplate: false });
  const flowWithSubflow: FlowConfigFile = {
    ...extracted,
    subflow_nodes: [
      {
        node_id: 'sub_1',
        label: 'Child Flow Step',
        flow_id: 'flw_child',
        output_kind: 'Text',
        turn_id: extracted.turns?.[0]?.id ?? 'turn_1',
        position: { x: 100, y: 100 },
      },
    ],
  };
  return makeSession({
    id: sessionId,
    status: 'Running',
    launch_snapshot: {
      flow: flowWithSubflow,
      skipped_step_ids: [],
      launched_at_utc_ms: 1_000,
    },
  });
}

function makePipelineResponse(
  topSessionId: SessionId,
  childStatus: SessionStatus,
  summary: string,
): SessionPipelineResponse {
  return {
    top_session_id: topSessionId,
    tree_flows: [],
    nodes: [
      {
        session: {
          session_id: topSessionId,
          depth: 0,
          title: 'Top',
          status: 'Running',
          waiting_count: 0,
          cards_count: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          active_ms: 100,
        },
        active_node_ids: [],
        waiting_node_ids: [],
        summary,
        started_at_utc_ms: 1_000,
      },
      {
        session: {
          session_id: `${topSessionId}_child`,
          parent_session_id: topSessionId,
          parent_node_id: 'sub_1',
          depth: 1,
          title: 'Child',
          status: childStatus,
          waiting_count: 0,
          cards_count: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          active_ms: 50,
        },
        active_node_ids: [],
        waiting_node_ids: [],
        summary: `child:${childStatus}`,
        started_at_utc_ms: 1_050,
      },
    ],
  };
}

function makeParentGraphWithSubflow(parentId: string, childFlowId: string): FlowGraph {
  const base = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
  return {
    ...base,
    id: parentId,
    nodes: [
      ...base.nodes,
      {
        id: 'node_sub_1',
        label: 'Run child',
        position: { x: 300, y: 120 },
        kind: { SubFlow: { flow_id: childFlowId, pinned_version: null, output_kind: 'Text' } },
        inputs: [],
        outputs: [],
      },
    ],
  };
}

beforeEach(() => {
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  useSessionStore.getState().reset();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('Phase 3 characterization — useRunInvocations reversed-order response & error resilience', () => {
  function Probe(props: {
    readonly sessionId: SessionId;
    readonly runId: string | null;
    readonly loadSessionInvocations: (sessionId: SessionId) => Promise<readonly InvocationRecord[]>;
  }): ReactElement {
    const items = useRunInvocations({
      sessionId: props.sessionId,
      runId: props.runId,
      loadSessionInvocations: props.loadSessionInvocations,
      apiBaseUrl: 'http://127.0.0.1:4321',
      enabled: true,
    });
    return <div data-testid="inv-ids">{items.map((i) => i.id).join(',')}</div>;
  }

  it('drops reversed-order stale responses when switching sessions and recovers cleanly after failed fetches', async () => {
    let resolveA: (v: readonly InvocationRecord[]) => void = (): void => {};
    let resolveB: (v: readonly InvocationRecord[]) => void = (): void => {};
    const loadSessionInvocations = vi.fn((sessionId: SessionId): Promise<readonly InvocationRecord[]> => {
      if (sessionId === 'ses_A') {
        return new Promise<readonly InvocationRecord[]>((resolve) => { resolveA = resolve; });
      }
      if (sessionId === 'ses_B') {
        return new Promise<readonly InvocationRecord[]>((resolve) => { resolveB = resolve; });
      }
      if (sessionId === 'ses_err') {
        return Promise.reject(new Error('network error'));
      }
      return Promise.resolve([makeInvocation('inv_ok', 'run_ok')]);
    });

    const { rerender, unmount } = render(
      <Probe sessionId="ses_A" runId={null} loadSessionInvocations={loadSessionInvocations} />,
    );

    // Switch from ses_A to ses_B while ses_A's request is still in flight.
    rerender(<Probe sessionId="ses_B" runId={null} loadSessionInvocations={loadSessionInvocations} />);

    // ses_B resolves first; ses_A resolves later and MUST NOT overwrite ses_B's invocations.
    await act(async () => {
      resolveB([makeInvocation('inv_B1', 'run_B')]);
      await Promise.resolve();
    });
    expect(screen.getByTestId('inv-ids').textContent).toBe('inv_B1');

    await act(async () => {
      resolveA([makeInvocation('inv_A_stale', 'run_A')]);
      await Promise.resolve();
    });
    expect(screen.getByTestId('inv-ids').textContent).toBe('inv_B1');

    // Failed fetch on ses_err renders empty list without throwing, then switching to ses_ok recovers cleanly.
    rerender(<Probe sessionId="ses_err" runId={null} loadSessionInvocations={loadSessionInvocations} />);
    await act(async () => { await Promise.resolve(); });
    expect(screen.getByTestId('inv-ids').textContent).toBe('');

    rerender(<Probe sessionId="ses_ok" runId={null} loadSessionInvocations={loadSessionInvocations} />);
    await act(async () => { await Promise.resolve(); });
    expect(screen.getByTestId('inv-ids').textContent).toBe('inv_ok');

    // Unmount cleanly cancels any further updates.
    unmount();
  });
});

describe('Phase 3 characterization — throttledReads & useLiveNestedPipeline concurrency, polling & cleanup', () => {
  it('throttledReads enforces single in-flight, coalesced trailing read, gap spacing, error survival, and clean stop()', async () => {
    vi.useFakeTimers();
    let resolveFirst: () => void = (): void => {};
    let calls = 0;
    const read = vi.fn((): Promise<void> => {
      calls += 1;
      if (calls === 1) {
        return new Promise<void>((resolve) => { resolveFirst = resolve; });
      }
      if (calls === 2) {
        return Promise.reject(new Error('transient read error'));
      }
      return Promise.resolve();
    });

    const controller = throttledReads(read, PIPELINE_READ_GAP_MS);
    controller.request();
    await vi.advanceTimersByTimeAsync(0);
    expect(read).toHaveBeenCalledTimes(1);

    // Multiple requests while call #1 is in flight coalesce into at most ONE trailing call after gapMs.
    controller.request();
    controller.request();
    controller.request();
    resolveFirst();
    await vi.advanceTimersByTimeAsync(PIPELINE_READ_GAP_MS - 1);
    expect(read).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(1);
    expect(read).toHaveBeenCalledTimes(2);

    // Failed call #2 does not wedge the controller; next request after gapMs succeeds.
    controller.request();
    await vi.advanceTimersByTimeAsync(PIPELINE_READ_GAP_MS);
    expect(read).toHaveBeenCalledTimes(3);

    // Calling stop() cancels pending timers so no reads fire after stop.
    controller.request();
    controller.stop();
    await vi.advanceTimersByTimeAsync(PIPELINE_READ_GAP_MS * 5);
    expect(read).toHaveBeenCalledTimes(3);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('useLiveNestedPipeline drops stale responses on session switch, polls only while child runs, and releases stream on unmount', async () => {
    vi.useFakeTimers();
    let resolveSesA: (v: SessionPipelineResponse) => void = (): void => {};
    let sesBCalls = 0;
    const getSessionPipeline = vi.fn((sessionId: SessionId): Promise<SessionPipelineResponse> => {
      if (sessionId === 'ses_pipe_A') {
        return new Promise<SessionPipelineResponse>((resolve) => { resolveSesA = resolve; });
      }
      sesBCalls += 1;
      // First read reports child Running (starts polling); second read reports child Completed (stops polling).
      return Promise.resolve(
        makePipelineResponse('ses_pipe_B', sesBCalls === 1 ? 'Running' : 'Completed', `B-read-${String(sesBCalls)}`),
      );
    });
    const unwatchCalls: SessionId[] = [];
    const connectSessionEvents = vi.fn((sessionId: SessionId) => (): void => {
      unwatchCalls.push(sessionId);
    });

    useSessionStore.getState().setClient({
      ...createSpec003ApiClient('http://127.0.0.1:4321'),
      getSessionPipeline,
      connectSessionEvents,
    });

    function PipelineProbe(props: { readonly session: Session }): ReactElement {
      const pipeline = useLiveNestedPipeline(props.session);
      return <div data-testid="pipe-summary">{pipeline?.nodes[0]?.summary ?? 'none'}</div>;
    }

    const sesA = makeSubflowParentSession('ses_pipe_A');
    const sesB = makeSubflowParentSession('ses_pipe_B');
    const { rerender, unmount } = render(<PipelineProbe session={sesA} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(getSessionPipeline).toHaveBeenCalledWith('ses_pipe_A');

    // Switch to ses_pipe_B before ses_pipe_A resolves -> ses_pipe_A stream unwatched & stale answer ignored.
    rerender(<PipelineProbe session={sesB} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(unwatchCalls).toEqual(['ses_pipe_A']);
    expect(screen.getByTestId('pipe-summary').textContent).toBe('B-read-1');

    // Late resolution for ses_pipe_A MUST NOT overwrite ses_pipe_B's pipeline.
    await act(async () => {
      resolveSesA(makePipelineResponse('ses_pipe_A', 'Running', 'A-stale'));
      await Promise.resolve();
    });
    expect(screen.getByTestId('pipe-summary').textContent).toBe('B-read-1');

    // Child is Running -> polling fires after PIPELINE_POLL_MS (scheduling throttledReads' 0ms timer),
    // receives Completed, and stops polling!
    await act(async () => {
      await vi.advanceTimersByTimeAsync(PIPELINE_POLL_MS + 1);
    });
    expect(screen.getByTestId('pipe-summary').textContent).toBe('B-read-2');
    const callsAfterComplete = getSessionPipeline.mock.calls.length;

    await act(async () => { await vi.advanceTimersByTimeAsync(PIPELINE_POLL_MS * 3); });
    expect(getSessionPipeline).toHaveBeenCalledTimes(callsAfterComplete);

    unmount();
    expect(unwatchCalls).toEqual(['ses_pipe_A', 'ses_pipe_B']);
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe('Phase 3 characterization — useDefinitionUpdates, useExpandedPipeline & useLiveClock lifecycle', () => {
  it('useDefinitionUpdates cancels stale reads on unmount and degrades to null on failed fetches', async () => {
    let resolveSlow: (v: DefinitionUpdates) => void = (): void => {};
    const slowClient: HarnessConfigApiClient = {
      listHarnesses: vi.fn(() => Promise.resolve([])),
      refreshHarnesses: vi.fn(() => Promise.resolve([])),
      seedDefaultAgents: vi.fn(() => Promise.resolve([])),
      getAgentConfigFile: vi.fn(() => Promise.reject(new Error('unused'))),
      runHarnessCommand: vi.fn(() => Promise.reject(new Error('unused'))),
      listFlowGraphTemplates: vi.fn(() => Promise.resolve([])),
      getDefinitionUpdates: vi.fn(() => new Promise<DefinitionUpdates>((resolve) => { resolveSlow = resolve; })),
    };

    function UpdatesProbe(props: { readonly client: HarnessConfigApiClient }): ReactElement {
      const { updates } = useDefinitionUpdates(props.client);
      return <div data-testid="updates-count">{updates === null ? 'null' : String(updates.agents.length)}</div>;
    }

    const { unmount } = render(<UpdatesProbe client={slowClient} />);
    expect(screen.getByTestId('updates-count').textContent).toBe('null');
    unmount();

    // Resolving after unmount must not throw or warn.
    await act(async () => {
      resolveSlow({ agents: [], flow_templates: [] });
      await Promise.resolve();
    });

    const failingClient: HarnessConfigApiClient = {
      ...slowClient,
      getDefinitionUpdates: vi.fn(() => Promise.reject(new Error('daemon offline'))),
    };
    render(<UpdatesProbe client={failingClient} />);
    await act(async () => { await Promise.resolve(); });
    expect(screen.getByTestId('updates-count').textContent).toBe('null');
  });

  it('useExpandedPipeline cancels stale subflow fetches when parent flow changes or unmounts', async () => {
    let resolveChildA: (v: FlowGraph) => void = (): void => {};
    const childB = { ...findBuiltInFlowGraphTemplate('tpl_parallel_fanout'), id: 'flw_child_B', name: 'Child B' };
    const childA = { ...findBuiltInFlowGraphTemplate('tpl_parallel_fanout'), id: 'flw_child_A', name: 'Child A' };

    const flowApi: Pick<FlowApiClient, 'getFlow'> = {
      getFlow: vi.fn((flowId: string): Promise<FlowGraph> => {
        if (flowId === 'flw_child_A') {
          return new Promise<FlowGraph>((resolve) => { resolveChildA = resolve; });
        }
        return Promise.resolve(childB);
      }),
    };
    const versionsApi: Pick<VersionsApiClient, 'getVersion'> = {
      getVersion: vi.fn(() => Promise.reject(new Error('unused'))),
    };

    function ExpandedProbe(props: { readonly graph: FlowGraph }): ReactElement {
      const { pipeline } = useExpandedPipeline(props.graph, flowApi, versionsApi);
      const childIds = pipeline === null ? 'none' : [...pipeline.frameIds].join(',');
      return <div data-testid="expanded-frames">{childIds}</div>;
    }

    const graphA = makeParentGraphWithSubflow('flw_parent_A', 'flw_child_A');
    const graphB = makeParentGraphWithSubflow('flw_parent_B', 'flw_child_B');

    const { rerender, unmount } = render(<ExpandedProbe graph={graphA} />);
    // Switch to graphB before childA resolves.
    rerender(<ExpandedProbe graph={graphB} />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(screen.getByTestId('expanded-frames').textContent).toBe('node_sub_1');

    // Late resolution of childA must be ignored and must not corrupt graphB's pipeline.
    await act(async () => {
      resolveChildA(childA);
      await Promise.resolve();
    });
    expect(screen.getByTestId('expanded-frames').textContent).toBe('node_sub_1');
    unmount();
  });

  it('useLiveClock shares a single interval across consumers and cleans up deterministically across repeated mount/unmount cycles', () => {
    vi.useFakeTimers();

    function ClockConsumer(props: { readonly running: boolean; readonly id: string }): ReactElement {
      const now = useLiveClock(props.running);
      return <span data-testid={`clock-${props.id}`}>{String(now)}</span>;
    }

    for (let cycle = 0; cycle < 5; cycle += 1) {
      const a = render(<ClockConsumer running id={`a-${String(cycle)}`} />);
      const b = render(<ClockConsumer running id={`b-${String(cycle)}`} />);
      // Single shared interval regardless of how many consumers mount.
      expect(vi.getTimerCount()).toBe(1);

      // Unmounting one consumer keeps the shared timer running for the remaining consumer.
      a.unmount();
      expect(vi.getTimerCount()).toBe(1);

      // Flipping the last consumer to running=false stops the interval immediately.
      b.rerender(<ClockConsumer running={false} id={`b-${String(cycle)}`} />);
      expect(vi.getTimerCount()).toBe(0);

      // Re-enabling starts it again, and unmounting tears it down cleanly.
      b.rerender(<ClockConsumer running id={`b-${String(cycle)}`} />);
      expect(vi.getTimerCount()).toBe(1);
      b.unmount();
      expect(vi.getTimerCount()).toBe(0);
    }
  });
});
