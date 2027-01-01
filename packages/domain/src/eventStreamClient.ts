import type {
  CardId, EphemeralEvent, EphemeralPayload, LiveToolCall, LogStream, NodeId,
  PlansChangedFrame, RunId, SessionId, SubRunLive, TelemetryReportingState, TurnId, WsClientCommand,
} from '@prometheon/contracts';
import { parseAttentionChangedFrame } from './attentionApiClient';
import type { AttentionFrame } from './attentionApiClient';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString,
  expectStringArray, isRecord, normalizeBaseUrl,
} from './wireHelpers';
import { LIMIT_KINDS, knownWord, parseLiveToolCall, parseWorkerState, toWebSocketBaseUrl } from './wireParsers';
import type { WebSocketConnectionState } from './wireParsers';

export { LIMIT_KINDS, knownWord, parseLiveToolCall, parseWorkerState } from './wireParsers';

/** WebSocket close code sent by the daemon when a live subscriber lagged past the broadcast buffer. */
export const WS_CLOSE_CODE_LAGGED: number = 1013;

const WS_NORMAL_CLOSE = 1000;
const WS_CONNECTING = 0;
const WS_OPEN = 1;

export interface EventWebSocketLike {
  readonly readyState: number;
  send(data: string): void;
  close(code?: number, reason?: string): void;
  addEventListener(
    type: string,
    listener: (event: unknown) => void,
    options?: { readonly signal?: AbortSignal },
  ): void;
  removeEventListener?: ((type: string, listener: (event: unknown) => void) => void) | undefined;
}

export interface DurableEventFrame {
  readonly seq: number;
  readonly ts_utc_ms: number;
  readonly session_id: SessionId | null;
  readonly run_id: RunId | null;
  readonly turn_id: TurnId | null;
  readonly card_id: CardId | null;
  readonly node_id: NodeId | null;
  readonly invocation_id: string | null;
  readonly top_session_id: SessionId | null;
  readonly session_path: readonly SessionId[] | null;
  readonly stream: 'run' | 'session';
  readonly eventType: string;
  readonly event: Readonly<Record<string, unknown>>;
}

export type ParsedEventStreamFrame =
  | { readonly kind: 'durable'; readonly frame: DurableEventFrame }
  | { readonly kind: 'ephemeral'; readonly event: EphemeralEvent }
  /** The whole new "what waits for you", sent only to `/ws/global?attention=1`; it is no stored event. */
  | { readonly kind: 'attention'; readonly frame: AttentionFrame }
  /** Plan readings or a limit hit were saved; the frame carries nothing else. */
  | { readonly kind: 'plans'; readonly frame: PlansChangedFrame };

export interface EventStreamListener {
  readonly onEvent?: ((frame: DurableEventFrame) => void) | undefined;
  readonly onEphemeral?: ((event: EphemeralEvent) => void) | undefined;
  readonly onAttention?: ((frame: AttentionFrame) => void) | undefined;
  /** Plan readings or a limit hit were saved (`/ws/global` only): read `GET /api/plans` again. */
  readonly onPlansChanged?: (() => void) | undefined;
  readonly onLagged?: ((lastSeq: number) => void) | undefined;
  readonly onStateChange?: ((state: WebSocketConnectionState) => void) | undefined;
  /**
   * The socket closed and tries again in `delayMs` (the app's connection strip counts it down).
   * `lagged`: the daemon closed it for falling behind (1013) and it reopens at the tail; the daemon never went away.
   */
  readonly onRetryScheduled?: ((delayMs: number, cause: 'lost' | 'lagged') => void) | undefined;
  /** A socket opened; `replayed`: it asked for what it missed (`since_seq`). Told just before `connected`. */
  readonly onOpened?: ((replayed: boolean) => void) | undefined;
  readonly onError?: ((error: Error) => void) | undefined;
}

export interface SessionStreamHandle {
  readonly sessionId: SessionId;
  readonly follow: (invocationId: string) => void;
  readonly unfollow: (invocationId: string) => void;
  readonly getLastSeq: () => number;
  readonly close: () => void;
}

