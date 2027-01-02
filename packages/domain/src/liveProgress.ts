import type {
  AgentId,
  CardId,
  InvocationKind,
  InvocationProgressEvent,
  LiveLimitKind,
  LiveToolCall,
  LiveWorkerState,
  NodeId,
  TelemetryReportingState,
  TokenUsage,
  TurnId,
} from '@prometheon/contracts';
import type { DurableEventFrame } from './eventStreamClient';

/** Live follows open at once. Watched running invocations past this many are only counted. */
export const MAX_LIVE_FOLLOWS: number = 12;
/** Tool calls kept per invocation, the newest by `seq`. The count to show stays `toolCallsTotal`. */
export const MAX_LIVE_TOOL_CALLS: number = 200;
/** Characters of answer and of reasoning kept per inspected invocation: the newest 64 K, as the drawer keeps 64 KB inline. */
export const LIVE_TEXT_KEEP_CHARS: number = 64 * 1024;

/** The answer and the reasoning streamed so far by an inspected invocation, the newest part of each. */
export interface LiveText {
  readonly text: string;
  readonly reasoning: string;
}

/** A streamed piece added to the text so far; past `LIVE_TEXT_KEEP_CHARS` only the newest part stays, its cut start marked `…`. */
export function appendLiveText(prev: string, piece: string): string {
  const next = prev + piece;
  return next.length > LIVE_TEXT_KEEP_CHARS ? `…${next.slice(next.length - LIVE_TEXT_KEEP_CHARS + 1)}` : next;
}

/** An invocation of a session that started and has not ended: what the live views show as running now. */
export interface RunningInvocation {
  readonly invocationId: string;
  readonly turnId: TurnId | null;
  readonly cardId: CardId | null;
  readonly agentId: AgentId | null;
  readonly nodeId: NodeId | null;
  /** `null`: not said (an older daemon); counted as work. */
  readonly kind: InvocationKind | null;
}

function textOf(event: Readonly<Record<string, unknown>>, key: string): string | null {
  const value = event[key];
  return typeof value === 'string' && value.length > 0 ? value : null;
}

/** `invocation_started` adds the invocation, `invocation_finished` takes it away; any other event changes nothing. */
export function applyRunningInvocationEvent(
  running: readonly RunningInvocation[],
  frame: DurableEventFrame,
): readonly RunningInvocation[] {
  const started = frame.eventType === 'invocation_started';
  if (frame.stream !== 'session' || (!started && frame.eventType !== 'invocation_finished')) return running;
  const invocationId = textOf(frame.event, 'invocation_id') ?? frame.invocation_id;
  if (invocationId === null) return running;
  const rest = running.filter((r) => r.invocationId !== invocationId);
  if (!started) return rest.length === running.length ? running : rest;
  return [...rest, {
    invocationId,
    turnId: textOf(frame.event, 'turn_id') ?? frame.turn_id,
    cardId: textOf(frame.event, 'card_id') ?? frame.card_id,
    agentId: textOf(frame.event, 'agent_id'),
    nodeId: textOf(frame.event, 'node_id') ?? frame.node_id,
    kind: kindOf(frame.event['kind']),
  }];
}

function kindOf(value: unknown): InvocationKind | null {
  return value === 'work' || value === 'consult' ? value : null;
}

const TURN_COPY = /^(.+)__turn(\d+)$/;

/**
 * The graph node a run's node stands for: a conversation's later turn runs on a copy named
 * `<node>__turn<t>` (t of 2 or more), which is its speaker's node; any other node is itself. The
 * engine's `session_engine::conversation::origin_of`.
 */
export function originNodeId(nodeId: string): string {
  const copy = TURN_COPY.exec(nodeId);
  const speaker = copy?.[1];
  return speaker !== undefined && Number(copy?.[2]) > 1 ? speaker : nodeId;
}

/** What a view asks for: one agent in one turn (a turn row), one card, or one graph node by any of its names within its turn. */
export type RunningInvocationMatch =
  | { readonly turnId: TurnId; readonly agentId: AgentId | null | undefined }
  | { readonly cardId: CardId }
  | { readonly turnId: TurnId; readonly refs: ReadonlySet<string> };

