import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentConfigFile,
  BuilderChat,
  BuilderDraft,
  BuilderMessage,
  EphemeralEvent,
  EphemeralPayload,
  LiveToolCall,
  PluginRunBatchEvent,
  RunEvent,
  SessionId,
  WatchActiveInvocation,
  WatchActiveResponse,
} from '@prometheon/contracts';
import { createFlowApiClient } from './apiClient';
import { createBuilderApiClient, subscribeChatStream } from './builderApiClient';
import type { BuilderStreamFrame, BuilderWebSocketLike } from './builderApiClient';
import {
  MAX_BUILDER_STREAM_CHARS,
  MAX_BUILDER_TOOL_SUMMARIES,
  createBuilderStore,
} from './builderStore';
import { createEventStreamClient } from './eventStreamClient';
import type { DurableEventFrame, EventStreamListener, EventWebSocketLike } from './eventStreamClient';
import { MAX_LIVE_TOOL_CALLS, mergeLiveToolCalls } from './liveProgress';
import { createPluginHostApiClient } from './pluginHostApiClient';
import {
  MAX_LOG_LINES_PER_NODE,
  selectNodeLogs,
  selectNodeRuntime,
  useRunTelemetryStore,
} from './runTelemetryStore';
import { createSpec003ApiClient } from './spec003ApiClient';
import { WATCH_REREAD_GAP_MS, createWatchWallStore } from './watchWallStore';
import type { WatchWallStream } from './watchWallStore';

interface RegisteredListener {
  readonly type: string;
  readonly listener: (event: unknown) => void;
  readonly signal: AbortSignal | undefined;
}

class TrackingWebSocket implements EventWebSocketLike {
  readonly url: string;
  readyState = 0;
  readonly sent: string[] = [];
  readonly closeCalls: number[] = [];
  readonly registered: RegisteredListener[] = [];
  private readonly activeByRemove = new Map<string, Set<(event: unknown) => void>>();

  constructor(url: string) {
    this.url = url;
  }

  send(data: string): void {
    this.sent.push(data);
  }

  close(code?: number): void {
    this.readyState = 3;
    this.closeCalls.push(code ?? 0);
  }

  addEventListener(
    type: string,
    listener: (event: unknown) => void,
    options?: { readonly signal?: AbortSignal },
  ): void {
    this.registered.push({ type, listener, signal: options?.signal });
    const bucket = this.activeByRemove.get(type) ?? new Set<(event: unknown) => void>();
    bucket.add(listener);
    this.activeByRemove.set(type, bucket);
  }

  removeEventListener(type: string, listener: (event: unknown) => void): void {
    this.activeByRemove.get(type)?.delete(listener);
  }

  emitOpen(): void {
    this.readyState = 1;
    this.dispatch('open', {});
  }

  emitMessage(frame: unknown): void {
    this.dispatch('message', { data: JSON.stringify(frame) });
  }

  emitClose(code = 1006): void {
    this.readyState = 3;
    this.dispatch('close', { code });
  }

  activeListenerCount(): number {
    let total = 0;
    for (const bucket of this.activeByRemove.values()) total += bucket.size;
    return total;
  }

  allSignalsPresent(): boolean {
    return this.registered.length > 0 && this.registered.every((entry) => entry.signal !== undefined);
  }

  allSignalsAborted(): boolean {
    return this.registered.length > 0 && this.registered.every((entry) => entry.signal?.aborted === true);
  }

  private dispatch(type: string, event: unknown): void {
    for (const entry of [...this.registered]) {
      if (entry.type !== type) continue;
      if (entry.signal?.aborted === true) continue;
      if (!this.activeByRemove.get(type)?.has(entry.listener)) continue;
      entry.listener(event);
    }
  }
}

class TrackingGlobalWebSocket extends TrackingWebSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  static instances: TrackingGlobalWebSocket[] = [];

  constructor(url: string) {
    super(url);
    TrackingGlobalWebSocket.instances.push(this);
  }
}

const originalWebSocket = globalThis.WebSocket;

function stubGlobalWebSocket(): void {
  TrackingGlobalWebSocket.instances = [];
  Object.defineProperty(globalThis, 'WebSocket', {
    value: TrackingGlobalWebSocket,
    configurable: true,
    writable: true,
  });
}

function restoreGlobalWebSocket(): void {
  Object.defineProperty(globalThis, 'WebSocket', {
    value: originalWebSocket,
    configurable: true,
    writable: true,
  });
}