export interface CreateEventStreamClientOptions {
  readonly baseUrl: string;
  readonly webSocketFactory?: ((url: string) => EventWebSocketLike) | undefined;
  readonly reconnectBaseDelayMs?: number | undefined;
  readonly reconnectMaxDelayMs?: number | undefined;
  readonly laggedReconnectDelayMs?: number | undefined;
  readonly maxReconnectAttempts?: number | undefined;
  /**
   * When true, high-frequency ephemeral frames (`text_delta`, `reasoning_delta`, `progress`) are
   * coalesced to one delivery per animation frame and flushed synchronously before non-delta events.
   */
  readonly coalesceEphemerals?: boolean | undefined;
}

export interface EventStreamClient {
  openSessionStream(sessionId: SessionId, listener: EventStreamListener): SessionStreamHandle;
  follow(sessionId: SessionId, invocationId: string): void;
  unfollow(sessionId: SessionId, invocationId: string): void;
  subscribeGlobal(listener: EventStreamListener): () => void;
  subscribeInvocation(invocationId: string, listener: EventStreamListener): () => void;
  getSessionLastSeq(sessionId: SessionId): number;
  getGlobalLastSeq(): number;
  closeAll(): void;
}

const optStr = (r: Record<string, unknown>, k: string, f: string): string | null | undefined =>
  r[k] !== undefined ? expectNullableString(r[k], `${f}.${k}`) : undefined;

const parseLogStream = (value: unknown, field: string): LogStream => {
  if (value === 'Stdout' || value === 'Stderr' || value === 'System') return value;
  throw new Error(`Invalid LogStream for ${field}`);
};

export function serializeWsClientCommand(command: WsClientCommand): string {
  return JSON.stringify(command);
}

// Every word of the union, so the compiler says when the contract gains one.
const TELEMETRY_STATES: Readonly<Record<TelemetryReportingState, true>> = { reported: true, not_reported_until_end: true, unreported: true, incomplete: true };

/** The `progress` frame, every optional field read; a missing one is `null` (not known), never 0. */
const parseProgressPayload = (rec: Record<string, unknown>, field: string): EphemeralPayload => {
  const tokens = rec['reported_tokens'], calls = rec['recent_tool_calls'];
  const usage = tokens === undefined || tokens === null ? null : expectRecord(tokens, `${field}.reported_tokens`);
  return {
    type: 'progress',
    elapsed_ms: expectNumber(rec['elapsed_ms'], `${field}.elapsed_ms`),
    state: parseWorkerState(rec['state'], `${field}.state`),
    telemetry: knownWord(TELEMETRY_STATES, rec['telemetry']),
    reported_tokens: usage === null ? null : {
      input_tokens: expectNumber(usage['input_tokens'], `${field}.reported_tokens.input_tokens`),
      output_tokens: expectNumber(usage['output_tokens'], `${field}.reported_tokens.output_tokens`),
    },
    last_action: expectNullableString(rec['last_action'], `${field}.last_action`),
    model_turns: expectNullableNumber(rec['model_turns'], `${field}.model_turns`),
    tightest_limit_ratio: expectNullableNumber(rec['tightest_limit_ratio'], `${field}.tightest_limit_ratio`),
    tightest_limit: knownWord(LIMIT_KINDS, rec['tightest_limit']),
    active_card_id: expectNullableString(rec['active_card_id'], `${field}.active_card_id`),
    recent_tool_calls: calls === undefined || calls === null ? []
      : expectArray(calls, `${field}.recent_tool_calls`).map((call, i) => parseLiveToolCall(call, `${field}.recent_tool_calls[${String(i)}]`)),
    tool_calls_total: expectNullableNumber(rec['tool_calls_total'], `${field}.tool_calls_total`),
    quiet_ms: expectNullableNumber(rec['quiet_ms'], `${field}.quiet_ms`),
  };
};

// A sub-agent whose state word this client does not know leaves the list; `active_subagents` still counts it.
const parseSubRunLive = (value: unknown, field: string): SubRunLive[] => {
  const rec = expectRecord(value, field), state = parseWorkerState(rec['state'], `${field}.state`);
  if (state === null) return [];
  const lastAction = rec['last_action'];
  // What names it in the frame itself (newer daemons): kept only when given.
  const label = rec['label'], task = rec['task'], started = rec['started_at_utc_ms'], calls = rec['tool_calls'];
  return [{
    sub_run_id: expectString(rec['sub_run_id'], `${field}.sub_run_id`), state,
    ...(lastAction !== undefined ? { last_action: expectNullableString(lastAction, `${field}.last_action`) } : {}),
    ...(label !== undefined && label !== null ? { label: expectString(label, `${field}.label`) } : {}),
    ...(task !== undefined && task !== null ? { task: expectString(task, `${field}.task`) } : {}),
    ...(started !== undefined && started !== null ? { started_at_utc_ms: expectNumber(started, `${field}.started_at_utc_ms`) } : {}),
    ...(calls !== undefined && calls !== null ? { tool_calls: expectNumber(calls, `${field}.tool_calls`) } : {}),
  }];
};

