import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentConfigFile,
  BuilderChat,
  BuilderDraft,
  BuilderMessage,
  ChatMessage,
  ChatThread,
  EphemeralEvent,
  InvocationInsideResponse,
  LiveRunningInvocation,
  LiveToolCall,
  PostChatMessageResponse,
  RunDetailsResponse,
  SessionChatsResponse,
  SessionId,
  UserQuestion,
  WatchActiveInvocation,
  WatchActiveResponse,
} from '@prometheon/contracts';
import type { AttentionLists, AttentionRow } from '../../attentionApiClient';
import { createAttentionStore } from '../../attentionStore';
import { createBuilderApiClient } from '../../builderApiClient';
import { createBuilderStore } from '../../builderStore';
import type { ChatApiClient } from '../../chatApiClient';
import { CHAT_REPLY_WAIT_TIMEOUT_MS, createChatStore } from '../../chatStore';
import { WS_CLOSE_CODE_LAGGED, createEventStreamClient } from '../../eventStreamClient';
import type { DurableEventFrame, EventStreamListener, EventWebSocketLike } from '../../eventStreamClient';
import {
  LIVE_TEXT_KEEP_CHARS,
  MAX_LIVE_TOOL_CALLS,
  appendLiveText,
  applyProgressFrame,
  mergeLiveToolCalls,
  touchLiveView,
} from '../../liveProgress';
import type { QuestionApiClient } from '../../questionApiClient';
import { createQuestionStore } from '../../questionStore';
import {
  MAX_LOG_LINES_PER_NODE,
  selectActiveRunSummary,
  selectInvocationInside,
  selectLiveInside,
  selectLiveInvocation,
  selectLiveText,
  selectNodeLogs,
  selectNodeRuntime,
  selectRunningInvocations,
  useRunTelemetryStore,
} from '../../runTelemetryStore';
import { useSessionStore } from '../../sessionStore';
import { createSpec003ApiClient } from '../../spec003ApiClient';
import {
  WATCH_REREAD_GAP_MS,
  WATCH_WALL_MAX_TILES,
  createWatchWallStore,
} from '../../watchWallStore';
import type { WatchWallStream } from '../../watchWallStore';

class FakeSocket implements EventWebSocketLike {
  readonly url: string;
  readyState = 0;
  readonly sent: string[] = [];
  readonly closeCalls: number[] = [];
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>();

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

  addEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }

  open(): void {
    this.readyState = 1;
    for (const listener of [...(this.listeners.get('open') ?? [])]) listener({});
  }

  emit(frame: unknown): void {
    const payload = { data: JSON.stringify(frame) };
    for (const listener of [...(this.listeners.get('message') ?? [])]) listener(payload);
  }

  drop(code: number): void {
    this.readyState = 3;
    for (const listener of [...(this.listeners.get('close') ?? [])]) listener({ code });
  }
}