/** The running invocation that matches, a work run before a consult of the same agent and the newest among equals; `null`: none runs. */
export function runningInvocationOf(running: readonly RunningInvocation[], match: RunningInvocationMatch): string | null {
  const matches = (r: RunningInvocation): boolean => {
    if ('cardId' in match) return r.cardId === match.cardId;
    if ('refs' in match) {
      return (r.turnId === null || r.turnId === match.turnId)
        && ((r.nodeId !== null && match.refs.has(originNodeId(r.nodeId))) || (r.agentId !== null && match.refs.has(r.agentId)));
    }
    return match.agentId != null && r.turnId === match.turnId && r.agentId === match.agentId;
  };
  let found: RunningInvocation | undefined;
  for (const r of running) {
    if (matches(r) && (found === undefined || r.kind !== 'consult' || found.kind === 'consult')) found = r;
  }
  return found?.invocationId ?? null;
}

/** What a screen shows of one running invocation, folded from its progress frames. */
export interface LiveInvocationView {
  readonly invocationId: string;
  readonly state: LiveWorkerState | null;
  readonly telemetry: TelemetryReportingState | null;
  /** Tokens to print, or `null`: not reported, said in words and never printed as 0. */
  readonly tokens: TokenUsage | null;
  readonly lastAction: string | null;
  /** `elapsed_ms` of the newest frame, on the daemon's clock. */
  readonly elapsedMs: number;
  /** Local time (the caller's clock) at which that frame arrived; `liveElapsedMs` counts on from it. */
  readonly receivedAtMs: number;
  /**
   * Local time of the run's last sign of life: a frame sent at a change, a streamed piece of text
   * or thinking, a raw line, a new inside picture (`touchLiveView`); a late follow's copy of the
   * last frame says how long the run had been still (`quiet_ms`). How long a silence lasts.
   */
  readonly changedAtMs: number;
  /** How far the tightest limit is used; `null`: no ring. */
  readonly limitRatio: number | null;
  readonly limitKind: LiveLimitKind | null;
  readonly activeCardId: CardId | null;
  /** Calls seen so far, oldest first, one per `seq`, the last `MAX_LIVE_TOOL_CALLS` of them. */
  readonly toolCalls: readonly LiveToolCall[];
  /** The count of calls: `tool_calls_total`, never the length of `toolCalls`. `null`: not reported. */
  readonly toolCallsTotal: number | null;
}

/** A watched invocation, as the choice of follows sees it. */
export interface LiveWatchOrder {
  readonly invocationId: string;
  /** When it was first watched: a counter that only grows. */
  readonly order: number;
  readonly ended: boolean;
  /** Open in an inspector: what the user asked to see comes before any other watch. */
  readonly pinned: boolean;
}

/** The token count a screen may print. Only `reported` and `incomplete` carry a number, and only when one was given. */
function liveTokensShown(
  telemetry: TelemetryReportingState | null,
  tokens: TokenUsage | null | undefined,
): TokenUsage | null {
  if (telemetry === null || tokens === null || tokens === undefined) return null;
  switch (telemetry) {
    case 'reported':
    case 'incomplete':
      return tokens;
    case 'not_reported_until_end':
    case 'unreported':
      return null;
    default:
      return telemetry satisfies never;
  }
}

/** The list so far extended and updated by a frame's window: one call per `seq`, a later frame wins, oldest first. */
export function mergeLiveToolCalls(
  kept: readonly LiveToolCall[],
  window: readonly LiveToolCall[],
): readonly LiveToolCall[] {
  if (window.length === 0) return kept;
  const firstIncoming = window[0];
  const lastKept = kept[kept.length - 1];
  let strictlyMonotonic =
    firstIncoming !== undefined && (lastKept === undefined || firstIncoming.seq > lastKept.seq);
  if (strictlyMonotonic) {
    for (let i = 1; i < window.length; i += 1) {
      const prev = window[i - 1];
      const curr = window[i];
      if (prev === undefined || curr === undefined || curr.seq <= prev.seq) {
        strictlyMonotonic = false;
        break;
      }
    }
  }
  if (strictlyMonotonic) {
    if (window.length >= MAX_LIVE_TOOL_CALLS) {
      return window.slice(window.length - MAX_LIVE_TOOL_CALLS);
    }
    const total = kept.length + window.length;
    if (total <= MAX_LIVE_TOOL_CALLS) {
      return [...kept, ...window];
    }
    return [...kept.slice(total - MAX_LIVE_TOOL_CALLS), ...window];
  }
  const bySeq = new Map<number, LiveToolCall>(kept.map((call) => [call.seq, call]));
  for (const call of window) bySeq.set(call.seq, call);
  const merged = [...bySeq.values()].sort((a, b) => a.seq - b.seq);
  return merged.length > MAX_LIVE_TOOL_CALLS ? merged.slice(merged.length - MAX_LIVE_TOOL_CALLS) : merged;
}