/** The `inside_changed` frame: the count of sub-agents at work and, when given, the working ones. */
const parseInsideChangedPayload = (rec: Record<string, unknown>, field: string): EphemeralPayload => {
  const working = rec['working'], kept = rec['processes_kept'], total = rec['total_subagents'], failed = rec['failed_subagents'];
  return {
    type: 'inside_changed',
    active_subagents: expectNumber(rec['active_subagents'], `${field}.active_subagents`),
    ...(working !== undefined && working !== null
      ? { working: expectArray(working, `${field}.working`).flatMap((w, i) => parseSubRunLive(w, `${field}.working[${String(i)}]`)) }
      : {}),
    ...(kept !== undefined && kept !== null ? { processes_kept: expectNumber(kept, `${field}.processes_kept`) } : {}),
    ...(total !== undefined && total !== null ? { total_subagents: expectNumber(total, `${field}.total_subagents`) } : {}),
    ...(failed !== undefined && failed !== null ? { failed_subagents: expectNumber(failed, `${field}.failed_subagents`) } : {}),
  };
};

/**
 * `null`: a frame type this client does not know, which a newer daemon may send; it is dropped.
 * A known type with a malformed body still throws.
 */
export function parseEphemeralPayload(value: unknown, field: string = 'EphemeralPayload'): EphemeralPayload | null {
  const rec = expectRecord(value, field);
  const kind = expectString(rec['type'], `${field}.type`);
  switch (kind) {
    case 'text_delta': return { type: 'text_delta', text: expectString(rec['text'], `${field}.text`) };
    case 'reasoning_delta': return { type: 'reasoning_delta', text: expectString(rec['text'], `${field}.text`) };
    case 'log': return { type: 'log', stream: parseLogStream(rec['stream'], `${field}.stream`), line: expectString(rec['line'], `${field}.line`) };
    case 'progress': return parseProgressPayload(rec, field);
    case 'inside_changed': return parseInsideChangedPayload(rec, field);
    case 'replay_done': return { type: 'replay_done' };
    case 'text_so_far': return { type: 'text_so_far', text: expectString(rec['text'], `${field}.text`) };
    case 'reasoning_so_far': return { type: 'reasoning_so_far', text: expectString(rec['text'], `${field}.text`) };
    default: return null;
  }
}

/** `null`: its payload is of a type this client does not know (see `parseEphemeralPayload`). */
export function parseEphemeralEvent(value: unknown, field: string = 'EphemeralEvent'): EphemeralEvent | null {
  const rec = expectRecord(value, field);
  if (expectNumber(rec['seq'], `${field}.seq`) !== 0) throw new Error(`Expected seq === 0 for ${field}.seq`);
  const rawPath = rec['session_path'];
  const payload = parseEphemeralPayload(rec['payload'], `${field}.payload`);
  if (payload === null) return null;
  const event: EphemeralEvent = {
    seq: 0,
    ts_utc_ms: expectNumber(rec['ts_utc_ms'], `${field}.ts_utc_ms`),
    invocation_id: expectString(rec['invocation_id'], `${field}.invocation_id`),
    payload,
  };
  const sessionId = optStr(rec, 'session_id', field); if (sessionId !== undefined) event.session_id = sessionId;
  const runId = optStr(rec, 'run_id', field); if (runId !== undefined) event.run_id = runId;
  const turnId = optStr(rec, 'turn_id', field); if (turnId !== undefined) event.turn_id = turnId;
  const cardId = optStr(rec, 'card_id', field); if (cardId !== undefined) event.card_id = cardId;
  const nodeId = optStr(rec, 'node_id', field); if (nodeId !== undefined) event.node_id = nodeId;
  const topId = optStr(rec, 'top_session_id', field); if (topId !== undefined) event.top_session_id = topId;
  if (rawPath !== undefined) event.session_path = rawPath === null ? null : expectStringArray(rawPath, `${field}.session_path`);
  return event;
}