function makeAgentConfig(name: string): AgentConfigFile {
  return {
    schema_version: 1,
    agent_id: 'agt_p8',
    name,
    role: 'Architect',
    category: 'Product',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'high',
    system_prompt: 'Design clean workflows.',
    main_prompt: '{{brief}}',
    output_contract: { kind: 'cards' },
    tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
    fallback_models: [],
    fallback_when_judging: false,
    capabilities: ['kanban-planning'],
    budgets: { timeout_secs: 300, max_turns: 8, max_consults: 2 },
    icon_glyph: 'BA',
    icon_color: 'blue',
  };
}

function makeBuilderChat(id: string, title: string): BuilderChat {
  return {
    id,
    title,
    summary: null,
    archived: false,
    orchestrator_agent_id: null,
    cli_conversation_id: null,
    target_flow_id: null,
    target_agent_id: null,
    draft_id: null,
    created_at_utc_ms: 1_000,
    updated_at_utc_ms: 1_000,
  };
}

function makeBuilderMessage(id: string, chatId: string, role: BuilderMessage['role'], content: string): BuilderMessage {
  return {
    id,
    chat_id: chatId,
    role,
    content,
    tool_summaries: [],
    changed_items: [],
    step_id_before: null,
    token_usage: { input_tokens: 10, output_tokens: 5 },
    created_at_utc_ms: 1_500,
  };
}

function makeBuilderDraft(id: string, chatId: string, name: string): BuilderDraft {
  return {
    id,
    chat_id: chatId,
    current: {
      agents: [{ agent_id: 'agt_p8', config: makeAgentConfig(name), base_revision: null, is_new: true }],
      flows: [],
      rationales: [],
    },
    steps: [],
    edited_by_hand_pending_note: false,
    updated_at_utc_ms: 1_600,
  };
}

function makeWatchAgent(n: number, sessionId: SessionId): WatchActiveInvocation {
  return {
    session_id: sessionId,
    session_title: `Session ${sessionId}`,
    project_name: 'Proj',
    running: {
      invocation_id: `inv_${String(n).padStart(2, '0')}`,
      node_id: 'n1',
      agent_id: 'agt_1',
      started_at_utc_ms: 10_000 + n,
    },
    agent_name: `Agent ${String(n)}`,
    elapsed_ms: 0,
  };
}