/**
 * Folds one progress frame into the picture. Each frame is the whole picture except the tool
 * calls, whose window is merged. A frame older than the picture (lower `elapsed_ms`, as a late
 * catch-up can be) changes nothing and returns `prev` itself. A frame whose time is not ahead of
 * the time shown now (the same frame sent again to a late follow, say) keeps the time it counts on from,
 * while that time leads the frame by less than 5 s: a larger lead (the machine slept, its clock
 * stepped forward) is wrong, and the frame's time is taken.
 */
export function applyProgressFrame(
  prev: LiveInvocationView | undefined,
  invocationId: string,
  frame: InvocationProgressEvent,
  receivedAtMs: number,
): LiveInvocationView {
  if (prev !== undefined && frame.elapsed_ms < prev.elapsedMs) return prev;
  const lead = prev === undefined ? -1 : prev.elapsedMs + receivedAtMs - prev.receivedAtMs - frame.elapsed_ms;
  const behind = prev !== undefined && lead >= 0 && lead < 5_000;
  const telemetry = frame.telemetry ?? null;
  return {
    invocationId,
    state: frame.state ?? null,
    telemetry,
    tokens: liveTokensShown(telemetry, frame.reported_tokens),
    lastAction: frame.last_action ?? null,
    elapsedMs: behind ? prev.elapsedMs : frame.elapsed_ms,
    receivedAtMs: behind ? prev.receivedAtMs : receivedAtMs,
    // A late follow's copy says how long the run has been still: it replaces what was held, which
    // a socket that dropped may have left stale.
    changedAtMs: receivedAtMs - Math.max(0, frame.quiet_ms ?? 0),
    limitRatio: frame.tightest_limit_ratio ?? null,
    limitKind: frame.tightest_limit ?? null,
    activeCardId: frame.active_card_id ?? null,
    toolCalls: mergeLiveToolCalls(prev?.toolCalls ?? [], frame.recent_tool_calls ?? []),
    toolCallsTotal: frame.tool_calls_total ?? null,
  };
}

/**
 * A sign of life of the run that changes no picture (text, thinking, a raw line, the inside):
 * the time of its last sign moves on, at most once a second. Returns `view` itself when nothing changes.
 */
export function touchLiveView(view: LiveInvocationView, atMs: number): LiveInvocationView {
  return atMs - view.changedAtMs < 1_000 ? view : { ...view, changedAtMs: atMs };
}

/** Time to show: counted on from the newest frame (one shared ticker passes `nowMs`). */
export function liveElapsedMs(view: LiveInvocationView, nowMs: number): number {
  return view.elapsedMs + Math.max(0, nowMs - view.receivedAtMs);
}

/**
 * Which watched invocations are followed live, at most `cap`, and how many running ones are left
 * over. Finished invocations need no follow and are not counted. A pinned run (open in an
 * inspector) comes first whatever its order: the user's choice beats the order of arrival. Among
 * the others the earliest watched win (lowest `order`): a followed run keeps its follow until it
 * ends, leaves the screen or a pin needs its place, so a run that comes on screen later never takes
 * it away, and when a place frees up the longest-waiting run takes it.
 */
export function chooseLiveFollows(
  watches: readonly LiveWatchOrder[],
  cap: number = MAX_LIVE_FOLLOWS,
): { readonly followed: readonly string[]; readonly overflow: number } {
  const running = watches
    .filter((watch) => !watch.ended)
    .sort((a, b) => Number(b.pinned) - Number(a.pinned) || a.order - b.order);
  return {
    followed: running.slice(0, cap).map((watch) => watch.invocationId),
    overflow: Math.max(0, running.length - cap),
  };
}