export function parseDurableEventFrame(value: unknown, field: string = 'StoredEvent'): DurableEventFrame {
  const rec = expectRecord(value, field);
  const seq = expectNumber(rec['seq'], `${field}.seq`);
  if (!Number.isInteger(seq) || seq < 1) throw new Error(`Expected positive integer for ${field}.seq`);
  const payload = expectRecord(rec['payload'], `${field}.payload`);
  const stream = expectString(payload['stream'], `${field}.payload.stream`);
  if (stream !== 'run' && stream !== 'session') throw new Error(`Invalid ${field}.payload.stream: ${stream}`);
  const event = expectRecord(payload['event'], `${field}.payload.event`);
  const eventType = stream === 'session'
    ? expectString(event['type'], `${field}.payload.event.type`)
    : (typeof event['type'] === 'string' ? event['type'] : (Object.keys(event)[0] ?? 'run'));
  const rawPath = rec['session_path'];
  return {
    seq, ts_utc_ms: expectNumber(rec['ts_utc_ms'], `${field}.ts_utc_ms`),
    session_id: expectNullableString(rec['session_id'], `${field}.session_id`),
    run_id: expectNullableString(rec['run_id'], `${field}.run_id`),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    card_id: expectNullableString(rec['card_id'], `${field}.card_id`),
    node_id: expectNullableString(rec['node_id'], `${field}.node_id`),
    invocation_id: expectNullableString(rec['invocation_id'], `${field}.invocation_id`),
    top_session_id: expectNullableString(rec['top_session_id'], `${field}.top_session_id`),
    session_path: rawPath === undefined || rawPath === null ? null : expectStringArray(rawPath, `${field}.session_path`),
    stream, eventType, event,
  };
}

/** The `/ws/global` frame sent after plan readings or a limit hit were saved (`plans_changed` is always true). */
export function parsePlansChangedFrame(rec: Readonly<Record<string, unknown>>): PlansChangedFrame {
  if (!expectBoolean(rec['plans_changed'], 'PlansChangedFrame.plans_changed')) {
    throw new Error('Invalid PlansChangedFrame.plans_changed: false');
  }
  return {
    seq: expectNumber(rec['seq'], 'PlansChangedFrame.seq'),
    ts_utc_ms: expectNumber(rec['ts_utc_ms'], 'PlansChangedFrame.ts_utc_ms'),
    plans_changed: true,
  };
}

/** `null`: an ephemeral frame of a type this client does not know, to be dropped. */
export function parseEventStreamFrame(value: unknown): ParsedEventStreamFrame | null {
  const rec = expectRecord(value, 'EventStreamFrame');
  // Told by its field before the `seq` test: its `seq` is 0 as on a live delta's.
  if ('attention' in rec) return { kind: 'attention', frame: parseAttentionChangedFrame(rec) };
  if ('plans_changed' in rec) return { kind: 'plans', frame: parsePlansChangedFrame(rec) };
  if (expectNumber(rec['seq'], 'EventStreamFrame.seq') !== 0) return { kind: 'durable', frame: parseDurableEventFrame(rec) };
  const event = parseEphemeralEvent(rec);
  return event === null ? null : { kind: 'ephemeral', event };
}

interface SharedSocket {
  readonly getLastSeq: () => number;
  readonly listenerCount: () => number;
  readonly addListener: (listener: EventStreamListener) => () => void;
  readonly start: () => void;
  readonly addFollow: (id: string) => void;
  readonly removeFollow: (id: string) => void;
  readonly dispose: () => void;
}

const MAX_COALESCED_TOOL_CALLS = 200;

type FrameHandle =
  | { readonly kind: 'raf'; readonly id: number }
  | { readonly kind: 'timeout'; readonly id: ReturnType<typeof setTimeout> };

function scheduleStreamFrame(cb: () => void): FrameHandle {
  if (typeof requestAnimationFrame === 'function') {
    return { kind: 'raf', id: requestAnimationFrame(cb) };
  }
  return { kind: 'timeout', id: setTimeout(cb, 16) };
}

function cancelStreamFrame(handle: FrameHandle): void {
  if (handle.kind === 'raf' && typeof cancelAnimationFrame === 'function') {
    cancelAnimationFrame(handle.id);
    return;
  }
  if (handle.kind === 'timeout') {
    clearTimeout(handle.id);
  }
}