function makeAgentConfig(name: string): AgentConfigFile {
  return {
    schema_version: 1,
    agent_id: 'agt_builder_char',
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
      agents: [{ agent_id: 'agt_builder_char', config: makeAgentConfig(name), base_revision: null, is_new: true }],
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

function makeAttentionRow(id: string, sessionId: SessionId): AttentionRow {
  return {
    id,
    kind: 'HumanReviewGate',
    session_id: sessionId,
    session_title: `Session ${sessionId}`,
    project_name: 'Proj',
    sentence: `Approve ${id}`,
    action_label: 'Approve',
    waiting_since_utc_ms: 1_000,
  };
}

function makeQuestion(id: string, sessionId: SessionId, answered: boolean): UserQuestion {
  return {
    id,
    session_id: sessionId,
    turn_id: 'trn_1',
    card_id: null,
    node_id: 'n1',
    invocation_id: 'inv_1',
    round_number: 1,
    dedup_key: `dedup_${id}`,
    prompt_text: `Question ${id}?`,
    rationale: 'Need clarification',
    choices: [],
    default_answer: 'Default',
    asked_at_utc_ms: 1_000,
    ...(answered
      ? { answer: 'Yes', answer_mode: 'free_text' as const, answered_by: 'human' as const, answered_at_utc_ms: 2_000 }
      : {}),
  };
}

const activeReleases: Array<() => void> = [];

function trackRelease(release: () => void): () => void {
  activeReleases.push(release);
  return release;
}

beforeEach(() => {
  useRunTelemetryStore.getState().reset();
  useSessionStore.getState().reset();
});

afterEach(() => {
  for (const release of activeReleases.splice(0)) release();
  useRunTelemetryStore.getState().reset();
  useSessionStore.getState().reset();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('Phase 3 characterization — runTelemetryStore isolation, ordering & bounded retention', () => {
  it('isolates active run events by run_id, deduplicates seq, and enforces MAX_LOG_LINES_PER_NODE (2000) FIFO retention', () => {
    const store = useRunTelemetryStore.getState();
    store.beginRun('run_A');

    // Events for run_A apply in order.
    store.applyRunEvent({ RunStateChanged: { run_id: 'run_A', status: 'Running', timestamp_unix_ms: 1, error: null } }, 1);
    store.applyRunEvent({
      NodeStateChanged: { run_id: 'run_A', node_id: 'n1', status: 'Running', iteration: 1, timestamp_unix_ms: 2, error: null },
    }, 2);
    store.applyRunEvent({
      NodeTelemetry: {
        run_id: 'run_A',
        node_id: 'n1',
        iteration: 1,
        token_usage: { input_tokens: 100, output_tokens: 50 },
        run_tokens: { input_tokens: 100, output_tokens: 50 },
        quota_status: 'Healthy',
      },
    }, 3);

    // Events tagged for run_B MUST NOT mutate run_A's state, logs, tokens, or lastSeq.
    store.applyRunEvent({ RunStateChanged: { run_id: 'run_B', status: 'Failed', timestamp_unix_ms: 4, error: 'boom' } }, 4);
    store.applyRunEvent({
      NodeStateChanged: { run_id: 'run_B', node_id: 'n1', status: 'Failed', iteration: 9, timestamp_unix_ms: 5, error: 'wrong run' },
    }, 5);
    store.applyRunEvent({
      NodeTelemetry: {
        run_id: 'run_B',
        node_id: 'n1',
        iteration: 9,
        token_usage: { input_tokens: 9999, output_tokens: 9999 },
        run_tokens: { input_tokens: 9999, output_tokens: 9999 },
        quota_status: 'Healthy',
      },
    }, 6);
    store.applyRunEvent({
      NodeLogChunk: { run_id: 'run_B', node_id: 'n1', stream: 'Stderr', text: 'rogue log', timestamp_unix_ms: 7 },
    }, 7);
    store.applyRunEvent({
      LoopBreakTriggered: {
        run_id: 'run_B',
        node_id: 'n1',
        iteration: 9,
        reason: 'MaxIterationsReached',
        rolled_back_to_ref: 'refs/flows/run_B/n1/iter_1',
      },
    }, 8);

    const afterIsolation = useRunTelemetryStore.getState();
    expect(afterIsolation.activeRunId).toBe('run_A');
    expect(afterIsolation.runStatus).toBe('Running');
    expect(afterIsolation.runError).toBeNull();
    expect(afterIsolation.lastSeq).toBe(3);
    expect(afterIsolation.totalTokens).toEqual({ input_tokens: 100, output_tokens: 50 });
    expect(selectNodeRuntime('n1')(afterIsolation)?.status).toBe('Running');
    expect(selectNodeLogs('n1')(afterIsolation)).toEqual([]);

    // Duplicate/stale seq <= lastSeq is ignored even for run_A.
    store.applyRunEvent({
      NodeTelemetry: {
        run_id: 'run_A',
        node_id: 'n1',
        iteration: 1,
        token_usage: { input_tokens: 100, output_tokens: 50 },
        run_tokens: { input_tokens: 200, output_tokens: 100 },
        quota_status: 'Healthy',
      },
    }, 3);
    expect(selectNodeRuntime('n1')(useRunTelemetryStore.getState())?.tokenUsage).toEqual({
      input_tokens: 100,
      output_tokens: 50,
    });

    // Bounded log retention: emit MAX_LOG_LINES_PER_NODE + 50 lines and verify exact cap & FIFO order.
    const extra = 50;
    const totalLines = MAX_LOG_LINES_PER_NODE + extra;
    for (let i = 0; i < totalLines; i += 1) {
      store.applyRunEvent({
        NodeLogChunk: {
          run_id: 'run_A',
          node_id: 'n1',
          stream: 'Stdout',
          text: `line-${String(i)}`,
          timestamp_unix_ms: 100 + i,
        },
      });
    }
    const keptLogs = selectNodeLogs('n1')(useRunTelemetryStore.getState());
    expect(keptLogs).toHaveLength(MAX_LOG_LINES_PER_NODE);
    expect(keptLogs[0]?.text).toBe(`line-${String(extra)}`);
    expect(keptLogs.at(-1)?.text).toBe(`line-${String(totalLines - 1)}`);

    // hydrateRunDetails preserves logs/seq for same run, and clears them when hydrating a different run.
    // Note (PERF-014): selectActiveRunSummary returns a fresh object per call (do not pass raw to useStore hook without useShallow).
    const summaryBefore = selectActiveRunSummary(useRunTelemetryStore.getState());
    expect(summaryBefore).toEqual({
      runId: 'run_A',
      status: 'Running',
      totalTokens: { input_tokens: 100, output_tokens: 50 },
    });

    const sameRunDetails: RunDetailsResponse = {
      summary: {
        run_id: 'run_A',
        flow_id: 'flw_1',
        status: 'Running',
        started_at_ms: 1,
        finished_at_ms: null,
        total_tokens: { input_tokens: 120, output_tokens: 60 },
      },
      nodes: [],
      result_branches: [],
    };
    store.hydrateRunDetails(sameRunDetails);
    expect(selectNodeLogs('n1')(useRunTelemetryStore.getState())).toHaveLength(MAX_LOG_LINES_PER_NODE);
    expect(useRunTelemetryStore.getState().lastSeq).toBe(3);

    store.hydrateRunDetails({
      ...sameRunDetails,
      summary: { ...sameRunDetails.summary, run_id: 'run_C', status: 'Succeeded' },
    });
    expect(useRunTelemetryStore.getState().activeRunId).toBe('run_C');
    expect(useRunTelemetryStore.getState().lastSeq).toBe(0);
    expect(selectNodeLogs('n1')(useRunTelemetryStore.getState())).toEqual([]);
  });

  it('isolates live session watches across sessions and resyncs running invocations & inside views after close code 1013', async () => {
    vi.useFakeTimers();
    const socketsBySession = new Map<string, FakeSocket[]>();
    const streamClient = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      laggedReconnectDelayMs: 10,
      reconnectBaseDelayMs: 50,
      webSocketFactory: (url): EventWebSocketLike => {
        const socket = new FakeSocket(url);
        const key = url.includes('ses_A') ? 'ses_A' : 'ses_B';
        const list = socketsBySession.get(key) ?? [];
        list.push(socket);
        socketsBySession.set(key, list);
        return socket;
      },
    });

    const listRunningInvocations = vi.fn(async (sessionId: SessionId): Promise<LiveRunningInvocation[]> => (
      sessionId === 'ses_A'
        ? [{ invocation_id: 'inv_a1', node_id: 'n1', agent_id: 'agt_a', started_at_utc_ms: 100 }]
        : [{ invocation_id: 'inv_b1', node_id: 'n2', agent_id: 'agt_b', started_at_utc_ms: 200 }]
    ));
    let insideReadsA = 0;
    const getInvocationInside = vi.fn(async (invocationId: string): Promise<InvocationInsideResponse> => {
      if (invocationId === 'inv_a1') insideReadsA += 1;
      return {
        invocation_id: invocationId,
        recorded: true,
        cli_reports_sub_agents: true,
        started_while_off: false,
        sub_runs: [],
        processes: [],
        processes_more: 0,
      };
    });

    useSessionStore.getState().setClient({
      ...createSpec003ApiClient('http://127.0.0.1:4321'),
      listRunningInvocations,
      getInvocationInside,
    });
    useSessionStore.getState().setEventStreamClient(streamClient);

    trackRelease(useRunTelemetryStore.getState().watchLiveSession('ses_A'));
    trackRelease(useRunTelemetryStore.getState().watchLiveSession('ses_B'));
    trackRelease(useRunTelemetryStore.getState().watchLiveInvocation('ses_A', 'inv_a1', true));
    trackRelease(useRunTelemetryStore.getState().watchLiveInvocation('ses_B', 'inv_b1', true));
    trackRelease(useRunTelemetryStore.getState().watchInvocationInside('ses_A', 'inv_a1'));

    const sockA0 = socketsBySession.get('ses_A')?.[0];
    const sockB0 = socketsBySession.get('ses_B')?.[0];
    sockA0?.open();
    sockB0?.open();
    sockA0?.emit({ seq: 0, ts_utc_ms: 1, invocation_id: '', session_id: 'ses_A', payload: { type: 'replay_done' } });
    sockB0?.emit({ seq: 0, ts_utc_ms: 1, invocation_id: '', session_id: 'ses_B', payload: { type: 'replay_done' } });
    await vi.advanceTimersByTimeAsync(0);

    expect(selectRunningInvocations('ses_A')(useRunTelemetryStore.getState()).map((r) => r.invocationId)).toEqual(['inv_a1']);
    expect(selectRunningInvocations('ses_B')(useRunTelemetryStore.getState()).map((r) => r.invocationId)).toEqual(['inv_b1']);
    expect(insideReadsA).toBe(1);

    // A frame sent on session B's socket tagged with session A's invocation_id MUST NOT mutate session A.
    sockB0?.emit({
      seq: 0,
      ts_utc_ms: 2,
      invocation_id: 'inv_a1',
      session_id: 'ses_B',
      payload: { type: 'progress', elapsed_ms: 5_000, last_action: 'cross-session injection' },
    });
    sockB0?.emit({
      seq: 0,
      ts_utc_ms: 3,
      invocation_id: 'inv_a1',
      session_id: 'ses_B',
      payload: { type: 'text_delta', text: 'hijacked text' },
    });
    sockB0?.emit({
      seq: 0,
      ts_utc_ms: 4,
      invocation_id: 'inv_a1',
      session_id: 'ses_B',
      payload: { type: 'inside_changed', active_subagents: 7 },
    });

    expect(selectLiveInvocation('inv_a1')(useRunTelemetryStore.getState())).toBeUndefined();
    expect(selectLiveText('inv_a1')(useRunTelemetryStore.getState())).toBeUndefined();
    expect(selectLiveInside('inv_a1')(useRunTelemetryStore.getState())).toBeUndefined();

    // Legitimate frames on session A apply cleanly without affecting session B.
    sockA0?.emit({
      seq: 0,
      ts_utc_ms: 5,
      invocation_id: 'inv_a1',
      session_id: 'ses_A',
      payload: { type: 'text_delta', text: 'legit-A' },
    });
    expect(selectLiveText('inv_a1')(useRunTelemetryStore.getState())).toEqual({ text: 'legit-A', reasoning: '' });
    expect(selectLiveText('inv_b1')(useRunTelemetryStore.getState())).toBeUndefined();

    // Close session A with code 1013 (lagged): session B stays untouched; session A re-reads inside & running invocations.
    listRunningInvocations.mockResolvedValueOnce([
      { invocation_id: 'inv_a2', node_id: 'n1', agent_id: 'agt_a', started_at_utc_ms: 300 },
    ]);
    sockA0?.drop(WS_CLOSE_CODE_LAGGED);
    await vi.advanceTimersByTimeAsync(10);

    const sockA1 = socketsBySession.get('ses_A')?.[1];
    expect(sockA1?.url).toContain('tail=true');
    sockA1?.open();
    // Pinned live text cleared on reconnect so text_so_far never duplicates; lagged flag triggers inside re-read.
    expect(selectLiveText('inv_a1')(useRunTelemetryStore.getState())).toBeUndefined();
    expect(insideReadsA).toBe(2);
    expect(selectInvocationInside('inv_a1')(useRunTelemetryStore.getState())?.status).toBe('ready');

    sockA1?.emit({ seq: 0, ts_utc_ms: 10, invocation_id: '', session_id: 'ses_A', payload: { type: 'replay_done' } });
    await vi.advanceTimersByTimeAsync(0);
    expect(selectRunningInvocations('ses_A')(useRunTelemetryStore.getState()).map((r) => r.invocationId)).toEqual(['inv_a2']);
    expect(selectRunningInvocations('ses_B')(useRunTelemetryStore.getState()).map((r) => r.invocationId)).toEqual(['inv_b1']);
  });

  it('takes a live frame as a sign of life, but not what a follow brings again after a reconnect', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(1_000_000);
    const sockets: FakeSocket[] = [];
    const streamClient = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      reconnectBaseDelayMs: 50,
      webSocketFactory: (url): EventWebSocketLike => { const socket = new FakeSocket(url); sockets.push(socket); return socket; },
    });
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), listRunningInvocations: vi.fn(async () => []) });
    useSessionStore.getState().setEventStreamClient(streamClient);
    trackRelease(useRunTelemetryStore.getState().watchLiveInvocation('ses_A', 'inv_q'));
    const live = (payload: Readonly<Record<string, unknown>>): void => {
      sockets.at(-1)?.emit({ seq: 0, ts_utc_ms: 1, invocation_id: 'inv_q', session_id: 'ses_A', payload });
    };
    const changedAt = (): number | undefined => selectLiveInvocation('inv_q')(useRunTelemetryStore.getState())?.changedAtMs;
    sockets[0]?.open();
    live({ type: 'progress', elapsed_ms: 5_000 });
    expect(changedAt()).toBe(1_000_000);
    await vi.advanceTimersByTimeAsync(60_000);
    live({ type: 'reasoning_delta', text: 'thinking on' });
    expect(changedAt()).toBe(1_060_000);
    // The socket drops; the new one's follow sends the thinking so far again, then how long it was still.
    sockets[0]?.drop(1006);
    await vi.advanceTimersByTimeAsync(120_000);
    sockets.at(-1)?.open();
    expect(sockets.at(-1)?.sent).toContain('{"follow":"inv_q"}');
    live({ type: 'reasoning_delta', text: 'thinking on, sent again' });
    live({ type: 'inside_changed', active_subagents: 1 });
    expect(changedAt()).toBe(1_060_000);
    live({ type: 'progress', elapsed_ms: 190_000, quiet_ms: 100_000 });
    expect(changedAt()).toBe(1_080_000);
    await vi.advanceTimersByTimeAsync(5_000);
    live({ type: 'text_delta', text: 'a new word' });
    expect(changedAt()).toBe(1_185_000);
  });

  it('bounds liveProgress text (64 KiB), tool call history (200 by seq), and drops stale elapsed_ms frames', () => {
    const oversized = appendLiveText('a'.repeat(LIVE_TEXT_KEEP_CHARS), 'TAIL');
    expect(oversized.length).toBe(LIVE_TEXT_KEEP_CHARS);
    expect(oversized.startsWith('…')).toBe(true);
    expect(oversized.endsWith('TAIL')).toBe(true);

    const initial: LiveToolCall[] = Array.from({ length: 150 }, (_, i) => ({
      seq: i + 1,
      name: 'Read',
      summary: `r${String(i + 1)}`,
      ok: null,
    }));
    const overlapAndNew: LiveToolCall[] = Array.from({ length: 100 }, (_, i) => ({
      seq: i + 120,
      name: 'Read',
      summary: `u${String(i + 120)}`,
      ok: true,
    }));
    const merged = mergeLiveToolCalls(initial, overlapAndNew);
    expect(merged).toHaveLength(MAX_LIVE_TOOL_CALLS);
    expect(merged[0]?.seq).toBe(20);
    expect(merged.at(-1)?.seq).toBe(219);
    expect(merged.find((c) => c.seq === 120)?.ok).toBe(true);

    const newer = applyProgressFrame(undefined, 'inv_p', { elapsed_ms: 5_000, last_action: 'current' }, 20_000);
    const stale = applyProgressFrame(newer, 'inv_p', { elapsed_ms: 4_500, last_action: 'stale' }, 20_100);
    expect(stale).toBe(newer);

    // A frame sent at a change dates the change; a late follow's copy says how long it was still.
    expect(newer.changedAtMs).toBe(20_000);
    const caughtUp = applyProgressFrame(undefined, 'inv_q', { elapsed_ms: 90_000, last_action: 'Bash make', quiet_ms: 70_000 }, 100_000);
    expect(caughtUp.changedAtMs).toBe(30_000);
    expect(applyProgressFrame(caughtUp, 'inv_q', { elapsed_ms: 91_000, last_action: 'Read a.ts' }, 101_000).changedAtMs).toBe(101_000);
    // A follow again after the socket dropped: its copy replaces a silence held from before.
    expect(applyProgressFrame(caughtUp, 'inv_q', { elapsed_ms: 200_000, last_action: 'Bash make', quiet_ms: 5_000 }, 210_000).changedAtMs).toBe(205_000);
    // A piece of text or a raw line is life too, counted at most once a second.
    expect(touchLiveView(caughtUp, 30_400)).toBe(caughtUp);
    expect(touchLiveView(caughtUp, 140_000).changedAtMs).toBe(140_000);
  });
});

