import type {
  AdapterErrorClass,
  AgentId,
  CardId,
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
  }];
}

/**
 * The running list checked against the session's invocation list. The daemon writes the record of
 * an invocation when it ends, so one that has a record ended (in a gap of the stream, say) and
 * goes; the others stay as the events left them.
 */
export function dropEndedInvocations(
  running: readonly RunningInvocation[],
  records: readonly { readonly id: string }[],
): readonly RunningInvocation[] {
  const ended = new Set(records.map((record) => record.id));
  const rest = running.filter((r) => !ended.has(r.invocationId));
  return rest.length === running.length ? running : rest;
}

/** What a view asks for: one agent in one turn (a turn row), one card, or one graph node by any of its names within its turn. */
export type RunningInvocationMatch =
  | { readonly turnId: TurnId; readonly agentId: AgentId | null | undefined }
  | { readonly cardId: CardId }
  | { readonly turnId: TurnId; readonly refs: ReadonlySet<string> };

/** The newest running invocation that matches; `null`: none runs. */
export function runningInvocationOf(running: readonly RunningInvocation[], match: RunningInvocationMatch): string | null {
  const found = running.findLast((r) => {
    if ('cardId' in match) return r.cardId === match.cardId;
    if ('refs' in match) {
      return (r.turnId === null || r.turnId === match.turnId)
        && ((r.nodeId !== null && match.refs.has(r.nodeId)) || (r.agentId !== null && match.refs.has(r.agentId)));
    }
    return match.agentId != null && r.turnId === match.turnId && r.agentId === match.agentId;
  });
  return found?.invocationId ?? null;
}

/** How an invocation ended, read from its `invocation_finished` event. */
export interface LiveInvocationEnd {
  readonly succeeded: boolean;
  /** `null`: the event gave no duration. */
  readonly durationMs: number | null;
  readonly errorClass: AdapterErrorClass | null;
}