function mergeCoalescedToolCalls(
  kept: readonly LiveToolCall[],
  incoming: readonly LiveToolCall[],
): LiveToolCall[] {
  if (incoming.length === 0) return [...kept];
  const first = incoming[0];
  const last = kept[kept.length - 1];
  let monotonic = first !== undefined && (last === undefined || first.seq > last.seq);
  if (monotonic) {
    for (let i = 1; i < incoming.length; i += 1) {
      const prev = incoming[i - 1];
      const curr = incoming[i];
      if (prev === undefined || curr === undefined || curr.seq <= prev.seq) {
        monotonic = false;
        break;
      }
    }
  }
  if (monotonic) {
    if (incoming.length >= MAX_COALESCED_TOOL_CALLS) {
      return incoming.slice(incoming.length - MAX_COALESCED_TOOL_CALLS);
    }
    const total = kept.length + incoming.length;
    return total <= MAX_COALESCED_TOOL_CALLS
      ? [...kept, ...incoming]
      : [...kept.slice(total - MAX_COALESCED_TOOL_CALLS), ...incoming];
  }
  const bySeq = new Map<number, LiveToolCall>(kept.map((c) => [c.seq, c]));
  for (const c of incoming) bySeq.set(c.seq, c);
  const merged = [...bySeq.values()].sort((a, b) => a.seq - b.seq);
  return merged.length > MAX_COALESCED_TOOL_CALLS
    ? merged.slice(merged.length - MAX_COALESCED_TOOL_CALLS)
    : merged;
}

function bindEventSocketListeners(
  socket: EventWebSocketLike,
  entries: ReadonlyArray<readonly [string, (event: unknown) => void]>,
): () => void {
  const controller = new AbortController();
  const listenerOptions = { signal: controller.signal };
  for (const [type, handler] of entries) {
    socket.addEventListener(type, handler, listenerOptions);
  }
  let detached = false;
  return (): void => {
    if (detached) return;
    detached = true;
    controller.abort();
    if (typeof socket.removeEventListener === 'function') {
      for (const [type, handler] of entries) {
        socket.removeEventListener(type, handler);
      }
    }
  };
}