describe('Phase 3 characterization — builderStore streaming, error recovery & concurrency notes', () => {
  it('preserves stream frame order, deduplicates message_complete upserts, and recovers cleanly from HTTP/422 errors', async () => {
    const store = createBuilderStore();
    const chat1 = makeBuilderChat('bchat_1', 'First');
    const draft1 = makeBuilderDraft('bdraft_1', 'bchat_1', 'V1');
    const msgUser = makeBuilderMessage('bmsg_u1', 'bchat_1', 'user', 'Build flow');
    const msgAsst = makeBuilderMessage('bmsg_a1', 'bchat_1', 'assistant', 'Built it');

    // Stream deltas, tool summaries, tokens, draft update, and completion in strict order.
    store.getState().applyStreamFrame({ type: 'text_delta', delta: 'Step 1. ' });
    store.getState().applyStreamFrame({ type: 'text_delta', delta: 'Step 2.' });
    store.getState().applyStreamFrame({
      type: 'tool_summary',
      summary: { tool_name: 'edit_flow', summary: 'Added review step', succeeded: true },
    });
    store.getState().applyStreamFrame({
      type: 'token_usage',
      token_usage: { input_tokens: 80, output_tokens: 40 },
    });
    store.getState().applyStreamFrame({ type: 'draft_updated', draft: draft1 });

    expect(store.getState().streamingText).toBe('Step 1. Step 2.');
    expect(store.getState().streamingToolSummaries).toHaveLength(1);
    expect(store.getState().isStreaming).toBe(true);

    // Completing message resets streaming buffers and deduplicates repeated message_complete by id.
    store.getState().applyStreamFrame({ type: 'message_complete', message: msgAsst, draft: draft1 });
    store.getState().applyStreamFrame({
      type: 'message_complete',
      message: { ...msgAsst, content: 'Built it (final)' },
    });
    expect(store.getState().isStreaming).toBe(false);
    expect(store.getState().streamingText).toBe('');
    expect(store.getState().messages).toHaveLength(1);
    expect(store.getState().messages[0]?.content).toBe('Built it (final)');
    expect(store.getState().activeDraft?.id).toBe('bdraft_1');

    // Error propagation: 422 on default_cli sets defaultCliRefusal (not generic error), clears isStreaming,
    // preserves existing chats/messages, and recovers on subsequent success.
    // Phase 8 hardened `builderStore` with monotonic selection/load/send guards and bounded streaming buffers.
    let attempt = 0;
    const fetchImpl: typeof fetch = async (input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      const method = init?.method ?? 'GET';
      if (method === 'GET' && url.includes('/api/builder/chats?')) {
        return new Response(JSON.stringify([chat1]), { status: 200 });
      }
      if (method === 'POST' && url.includes('/messages')) {
        attempt += 1;
        if (attempt === 1) {
          return new Response(
            JSON.stringify({
              detail: 'Default CLI is not installed.',
              fields: [{ field: 'default_cli', code: 'unavailable', message: 'Install a CLI' }],
            }),
            { status: 422 },
          );
        }
        if (attempt === 2) {
          return new Response(JSON.stringify({ detail: 'Daemon busy' }), { status: 503 });
        }
        return new Response(
          JSON.stringify({ user_message: msgUser, assistant_message: msgAsst, draft: draft1 }),
          { status: 200 },
        );
      }
      return new Response(JSON.stringify({ detail: 'Not found' }), { status: 404 });
    };

    const client = createBuilderApiClient({ baseUrl: 'http://127.0.0.1:4321', fetchImpl });
    await store.getState().loadChats(client);
    expect(store.getState().chats).toEqual([chat1]);

    const refused = await store.getState().sendChatMessage(client, 'bchat_1', 'Try 1');
    expect(refused).toBeNull();
    expect(store.getState().defaultCliRefusal).toBe('Default CLI is not installed.');
    expect(store.getState().error).toBeNull();
    expect(store.getState().isStreaming).toBe(false);
    expect(store.getState().chats).toEqual([chat1]);

    const failed = await store.getState().sendChatMessage(client, 'bchat_1', 'Try 2');
    expect(failed).toBeNull();
    expect(store.getState().error).toBe('Daemon busy');
    expect(store.getState().defaultCliRefusal).toBeNull();
    expect(store.getState().isStreaming).toBe(false);

    const recovered = await store.getState().sendChatMessage(client, 'bchat_1', 'Try 3');
    expect(recovered?.id).toBe('bmsg_a1');
    expect(store.getState().error).toBeNull();
    expect(store.getState().messages.map((m) => m.id)).toEqual(['bmsg_a1', 'bmsg_u1']);
  });
});

