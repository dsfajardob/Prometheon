import type {
  AdapterErrorClass,
  CardId,
  InvocationProgressEvent,
  LiveLimitKind,
  LiveToolCall,
  LiveWorkerState,
  TelemetryReportingState,
  TokenUsage,
} from '@prometheon/contracts';

/** Live follows open at once. Watched running invocations past this many are only counted. */
export const MAX_LIVE_FOLLOWS: number = 12;
/** Tool calls kept per invocation, the newest by `seq`. The count to show stays `toolCallsTotal`. */
export const MAX_LIVE_TOOL_CALLS: number = 200;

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
 * over. Finished invocations need no follow and are not counted. Among the running ones the
 * earliest watched win (lowest `order`): a followed run keeps its follow until it ends or leaves
 * the screen, so a run that comes on screen later never takes it away, and when a place frees up
 * the longest-waiting run takes it.
 */
export function chooseLiveFollows(
  watches: readonly LiveWatchOrder[],
  cap: number = MAX_LIVE_FOLLOWS,
): { readonly followed: readonly string[]; readonly overflow: number } {
  const running = watches.filter((watch) => !watch.ended).sort((a, b) => a.order - b.order);
  return {
    followed: running.slice(0, cap).map((watch) => watch.invocationId),
    overflow: Math.max(0, running.length - cap),
  };
}