export function createEventStreamClient(options: CreateEventStreamClientOptions): EventStreamClient {
  const wsBase = toWebSocketBaseUrl(normalizeBaseUrl(options.baseUrl));
  const factory = options.webSocketFactory ?? ((url: string): EventWebSocketLike => new WebSocket(url));
  const baseDelayMs = options.reconnectBaseDelayMs ?? 200;
  const maxDelayMs = options.reconnectMaxDelayMs ?? 5_000;
  const laggedDelayMs = options.laggedReconnectDelayMs ?? 100;
  const maxAttempts = options.maxReconnectAttempts ?? 12;
  const coalesceEphemerals = options.coalesceEphemerals === true;

  const createSharedSocket = (
    basePath: string,
    stopOnNormalClose: boolean,
    isGlobal: boolean,
    onEmpty: () => void,
  ): SharedSocket => {
    const listeners = new Set<EventStreamListener>();
    const follows = new Map<string, number>();
    const lastSeqBySession = new Map<string, number>();
    let socket: EventWebSocketLike | null = null;
    let detachSocketListeners: (() => void) | null = null;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let state: WebSocketConnectionState = 'connecting';
    let lastSeq = 0, attempts = 0, started = false, disposed = false, tailNextOpen = false;
    // The current socket said its replay is over; a listener that joins later is told at once.
    let replayDone: EphemeralEvent | null = null;

    type PendingEphemeralEntry =
      | { readonly kind: 'text_delta'; event: EphemeralEvent; readonly chunks: string[] }
      | { readonly kind: 'reasoning_delta'; event: EphemeralEvent; readonly chunks: string[] }
      | { readonly kind: 'progress'; event: EphemeralEvent };
    const pendingEphemerals = new Map<string, PendingEphemeralEntry>();
    let ephemeralFlushHandle: FrameHandle | null = null;

    const cancelPendingEphemerals = (): void => {
      if (ephemeralFlushHandle !== null) {
        cancelStreamFrame(ephemeralFlushHandle);
        ephemeralFlushHandle = null;
      }
      pendingEphemerals.clear();
    };

    const deliverEphemeral = (event: EphemeralEvent): void => {
      for (const l of [...listeners]) l.onEphemeral?.(event);
    };

    const flushPendingEphemerals = (): void => {
      if (ephemeralFlushHandle !== null) {
        cancelStreamFrame(ephemeralFlushHandle);
        ephemeralFlushHandle = null;
      }
      if (pendingEphemerals.size === 0) return;
      const queued = [...pendingEphemerals.values()];
      pendingEphemerals.clear();
      for (const entry of queued) {
        if (disposed) return;
        if (entry.kind === 'progress') {
          deliverEphemeral(entry.event);
        } else {
          const text = entry.chunks.length === 1 ? (entry.chunks[0] ?? '') : entry.chunks.join('');
          deliverEphemeral({
            ...entry.event,
            payload: entry.kind === 'text_delta'
              ? { type: 'text_delta', text }
              : { type: 'reasoning_delta', text },
          });
        }
      }
    };

    const enqueueCoalescedEphemeral = (event: EphemeralEvent): boolean => {
      if (!coalesceEphemerals) return false;
      const { payload } = event;
      if (payload.type === 'text_delta' || payload.type === 'reasoning_delta') {
        const key = `${payload.type}\0${event.invocation_id}`;
        const existing = pendingEphemerals.get(key);
        if (existing !== undefined && existing.kind === payload.type) {
          existing.event = event;
          existing.chunks.push(payload.text);
        } else {
          pendingEphemerals.set(key, { kind: payload.type, event, chunks: [payload.text] });
        }
      } else if (payload.type === 'progress') {
        const key = `progress\0${event.invocation_id}`;
        const existing = pendingEphemerals.get(key);
        if (existing !== undefined && existing.kind === 'progress' && existing.event.payload.type === 'progress') {
          const prevPayload = existing.event.payload;
          if (payload.elapsed_ms >= prevPayload.elapsed_ms) {
            existing.event = {
              ...event,
              payload: {
                ...payload,
                recent_tool_calls: mergeCoalescedToolCalls(
                  prevPayload.recent_tool_calls ?? [],
                  payload.recent_tool_calls ?? [],
                ),
              },
            };
          }
        } else {
          pendingEphemerals.set(key, { kind: 'progress', event });
        }
      } else {
        return false;
      }
      if (ephemeralFlushHandle === null) {
        ephemeralFlushHandle = scheduleStreamFrame((): void => {
          ephemeralFlushHandle = null;
          if (!disposed) flushPendingEphemerals();
        });
      }
      return true;
    };

    const reconnectCursor = (): number => {
      if (!isGlobal || lastSeqBySession.size === 0) return lastSeq;
      let minSeq = Infinity;
      for (const seq of lastSeqBySession.values()) {
        if (seq < minSeq) minSeq = seq;
      }
      return Number.isFinite(minSeq) ? minSeq : lastSeq;
    };

    const setState = (next: WebSocketConnectionState): void => {
      state = next;
      for (const l of [...listeners]) l.onStateChange?.(next);
    };
    const schedule = (delayMs: number, cause: 'lost' | 'lagged' = 'lost'): void => {
      if (disposed || timer !== null) return;
      timer = setTimeout((): void => { timer = null; open(); }, delayMs);
      for (const l of [...listeners]) l.onRetryScheduled?.(delayMs, cause);
    };
    const open = (): void => {
      if (disposed) return;
      detachSocketListeners?.();
      detachSocketListeners = null;
      setState('connecting');
      replayDone = null;
      const since = reconnectCursor();
      const replays = !tailNextOpen && since > 0;
      const cursor = tailNextOpen ? 'tail=true' : (replays ? `since_seq=${String(since)}` : '');
      // The global stream always asks for the attention frames; they carry no cursor.
      const query = [isGlobal ? 'attention=1' : '', cursor].filter((part) => part !== '').join('&');
      const current = factory(query === '' ? basePath : `${basePath}?${query}`);
      socket = current;
      const onOpen = (): void => {
        if (disposed || socket !== current) return;
        attempts = 0;
        tailNextOpen = false;
        for (const l of [...listeners]) l.onOpened?.(replays);
        setState('connected');
        for (const [id, count] of follows) {
          if (count > 0 && current.readyState === WS_OPEN) current.send(serializeWsClientCommand({ follow: id } satisfies WsClientCommand));
        }
      };
      const onMessage = (event: unknown): void => {
        if (disposed || socket !== current || !isRecord(event) || typeof event['data'] !== 'string') return;
        try {
          const frame = parseEventStreamFrame(JSON.parse(event['data']));
          if (frame === null) return;
          if (frame.kind === 'ephemeral') {
            if (enqueueCoalescedEphemeral(frame.event)) return;
            flushPendingEphemerals();
            if (frame.event.payload.type === 'replay_done') replayDone = frame.event;
            deliverEphemeral(frame.event);
            return;
          }
          flushPendingEphemerals();
          if (frame.kind === 'attention') { for (const l of [...listeners]) l.onAttention?.(frame.frame); return; }
          if (frame.kind === 'plans') { for (const l of [...listeners]) l.onPlansChanged?.(); return; }
          if (isGlobal) {
            const scopeKey = frame.frame.session_id ?? '';
            const prev = lastSeqBySession.get(scopeKey) ?? 0;
            if (frame.frame.seq <= prev) return;
            lastSeqBySession.set(scopeKey, frame.frame.seq);
          } else if (frame.frame.seq <= lastSeq) {
            return;
          }
          lastSeq = frame.frame.seq;
          for (const l of [...listeners]) l.onEvent?.(frame.frame);
        } catch (err: unknown) {
          flushPendingEphemerals();
          setState('error');
          const error = err instanceof Error ? err : new Error('Failed to parse WebSocket frame');
          for (const l of [...listeners]) l.onError?.(error);
        }
      };
      const onError = (): void => {
        if (disposed || socket !== current) return;
        flushPendingEphemerals();
        setState('error');
        const error = new Error('WebSocket connection error');
        for (const l of [...listeners]) l.onError?.(error);
      };
      const onClose = (event: unknown): void => {
        if (socket !== current) return;
        socket = null;
        detachSocketListeners?.();
        detachSocketListeners = null;
        if (disposed) {
          cancelPendingEphemerals();
          setState('disconnected');
          return;
        }
        flushPendingEphemerals();
        const code = isRecord(event) && typeof event['code'] === 'number' && Number.isFinite(event['code']) ? event['code'] : null;
        if (stopOnNormalClose && code === WS_NORMAL_CLOSE) { setState('disconnected'); return; }
        if (code === WS_CLOSE_CODE_LAGGED) {
          const laggedSeq = lastSeq;
          attempts = 0;
          lastSeq = 0;
          lastSeqBySession.clear();
          tailNextOpen = true;
          setState('disconnected');
          for (const l of [...listeners]) l.onLagged?.(laggedSeq);
          schedule(laggedDelayMs, 'lagged');
          return;
        }
        // Past its attempts the socket says it cannot reach the daemon and keeps trying at its longest delay.
        if (attempts >= maxAttempts) { setState('error'); schedule(maxDelayMs); return; }
        const delay = Math.min(baseDelayMs * 2 ** attempts, maxDelayMs);
        attempts += 1;
        setState('disconnected');
        schedule(delay);
      };
      detachSocketListeners = bindEventSocketListeners(current, [
        ['open', onOpen],
        ['message', onMessage],
        ['error', onError],
        ['close', onClose],
      ]);
    };
    const dispose = (): void => {
      if (disposed) return;
      disposed = true;
      cancelPendingEphemerals();
      if (timer !== null) { clearTimeout(timer); timer = null; }
      detachSocketListeners?.();
      detachSocketListeners = null;
      const active = socket;
      socket = null;
      if (active !== null && (active.readyState === WS_CONNECTING || active.readyState === WS_OPEN)) active.close(WS_NORMAL_CLOSE);
      setState('disconnected');
      follows.clear();
      listeners.clear();
      onEmpty();
    };
    return {
      getLastSeq: (): number => lastSeq,
      listenerCount: (): number => listeners.size,
      addListener(listener: EventStreamListener): () => void {
        const active = started;
        listeners.add(listener);
        if (active) listener.onStateChange?.(state);
        if (active && state === 'connected' && replayDone !== null) listener.onEphemeral?.(replayDone);
        let removed = false;
        return (): void => {
          if (removed) return;
          removed = true;
          listeners.delete(listener);
          if (listeners.size === 0 && !disposed) dispose();
        };
      },
      start(): void { if (!started && !disposed) { started = true; open(); } },
      addFollow(id: string): void {
        if (disposed) return;
        const prev = follows.get(id) ?? 0;
        follows.set(id, prev + 1);
        if (prev === 0 && socket?.readyState === WS_OPEN) socket.send(serializeWsClientCommand({ follow: id } satisfies WsClientCommand));
      },
      removeFollow(id: string): void {
        if (disposed) return;
        const prev = follows.get(id);
        if (prev === undefined) return;
        if (prev <= 1) {
          follows.delete(id);
          if (socket?.readyState === WS_OPEN) socket.send(serializeWsClientCommand({ unfollow: id } satisfies WsClientCommand));
        } else follows.set(id, prev - 1);
      },
      dispose,
    };
  };

  const sessions = new Map<SessionId, { readonly socket: SharedSocket; readonly directFollows: Set<string> }>();
  const pendingFollows = new Map<SessionId, Set<string>>();
  const invocations = new Map<string, SharedSocket>();
  let globalSocket: SharedSocket | null = null;

  return {
    openSessionStream(sessionId: SessionId, listener: EventStreamListener): SessionStreamHandle {
      let entry = sessions.get(sessionId);
      const isNew = entry === undefined;
      if (entry === undefined) {
        const directFollows = new Set<string>();
        const socket = createSharedSocket(`${wsBase}/ws/sessions/${encodeURIComponent(sessionId)}`, false, false, (): void => { sessions.delete(sessionId); });
        for (const id of pendingFollows.get(sessionId) ?? []) { directFollows.add(id); socket.addFollow(id); }
        pendingFollows.delete(sessionId);
        entry = { socket, directFollows };
        sessions.set(sessionId, entry);
      }
      const active = entry;
      const removeListener = active.socket.addListener(listener);
      if (isNew) active.socket.start();
      const localFollows = new Set<string>();
      let closed = false;
      return {
        sessionId,
        follow(id: string): void { if (!closed && !localFollows.has(id)) { localFollows.add(id); active.socket.addFollow(id); } },
        unfollow(id: string): void { if (!closed && localFollows.delete(id)) active.socket.removeFollow(id); },
        getLastSeq: (): number => active.socket.getLastSeq(),
        close(): void {
          if (closed) return;
          closed = true;
          if (active.socket.listenerCount() > 1) for (const id of localFollows) active.socket.removeFollow(id);
          localFollows.clear();
          removeListener();
        },
      };
    },

    follow(sessionId: SessionId, invocationId: string): void {
      const entry = sessions.get(sessionId);
      if (entry !== undefined) {
        if (!entry.directFollows.has(invocationId)) { entry.directFollows.add(invocationId); entry.socket.addFollow(invocationId); }
        return;
      }
      const pending = pendingFollows.get(sessionId) ?? new Set<string>();
      pending.add(invocationId);
      pendingFollows.set(sessionId, pending);
    },

    unfollow(sessionId: SessionId, invocationId: string): void {
      const pending = pendingFollows.get(sessionId);
      if (pending !== undefined) { pending.delete(invocationId); if (pending.size === 0) pendingFollows.delete(sessionId); }
      const entry = sessions.get(sessionId);
      if (entry !== undefined && entry.directFollows.delete(invocationId)) entry.socket.removeFollow(invocationId);
    },

    subscribeGlobal(listener: EventStreamListener): () => void {
      const isNew = globalSocket === null;
      globalSocket ??= createSharedSocket(`${wsBase}/ws/global`, false, true, (): void => { globalSocket = null; });
      const remove = globalSocket.addListener(listener);
      if (isNew) globalSocket.start();
      return remove;
    },

    subscribeInvocation(invocationId: string, listener: EventStreamListener): () => void {
      let socket = invocations.get(invocationId);
      const isNew = socket === undefined;
      if (socket === undefined) {
        socket = createSharedSocket(`${wsBase}/ws/invocations/${encodeURIComponent(invocationId)}`, true, false, (): void => { invocations.delete(invocationId); });
        invocations.set(invocationId, socket);
      }
      const remove = socket.addListener(listener);
      if (isNew) socket.start();
      return remove;
    },

    getSessionLastSeq: (sessionId: SessionId): number => sessions.get(sessionId)?.socket.getLastSeq() ?? 0,
    getGlobalLastSeq: (): number => globalSocket?.getLastSeq() ?? 0,

    closeAll(): void {
      for (const entry of [...sessions.values()]) entry.socket.dispose();
      sessions.clear();
      pendingFollows.clear();
      for (const socket of [...invocations.values()]) socket.dispose();
      invocations.clear();
      globalSocket?.dispose();
      globalSocket = null;
    },
  };
}