describe('Phase 3 characterization — watchWallStore isolation, coalescing, recovery & stop hygiene', () => {
  it('isolates per-tile ephemeral streams, drops stale generations on restart/stop, and recovers from failed reads', async () => {
    vi.useFakeTimers();
    const globalListeners: EventStreamListener[] = [];
    const invocationListeners = new Map<string, EventStreamListener>();
    const stream: WatchWallStream = {
      subscribeGlobal: (listener): (() => void) => {
        globalListeners.push(listener);
        return (): void => {
          const idx = globalListeners.indexOf(listener);
          if (idx >= 0) globalListeners.splice(idx, 1);
        };
      },
      subscribeInvocation: (id, listener): (() => void) => {
        invocationListeners.set(id, listener);
        return (): void => { invocationListeners.delete(id); };
      },
    };

    let resolveFirst: (v: WatchActiveResponse) => void = (): void => {};
    let callCount = 0;
    const getWatchActive = vi.fn((): Promise<WatchActiveResponse> => {
      callCount += 1;
      if (callCount === 1) {
        return new Promise<WatchActiveResponse>((resolve) => { resolveFirst = resolve; });
      }
      if (callCount === 2) {
        return Promise.reject(new Error('temporary daemon error'));
      }
      return Promise.resolve({
        invocations: [makeWatchAgent(1, 'ses_a'), makeWatchAgent(2, 'ses_b')],
      });
    });

    const store = createWatchWallStore();
    // Generation 1 starts a slow read, then stop() runs before it resolves.
    const stop1 = store.getState().start({ getWatchActive }, stream);
    stop1();
    resolveFirst({ invocations: [makeWatchAgent(99, 'ses_stale')] });
    await vi.advanceTimersByTimeAsync(0);
    // Stale generation 1 answer MUST NOT populate the stopped wall.
    expect(store.getState().agents).toEqual([]);
    expect(invocationListeners.size).toBe(0);

    // Generation 2: initial read fails -> records error without crashing; reconnect recovers cleanly.
    const stop2 = store.getState().start({ getWatchActive }, stream);
    await vi.advanceTimersByTimeAsync(0);
    expect(store.getState().error).toBe('temporary daemon error');
    expect(store.getState().loading).toBe(false);

    globalListeners[0]?.onStateChange?.('disconnected');
    globalListeners[0]?.onStateChange?.('connected');
    await vi.advanceTimersByTimeAsync(WATCH_REREAD_GAP_MS);
    expect(store.getState().error).toBeNull();
    expect(store.getState().tiles.map((t) => t.running.invocation_id)).toEqual(['inv_01', 'inv_02']);

    // Cross-invocation ephemeral frame delivered on inv_01's channel tagged as inv_02 MUST be ignored.
    const wrongEvent: EphemeralEvent = {
      seq: 0,
      ts_utc_ms: 1,
      invocation_id: 'inv_02',
      payload: { type: 'text_delta', text: 'wrong-tile' },
    };
    invocationListeners.get('inv_01')?.onEphemeral?.(wrongEvent);
    await vi.advanceTimersByTimeAsync(16);
    expect(store.getState().live['inv_01']).toBeUndefined();
    expect(store.getState().live['inv_02']).toBeUndefined();

    // Legitimate frame updates only inv_01 without mutating inv_02 (coalesced on rAF).
    invocationListeners.get('inv_01')?.onEphemeral?.({
      seq: 0,
      ts_utc_ms: 2,
      invocation_id: 'inv_01',
      payload: { type: 'text_delta', text: 'line-a' },
    });
    await vi.advanceTimersByTimeAsync(16);
    expect(store.getState().tails['inv_01']).toEqual(['line-a']);
    expect(store.getState().tails['inv_02']).toBeUndefined();

    // Calling stop2 tears down all global & per-invocation subscriptions, cancels pending timers, and resets state.
    stop2();
    expect(globalListeners).toHaveLength(0);
    expect(invocationListeners.size).toBe(0);
    expect(store.getState().tiles).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
    expect(WATCH_WALL_MAX_TILES).toBe(12);
  });
});