/** What a screen shows of one running (or just finished) invocation, folded from its progress frames. */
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
  readonly modelTurns: number | null;
  /** How far the tightest limit is used; `null`: no ring. */
  readonly limitRatio: number | null;
  readonly limitKind: LiveLimitKind | null;
  readonly activeCardId: CardId | null;
  /** Calls seen so far, oldest first, one per `seq`, the last `MAX_LIVE_TOOL_CALLS` of them. */
  readonly toolCalls: readonly LiveToolCall[];
  /** The count of calls: `tool_calls_total`, never the length of `toolCalls`. `null`: not reported. */
  readonly toolCallsTotal: number | null;
  /** Set by `invocation_finished`: the picture is at rest and takes no more frames. */
  readonly end: LiveInvocationEnd | null;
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
export function liveTokensShown(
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

/** Mirror of `TelemetryReportingState::at_end` in the Rust contract. Never `not_reported_until_end`. */
export function liveTelemetryAtEnd(cut: boolean, anyUsage: boolean): TelemetryReportingState {
  if (!anyUsage) return 'unreported';
  return cut ? 'incomplete' : 'reported';
}

// The ends that cut the counts short, as the daemon marks `incomplete_metrics` (`invocation_runner.rs`, `cut`).
const CUT_BY_ERROR_CLASS: Readonly<Record<AdapterErrorClass, boolean>> = {
  timeout: true, cancelled: true, stuck: true, rate_limit: false, model_not_found: false, local_server_unreachable: false,
  tool_server_unreachable: false, invalid_output: false, provider_not_supported: false, internal_error: false,
};

/** Whether an end cuts the counts short. */
export function isCutEnd(errorClass: AdapterErrorClass | null): boolean {
  return errorClass !== null && CUT_BY_ERROR_CLASS[errorClass];
}

/** Reads the body of an `invocation_finished` event, which reaches the socket untyped. */
export function readLiveInvocationEnd(event: Readonly<Record<string, unknown>>): LiveInvocationEnd {
  const duration = event['duration_ms'], errorClass = event['error_class'];
  return {
    succeeded: event['succeeded'] === true,
    durationMs: typeof duration === 'number' && Number.isFinite(duration) ? duration : null,
    errorClass: Object.keys(CUT_BY_ERROR_CLASS).find((c): c is AdapterErrorClass => c === errorClass) ?? null,
  };
}

/** The worker's state in the user's words. */
export function liveStateLabel(state: LiveWorkerState): string {
  switch (state.kind) {
    case 'starting': return 'Starting';
    case 'thinking': return 'Thinking';
    case 'writing': return 'Writing';
    case 'tool_call': return `Using ${state.tool_name}`;
    case 'waiting_answer': return 'Waiting for an answer';
    case 'waiting_plan': return 'Waiting for the plan';
    case 'checking_output': return 'Checking the output';
    case 'stuck': return 'Stuck';
    default: return state satisfies never;
  }
}

/** The list so far extended and updated by a frame's window: one call per `seq`, a later frame wins, oldest first. */
export function mergeLiveToolCalls(
  kept: readonly LiveToolCall[],
  window: readonly LiveToolCall[],
): readonly LiveToolCall[] {
  if (window.length === 0) return kept;
  const bySeq = new Map<number, LiveToolCall>(kept.map((call) => [call.seq, call]));
  for (const call of window) bySeq.set(call.seq, call);
  const merged = [...bySeq.values()].sort((a, b) => a.seq - b.seq);
  return merged.length > MAX_LIVE_TOOL_CALLS ? merged.slice(merged.length - MAX_LIVE_TOOL_CALLS) : merged;
}

/**
 * Folds one progress frame into the picture. Each frame is the whole picture except the tool
 * calls, whose window is merged. A frame older than the picture (lower `elapsed_ms`, as a late
 * catch-up can be) or one after the end changes nothing and returns `prev` itself.
 */
export function applyProgressFrame(
  prev: LiveInvocationView | undefined,
  invocationId: string,
  frame: InvocationProgressEvent,
  receivedAtMs: number,
): LiveInvocationView {
  if (prev !== undefined && (prev.end !== null || frame.elapsed_ms < prev.elapsedMs)) return prev;
  const telemetry = frame.telemetry ?? null;
  return {
    invocationId,
    state: frame.state ?? null,
    telemetry,
    tokens: liveTokensShown(telemetry, frame.reported_tokens),
    lastAction: frame.last_action ?? null,
    elapsedMs: frame.elapsed_ms,
    receivedAtMs,
    modelTurns: frame.model_turns ?? null,
    limitRatio: frame.tightest_limit_ratio ?? null,
    limitKind: frame.tightest_limit ?? null,
    activeCardId: frame.active_card_id ?? null,
    toolCalls: mergeLiveToolCalls(prev?.toolCalls ?? [], frame.recent_tool_calls ?? []),
    toolCallsTotal: frame.tool_calls_total ?? null,
    end: null,
  };
}

/**
 * Puts the picture at rest. The telemetry follows `liveTelemetryAtEnd`, with the frames' counts
 * as the usage seen. Totals a CLI gives only when it ends never reach the frames: a screen that
 * needs them reads the invocation record, whose `incomplete_metrics` and usage go through the same rule.
 */
export function endLiveInvocation(prev: LiveInvocationView, end: LiveInvocationEnd): LiveInvocationView {
  if (prev.end !== null) return prev;
  const telemetry = liveTelemetryAtEnd(isCutEnd(end.errorClass), prev.tokens !== null);
  return { ...prev, telemetry, tokens: liveTokensShown(telemetry, prev.tokens), end };
}

/** Time to show: counted on from the newest frame while running (one shared ticker passes `nowMs`), fixed at rest. */
export function liveElapsedMs(view: LiveInvocationView, nowMs: number): number {
  if (view.end !== null) return view.end.durationMs ?? view.elapsedMs;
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