function makeDeferred<T>(): {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
  readonly reject: (reason: unknown) => void;
} {
  let resolve: (value: T) => void = (): void => {};
  let reject: (reason: unknown) => void = (): void => {};
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeLogEvent(runId: string, nodeId: string, text: string, ts: number): RunEvent {
  return {
    NodeLogChunk: {
      run_id: runId,
      node_id: nodeId,
      stream: 'Stdout',
      text,
      timestamp_unix_ms: ts,
    },
  };
}

function makeToolCall(seq: number, ok: boolean | null = null, summary = `call-${String(seq)}`): LiveToolCall {
  return { seq, name: 'Read', summary, ok };
}

beforeEach(() => {
  useRunTelemetryStore.getState().reset();
});

afterEach(() => {
  useRunTelemetryStore.getState().reset();
  restoreGlobalWebSocket();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('Phase 8 — liveProgress.mergeLiveToolCalls monotonic fast-path and fallback', () => {
  it('returns the original reference for empty incoming windows', () => {
    const kept: readonly LiveToolCall[] = [makeToolCall(1), makeToolCall(2)];
    expect(mergeLiveToolCalls(kept, [])).toBe(kept);
  });

  it('appends strictly monotonic windows in order and trims FIFO at MAX_LIVE_TOOL_CALLS', () => {
    const fromEmpty = mergeLiveToolCalls(
      [],
      Array.from({ length: MAX_LIVE_TOOL_CALLS + 15 }, (_, idx) => makeToolCall(idx + 1)),
    );
    expect(fromEmpty).toHaveLength(MAX_LIVE_TOOL_CALLS);
    expect(fromEmpty[0]?.seq).toBe(16);
    expect(fromEmpty.at(-1)?.seq).toBe(MAX_LIVE_TOOL_CALLS + 15);

    const kept = Array.from({ length: 180 }, (_, idx) => makeToolCall(idx + 1));
    const incoming = Array.from({ length: 50 }, (_, idx) => makeToolCall(181 + idx, true));
    const merged = mergeLiveToolCalls(kept, incoming);
    expect(merged).toHaveLength(MAX_LIVE_TOOL_CALLS);
    expect(merged[0]?.seq).toBe(31);
    expect(merged.at(-1)?.seq).toBe(230);
    expect(merged.find((c) => c.seq === 181)?.ok).toBe(true);
  });

  it('falls back cleanly on overlapping, duplicate, or out-of-order windows', () => {
    const kept = [makeToolCall(10, null, 'old-10'), makeToolCall(20, null, 'old-20')];
    const window = [
      makeToolCall(30, true, 'first-30'),
      makeToolCall(20, true, 'updated-20'),
      makeToolCall(15, false, 'inserted-15'),
      makeToolCall(30, false, 'final-30'),
    ];
    const merged = mergeLiveToolCalls(kept, window);
    expect(merged.map((c) => [c.seq, c.summary, c.ok])).toEqual([
      [10, 'old-10', null],
      [15, 'inserted-15', false],
      [20, 'updated-20', true],
      [30, 'final-30', false],
    ]);
  });
});

describe('Phase 8 — runTelemetryStore batched log ingestion and deterministic flush', () => {
  it('applyRunEvents folds log bursts and state transitions in one store notification and bounds FIFO retention', () => {
    useRunTelemetryStore.getState().beginRun('run_batch_1');
    let notifications = 0;
    const unsub = useRunTelemetryStore.subscribe(() => {
      notifications += 1;
    });

    const batch: Array<{ readonly event: RunEvent; readonly seq: number }> = [];
    for (let i = 1; i <= MAX_LOG_LINES_PER_NODE + 120; i += 1) {
      batch.push({ event: makeLogEvent('run_batch_1', 'n1', `line-${String(i)}`, 1000 + i), seq: i });
    }
    batch.push({
      seq: MAX_LOG_LINES_PER_NODE + 121,
      event: {
        NodeStateChanged: {
          run_id: 'run_batch_1',
          node_id: 'n1',
          status: 'Succeeded',
          iteration: 1,
          timestamp_unix_ms: 9999,
          error: null,
        },
      },
    });

    useRunTelemetryStore.getState().applyRunEvents(batch);
    unsub();

    expect(notifications).toBe(1);
    const logs = selectNodeLogs('n1')(useRunTelemetryStore.getState());
    expect(logs).toHaveLength(MAX_LOG_LINES_PER_NODE);
    expect(logs[0]?.text).toBe('line-121');
    expect(logs.at(-1)?.text).toBe(`line-${String(MAX_LOG_LINES_PER_NODE + 120)}`);
    expect(selectNodeRuntime('n1')(useRunTelemetryStore.getState())?.status).toBe('Succeeded');
    expect(useRunTelemetryStore.getState().lastSeq).toBe(MAX_LOG_LINES_PER_NODE + 121);
  });

  it('enqueueRunEvent coalesces NodeLogChunk on rAF, flushes synchronously before state transitions, and cancels on beginRun/reset', () => {
    vi.useFakeTimers();
    useRunTelemetryStore.getState().beginRun('run_raf_1');

    const observedTransitions: Array<{ readonly logsCount: number; readonly nodeStatus: string | undefined }> = [];
    const unsub = useRunTelemetryStore.subscribe((state) => {
      observedTransitions.push({
        logsCount: selectNodeLogs('n1')(state).length,
        nodeStatus: selectNodeRuntime('n1')(state)?.status,
      });
    });

    // Queue 50 log chunks -> 0 immediate notifications, 1 notification on rAF tick.
    for (let i = 1; i <= 50; i += 1) {
      useRunTelemetryStore.getState().enqueueRunEvent(makeLogEvent('run_raf_1', 'n1', `a-${String(i)}`, i), i);
    }
    expect(observedTransitions).toHaveLength(0);
    vi.advanceTimersByTime(16);
    expect(observedTransitions).toHaveLength(1);
    expect(selectNodeLogs('n1')(useRunTelemetryStore.getState())).toHaveLength(50);

    // Queue 2 more logs then immediately enqueue NodeStateChanged -> logs MUST flush before status transition.
    useRunTelemetryStore.getState().enqueueRunEvent(makeLogEvent('run_raf_1', 'n1', 'tail-1', 51), 51);
    useRunTelemetryStore.getState().enqueueRunEvent(makeLogEvent('run_raf_1', 'n1', 'tail-2', 52), 52);
    useRunTelemetryStore.getState().enqueueRunEvent(
      {
        NodeStateChanged: {
          run_id: 'run_raf_1',
          node_id: 'n1',
          status: 'Succeeded',
          iteration: 1,
          timestamp_unix_ms: 53,
          error: null,
        },
      },
      53,
    );
    expect(selectNodeLogs('n1')(useRunTelemetryStore.getState()).map((l) => l.text).slice(-2)).toEqual(['tail-1', 'tail-2']);
    expect(selectNodeRuntime('n1')(useRunTelemetryStore.getState())?.status).toBe('Succeeded');
    expect(vi.getTimerCount()).toBe(0);

    // Queue stale logs, then switch runs with beginRun -> stale pending logs are discarded and timer is canceled.
    useRunTelemetryStore.getState().enqueueRunEvent(makeLogEvent('run_raf_1', 'n1', 'stale-log', 54), 54);
    useRunTelemetryStore.getState().beginRun('run_raf_2');
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(100);
    expect(selectNodeLogs('n1')(useRunTelemetryStore.getState())).toEqual([]);

    // Explicit flushPendingRunEvents commits synchronously and cancels pending timer.
    useRunTelemetryStore.getState().enqueueRunEvent(makeLogEvent('run_raf_2', 'n2', 'direct-flush', 1), 1);
    useRunTelemetryStore.getState().flushPendingRunEvents();
    expect(selectNodeLogs('n2')(useRunTelemetryStore.getState()).map((l) => l.text)).toEqual(['direct-flush']);
    expect(vi.getTimerCount()).toBe(0);
    unsub();
  });
});

describe('Phase 8 — builderStore concurrency guards and bounded streaming buffers', () => {
  it('drops reversed-order selectChat, loadChats, and sendChatMessage responses (both success and error)', async () => {
    const store = createBuilderStore();
    const chatA = makeBuilderChat('bchat_a', 'Chat A');
    const chatB = makeBuilderChat('bchat_b', 'Chat B');
    const draftA = makeBuilderDraft('bdraft_a', 'bchat_a', 'Draft A');
    const draftB = makeBuilderDraft('bdraft_b', 'bchat_b', 'Draft B');
    const msgA = makeBuilderMessage('bmsg_a', 'bchat_a', 'assistant', 'From A');
    const msgB = makeBuilderMessage('bmsg_b', 'bchat_b', 'assistant', 'From B');

    const list1 = makeDeferred<Response>();
    const list2 = makeDeferred<Response>();
    const getA = makeDeferred<Response>();
    const getB = makeDeferred<Response>();
    const sendA = makeDeferred<Response>();
    let listCall = 0;

    const fetchImpl: typeof fetch = (input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      const method = init?.method ?? 'GET';
      if (method === 'GET' && url.includes('/api/builder/chats?')) {
        listCall += 1;
        return listCall === 1 ? list1.promise : list2.promise;
      }
      if (method === 'GET' && url.includes('/api/builder/chats/bchat_a')) return getA.promise;
      if (method === 'GET' && url.includes('/api/builder/chats/bchat_b')) return getB.promise;
      if (method === 'POST' && url.includes('/api/builder/chats/bchat_a/messages')) return sendA.promise;
      return Promise.resolve(new Response(JSON.stringify({ detail: 'Not found' }), { status: 404 }));
    };
    const client = createBuilderApiClient({ baseUrl: 'http://127.0.0.1:4321', fetchImpl });

    // Reversed-order loadChats: call 2 finishes before call 1.
    const loadP1 = store.getState().loadChats(client);
    const loadP2 = store.getState().loadChats(client);
    list2.resolve(new Response(JSON.stringify([chatB]), { status: 200 }));
    await loadP2;
    expect(store.getState().chats.map((c) => c.id)).toEqual(['bchat_b']);

    list1.resolve(new Response(JSON.stringify([chatA]), { status: 200 }));
    await loadP1;
    expect(store.getState().chats.map((c) => c.id)).toEqual(['bchat_b']);

    // Reversed-order selectChat: select A (slow), then select B (fast); B resolves, then stale A resolves.
    const selA = store.getState().selectChat(client, 'bchat_a');
    const selB = store.getState().selectChat(client, 'bchat_b');
    getB.resolve(new Response(JSON.stringify({ chat: chatB, messages: [msgB], draft: draftB }), { status: 200 }));
    await selB;
    expect(store.getState().activeChatId).toBe('bchat_b');
    expect(store.getState().messages.map((m) => m.id)).toEqual(['bmsg_b']);
    expect(store.getState().activeDraft?.id).toBe('bdraft_b');

    getA.resolve(new Response(JSON.stringify({ chat: chatA, messages: [msgA], draft: draftA }), { status: 200 }));
    await selA;
    expect(store.getState().activeChatId).toBe('bchat_b');
    expect(store.getState().messages.map((m) => m.id)).toEqual(['bmsg_b']);
    expect(store.getState().activeDraft?.id).toBe('bdraft_b');

    // Stale sendChatMessage on chat A after switching/resetting MUST NOT mutate active state.
    const sendPromise = store.getState().sendChatMessage(client, 'bchat_a', 'Hello A');
    store.getState().resetBuilderStore();
    sendA.resolve(
      new Response(
        JSON.stringify({
          user_message: makeBuilderMessage('bmsg_u', 'bchat_a', 'user', 'Hello A'),
          assistant_message: msgA,
          draft: draftA,
        }),
        { status: 200 },
      ),
    );
    expect(await sendPromise).toBeNull();
    expect(store.getState().activeChatId).toBeNull();
    expect(store.getState().messages).toEqual([]);
    expect(store.getState().activeDraft).toBeNull();
    expect(store.getState().error).toBeNull();
  });

  it('drops stale selectChat and sendChatMessage failures after switching chats', async () => {
    const store = createBuilderStore();
    const chatB = makeBuilderChat('bchat_b', 'Chat B');
    const msgB = makeBuilderMessage('bmsg_b', 'bchat_b', 'assistant', 'From B');
    const getA = makeDeferred<Response>();
    const getB = makeDeferred<Response>();

    const fetchImpl: typeof fetch = (input) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      if (url.includes('/api/builder/chats/bchat_a')) return getA.promise;
      return getB.promise;
    };
    const client = createBuilderApiClient({ baseUrl: 'http://127.0.0.1:4321', fetchImpl });

    const selA = store.getState().selectChat(client, 'bchat_a');
    const selB = store.getState().selectChat(client, 'bchat_b');
    getB.resolve(new Response(JSON.stringify({ chat: chatB, messages: [msgB], draft: null }), { status: 200 }));
    await selB;

    getA.resolve(new Response(JSON.stringify({ detail: 'Stale error on A' }), { status: 500 }));
    await selA;
    expect(store.getState().activeChatId).toBe('bchat_b');
    expect(store.getState().error).toBeNull();
    expect(store.getState().loading).toBe(false);
  });

  it('bounds streamingText and streamingToolSummaries without truncating final persisted message_complete', () => {
    const store = createBuilderStore();
    const chunk = 'x'.repeat(64 * 1024);
    for (let i = 0; i < 5; i += 1) {
      store.getState().applyStreamFrame({ type: 'text_delta', delta: chunk });
    }
    store.getState().applyStreamFrame({ type: 'text_delta', delta: 'FINAL_TAIL' });

    expect(store.getState().streamingText.length).toBe(MAX_BUILDER_STREAM_CHARS);
    expect(store.getState().streamingText.startsWith('…')).toBe(true);
    expect(store.getState().streamingText.endsWith('FINAL_TAIL')).toBe(true);

    for (let i = 0; i < MAX_BUILDER_TOOL_SUMMARIES + 60; i += 1) {
      store.getState().applyStreamFrame({
        type: 'tool_summary',
        summary: { tool_name: `tool_${String(i)}`, summary: `step ${String(i)}`, succeeded: true },
      });
    }
    expect(store.getState().streamingToolSummaries).toHaveLength(MAX_BUILDER_TOOL_SUMMARIES);
    expect(store.getState().streamingToolSummaries[0]?.tool_name).toBe('tool_60');
    expect(store.getState().streamingToolSummaries.at(-1)?.tool_name).toBe(
      `tool_${String(MAX_BUILDER_TOOL_SUMMARIES + 59)}`,
    );

    const fullContent = 'P'.repeat(MAX_BUILDER_STREAM_CHARS + 4096);
    store.getState().applyStreamFrame({
      type: 'message_complete',
      message: makeBuilderMessage('bmsg_full', 'bchat_1', 'assistant', fullContent),
    });
    expect(store.getState().isStreaming).toBe(false);
    expect(store.getState().streamingText).toBe('');
    expect(store.getState().streamingToolSummaries).toEqual([]);
    expect(store.getState().messages[0]?.content.length).toBe(fullContent.length);
  });
});

describe('Phase 8 — watchWallStore timer cleanup and rAF coalescing', () => {
  it('cancels pending throttle setTimeout and rAF handles on stopAll with zero remaining timers', async () => {
    vi.useFakeTimers();
    const globalListeners: EventStreamListener[] = [];
    const invListeners = new Map<string, EventStreamListener>();
    const stream: WatchWallStream = {
      subscribeGlobal: (listener): (() => void) => {
        globalListeners.push(listener);
        return (): void => {
          const idx = globalListeners.indexOf(listener);
          if (idx >= 0) globalListeners.splice(idx, 1);
        };
      },
      subscribeInvocation: (id, listener): (() => void) => {
        invListeners.set(id, listener);
        return (): void => { invListeners.delete(id); };
      },
    };
    const getWatchActive = vi.fn((): Promise<WatchActiveResponse> =>
      Promise.resolve({ invocations: [makeWatchAgent(1, 'ses_a')] }),
    );

    const store = createWatchWallStore();
    const stop = store.getState().start({ getWatchActive }, stream);
    await vi.advanceTimersByTimeAsync(0);
    expect(getWatchActive).toHaveBeenCalledTimes(1);

    // Queue a throttled re-read setTimeout (within WATCH_REREAD_GAP_MS) AND a rAF text_delta flush.
    globalListeners[0]?.onEvent?.({
      seq: 1,
      ts_utc_ms: 100,
      session_id: 'ses_a',
      run_id: null,
      turn_id: null,
      card_id: null,
      invocation_id: 'inv_02',
      node_id: null,
      top_session_id: null,
      session_path: [],
      stream: 'session',
      eventType: 'invocation_started',
      event: { type: 'invocation_started', invocation_id: 'inv_02' },
    });
    invListeners.get('inv_01')?.onEphemeral?.({
      seq: 0,
      ts_utc_ms: 101,
      invocation_id: 'inv_01',
      payload: { type: 'text_delta', text: 'pending-before-stop' },
    });
    expect(vi.getTimerCount()).toBeGreaterThan(0);

    stop();
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(WATCH_REREAD_GAP_MS * 5);
    expect(getWatchActive).toHaveBeenCalledTimes(1);
    expect(store.getState().agents).toEqual([]);
  });

  it('coalesces high-frequency text_delta and progress frames to one store update per rAF and flushes before inside_changed', async () => {
    vi.useFakeTimers();
    const invListeners = new Map<string, EventStreamListener>();
    const stream: WatchWallStream = {
      subscribeGlobal: (): (() => void) => (): void => {},
      subscribeInvocation: (id, listener): (() => void) => {
        invListeners.set(id, listener);
        return (): void => { invListeners.delete(id); };
      },
    };
    const getWatchActive = vi.fn((): Promise<WatchActiveResponse> =>
      Promise.resolve({ invocations: [makeWatchAgent(1, 'ses_a')] }),
    );

    const store = createWatchWallStore();
    const stop = store.getState().start({ getWatchActive }, stream);
    await vi.advanceTimersByTimeAsync(0);

    let notifications = 0;
    const unsub = store.subscribe(() => {
      notifications += 1;
    });

    const listener = invListeners.get('inv_01');
    for (let i = 1; i <= 25; i += 1) {
      listener?.onEphemeral?.({
        seq: 0,
        ts_utc_ms: i,
        invocation_id: 'inv_01',
        payload: { type: 'text_delta', text: `${String(i)},` },
      });
      listener?.onEphemeral?.({
        seq: 0,
        ts_utc_ms: i,
        invocation_id: 'inv_01',
        payload: {
          type: 'progress',
          elapsed_ms: i * 100,
          state: { kind: 'writing' },
          last_action: `step-${String(i)}`,
          recent_tool_calls: [makeToolCall(i, true)],
          tool_calls_total: i,
          reported_tokens: { input_tokens: i * 10, output_tokens: i * 2 },
        },
      });
    }
    // Out-of-order stale elapsed_ms inside the same frame must not regress progress.
    listener?.onEphemeral?.({
      seq: 0,
      ts_utc_ms: 99,
      invocation_id: 'inv_01',
      payload: {
        type: 'progress',
        elapsed_ms: 500,
        last_action: 'stale-step',
        recent_tool_calls: [makeToolCall(1, false)],
      },
    });

    expect(notifications).toBe(0);
    await vi.advanceTimersByTimeAsync(16);
    expect(notifications).toBe(1);
    expect(store.getState().live['inv_01']?.text).toBe(
      Array.from({ length: 25 }, (_, i) => `${String(i + 1)},`).join(''),
    );
    expect(store.getState().live['inv_01']?.toolCalls.map((c) => c.seq)).toEqual(
      Array.from({ length: 25 }, (_, i) => i + 1),
    );
    expect(store.getState().tiles[0]?.last_action).toBe('step-25');
    expect(store.getState().tiles[0]?.elapsed_ms).toBe(2500);

    // Queued text_delta flushes synchronously before inside_changed.
    listener?.onEphemeral?.({
      seq: 0,
      ts_utc_ms: 200,
      invocation_id: 'inv_01',
      payload: { type: 'text_delta', text: 'before-inside' },
    });
    listener?.onEphemeral?.({
      seq: 0,
      ts_utc_ms: 201,
      invocation_id: 'inv_01',
      payload: { type: 'inside_changed', active_subagents: 1, working: [] },
    });
    expect(store.getState().live['inv_01']?.text.endsWith('before-inside')).toBe(true);
    expect(store.getState().inside['inv_01']?.active_subagents).toBe(1);

    unsub();
    stop();
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe('Phase 8 — WebSocket listener detachment ({ signal } + removeEventListener) and stream coalescing across all 5 clients', () => {
  it('eventStreamClient detaches listeners on close/reconnect/dispose and coalesces ephemerals when enabled', () => {
    vi.useFakeTimers();
    const sockets: TrackingWebSocket[] = [];
    const client = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      coalesceEphemerals: true,
      reconnectBaseDelayMs: 50,
      webSocketFactory: (url: string): EventWebSocketLike => {
        const ws = new TrackingWebSocket(url);
        sockets.push(ws);
        return ws;
      },
    });

    const delivered: Array<string> = [];
    const handle = client.openSessionStream('ses_ws_1', {
      onEphemeral: (event: EphemeralEvent): void => {
        if (event.payload.type === 'text_delta') delivered.push(`text:${event.payload.text}`);
        else if (event.payload.type === 'reasoning_delta') delivered.push(`reason:${event.payload.text}`);
        else if (event.payload.type === 'progress') {
          delivered.push(`progress:${String(event.payload.elapsed_ms)}:${String(event.payload.recent_tool_calls?.length ?? 0)}`);
        } else {
          delivered.push(`eph:${event.payload.type}`);
        }
      },
      onEvent: (frame: DurableEventFrame): void => {
        delivered.push(`durable:${frame.eventType}`);
      },
    });

    const ws0 = sockets[0];
    expect(ws0).toBeDefined();
    expect(ws0?.allSignalsPresent()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(4);
    ws0?.emitOpen();

    // Burst of text_delta, reasoning_delta, and progress within one frame -> coalesced into one delivery each.
    const eph = (payload: EphemeralPayload): Record<string, unknown> => ({
      seq: 0,
      ts_utc_ms: 10,
      invocation_id: 'inv_1',
      session_id: 'ses_ws_1',
      payload,
    });
    ws0?.emitMessage(eph({ type: 'text_delta', text: 'hel' }));
    ws0?.emitMessage(eph({ type: 'text_delta', text: 'lo' }));
    ws0?.emitMessage(eph({ type: 'reasoning_delta', text: 'th' }));
    ws0?.emitMessage(eph({ type: 'reasoning_delta', text: 'ink' }));
    ws0?.emitMessage(eph({ type: 'progress', elapsed_ms: 100, recent_tool_calls: [makeToolCall(1)] }));
    ws0?.emitMessage(eph({ type: 'progress', elapsed_ms: 200, recent_tool_calls: [makeToolCall(2)] }));
    expect(delivered).toEqual([]);

    vi.advanceTimersByTime(16);
    expect(delivered).toEqual(['text:hello', 'reason:think', 'progress:200:2']);

    // Durable event flushes pending deltas synchronously BEFORE durable delivery.
    ws0?.emitMessage(eph({ type: 'text_delta', text: 'last-words' }));
    ws0?.emitMessage({
      seq: 1,
      ts_utc_ms: 20,
      session_id: 'ses_ws_1',
      invocation_id: 'inv_1',
      payload: { stream: 'session', event: { type: 'invocation_finished', invocation_id: 'inv_1' } },
    });
    expect(delivered.slice(-2)).toEqual(['text:last-words', 'durable:invocation_finished']);

    // Close triggers detachment (signal aborted + removeEventListener) and reconnects cleanly.
    ws0?.emitClose(1006);
    expect(ws0?.allSignalsAborted()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(0);

    vi.advanceTimersByTime(50);
    const ws1 = sockets[1];
    expect(ws1).toBeDefined();
    expect(ws1?.allSignalsPresent()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(4);

    // Unsubscribe detaches active socket listeners and leaves 0 pending timers.
    handle.close();
    expect(ws1?.allSignalsAborted()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('apiClient.connectRunEvents detaches listeners on close/unsubscribe and batches NodeLogChunk with sync flush before state events', () => {
    vi.useFakeTimers();
    stubGlobalWebSocket();
    const client = createFlowApiClient('http://127.0.0.1:4321');
    const batches: Array<readonly number[]> = [];
    const singles: number[] = [];

    const stop = client.connectRunEvents('run_ws_1', {
      onEvent: (_event, seq): void => {
        if (seq !== undefined) singles.push(seq);
      },
      onEventBatch: (batch): void => {
        batches.push(batch.map((item) => item.seq));
      },
    });

    const ws0 = TrackingGlobalWebSocket.instances[0];
    expect(ws0?.allSignalsPresent()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(4);
    ws0?.emitOpen();

    const frame = (seq: number, event: RunEvent): Record<string, unknown> => ({
      seq,
      ts_utc_ms: 1000 + seq,
      session_id: null,
      run_id: 'run_ws_1',
      payload: { stream: 'run', event },
    });

    ws0?.emitMessage(frame(1, makeLogEvent('run_ws_1', 'n1', 'l1', 1)));
    ws0?.emitMessage(frame(2, makeLogEvent('run_ws_1', 'n1', 'l2', 2)));
    expect(batches).toEqual([]);
    vi.advanceTimersByTime(16);
    expect(batches).toEqual([[1, 2]]);

    // Non-log event flushes pending NodeLogChunk batch BEFORE calling onEvent.
    ws0?.emitMessage(frame(3, makeLogEvent('run_ws_1', 'n1', 'l3', 3)));
    ws0?.emitMessage(
      frame(4, {
        RunStateChanged: { run_id: 'run_ws_1', status: 'Running', timestamp_unix_ms: 4, error: null },
      }),
    );
    expect(batches).toEqual([[1, 2], [3]]);
    expect(singles).toEqual([4]);

    // Close flushes pending logs, detaches old socket listeners, and reconnects.
    ws0?.emitMessage(frame(5, makeLogEvent('run_ws_1', 'n1', 'before-close', 5)));
    ws0?.emitClose(1006);
    expect(batches).toEqual([[1, 2], [3], [5]]);
    expect(ws0?.allSignalsAborted()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(0);

    vi.advanceTimersByTime(250);
    const ws1 = TrackingGlobalWebSocket.instances[1];
    expect(ws1?.allSignalsPresent()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(4);

    stop();
    expect(ws1?.allSignalsAborted()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('spec003ApiClient.connectSessionEvents detaches listeners on close/reconnect and unsubscribe', () => {
    vi.useFakeTimers();
    const sockets: TrackingWebSocket[] = [];
    const client = createSpec003ApiClient('http://127.0.0.1:4321', {
      webSocketFactory: (url: string): BuilderWebSocketLike => {
        const ws = new TrackingWebSocket(url);
        sockets.push(ws);
        return ws;
      },
    });

    const stop = client.connectSessionEvents?.('ses_spec_1', { onEvent: (): void => {} });
    expect(stop).toBeDefined();
    const ws0 = sockets[0];
    expect(ws0?.allSignalsPresent()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(3);

    ws0?.emitClose(1006);
    expect(ws0?.allSignalsAborted()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(0);

    vi.advanceTimersByTime(250);
    const ws1 = sockets[1];
    expect(ws1?.allSignalsPresent()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(3);

    stop?.();
    expect(ws1?.allSignalsAborted()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('builderApiClient.subscribeChatStream detaches listeners on close and unsubscribe', () => {
    const sockets: TrackingWebSocket[] = [];
    const frames: BuilderStreamFrame[] = [];
    const stop1 = subscribeChatStream('bchat_ws_1', (f) => { frames.push(f); }, {
      baseUrl: 'http://127.0.0.1:4321',
      webSocketFactory: (url: string): BuilderWebSocketLike => {
        const ws = new TrackingWebSocket(url);
        sockets.push(ws);
        return ws;
      },
    });
    const ws0 = sockets[0];
    expect(ws0?.allSignalsPresent()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(4);
    ws0?.emitClose(1000);
    expect(ws0?.allSignalsAborted()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(0);
    stop1();

    const stop2 = subscribeChatStream('bchat_ws_2', (f) => { frames.push(f); }, {
      baseUrl: 'http://127.0.0.1:4321',
      webSocketFactory: (url: string): BuilderWebSocketLike => {
        const ws = new TrackingWebSocket(url);
        sockets.push(ws);
        return ws;
      },
    });
    const ws1 = sockets[1];
    expect(ws1?.allSignalsPresent()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(4);
    stop2();
    expect(ws1?.allSignalsAborted()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(0);
    expect(frames).toEqual([]);
  });

  it('pluginHostApiClient.subscribeRunBatch detaches listeners on close and unsubscribe', () => {
    stubGlobalWebSocket();
    const client = createPluginHostApiClient('http://127.0.0.1:4321');
    const events: PluginRunBatchEvent[] = [];

    const stop1 = client.subscribeRunBatch('plg_1', 'batch_1', 'proj_1', (ev) => { events.push(ev); });
    const ws0 = TrackingGlobalWebSocket.instances[0];
    expect(ws0?.allSignalsPresent()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(2);
    ws0?.emitClose(1000);
    expect(ws0?.allSignalsAborted()).toBe(true);
    expect(ws0?.activeListenerCount()).toBe(0);
    stop1();

    const stop2 = client.subscribeRunBatch('plg_1', 'batch_2', 'proj_1', (ev) => { events.push(ev); });
    const ws1 = TrackingGlobalWebSocket.instances[1];
    expect(ws1?.allSignalsPresent()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(2);
    stop2();
    expect(ws1?.allSignalsAborted()).toBe(true);
    expect(ws1?.activeListenerCount()).toBe(0);
    expect(events).toEqual([]);
  });
});