describe('Phase 3 characterization — attentionStore, chatStore & questionStore concurrency & cleanup', () => {
  it('attentionStore drops reversed-order stale reads and reads superseded by live frames or dropItem', async () => {
    const store = createAttentionStore();
    let resolveSlow: (v: AttentionLists) => void = (): void => {};
    let resolveFast: (v: AttentionLists) => void = (): void => {};
    let call = 0;
    const reader = {
      listAttention: vi.fn((): Promise<AttentionLists> => {
        call += 1;
        return new Promise<AttentionLists>((resolve) => {
          if (call === 1) resolveSlow = resolve;
          else resolveFast = resolve;
        });
      }),
    };

    const pSlow = store.getState().read(reader);
    const pFast = store.getState().read(reader);

    // Fast read #2 resolves first with newer snapshot; slow read #1 resolves later and MUST NOT overwrite.
    resolveFast({ items: [makeAttentionRow('att_new', 'ses_1')], notices: [], activity: [] });
    await pFast;
    expect(store.getState().items.map((i) => i.id)).toEqual(['att_new']);

    resolveSlow({ items: [makeAttentionRow('att_stale', 'ses_1')], notices: [], activity: [] });
    expect(await pSlow).toBe(true);
    expect(store.getState().items.map((i) => i.id)).toEqual(['att_new']);

    // Failed read returns false and preserves last good snapshot.
    const failingReader = { listAttention: vi.fn(() => Promise.reject(new Error('offline'))) };
    expect(await store.getState().read(failingReader)).toBe(false);
    expect(store.getState().items.map((i) => i.id)).toEqual(['att_new']);

    // Stale watch release from before reset does not break a new watch after reset.
    const unsubSpy = vi.fn();
    const fakeGlobalStream = { subscribeGlobal: vi.fn(() => unsubSpy) };
    const oldRelease = store.getState().watch(reader, fakeGlobalStream);
    store.getState().reset();
    expect(unsubSpy).toHaveBeenCalledTimes(1);

    const newRelease = store.getState().watch(reader, fakeGlobalStream);
    oldRelease(); // stale release must be a no-op
    expect(unsubSpy).toHaveBeenCalledTimes(1);
    newRelease();
    expect(unsubSpy).toHaveBeenCalledTimes(2);
  });

  it('chatStore isolates sessions, ignores post-close openSession responses, and clears reply wait timers on close', async () => {
    vi.useFakeTimers();
    const store = createChatStore();
    let resolveOpenA: (v: SessionChatsResponse) => void = (): void => {};

    const chatLimits = { max_chars: 10_000, max_attachments: 4, max_attachment_bytes: 1_000_000 };
    const threadB: ChatThread = {
      id: 'chat_b',
      session_id: 'ses_b',
      title: 'Thread B',
      is_default: true,
      created_at_utc_ms: 100,
    };
    const sentMsg: ChatMessage = {
      id: 'cmsg_1',
      chat_id: 'chat_b',
      role: 'user',
      content: 'Status?',
      attachment_ids: [],
      seq: 1,
      created_at_utc_ms: 200,
    };
    const postAnswer: PostChatMessageResponse = {
      message: sentMsg,
      route: { kind: 'unknown_mention', available_names: [] },
      dispatched: true,
    };

    const client: ChatApiClient = {
      listChats: vi.fn((sessionId: SessionId): Promise<SessionChatsResponse> => {
        if (sessionId === 'ses_a') {
          return new Promise<SessionChatsResponse>((resolve) => { resolveOpenA = resolve; });
        }
        return Promise.resolve({ chats: [threadB], mention_targets: [], limits: chatLimits });
      }),
      createChat: vi.fn(() => Promise.resolve(threadB)),
      listMessages: vi.fn(() => Promise.resolve({ messages: [] })),
      postMessage: vi.fn(() => Promise.resolve(postAnswer)),
    };

    // Start opening ses_a, then close ses_a before listChats resolves -> stale response is discarded.
    const openAPromise = store.getState().openSession(client, 'ses_a');
    store.getState().closeSession('ses_a');
    resolveOpenA({ chats: [], mention_targets: [], limits: chatLimits });
    await openAPromise;
    expect(store.getState().sessions['ses_a']).toBeUndefined();

    // Open ses_b, send a dispatched message (starts CHAT_REPLY_WAIT_TIMEOUT_MS timer), and verify cleanup on closeSession.
    await store.getState().openSession(client, 'ses_b');
    await store.getState().sendMessage(client, 'chat_b', { content: 'Status?' });
    expect(store.getState().threads['chat_b']?.awaitingReply).toEqual(['cmsg_1']);
    expect(vi.getTimerCount()).toBe(1);

    // Duplicate frame for same message id does not duplicate; out-of-order seq sorts cleanly.
    store.getState().applyFrame({ stream: 'session', eventType: 'chat_message', event: { message: sentMsg } });
    expect(store.getState().threads['chat_b']?.messages).toHaveLength(1);

    // Closing session clears pending reply wait timers deterministically.
    store.getState().closeSession('ses_b');
    expect(store.getState().sessions['ses_b']).toBeUndefined();
    expect(store.getState().threads['chat_b']).toBeUndefined();
    expect(vi.getTimerCount()).toBe(0);

    // Also verify timeout itself clears awaitingReply if no reply arrives within CHAT_REPLY_WAIT_TIMEOUT_MS.
    await store.getState().openSession(client, 'ses_b');
    await store.getState().sendMessage(client, 'chat_b', { content: 'Still there?' });
    vi.advanceTimersByTime(CHAT_REPLY_WAIT_TIMEOUT_MS);
    expect(store.getState().threads['chat_b']?.awaitingReply).toEqual([]);
    store.getState().closeSession('ses_b');
  });

  it('questionStore isolates sessions, resyncs on lag 1013 without reverting answered questions, and closes stream on last release', async () => {
    const store = createQuestionStore();
    const listenersBySession = new Map<SessionId, EventStreamListener>();
    const closedSessions: SessionId[] = [];
    const stream = {
      openSessionStream: (sessionId: SessionId, listener: EventStreamListener) => {
        listenersBySession.set(sessionId, listener);
        return {
          sessionId,
          follow: (): void => {},
          unfollow: (): void => {},
          getLastSeq: (): number => 0,
          close: (): void => {
            closedSessions.push(sessionId);
            listenersBySession.delete(sessionId);
          },
        };
      },
    };

    let listCallA = 0;
    const client: QuestionApiClient = {
      listQuestions: vi.fn((sessionId: SessionId) => {
        if (sessionId === 'ses_a') {
          listCallA += 1;
          // On lag resync (call 2), daemon returns both q1 (stale pending) and q2 (missed during lag).
          return Promise.resolve({
            questions: listCallA === 1
              ? [makeQuestion('q_1', 'ses_a', false)]
              : [makeQuestion('q_1', 'ses_a', false), makeQuestion('q_2', 'ses_a', false)],
          });
        }
        return Promise.resolve({ questions: [makeQuestion('q_b', 'ses_b', false)] });
      }),
      answerQuestions: vi.fn(() => Promise.resolve({ answered: [makeQuestion('q_1', 'ses_a', true)], pending: 0 })),
      answerCardQuestions: vi.fn(() => Promise.resolve({ answered: [], pending: 0 })),
      listCardQuestions: vi.fn(() => Promise.resolve({ questions: [] })),
      listDecisions: vi.fn(() => Promise.resolve({ decisions: [] })),
    };

    const relA1 = store.getState().watchSession(client, stream, 'ses_a');
    const relA2 = store.getState().watchSession(client, stream, 'ses_a');
    const relB = store.getState().watchSession(client, stream, 'ses_b');
    await Promise.resolve();

    // Answer q_1 on ses_a -> becomes answered without affecting ses_b.
    await store.getState().answerQuestions(client, 'ses_a', {
      answers: [{ question_id: 'q_1', mode: 'free_text', answer: 'Yes' }],
    });
    expect(store.getState().sessions['ses_a']?.questions[0]?.answer).toBe('Yes');
    expect(store.getState().sessions['ses_b']?.questions.map((q) => q.id)).toEqual(['q_b']);

    // Lag 1013 triggers resync: q_2 is added, while already-answered q_1 is NEVER reverted to pending!
    listenersBySession.get('ses_a')?.onLagged?.(10);
    await Promise.resolve();
    const questionsA = store.getState().sessions['ses_a']?.questions ?? [];
    expect(questionsA.map((q) => q.id)).toEqual(['q_1', 'q_2']);
    expect(questionsA[0]?.answer).toBe('Yes');

    // Ref-counted cleanup: first release on ses_a keeps stream open; second closes and deletes ses_a only.
    relA1();
    expect(closedSessions).toEqual([]);
    relA2();
    expect(closedSessions).toEqual(['ses_a']);
    expect(store.getState().sessions['ses_a']).toBeUndefined();
    expect(store.getState().sessions['ses_b']).toBeDefined();

    relB();
    expect(closedSessions).toEqual(['ses_a', 'ses_b']);
    expect(store.getState().sessions).toEqual({});
  });
});

describe('Phase 3 characterization — DurableEventFrame type helper sanity', () => {
  it('constructs valid session event frames without unsafe casts', () => {
    const sample: DurableEventFrame = {
      seq: 1,
      ts_utc_ms: 100,
      session_id: 'ses_1',
      run_id: null,
      turn_id: null,
      card_id: null,
      node_id: null,
      invocation_id: null,
      top_session_id: null,
      session_path: null,
      stream: 'session',
      eventType: 'session_started',
      event: { type: 'session_started' },
    };
    expect(sample.stream).toBe('session');
  });
});
