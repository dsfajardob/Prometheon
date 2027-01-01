import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  ChosenBranch,
  GitIdentitySource,
  BreakpointActionRequest,
  BreakpointTarget,
  CardId,
  CreateSessionCardRequest,
  CreateSessionRequest,
  CreateSessionTurnInput,
  DeliverResponse,
  DeliveryId,
  DeliveryPolicy,
  EmergencyStopReport,
  FolderDeliveryStatus,
  MergeOutcome,
  GateConflictReason,
  GateDecision,
  GateDecisionRequest,
  HeldBreakpoint,
  OpenGate,
  ProjectId,
  RecoveryBannerSummary,
  ReviseSessionSpecRequest,
  ReviseSessionSpecResponse,
  Session,
  SessionCard,
  SessionEvent,
  SessionId,
  SessionPlanResponse,
  RouteTarget,
  SessionPreflightResponse,
  SessionStatus,
  SessionTurn,
  SpecCheckAttempt,
  StepId,
  SyncTurnCardsRequest,
  TurnId,
  TurnOutputRecord,
  TurnStatus,
  UpdateSessionCardRequest,
  UpdateSessionRequest,
  UpdateSessionStepRequest,
  UpdateSessionTurnRequest,
} from '@prometheon/contracts';
import {
  getUnmetCardDependencies,
  recomputeSessionStatus,
  synchronizeSessionTurnCards,
} from './kanbanRules';
import type { AttentionRow } from './attentionApiClient';
import { useAttentionStore } from './attentionStore';
import type { AttentionReader } from './attentionStore';
import type { ArtifactsApiClient } from './artifactsApiClient';
import type { DurableEventFrame, EventStreamClient } from './eventStreamClient';
import { GateConflictError } from './spec003ApiClient';
import type { CardMove, SessionControlAction, SessionQueueChange, Spec003ApiClient, SpecCheckAnswer } from './spec003ApiClient';
import { collectFieldErrorMessages } from './agentFormRules';
import { Spec002ApiError } from './spec002ApiClient';
import { isRecord } from './wireHelpers';
import { leaveGoneSession } from './navigationAddressSync';
import { isYoloOn, sessionYoloSwitches, withYoloFlips } from './sessionYolo';
import { isDisclaimerRequired, useDisclaimerStore } from './disclaimerApiClient';
import { parseBackToBacklogRefusal, parseTakeBackRefusal, refusalText } from './gitDeliveryApiClient';
import type { RefusalText, TakeBackApiClient } from './gitDeliveryApiClient';
import type { YoloFlip, YoloSwitchKind } from './sessionYolo';

interface SessionStoreData {
  readonly sessions: readonly Session[];
  /** `'\n'`-joined IDs of sessions with `status === 'Running'` (in list order); updated only when session list or running status changes. */
  readonly runningSessionsKey: string;
  readonly loading: boolean;
  readonly errorMessage: string | null;
  readonly client: Spec003ApiClient | null;
  readonly artifactsClient: ArtifactsApiClient | null;
  readonly eventStreamClient: EventStreamClient | null;
  /** The open gates of the daemon's attention items (`useAttentionStore`); null until first read. */
  readonly gates: readonly OpenGate[] | null;
  /** True when the last read of the open gates failed; `gates` still holds the last good list. */
  readonly gatesReadFailed: boolean;
  /** One calm line about a gate whose decision was refused because the gate moved on. */
  readonly gateNotice: GateNotice | null;
  /** The daemon's own sentence when the last gate decision was refused (including 409 conflicts). */
  readonly lastGateError: string | null;
  /** The conflict reason when the last gate decision answered 409; null otherwise. */
  readonly lastGateConflictReason: GateConflictReason | null;
  /** True when the last `controlSession` failed with HTTP 409 (excluding the disclaimer prompt). */
  readonly lastControlConflict: boolean;
  /** The sessions a restart stopped and that still wait; null until read from the daemon. */
  readonly recoveryBanner: RecoveryBannerSummary | null;
  /** What the last emergency stop ended; null once nothing waits and triggers are on again. */
  readonly emergencyStopReport: EmergencyStopReport | null;
  /** Switch flips per session not yet confirmed by the daemon, in click order. */
  readonly yoloFlips: Readonly<Record<SessionId, readonly YoloFlip[]>>;
  /** Why the last switch change of a session failed, in plain words. */
  readonly yoloErrors: Readonly<Record<SessionId, string>>;
  /** Nodes of each watched session waiting for a place to run, from its live events. */
  readonly queuedNodes: Readonly<Record<SessionId, readonly QueuedNode[]>>;
  /** Per watched session, the folders where Git now commits as someone else, and the source it uses. */
  readonly identityChanges: Readonly<Record<SessionId, Readonly<Record<string, GitIdentitySource>>>>;
  /** Nodes of each session paused at a breakpoint now. */
  readonly heldBreakpoints: Readonly<Record<SessionId, readonly HeldBreakpoint[]>>;
  /** One calm line about a decision that came too late: the hold no longer waits. */
  readonly breakpointNotice: string | null;
  /** The held breakpoint a view should open (a Needs you item, or the person's click). */
  readonly focusedBreakpointId: string | null;
  /** What the delivery status bar of each session it was read for shows. */
  readonly deliveries: Readonly<Record<SessionId, SessionDelivery>>;
  /** Takes deliveries back and puts their cards back on the Backlog; null without a daemon. */
  readonly takeBackClient: TakeBackApiClient | null;
  /** Each session's plan as the daemon last computed it; absent until read. */
  readonly plans: Readonly<Record<SessionId, SessionPlanResponse>>;
  /** The owners a card may get, by `ownerRoutesKey(session, folder)`, as the daemon last answered. */
  readonly ownerRoutes: Readonly<Record<string, readonly RouteTarget[]>>;
  /** Sessions whose cards may go only to their folder's owner routes (`owners_checked`), as the daemon last answered. */
  readonly ownersChecked: Readonly<Record<SessionId, boolean>>;
  /** The daemon's words when the last card add or edit had no owner route (422 no_owner_route). */
  readonly ownerRouteRefusal: string | null;
  /** Per watched session, the last move of each card its event stream reported. */
  readonly cardMoves: Readonly<Record<SessionId, Readonly<Record<CardId, CardMove>>>>;
  /**
   * The card whose diff is open, and whether as the full page. Kept here because the Board, which
   * opens it, reaches the session's workspace only through the view props of the contracts.
   */
  readonly cardDiff: OpenCardDiff | null;
  /** Per watched session, how many of its events changed its tree (`PIPELINE_EVENT_TYPES`): its pipeline is read again on each. */
  readonly treeEvents: Readonly<Record<SessionId, number>>;
  /** The card code of each session's board the person picked, on the Board or on a graph frame's card strip. */
  readonly boardCardFocus: Readonly<Record<SessionId, string | null>>;
}

export interface OpenCardDiff {
  readonly sessionId: SessionId;
  readonly cardId: CardId;
  readonly expanded: boolean;
  /** The file the reviewer opens at, when one was asked for. */
  readonly path?: string;
}

/**
 * Whether the daemon has a diff to show for the card: a merged diff was recorded, or (before
 * Done, where a merged branch shows no change) it has a branch. A card that never started
 * answers 404 (no branch) or 409 `no_session_branch`.
 */
export function cardHasDiff(card: SessionCard): boolean {
  const merged = (card.folder_commits ?? []).some((c) => c.merged_head_sha != null);
  return merged || (card.column !== 'Done' && card.branch_name != null);
}

/** Runs `run` before the next paint (or soon where there is no paint) and returns a cancel handle. */
function nextFrame(run: () => void): () => void {
  if (typeof requestAnimationFrame === 'function') {
    const id = requestAnimationFrame(run);
    return (): void => {
      if (typeof cancelAnimationFrame === 'function') cancelAnimationFrame(id);
    };
  }
  const id = setTimeout(run, 16);
  return (): void => {
    clearTimeout(id);
  };
}

/** The key of `ownerRoutes` for a card of the session in the folder (`null`: the daemon picks it). */
export function ownerRoutesKey(sessionId: SessionId, folderId: string | null): string {
  return `${sessionId}/${folderId ?? ''}`;
}

/** A refused card add or edit: the no-owner-route message goes by the form, anything else is the daemon's sentence. */
function cardRefusal(err: Spec002ApiError): Partial<SessionStoreData> {
  const refusal = err.fields.find((f) => f.code === 'no_owner_route')?.message;
  return refusal !== undefined ? { ownerRouteRefusal: refusal } : { errorMessage: refusalSentence(err) };
}

/** The daemon's own sentence for a refusal: its first field's message says more than a generic detail. */
function refusalSentence(err: unknown): string {
  const first = err instanceof Spec002ApiError ? err.fields[0]?.message : undefined;
  return first !== undefined && first.trim() !== '' ? first : extractErrorMessage(err);
}

/** The delivery status bar of one session: what the daemon reported, and how the last action went. */
export interface SessionDelivery {
  /** One status per writable Git folder; null until read. */
  readonly folders: readonly FolderDeliveryStatus[] | null;
  /** Why the last read or delivery action failed, in the daemon's words. */
  readonly error: string | null;
  /** What the last Deliver now, Try again or Bring target into session did; the canvas words it. */
  readonly notice: DeliveryNotice | null;
  readonly busy: boolean;
}

const NO_DELIVERY: SessionDelivery = { folders: null, error: null, notice: null, busy: false };
const NO_DAEMON = 'Delivery needs the Prometheon daemon.';

function patchDelivery(sessionId: SessionId, change: Partial<SessionDelivery>): void {
  useSessionStore.setState((state) => ({
    deliveries: { ...state.deliveries, [sessionId]: { ...(state.deliveries[sessionId] ?? NO_DELIVERY), ...change } },
  }));
}

/** Runs one delivery action, reads the status again, then keeps the action's line or its refusal. */
/** What one delivery action said, apart from any status read after it. */
export interface DeliveryActionResult {
  readonly notice: DeliveryNotice | null;
  /** The daemon's words. */
  readonly error: string | null;
}

async function runDeliveryAction(
  sessionId: SessionId,
  client: Spec003ApiClient | undefined,
  act: () => Promise<DeliveryNotice | null>,
): Promise<DeliveryActionResult> {
  patchDelivery(sessionId, { busy: true, notice: null, error: null });
  let result: Partial<SessionDelivery>;
  try {
    result = { notice: await act() };
  } catch (err: unknown) {
    result = { error: extractErrorMessage(err) };
  }
  if (client?.getDeliveryStatus !== undefined) await useSessionStore.getState().loadDeliveryStatus(sessionId, client);
  patchDelivery(sessionId, { ...result, busy: false });
  return { notice: result.error != null ? null : (result.notice ?? null), error: result.error ?? null };
}

/** Per session, the status read in flight and whether another must follow it (events came meanwhile). */
const deliveryReads = new Map<SessionId, { again: boolean; done: Promise<void> }>();
/** Monotonic ticket counter (never reset to 0) so stale responses across calls or resets never match. */
let nextReadTicket = 0;
/** The ticket of the newest `loadSessions` read: an older answer or error arriving later is dropped. */
let sessionListRead = 0;
/** The error the last `loadSessions` left, if it failed: it shows until a read of the list answers (the app-wide watch's too). */
let sessionListError: string | null = null;
/** Reads the list again soon, while the app-wide watch runs (a session only it kept, whose watch ended, goes then). */
let queueGlobalListRead: (() => void) | null = null;
/** The ticket of each session's newest plan read: an older answer arriving later is dropped. */
const planReads = new Map<SessionId, number>();
/** The ticket of each session's newest held-breakpoints read: an older answer arriving later is dropped. */
const heldBreakpointReads = new Map<SessionId, number>();
/** The ticket of each `(sessionId, folderId)` newest owner-routes read: an older answer arriving later is dropped. */
const ownerRouteReads = new Map<string, number>();
/** The ticket of each session's newest `ownersChecked` read: an older answer arriving later is dropped. */
const ownersCheckedReads = new Map<SessionId, number>();

/** The session events after which the delivery status is read again. */
const DELIVERY_EVENT_TYPES: ReadonlySet<string> = new Set([
  'delivery_started', 'delivery_finished', 'delivery_recorded', 'delivery_taken_back', 'target_brought_in', 'conflict_fix_card_added',
  'card_moved', 'card_merged', 'session_finished', 'session_reopened', 'branches_tidied', 'change_set_recorded',
]);

/** What a delivery action did, as codes and counts; a refusal's `reasons` are the daemon's own words. */
export type DeliveryNotice =
  | { readonly kind: 'none_deliverable' }
  | { readonly kind: 'delivered'; readonly delivered: number; readonly conflicts: number; readonly reasons: readonly string[] }
  | { readonly kind: 'target_merged'; readonly redelivering: boolean }
  | { readonly kind: 'target_conflict'; readonly files: number }
  | { readonly kind: 'target_had_nothing' };

/**
 * What a Deliver now did: how many folders went in, conflicted or were refused, and why. A refusal
 * with no delivery for a folder the status bar does not list (read-only, not Git) is left out.
 */
export function deliverNotice(resp: DeliverResponse, deliverable: ReadonlySet<string> | null): DeliveryNotice {
  // `null`: the status was never read, so no refusal can be known to be noise and every one is shown.
  const results = resp.results.filter((r) =>
    deliverable === null || r.outcome.outcome !== 'refused' || r.delivery_id != null || deliverable.has(r.folder_id));
  if (results.length === 0) return { kind: 'none_deliverable' };
  const outcomes = results.map((r) => r.outcome);
  const delivered = outcomes.filter((o) => o.outcome === 'delivered').length;
  const conflicts = outcomes.filter((o) => o.outcome === 'conflict').length;
  const reasons = outcomes.flatMap((o) => (o.outcome === 'refused' && o.reason.length > 0 ? [o.reason] : []));
  return { kind: 'delivered', delivered, conflicts, reasons };
}

/** What bringing the target into the session did; the driver delivers again by itself only after each card. */
export function mergeNotice(outcome: MergeOutcome, policy: DeliveryPolicy | undefined): DeliveryNotice {
  switch (outcome.outcome) {
    case 'merged': return { kind: 'target_merged', redelivering: policy === 'AfterEachCard' };
    case 'conflict': return { kind: 'target_conflict', files: outcome.files.length };
    case 'nothing_to_merge': return { kind: 'target_had_nothing' };
    default: return outcome satisfies never;
  }
}

/** A node waiting for a place to run; `position` 1 is next. */
export interface QueuedNode {
  readonly runId: string;
  readonly nodeId: string;
  readonly position: number;
}

/** The line after one change: a node moves to its new place or leaves; a run's end empties its part. */
export function applyQueueChange(line: readonly QueuedNode[], change: SessionQueueChange): readonly QueuedNode[] {
  const rest = line.filter((q) => q.runId !== change.runId || (change.nodeId !== null && q.nodeId !== change.nodeId));
  return change.nodeId !== null && change.position !== null
    ? [...rest, { runId: change.runId, nodeId: change.nodeId, position: change.position }]
    : rest;
}

/** The events a session logs when a child session of one of its flow steps starts or ends: its tree changed. */
export const CHILD_SESSION_EVENT_TYPES: ReadonlySet<SessionEvent['type']> = new Set<SessionEvent['type']>(['child_session_started', 'child_session_ended']);

/** The events after which a session's pipeline (`GET .../pipeline`) is read again: a child started, ended or handed over. */
export const PIPELINE_EVENT_TYPES: ReadonlySet<string> = new Set<string>([...CHILD_SESSION_EVENT_TYPES, 'handover_made']);

/** Session events after which no node of the session waits in line (asking for a pause drains the line). */
const QUEUE_CLEARING_EVENT_TYPES: ReadonlySet<string> = new Set(['session_pausing', 'session_paused', 'session_finished']);

/** The part of the daemon client the recovery strip and the Stop everything button need. */
export type RecoveryClient = Pick<
  Spec003ApiClient,
  'getRecoveryBanner' | 'resumeAllStopped' | 'dismissRecoveryBanner' | 'emergencyStop' | 'resumeTriggers'
>;

export type RecoveryAction = 'load' | 'resume-all' | 'dismiss' | 'resume-triggers' | 'emergency-stop';

export interface GateNotice {
  readonly gateId: string;
  readonly text: string;
}

/** What the daemon says on a turn when a person let its output go on without a passing check
 * (`WENT_ON_UNCHECKED` in `crates/flow-daemon/src/sessions_db.rs`). */
const WENT_ON_UNCHECKED = 'Went on without a passing check';
/** How the daemon's sentence for a check that could not run begins (`CHECK_NOT_RUN` in
 * `crates/flow-engine/src/session_engine/spec_check.rs`). */
const CHECK_NOT_RUN = 'The check could not run: ';
/** What the turn says after a person answered a held check (`RETRY_THE_CHECK` and the revise
 * line in `crates/flow-daemon/src/sessions_routes.rs`). */
const RETRY_THE_CHECK = 'Retry the check';
const REVISE_ASKED = 'Revise asked for: ';

/** The failed check a turn waits on for a person, or null when it waits on none. A failed check
 * the person let go on after it (in an earlier round, say) no longer waits, as the daemon's
 * Needs you reads it (`check_failed`). */
export function failedSpecCheck(turn: SessionTurn | undefined): SpecCheckAttempt | null {
  const last = turn?.spec_checks?.at(-1);
  if (turn?.status !== 'WaitingForYou' || last === undefined || last.passed) return null;
  const wentOn = turn.activity.some((a) => a.text === WENT_ON_UNCHECKED && a.timestamp_utc_ms >= last.checked_at_utc_ms);
  return wentOn ? null : last;
}

/** Whether a check that could not run holds the turn for a person: since its last check, the
 * last thing the turn said about its check is that it could not run (no answer came after). */
export function checkNotRun(turn: SessionTurn | undefined): boolean {
  if (turn?.status !== 'WaitingForYou') return false;
  const lastCheckAt = turn.spec_checks?.at(-1)?.checked_at_utc_ms ?? Number.NEGATIVE_INFINITY;
  const said = turn.activity
    .filter((a) => a.text.startsWith(CHECK_NOT_RUN) || a.text === WENT_ON_UNCHECKED || a.text === RETRY_THE_CHECK || a.text.startsWith(REVISE_ASKED))
    .at(-1);
  return said !== undefined && said.text.startsWith(CHECK_NOT_RUN) && said.timestamp_utc_ms >= lastCheckAt;
}

/** Whether the turn waits on a person's answer to its check: a failed check or one that could not run. */
export function specCheckWaits(turn: SessionTurn | undefined): boolean {
  return failedSpecCheck(turn) !== null || checkNotRun(turn);
}

export type AttentionResolutionDecision =
  | 'approve'
  | 'retry'
  | 'continue';

export interface SessionStoreState extends SessionStoreData {
  readonly setClient: (client: Spec003ApiClient | null) => void;
  readonly setArtifactsClient: (client: ArtifactsApiClient | null) => void;
  readonly setEventStreamClient: (streamClient: EventStreamClient | null) => void;
  readonly loadSessions: (
    client?: Spec003ApiClient,
    projectId?: ProjectId,
  ) => Promise<readonly Session[]>;
  readonly setSessions: (sessions: readonly Session[]) => void;
  readonly createSession: (
    req: CreateSessionRequest,
    client?: Spec003ApiClient,
  ) => Promise<Session>;
  /** Checks a flow launch; null when no daemon can answer. A refusal is kept as the error. */
  readonly preflightSession: (
    req: CreateSessionRequest,
    client?: Spec003ApiClient,
  ) => Promise<SessionPreflightResponse | null>;
  readonly updateSession: (
    sessionId: SessionId,
    req: UpdateSessionRequest,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  /**
   * Turns one YOLO switch of a session on or off. Changes are sent one at a time per session,
   * each built from the switches the daemon last confirmed plus every flip still pending.
   */
  readonly flipSessionYolo: (
    sessionId: SessionId,
    kind: YoloSwitchKind,
    on: boolean,
    client?: Spec003ApiClient,
  ) => Promise<void>;
  readonly deleteSession: (
    sessionId: SessionId,
    client?: Spec003ApiClient,
    deleteBranches?: readonly ChosenBranch[],
  ) => Promise<boolean>;
  readonly addTurn: (
    sessionId: SessionId,
    input: CreateSessionTurnInput,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  readonly updateTurn: (
    sessionId: SessionId,
    turnId: TurnId,
    req: UpdateSessionTurnRequest,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  /**
   * Changes a step of the session that has not started (the daemon checks it and rebuilds the
   * plan). Resolves to null once applied, else to the daemon's refusal in words.
   */
  readonly updateStep: (
    sessionId: SessionId,
    stepId: StepId,
    req: UpdateSessionStepRequest,
  ) => Promise<string | null>;
  readonly removeTurn: (
    sessionId: SessionId,
    turnId: TurnId,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  readonly executeOrAdvanceTurn: (
    sessionId: SessionId,
    turnId: TurnId,
    optionalOutput?: TurnOutputRecord | null,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  readonly addCard: (
    sessionId: SessionId,
    req: CreateSessionCardRequest,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  readonly updateCard: (
    sessionId: SessionId,
    cardId: CardId,
    req: UpdateSessionCardRequest,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  readonly removeCard: (
    sessionId: SessionId,
    cardId: CardId,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  /** Returns the card to the Backlog with the person's comment; answers the daemon's refusal in its own words, or null. */
  readonly returnCard: (sessionId: SessionId, cardId: CardId, comment: string | null, client?: Spec003ApiClient) => Promise<string | null>;
  /** Tries the merge of a card a failed merge left in Blocked again; answers the daemon's refusal, or null. */
  readonly retryCardMerge: (sessionId: SessionId, cardId: CardId, client?: Spec003ApiClient) => Promise<string | null>;
  readonly syncTurnCards: (
    sessionId: SessionId,
    turnId: TurnId,
    req: SyncTurnCardsRequest,
    client?: Spec003ApiClient,
  ) => Promise<Session | null>;
  readonly reviseSessionSpec: (sessionId: SessionId, req: ReviseSessionSpecRequest, client?: Spec003ApiClient) => Promise<ReviseSessionSpecResponse | null>;
  /** Starts a new attempt of the turn's failed work on the daemon, then reloads the session. */
  readonly retryTurn: (
    sessionId: SessionId,
    turnId: TurnId,
    client?: Spec003ApiClient,
  ) => Promise<boolean>;
  /** Answers a turn's failed spec check on the daemon and keeps the session it answers with. */
  readonly answerSpecCheck: (
    sessionId: SessionId,
    turnId: TurnId,
    answer: SpecCheckAnswer,
    client?: Spec003ApiClient,
  ) => Promise<boolean>;
  /** Pauses, stops now, resumes, cancels or finishes the session; without a daemon it changes here. */
  readonly controlSession: (
    sessionId: SessionId,
    action: SessionControlAction,
    client?: Spec003ApiClient,
  ) => Promise<boolean>;
  /**
   * Follows the session's event stream and reloads the session from the daemon on each of its
   * events. Watching the same session again shares the stream; call the returned function to stop.
   */
  readonly watchSession: (sessionId: SessionId) => () => void;
  /** Picks the card of `sessionId`'s board that the Board and the graph's card strips show; null picks none. */
  readonly focusBoardCard: (sessionId: SessionId, code: string | null) => void;
  /** Subscribes to `/ws/global` (shared across callers), patching status immediately and coalescing reloads. */
  readonly watchGlobalSessions: () => () => void;
  /** Follows an invocation's ephemeral stream on its session WebSocket (ref-counted); call disposer to unfollow. */
  readonly followInvocation: (sessionId: SessionId, invocationId: string) => () => void;
  /** Acts on the item it is given (one of `useAttentionStore`'s), as its kind and its open gate say. */
  readonly resolveAttentionItem: (
    item: AttentionRow,
    decision: AttentionResolutionDecision,
    client?: Spec003ApiClient,
  ) => Promise<void>;
  /** Reads the open gates from the daemon's attention list; false when they could not be read. */
  readonly loadGates: (client?: Spec003ApiClient) => Promise<boolean>;
  /**
   * Sends a decision (a selection goes to select-cards) against the gate's version. On a 409 the
   * gates are read again: a stale gate shows its newer version, a closed one leaves the view.
   */
  readonly decideGate: (
    gate: OpenGate,
    decision: GateDecision,
    client?: Spec003ApiClient,
    options?: { readonly confirmOpenComments?: boolean | undefined },
  ) => Promise<boolean>;
  /** Drops the gate notice; the view that showed it calls this when it goes away. */
  readonly clearGateNotice: () => void;
  /** Opens the card's diff in the reviewer, at `path` when given. */
  readonly openCardDiff: (sessionId: SessionId, cardId: CardId, path?: string) => void;
  /** Shows the open diff as the full page (true) or in the drawer (false). */
  readonly expandCardDiff: (expanded: boolean) => void;
  /** The file the review opened at was shown: a later view of the same review starts where the person is. */
  readonly forgetCardDiffPath: () => void;
  readonly closeCardDiff: () => void;
  /**
   * Reads, resumes all of, or dismisses the sessions a restart or an emergency stop stopped;
   * turns triggers on again; or stops everything at once. Answers the daemon's refusal in its
   * own words, or null; the caller shows it, the session error stays untouched.
   */
  readonly recoveryAction: (action: RecoveryAction, client?: RecoveryClient) => Promise<string | null>;
  /** Replaces where the session pauses; `stepMode` left out keeps it. Without a daemon it changes here. */
  readonly setBreakpoints: (sessionId: SessionId, targets: readonly BreakpointTarget[], stepMode?: boolean, client?: Spec003ApiClient) => Promise<boolean>;
  readonly loadHeldBreakpoints: (sessionId: SessionId, client?: Spec003ApiClient) => Promise<void>;
  /**
   * Sends a decision at a held breakpoint. Answers the daemon's refusal in its own words (an
   * invalid manual output), or null; a hold that no longer waits sets the calm notice instead.
   */
  readonly resolveBreakpoint: (sessionId: SessionId, breakpointId: string, action: BreakpointActionRequest, client?: Spec003ApiClient) => Promise<string | null>;
  readonly focusBreakpoint: (breakpointId: string | null) => void;
  /** Reads what the delivery status bar shows; a failure is kept as its `error`. */
  readonly loadDeliveryStatus: (sessionId: SessionId, client?: Spec003ApiClient) => Promise<void>;
  /** Delivers every folder of the session now (also Try again), then reads the status again. */
  readonly deliverSession: (sessionId: SessionId, client?: Spec003ApiClient) => Promise<DeliveryActionResult>;
  /** Brings the folder's target into the session after a conflict, then reads the status again. */
  readonly bringTargetIn: (sessionId: SessionId, folderId: string, client?: Spec003ApiClient) => Promise<void>;
  /** Switches the session's delivery timing mid-session, then reads the status again. */
  readonly setDeliveryTiming: (sessionId: SessionId, policy: DeliveryPolicy, client?: Spec003ApiClient) => Promise<void>;
  /**
   * How many cards the session runs at once from its next card pick (`max_parallel_cards`); `null`
   * goes back to each step's own number. Answers the daemon's refusal in its own words, or null
   * once it is kept; never the session-wide error.
   */
  readonly setCardsAtOnce: (sessionId: SessionId, count: number | null, client?: Spec003ApiClient) => Promise<string | null>;
  /**
   * A person's edit of a card, kept only by the daemon: without it, or when it refuses, nothing
   * changes here and the answer says why (the owner-route and session-wide errors stay as they
   * are). Null once it is kept.
   */
  readonly saveCard: (sessionId: SessionId, cardId: CardId, req: UpdateSessionCardRequest, client?: Spec003ApiClient) => Promise<string | null>;
  readonly setTakeBackClient: (client: TakeBackApiClient | null) => void;
  /** Takes one delivery back, then reads the session and its delivery status again; null when it was taken back. */
  readonly takeBackDelivery: (sessionId: SessionId, deliveryId: DeliveryId) => Promise<RefusalText | null>;
  /** Puts taken-back cards (every one when `cardIds` is missing) back on the Backlog; null when they went. */
  readonly sendTakenBackToBacklog: (sessionId: SessionId, cardIds?: readonly CardId[]) => Promise<RefusalText | null>;
  /** Reads the session's plan from the daemon; answers why it could not be read, or null. */
  readonly loadPlan: (sessionId: SessionId, client?: Spec003ApiClient) => Promise<string | null>;
  /** Reads the owners a card in the folder may get, and whether owners are checked at all; a failed read leaves none. */
  readonly loadOwnerRoutes: (sessionId: SessionId, folderId: string | null, client?: Spec003ApiClient) => Promise<void>;
  /**
   * Makes the card wait for the card `code`, or no longer (`remove`), and keeps the session the
   * daemon answers with. Answers the daemon's refusal in its own words (a cycle, named), or null.
   */
  readonly editCardDependency: (sessionId: SessionId, cardId: CardId, code: string, remove: boolean, client?: Spec003ApiClient) => Promise<string | null>;
  readonly clearError: () => void;
  readonly reset: () => void;
}

/** The open gate an attention item of Home waits on: its turn's gate, or its card's. */
export function findGateForAttention(
  item: AttentionRow,
  gates: readonly OpenGate[],
  sessions: readonly Session[],
): OpenGate | null {
  if (item.gate !== undefined && item.gate !== null) return item.gate;
  const turnId = item.turn_id ?? null;
  const cardId = item.card_id ?? (item.card_code === null || item.card_code === undefined
    ? null
    : sessions.find((s) => s.id === item.session_id)?.cards.find((c) => c.code === item.card_code)?.id ?? null);
  return gates.find((g) => g.session_id === item.session_id && (cardId !== null
    ? g.card_id === cardId
    : turnId !== null && g.turn_id === turnId && (g.card_id ?? null) === null)) ?? null;
}

function isGateOpenConflict(err: Spec002ApiError): boolean {
  try {
    const parsed: unknown = JSON.parse(err.detail);
    return isRecord(parsed) && parsed['reason'] === 'gate_open';
  } catch {
    return false;
  }
}

/** The gates still open among what waits for the person. */
function openGatesOf(items: readonly AttentionRow[]): OpenGate[] {
  return items.flatMap((item) => item.gate !== undefined && item.gate !== null && (item.gate.closed_note ?? null) === null ? [item.gate] : []);
}

let localIdCounter = 0;

interface SessionWatch {
  count: number;
  readonly stop: () => void;
  /** Reads the followed session again (soon): a 404 drops it and closes its page. */
  readonly readAgain?: () => void;
}

const sessionWatches = new Map<SessionId, SessionWatch>();
let globalSessionWatch: SessionWatch | null = null;
const invocationFollowCounts = new Map<string, number>();

function tryParseSessionStatus(value: unknown): SessionStatus | null {
  switch (value) {
    case 'Running': case 'NeedsYou': case 'Pausing': case 'Paused': case 'Completed':
    case 'Failed': case 'Stopped': case 'StoppedAtLimit': case 'Cancelled': case 'BlockedNeedsYou':
    case 'BetweenRounds':
      return value;
    default: return null;
  }
}

function tryParseTurnStatus(value: unknown): TurnStatus | null {
  switch (value) {
    case 'Pending': case 'Running': case 'WaitingForYou': case 'Done': case 'Skipped': case 'Failed':
      return value;
    default: return null;
  }
}

function applyGlobalSessionEvent(sessions: readonly Session[], frame: DurableEventFrame): readonly Session[] | null {
  if (frame.stream !== 'session') return null;
  const sessionId = frame.session_id ?? (typeof frame.event['session_id'] === 'string' ? frame.event['session_id'] : null);
  const target = sessionId === null ? undefined : sessions.find((s) => s.id === sessionId);
  if (target === undefined) return null;
  const turnId = (typeof frame.event['turn_id'] === 'string' ? frame.event['turn_id'] : null) ?? frame.turn_id;
  let nextStatus: SessionStatus | null = null;
  let turnPatch: { readonly turnId: TurnId; readonly status: TurnStatus } | null = null;
  switch (frame.eventType) {
    case 'session_started': case 'session_resumed': case 'session_reopened': nextStatus = 'Running'; break;
    case 'session_pausing': nextStatus = 'Pausing'; break;
    case 'session_paused': nextStatus = 'Paused'; break;
    case 'session_finished': nextStatus = tryParseSessionStatus(frame.event['status']); break;
    case 'turn_started': if (turnId !== null) turnPatch = { turnId, status: 'Running' }; break;
    case 'turn_finished': { const s = tryParseTurnStatus(frame.event['status']); if (turnId !== null && s !== null) turnPatch = { turnId, status: s }; break; }
    case 'turn_held': if (turnId !== null) turnPatch = { turnId, status: 'WaitingForYou' }; break;
    case 'turn_skipped': if (turnId !== null) turnPatch = { turnId, status: 'Skipped' }; break;
    default: return null;
  }
  let changed = false;
  const turns = turnPatch === null ? target.turns : target.turns.map((turn) => {
    if (turn.id !== turnPatch.turnId || turn.status === turnPatch.status) return turn;
    changed = true;
    return { ...turn, status: turnPatch.status };
  });
  const status = nextStatus ?? target.status;
  if (status !== target.status) changed = true;
  return changed ? sessions.map((session) => (session.id === target.id ? { ...target, status, turns } : session)) : null;
}

function createLocalId(prefix: string): string {
  localIdCounter += 1;
  return `${prefix}_${String(Date.now())}_${String(localIdCounter)}`;
}

function extractErrorMessage(err: unknown): string {
  if (err instanceof Spec002ApiError) {
    return err.detail;
  }
  if (err instanceof Error) {
    return err.message;
  }
  return 'An unexpected session error occurred.';
}

/** What a control does to a session when no daemon runs it: no runs are going, so a pause is at once. */
function applySessionControlLocally(session: Session, action: SessionControlAction, nowUtcMs: number): Session {
  switch (action) {
    case 'pause':
    case 'stop-now':
      return { ...session, status: 'Paused', pause_reason: session.pause_reason ?? { reason: 'user' }, paused_at_utc_ms: session.paused_at_utc_ms ?? nowUtcMs, finishing_runs_count: null };
    case 'resume':
      return { ...session, status: 'Running', pause_reason: null, paused_at_utc_ms: null, finishing_runs_count: null };
    case 'cancel':
      return { ...session, status: 'Cancelled', finishing_runs_count: null };
    case 'finish':
      return { ...session, status: 'Completed', finished_by_user_at_utc_ms: nowUtcMs };
    default: {
      const unreachable: never = action;
      return unreachable;
    }
  }
}
/** Sessions with a YOLO change on its way to the daemon. */
const yoloSending = new Set<SessionId>();

function computeRunningSessionsKey(sessions: readonly Session[]): string {
  const runningIds: string[] = [];
  for (const session of sessions) {
    if (session.status === 'Running') {
      runningIds.push(session.id);
    }
  }
  return runningIds.length === 0 ? '' : runningIds.join('\n');
}

function nextRunningSessionsKey(
  prevSessions: readonly Session[],
  prevKey: string,
  nextSessions: readonly Session[],
): string {
  if (prevSessions === nextSessions) {
    return prevKey;
  }
  if (prevSessions.length === nextSessions.length) {
    let runningUnchanged = true;
    for (let i = 0; i < nextSessions.length; i += 1) {
      const prev = prevSessions[i];
      const next = nextSessions[i];
      if (prev === next) {
        continue;
      }
      if (
        prev === undefined ||
        next === undefined ||
        prev.id !== next.id ||
        (prev.status === 'Running') !== (next.status === 'Running')
      ) {
        runningUnchanged = false;
        break;
      }
    }
    if (runningUnchanged) {
      return prevKey;
    }
  }
  return computeRunningSessionsKey(nextSessions);
}

type SessionSetStateArgs =
  | readonly [
      partial:
        | SessionStoreState
        | Partial<SessionStoreState>
        | ((
            state: SessionStoreState,
          ) => SessionStoreState | Partial<SessionStoreState>),
      replace?: false | undefined,
    ]
  | readonly [
      state:
        | SessionStoreState
        | ((state: SessionStoreState) => SessionStoreState),
      replace: true,
    ];

function withRunningSessionsKeyPatch(
  state: SessionStoreState,
  nextPatch: SessionStoreState | Partial<SessionStoreState>,
): SessionStoreState | Partial<SessionStoreState> {
  if (Object.is(nextPatch, state)) {
    return state;
  }
  if (
    typeof nextPatch === 'object' &&
    nextPatch !== null &&
    'sessions' in nextPatch &&
    nextPatch.sessions !== undefined
  ) {
    const nextKey = nextRunningSessionsKey(
      state.sessions,
      state.runningSessionsKey,
      nextPatch.sessions,
    );
    if (
      nextKey !== state.runningSessionsKey ||
      ('runningSessionsKey' in nextPatch &&
        nextPatch.runningSessionsKey !== nextKey)
    ) {
      return { ...nextPatch, runningSessionsKey: nextKey };
    }
  }
  return nextPatch;
}

function withRunningSessionsKeyFull(
  nextState: SessionStoreState,
): SessionStoreState {
  const nextKey = computeRunningSessionsKey(nextState.sessions);
  return nextState.runningSessionsKey === nextKey
    ? nextState
    : { ...nextState, runningSessionsKey: nextKey };
}

function createInitialData(): SessionStoreData {
  return {
    sessions: [],
    runningSessionsKey: '',
    loading: false,
    errorMessage: null,
    client: null,
    artifactsClient: null,
    eventStreamClient: null,
    gates: null,
    gatesReadFailed: false,
    gateNotice: null,
    lastGateError: null,
    lastGateConflictReason: null,
    lastControlConflict: false,
    recoveryBanner: null,
    emergencyStopReport: null,
    yoloFlips: {},
    yoloErrors: {},
    queuedNodes: {},
    identityChanges: {},
    heldBreakpoints: {},
    breakpointNotice: null,
    focusedBreakpointId: null,
    deliveries: {},
    takeBackClient: null,
    plans: {},
    ownerRoutes: {},
    ownersChecked: {},
    ownerRouteRefusal: null,
    cardMoves: {},
    cardDiff: null,
    treeEvents: {},
    boardCardFocus: {},
  };
}

/**
 * `answer` as the store keeps it. Only the session read (`GET /api/sessions/{id}`) fills the
 * active nodes and a turn's card progress; every other answer (the list, create, a check
 * answer, the breakpoint routes) carries the session without them, so the last read's values
 * stay until the next read.
 */
function keepReadValues(previous: Session | undefined, answer: Session): Session {
  if (previous === undefined) return answer;
  const progress = new Map(previous.turns.flatMap((t) => (t.card_progress != null ? [[t.id, t.card_progress] as const] : [])));
  return {
    ...answer,
    ...(answer.active_nodes == null && previous.active_nodes != null ? { active_nodes: previous.active_nodes } : {}),
    turns: answer.turns.map((t) => {
      const kept = t.card_progress == null ? progress.get(t.id) : undefined;
      return kept === undefined ? t : { ...t, card_progress: kept };
    }),
  };
}

/**
 * The list after the app-wide watch read it again, or `null` when nothing changed. The store's
 * copy of a session stays when it is as new as the answer's (the list route leaves out fields the
 * session read fills: card failures, who stopped it, the cards chosen for the round...), and
 * always for a session followed on its own (the open one), which is never dropped either: a
 * folder the daemon cannot open for a moment leaves its sessions out of the list.
 */
export function mergeWatchedSessionList(
  previous: readonly Session[],
  fetched: readonly Session[],
  followed: (sessionId: SessionId) => boolean,
): readonly Session[] | null {
  const held = new Map(previous.map((session) => [session.id, session] as const));
  const answered = new Set(fetched.map((session) => session.id));
  const kept = previous.filter((session) => !answered.has(session.id) && followed(session.id));
  const next = [...kept, ...fetched.map((answer) => {
    const mine = held.get(answer.id);
    if (mine === undefined) return answer;
    if (followed(answer.id) || mine.updated_at_utc_ms >= answer.updated_at_utc_ms) return mine;
    return keepReadValues(mine, answer);
  })];
  return next.length === previous.length && next.every((session, i) => session === previous[i]) ? null : next;
}

/** Puts an answer other than the session read into the list (see `keepReadValues`). */
function upsertSessionInList(
  sessions: readonly Session[],
  updated: Session,
): readonly Session[] {
  const previous = sessions.find((session) => session.id === updated.id);
  if (previous === undefined) {
    return [updated, ...sessions];
  }
  const kept = keepReadValues(previous, updated);
  return sessions.map((session) => (session.id === updated.id ? kept : session));
}

/**
 * Puts a session read into the list as it is: the read is the one source of its derived values.
 * The read leaves the active nodes out when no node works, so a read without them means none.
 */
function putSessionRead(sessions: readonly Session[], answer: Session): readonly Session[] {
  const fresh: Session = { ...answer, active_nodes: answer.active_nodes ?? [] };
  return sessions.some((s) => s.id === fresh.id) ? sessions.map((s) => (s.id === fresh.id ? fresh : s)) : [fresh, ...sessions];
}

function findNextActiveTurnId(turns: readonly SessionTurn[]): TurnId | null {
  const running = turns.find((turn) => turn.status === 'Running');
  if (running !== undefined) {
    return running.id;
  }
  const waiting = turns.find((turn) => turn.status === 'WaitingForYou');
  if (waiting !== undefined) {
    return waiting.id;
  }
  const pending = turns.find((turn) => turn.status === 'Pending');
  if (pending !== undefined) {
    return pending.id;
  }
  return null;
}

function buildLocalTurn(
  sessionId: SessionId,
  orderIndex: number,
  input: CreateSessionTurnInput,
): SessionTurn {
  return {
    id: createLocalId('trn'),
    session_id: sessionId,
    order_index: orderIndex,
    round: input.round,
    title: input.title,
    requires: input.requires,
    output_spec: {
      requirement: input.output_spec.requirement,
      expected_kind: input.output_spec.expected_kind ?? null,
      description: input.output_spec.description,
    },
    human_gate: input.human_gate,
    loop_label: input.loop_label ?? null,
    status: 'Pending',
    started_at_utc_ms: null,
    ended_at_utc_ms: null,
    duration_ms: 0,
    tokens: { input_tokens: 0, output_tokens: 0 },
    agents: input.agent_names.map((agentName) => ({
      agent_id: null,
      agent_name: agentName,
      agent_role: 'Agent',
      model_label: 'default',
      status: 'Pending',
      duration_ms: 0,
      tokens: { input_tokens: 0, output_tokens: 0 },
      cached_tokens: 0,
      note: null,
      consult_targets: [],
      incomplete_metrics: false,
    })),
    outputs: [],
    conversation: [],
    activity: [],
  };
}

function nextCardCode(cards: readonly SessionCard[]): string {
  let maxNum = 0;
  for (const card of cards) {
    const match = /^C-(\d+)$/.exec(card.code.trim());
    if (match !== null && match[1] !== undefined) {
      const parsed = Number.parseInt(match[1], 10);
      if (Number.isFinite(parsed) && parsed > maxNum) {
        maxNum = parsed;
      }
    }
  }
  return `C-${String(maxNum + 1)}`;
}

function applyLocalTurnUpdate(
  session: Session,
  turnId: TurnId,
  req: UpdateSessionTurnRequest,
  nowUtcMs: number,
): Session | null {
  const targetTurn = session.turns.find((turn) => turn.id === turnId);
  if (targetTurn === undefined) {
    return null;
  }

  const nextTurns = session.turns.map((turn) => {
    if (turn.id !== turnId) {
      return turn;
    }
    const nextStatus = req.status ?? turn.status;
    const startedAt =
      turn.started_at_utc_ms ??
      (nextStatus === 'Running' ||
      nextStatus === 'WaitingForYou' ||
      nextStatus === 'Done'
        ? nowUtcMs
        : null);
    const endedAt =
      nextStatus === 'Done' ||
      nextStatus === 'Skipped' ||
      nextStatus === 'Failed'
        ? (turn.ended_at_utc_ms ?? nowUtcMs)
        : nextStatus === 'Running' || nextStatus === 'Pending'
          ? null
          : turn.ended_at_utc_ms ?? null;
    const durationMs =
      startedAt !== null && endedAt !== null && endedAt >= startedAt
        ? endedAt - startedAt
        : turn.duration_ms;

    return {
      ...turn,
      title: req.title ?? turn.title,
      round: req.round ?? turn.round,
      requires: req.requires ?? turn.requires,
      output_spec: req.output_spec ?? turn.output_spec,
      human_gate: req.human_gate ?? turn.human_gate,
      loop_label:
        (req.loop_label !== undefined ? req.loop_label : turn.loop_label) ??
        null,
      status: nextStatus,
      started_at_utc_ms: startedAt,
      ended_at_utc_ms: endedAt,
      duration_ms: durationMs,
      outputs:
        req.add_output !== undefined && req.add_output !== null
          ? [...turn.outputs, req.add_output]
          : turn.outputs,
      conversation:
        req.add_conversation !== undefined && req.add_conversation !== null
          ? [...turn.conversation, req.add_conversation]
          : turn.conversation,
      activity:
        req.add_activity !== undefined && req.add_activity !== null
          ? [
              ...turn.activity,
              {
                id: createLocalId('act'),
                text: req.add_activity,
                timestamp_utc_ms: nowUtcMs,
              },
            ]
          : turn.activity,
    };
  });

  const nextActiveTurnId = findNextActiveTurnId(nextTurns);
  const nextStatus = recomputeSessionStatus(
    nextTurns,
    session.cards,
    session.status === 'Paused' && req.status === 'Done'
      ? 'Running'
      : session.status,
  );

  return {
    ...session,
    turns: nextTurns,
    active_turn_id: nextActiveTurnId,
    status: nextStatus,
    updated_at_utc_ms: nowUtcMs,
  };
}

export const useSessionStore: UseBoundStore<StoreApi<SessionStoreState>> =
  create<SessionStoreState>((zustandSet, get, api) => {
    function set(
      partial:
        | SessionStoreState
        | Partial<SessionStoreState>
        | ((
            state: SessionStoreState,
          ) => SessionStoreState | Partial<SessionStoreState>),
      replace?: false,
    ): void;
    function set(
      state:
        | SessionStoreState
        | ((state: SessionStoreState) => SessionStoreState),
      replace: true,
    ): void;
    function set(...args: SessionSetStateArgs): void {
      if (args[1] === true) {
        const [nextOrFn] = args;
        zustandSet((state) => {
          const next =
            typeof nextOrFn === 'function' ? nextOrFn(state) : nextOrFn;
          return withRunningSessionsKeyFull(next);
        }, true);
        return;
      }
      const [partial] = args;
      zustandSet((state) => {
        const nextPatch =
          typeof partial === 'function' ? partial(state) : partial;
        return withRunningSessionsKeyPatch(state, nextPatch);
      });
    }
    api.setState = set;

    return {
    ...createInitialData(),

    setClient(client: Spec003ApiClient | null): void {
      set({ client });
    },

    setArtifactsClient(artifactsClient: ArtifactsApiClient | null): void {
      set({ artifactsClient });
    },

    setEventStreamClient(eventStreamClient: EventStreamClient | null): void {
      set({ eventStreamClient });
    },

    async loadSessions(
      client?: Spec003ApiClient,
      projectId?: ProjectId,
    ): Promise<readonly Session[]> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient === undefined) {
        return get().sessions;
      }

      const read = ++nextReadTicket;
      sessionListRead = read;
      set({ loading: true, errorMessage: null });
      try {
        const fetched = await activeClient.listSessions(projectId);
        if (sessionListRead !== read) {
          return get().sessions;
        }
        sessionListError = null;
        set((state) => ({
          sessions: fetched.map((s) => keepReadValues(state.sessions.find((p) => p.id === s.id), s)),
          loading: false,
          errorMessage: null,
        }));
        return get().sessions;
      } catch (err: unknown) {
        if (sessionListRead !== read) {
          return get().sessions;
        }
        sessionListError = extractErrorMessage(err);
        set({
          loading: false,
          errorMessage: extractErrorMessage(err),
        });
        return get().sessions;
      }
    },

    setSessions(sessions: readonly Session[]): void {
      set({ sessions: [...sessions], errorMessage: null });
    },

    async createSession(
      req: CreateSessionRequest,
      client?: Spec003ApiClient,
    ): Promise<Session> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const created = await activeClient.createSession(req);
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, created),
          }));
          return created;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            // A disclaimer refusal is answered by the disclaimer itself, never by an error line.
            if (!isDisclaimerRequired(err)) {
              const fieldMsgs = collectFieldErrorMessages(err.fields);
              set({ errorMessage: fieldMsgs.length > 0 ? fieldMsgs.join(' ') : err.detail });
            }
            throw err;
          }
          // Daemon offline: fall back seamlessly to local creation
        }
      }

      const now = Date.now();
      const sessionId = createLocalId('ses');
      const turns = req.turns.map((turnInput, idx) =>
        buildLocalTurn(sessionId, idx, turnInput),
      );
      const maxRound = turns.reduce(
        (acc, turn) => Math.max(acc, turn.round),
        1,
      );
      const created: Session = {
        id: sessionId,
        project_id: req.project_id ?? null,
        flow_id: req.flow_id ?? null,
        project_name:
          req.project_name !== undefined &&
          req.project_name !== null &&
          req.project_name.trim().length > 0
            ? req.project_name.trim()
            : 'Workspace',
        title: req.title.trim(),
        brief: req.brief.trim(),
        status: recomputeSessionStatus(turns, [], 'Paused'),
        yolo_enabled: req.yolo_enabled,
        delivered_round: 0,
        current_round: maxRound,
        delivery_policy: req.delivery_policy ?? 'AfterEachCard',
        commit_author_mode: req.commit_author_mode ?? 'KeepAgentName',
        active_turn_id: turns[0]?.id ?? null,
        linked_run_id: null,
        ...(req.spec_id !== undefined ? { spec_id: req.spec_id } : {}),
        ...(req.spec_version !== undefined ? { spec_version: req.spec_version } : {}),
        ...(req.skip_spec_turn !== undefined ? { skip_spec_turn: req.skip_spec_turn } : {}),
        ...(req.skip_optional_steps !== undefined ? { skip_optional_steps: req.skip_optional_steps } : {}),
        ...(req.appetite !== undefined ? { appetite: req.appetite } : {}),
        // A target branch chosen at launch wins over the folder's default, as in the daemon.
        ...(req.folder_bindings !== undefined
          ? {
              folder_bindings: req.folder_bindings?.map((b) => {
                const chosen = req.folder_target_branches?.[b.folder_id];
                return chosen === undefined ? b : { ...b, target_branch: chosen };
              }) ?? null,
            }
          : {}),
        turns,
        cards: [],
        timeline: [],
        assets: [],
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
      };
      set((state) => ({
        sessions: [created, ...state.sessions],
      }));
      return created;
    },

    async preflightSession(
      req: CreateSessionRequest,
      client?: Spec003ApiClient,
    ): Promise<SessionPreflightResponse | null> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client;
      if (activeClient?.preflightSession === undefined) {
        return null;
      }
      try {
        return await activeClient.preflightSession(req);
      } catch (err: unknown) {
        set({ errorMessage: extractErrorMessage(err) });
        return null;
      }
    },

    async flipSessionYolo(
      sessionId: SessionId,
      kind: YoloSwitchKind,
      on: boolean,
      client?: Spec003ApiClient,
    ): Promise<void> {
      // The last failure stays shown until a change is sent.
      set((state) => ({
        yoloFlips: { ...state.yoloFlips, [sessionId]: [...(state.yoloFlips[sessionId] ?? []), { kind, on }] },
      }));
      // The send already running picks this flip up when its answer arrives.
      if (yoloSending.has(sessionId)) return;
      yoloSending.add(sessionId);
      const activeClient = client ?? get().client ?? undefined;
      try {
        for (;;) {
          const pending = get().yoloFlips[sessionId] ?? [];
          const target = get().sessions.find((s) => s.id === sessionId);
          if (pending.length === 0) break;
          if (target === undefined) {
            set((state) => ({ yoloFlips: { ...state.yoloFlips, [sessionId]: [] } }));
            break;
          }
          const yolo = withYoloFlips(sessionYoloSwitches(target), pending);
          try {
            const updated = activeClient?.updateSessionYolo !== undefined
              ? await activeClient.updateSessionYolo(sessionId, { yolo })
              : { ...target, yolo_enabled: isYoloOn(yolo), yolo: isYoloOn(yolo) ? yolo : null, updated_at_utc_ms: Date.now() };
            set((state) => {
              const { [sessionId]: _sent, ...yoloErrors } = state.yoloErrors;
              return {
                sessions: upsertSessionInList(state.sessions, updated),
                yoloFlips: { ...state.yoloFlips, [sessionId]: (state.yoloFlips[sessionId] ?? []).slice(pending.length) },
                yoloErrors,
              };
            });
          } catch (err: unknown) {
            const busy = err instanceof Spec002ApiError && err.status === 409;
            // Nothing was applied: the daemon answers only once the switches are in force.
            const reason = busy
              ? 'The session was busy, so YOLO did not change. Try again.'
              : `YOLO did not change: ${extractErrorMessage(err)}`;
            set((state) => ({
              yoloFlips: { ...state.yoloFlips, [sessionId]: [] },
              yoloErrors: { ...state.yoloErrors, [sessionId]: reason },
            }));
            if (busy && activeClient !== undefined) {
              const fresh = await activeClient.getSession(sessionId).catch(() => null);
              if (fresh !== null) set((state) => ({ sessions: putSessionRead(state.sessions, fresh) }));
            }
            // The queue goes on: a switch clicked meanwhile is sent now, on top of the session
            // as it is.
          }
        }
      } finally {
        yoloSending.delete(sessionId);
      }
    },

    async updateSession(
      sessionId: SessionId,
      req: UpdateSessionRequest,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const updated = await activeClient.updateSession(sessionId, req);
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, updated),
          }));
          return updated;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set({ errorMessage: err.detail });
            return null;
          }
        }
      }

      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) {
        return null;
      }
      const updated: Session = {
        ...target,
        title: req.title ?? target.title,
        flow_id:
          req.flow_id !== undefined ? req.flow_id : (target.flow_id ?? null),
        status: req.status ?? target.status,
        yolo_enabled: req.yolo_enabled ?? target.yolo_enabled,
        delivered_round: req.delivered_round ?? target.delivered_round,
        current_round: req.current_round ?? target.current_round,
        delivery_policy: req.delivery_policy ?? target.delivery_policy,
        commit_author_mode:
          req.commit_author_mode ?? target.commit_author_mode,
        active_turn_id:
          (req.active_turn_id !== undefined
            ? req.active_turn_id
            : target.active_turn_id) ?? null,
        updated_at_utc_ms: Date.now(),
      };
      set((state) => ({
        sessions: upsertSessionInList(state.sessions, updated),
      }));
      return updated;
    },

    async deleteSession(
      sessionId: SessionId,
      client?: Spec003ApiClient,
      deleteBranches?: readonly ChosenBranch[],
    ): Promise<boolean> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          await (deleteBranches !== undefined && deleteBranches.length > 0 ? activeClient.deleteSession(sessionId, deleteBranches) : activeClient.deleteSession(sessionId));
          set((state) => ({
            sessions: state.sessions.filter((s) => s.id !== sessionId),
          }));
          return true;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set({ errorMessage: err.detail });
            return false;
          }
        }
      }

      const existed = get().sessions.some((s) => s.id === sessionId);
      if (!existed) {
        return false;
      }
      set((state) => ({
        sessions: state.sessions.filter((s) => s.id !== sessionId),
      }));
      return true;
    },

    async addTurn(
      sessionId: SessionId,
      input: CreateSessionTurnInput,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const updated = await activeClient.addSessionTurn(sessionId, input);
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, updated),
          }));
          return updated;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set({ errorMessage: err.detail });
            return null;
          }
        }
      }

      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) {
        return null;
      }
      const nextTurn = buildLocalTurn(sessionId, target.turns.length, input);
      const nextTurns = [...target.turns, nextTurn];
      const updated: Session = {
        ...target,
        turns: nextTurns,
        active_turn_id:
          target.active_turn_id ?? findNextActiveTurnId(nextTurns),
        status: recomputeSessionStatus(nextTurns, target.cards, target.status),
        updated_at_utc_ms: Date.now(),
      };
      set((state) => ({
        sessions: upsertSessionInList(state.sessions, updated),
      }));
      return updated;
    },

    async updateStep(
      sessionId: SessionId,
      stepId: StepId,
      req: UpdateSessionStepRequest,
    ): Promise<string | null> {
      const activeClient = get().client;
      if (activeClient === null) {
        return 'No daemon to change the step';
      }
      try {
        const updated = await activeClient.updateSessionStep(sessionId, stepId, req);
        set((state) => ({ sessions: upsertSessionInList(state.sessions, updated) }));
        return null;
      } catch (err: unknown) {
        if (err instanceof Spec002ApiError) {
          return err.detail;
        }
        return err instanceof Error ? err.message : String(err);
      }
    },

    async updateTurn(
      sessionId: SessionId,
      turnId: TurnId,
      req: UpdateSessionTurnRequest,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const updated = await activeClient.updateSessionTurn(
            sessionId,
            turnId,
            req,
          );
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, updated),
          }));
          return updated;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set({ errorMessage: err.detail });
            return null;
          }
        }
      }

      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) {
        return null;
      }
      const updated = applyLocalTurnUpdate(target, turnId, req, Date.now());
      if (updated === null) {
        return null;
      }
      set((state) => ({
        sessions: upsertSessionInList(state.sessions, updated),
      }));
      return updated;
    },

    async removeTurn(
      sessionId: SessionId,
      turnId: TurnId,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const updated = await activeClient.deleteSessionTurn(sessionId, turnId);
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, updated),
          }));
          return updated;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set({ errorMessage: err.detail });
            return null;
          }
        }
      }

      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) {
        return null;
      }
      const remainingTurns = target.turns
        .filter((turn) => turn.id !== turnId)
        .map((turn, idx) => ({ ...turn, order_index: idx }));
      const updated: Session = {
        ...target,
        turns: remainingTurns,
        active_turn_id:
          (target.active_turn_id === turnId
            ? findNextActiveTurnId(remainingTurns)
            : target.active_turn_id) ?? null,
        status: recomputeSessionStatus(
          remainingTurns,
          target.cards,
          target.status,
        ),
        updated_at_utc_ms: Date.now(),
      };
      set((state) => ({
        sessions: upsertSessionInList(state.sessions, updated),
      }));
      return updated;
    },

    async executeOrAdvanceTurn(
      sessionId: SessionId,
      turnId: TurnId,
      optionalOutput?: TurnOutputRecord | null,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      const targetSession = get().sessions.find((s) => s.id === sessionId);
      if (targetSession === undefined) {
        return null;
      }
      const targetTurn = targetSession.turns.find((t) => t.id === turnId);
      if (targetTurn === undefined) {
        return null;
      }

      // Outputs come from the agents (or the operator); the client never makes one up.
      const outputToAdd: TurnOutputRecord | null =
        targetTurn.output_spec.requirement === 'None' ? null : (optionalOutput ?? null);

      const activityText =
        outputToAdd !== null
          ? `Completed ${targetTurn.title} with ${outputToAdd.kind} output`
          : `Completed ${targetTurn.title}`;

      return get().updateTurn(
        sessionId,
        turnId,
        {
          status: 'Done',
          add_output: outputToAdd,
          add_activity: activityText,
        },
        client,
      );
    },

    async addCard(
      sessionId: SessionId,
      req: CreateSessionCardRequest,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      set({ errorMessage: null, ownerRouteRefusal: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const updated = await activeClient.createSessionCard(sessionId, req);
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, updated),
          }));
          return updated;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set(cardRefusal(err));
            return null;
          }
        }
      }

      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) {
        return null;
      }
      const now = Date.now();
      const newCard: SessionCard = {
        id: createLocalId('crd'),
        session_id: sessionId,
        code:
          req.code !== undefined &&
          req.code !== null &&
          req.code.trim().length > 0
            ? req.code.trim()
            : nextCardCode(target.cards),
        title: req.title.trim(),
        brief: req.brief.trim(),
        acceptance_criteria: req.acceptance_criteria ?? null,
        column: req.column,
        group_name: req.group_name ?? null,
        ...(req.folder_id !== undefined ? { folder_id: req.folder_id } : {}),
        ...(req.group_id !== undefined ? { group_id: req.group_id } : {}),
        ...(req.chat_draft === true ? { chat_draft: true } : {}),
        tags: [...req.tags],
        depends_on_codes: [...req.depends_on_codes],
        assigned_agent_name: req.assigned_agent_name ?? null,
        author_name: req.author_name ?? 'You',
        round: req.round ?? target.current_round,
        iteration: 1,
        max_iterations: 3,
        size: req.size ?? 'M',
        branch_name: null,
        commits_count: 0,
        passed_qa_first_try: true,
        sent_back_count: 0,
        total_tokens: 0,
        updated_at_utc_ms: now,
      };
      const nextCards = [...target.cards, newCard];
      const updated: Session = {
        ...target,
        cards: nextCards,
        status: recomputeSessionStatus(target.turns, nextCards, target.status),
        updated_at_utc_ms: now,
      };
      set((state) => ({
        sessions: upsertSessionInList(state.sessions, updated),
      }));
      return updated;
    },

    async updateCard(
      sessionId: SessionId,
      cardId: CardId,
      req: UpdateSessionCardRequest,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      set({ errorMessage: null, ownerRouteRefusal: null });

      const preflightSession = get().sessions.find((s) => s.id === sessionId);
      if (req.column === 'InProgress' && preflightSession !== undefined) {
        const preflightCard = preflightSession.cards.find(
          (card) => card.id === cardId,
        );
        if (preflightCard !== undefined) {
          const effectiveDeps =
            req.depends_on_codes !== undefined && req.depends_on_codes !== null
              ? req.depends_on_codes
              : preflightCard.depends_on_codes;
          const unmet = getUnmetCardDependencies(
            { ...preflightCard, depends_on_codes: effectiveDeps },
            preflightSession.cards,
          );
          if (unmet.length > 0) {
            set({
              errorMessage: `Cannot move card ${preflightCard.code} to InProgress: unmet dependencies (${unmet.join(', ')}).`,
            });
            return null;
          }
        }
      }

      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const updated = await activeClient.updateSessionCard(
            sessionId,
            cardId,
            req,
          );
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, updated),
          }));
          return updated;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set(cardRefusal(err));
            return null;
          }
        }
      }

      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) {
        return null;
      }
      const exists = target.cards.some((card) => card.id === cardId);
      if (!exists) {
        return null;
      }
      const now = Date.now();
      const nextCards = target.cards.map((card) => {
        if (card.id !== cardId) {
          return card;
        }
        const isSentBackFromReview =
          card.column === 'HumanReview' && req.column === 'InProgress';
        const {
          chat_draft: prevChatDraft,
          pending_chat_return: prevPendingChatReturn,
          ...restCard
        } = card;
        const nextChatDraft =
          req.chat_draft === undefined
            ? prevChatDraft
            : req.chat_draft === true
              ? true
              : undefined;
        const nextPendingChatReturn =
          req.dismiss_chat_return === true ? undefined : prevPendingChatReturn;
        return {
          ...restCard,
          ...(nextChatDraft !== undefined ? { chat_draft: nextChatDraft } : {}),
          ...(nextPendingChatReturn !== undefined
            ? { pending_chat_return: nextPendingChatReturn }
            : {}),
          title: req.title ?? card.title,
          brief: req.brief ?? card.brief,
          acceptance_criteria:
            req.acceptance_criteria !== undefined
              ? req.acceptance_criteria
              : (card.acceptance_criteria ?? null),
          column: req.column ?? card.column,
          group_name:
            (req.group_name !== undefined ? req.group_name : card.group_name) ??
            null,
          folder_id: req.folder_id !== undefined ? req.folder_id : (card.folder_id ?? null),
          group_id: req.group_id !== undefined ? req.group_id : (card.group_id ?? null),
          tags:
            req.tags !== undefined && req.tags !== null
              ? [...req.tags]
              : card.tags,
          depends_on_codes:
            req.depends_on_codes !== undefined && req.depends_on_codes !== null
              ? [...req.depends_on_codes]
              : card.depends_on_codes,
          assigned_agent_name:
            (req.assigned_agent_name !== undefined
              ? req.assigned_agent_name
              : card.assigned_agent_name) ?? null,
          size: req.size ?? card.size,
          iteration: isSentBackFromReview ? 1 : card.iteration,
          passed_qa_first_try: isSentBackFromReview
            ? false
            : card.passed_qa_first_try,
          sent_back_count: isSentBackFromReview
            ? card.sent_back_count + 1
            : card.sent_back_count,
          updated_at_utc_ms: now,
        };
      });
      const updated: Session = {
        ...target,
        cards: nextCards,
        status: recomputeSessionStatus(target.turns, nextCards, target.status),
        updated_at_utc_ms: now,
      };
      set((state) => ({
        sessions: upsertSessionInList(state.sessions, updated),
      }));
      return updated;
    },

    async removeCard(
      sessionId: SessionId,
      cardId: CardId,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const updated = await activeClient.deleteSessionCard(sessionId, cardId);
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, updated),
          }));
          // No event follows a delete: the status bar is read again so it drops the card.
          if (get().deliveries[sessionId] !== undefined) void get().loadDeliveryStatus(sessionId, activeClient);
          return updated;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set({ errorMessage: refusalSentence(err) });
            return null;
          }
        }
      }

      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) {
        return null;
      }
      const nextCards = target.cards.filter((card) => card.id !== cardId);
      const updated: Session = {
        ...target,
        cards: nextCards,
        status: recomputeSessionStatus(target.turns, nextCards, target.status),
        updated_at_utc_ms: Date.now(),
      };
      set((state) => ({
        sessions: upsertSessionInList(state.sessions, updated),
      }));
      return updated;
    },

    async returnCard(sessionId: SessionId, cardId: CardId, comment: string | null, client?: Spec003ApiClient): Promise<string | null> {
      const active = client ?? get().client;
      if (active === null) {
        // No daemon: only the board changes, as the daemon's rule for a session without a flow.
        const target = get().sessions.find((s) => s.id === sessionId);
        if (target === undefined) return null;
        const cards = target.cards.map((c) => {
          if (c.id !== cardId) return c;
          const { pending_chat_return: _cleared, ...rest } = c;
          return { ...rest, column: 'Backlog' as const, column_entered_at_utc_ms: Date.now() };
        });
        set((state) => ({ sessions: upsertSessionInList(state.sessions, { ...target, cards }) }));
        return null;
      }
      if (active.returnSessionCard === undefined) return 'Returning a card needs the Prometheon daemon.';
      try {
        const saved = await active.returnSessionCard(sessionId, cardId, comment);
        set((state) => ({ sessions: upsertSessionInList(state.sessions, saved) }));
        return null;
      } catch (err: unknown) {
        return refusalSentence(err);
      }
    },

    async retryCardMerge(sessionId: SessionId, cardId: CardId, client?: Spec003ApiClient): Promise<string | null> {
      const active = client ?? get().client;
      if (active?.retryCardMerge === undefined) return 'Trying a merge again needs the Prometheon daemon.';
      try {
        const saved = await active.retryCardMerge(sessionId, cardId);
        set((state) => ({ sessions: upsertSessionInList(state.sessions, saved) }));
        return null;
      } catch (err: unknown) {
        return refusalSentence(err);
      }
    },

    async syncTurnCards(
      sessionId: SessionId,
      turnId: TurnId,
      req: SyncTurnCardsRequest,
      client?: Spec003ApiClient,
    ): Promise<Session | null> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient !== undefined) {
        try {
          const updated = await activeClient.syncTurnCards(sessionId, turnId, req);
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, updated),
          }));
          return updated;
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError) {
            set({ errorMessage: err.detail });
            return null;
          }
        }
      }

      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) {
        return null;
      }
      const synced = synchronizeSessionTurnCards(target, turnId, req);
      if (!synced.ok) {
        set({ errorMessage: synced.error });
        return null;
      }
      set((state) => ({
        sessions: upsertSessionInList(state.sessions, synced.session),
      }));
      return synced.session;
    },

    async reviseSessionSpec(sessionId: SessionId, req: ReviseSessionSpecRequest, client?: Spec003ApiClient): Promise<ReviseSessionSpecResponse | null> {
      set({ errorMessage: null });
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient?.reviseSessionSpec !== undefined) {
        try {
          const response = await activeClient.reviseSessionSpec(sessionId, req);
          set((state) => ({ sessions: upsertSessionInList(state.sessions, response.session) }));
          return response;
        } catch (err: unknown) {
          set({ errorMessage: extractErrorMessage(err) });
          return null;
        }
      }
      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) return null;
      const nextVersion = req.spec_version ?? (target.spec_version ?? 0) + 1;
      const updated: Session = { ...target, ...(req.spec_id !== undefined ? { spec_id: req.spec_id } : {}), spec_version: nextVersion, updated_at_utc_ms: Date.now() };
      set((state) => ({ sessions: upsertSessionInList(state.sessions, updated) }));
      return { session: updated, spec_version: nextVersion, reset_turn_id: req.target_turn_id ?? null, reopened_turn_ids: [], preserved_card_ids: [], replaced_card_ids: [] };
    },

    async resolveAttentionItem(
      item: AttentionRow,
      decision: AttentionResolutionDecision,
      client?: Spec003ApiClient,
    ): Promise<void> {
      if (item.session_id.length === 0) {
        return;
      }
      switch (item.kind) {
        case 'HumanReviewGate':
        case 'TurnWaitingForYou':
        case 'FailedTurn':
          break;
        // Questions are answered in their session; a blocked card on the Board, which knows why.
        // A kind this build does not know (null) is done where the daemon's button leads.
        case 'AgentQuestion':
        case 'BlockedCard':
        case 'QuotaWarning':
        case 'ModelRemoved':
        case 'BreakpointReached':
        case 'BlockedTrigger':
        case 'AppetiteExceeded':
        case 'SessionPaused':
        case 'DeliveryWaiting':
        case 'QuotaExhausted':
        case 'UnreadProgram':
        case 'UnreadCodeNode':
        case 'PictureWanted':
        case null:
          return;
        default: {
          const unreachable: never = item.kind;
          return unreachable;
        }
      }

      const activeClient = client ?? get().client ?? undefined;
      let gate = findGateForAttention(item, get().gates ?? [], get().sessions);
      if (gate === null && (decision === 'approve' || decision === 'continue') && activeClient?.decideGate !== undefined) {
        // The daemon may have opened a gate since the last read: read again before choosing a
        // path, and never mark the turn done while a gate for it may be open.
        if (!(await get().loadGates(activeClient))) {
          const msg = 'Could not read the open decisions from the daemon. Try again.';
          set({ errorMessage: msg });
          throw new Error(msg);
        }
        gate = findGateForAttention(item, get().gates ?? [], get().sessions);
      }
      // Cards are chosen on the Board: an approve here would let every card go on unchosen.
      if (gate?.kind === 'select_items') return;
      if (gate !== null && (decision === 'approve' || decision === 'continue')) {
        const ok = await get().decideGate(gate, { decision: 'approve' }, client);
        if (ok) {
          useAttentionStore.getState().dropItem(item.id);
          return;
        }
        const reason = get().lastGateConflictReason;
        if (reason === 'closed') {
          set({ errorMessage: null, lastGateError: null });
          useAttentionStore.getState().dropItem(item.id);
          return;
        }
        if (reason === 'stale') {
          return;
        }
        throw new Error(get().lastGateError ?? get().errorMessage ?? 'That did not work. Try again.');
      }

      if (item.kind === 'FailedTurn') {
        const turnId = item.turn_id ?? null;
        if (turnId === null || (decision !== 'retry' && decision !== 'continue')) {
          return;
        }
        if (activeClient?.retrySessionTurn === undefined) {
          const msg = 'Retrying a turn needs the Prometheon daemon.';
          set({ errorMessage: msg });
          throw new Error(msg);
        }
        set({ errorMessage: null });
        try {
          await activeClient.retrySessionTurn(item.session_id, turnId);
        } catch (err: unknown) {
          if (err instanceof Spec002ApiError && err.status === 409) {
            set({ errorMessage: null });
            useAttentionStore.getState().dropItem(item.id);
            const fresh = await activeClient.getSession(item.session_id).catch(() => null);
            if (fresh !== null) set((state) => ({ sessions: putSessionRead(state.sessions, fresh) }));
            return;
          }
          const msg = extractErrorMessage(err);
          set({ errorMessage: msg });
          throw new Error(msg, { cause: err });
        }
        useAttentionStore.getState().dropItem(item.id);
        const fresh = await activeClient.getSession(item.session_id).catch(() => null);
        if (fresh !== null) set((state) => ({ sessions: putSessionRead(state.sessions, fresh) }));
        return;
      }

      const turnId = item.turn_id ?? null;
      if (turnId !== null) {
        if (decision !== 'approve' && decision !== 'continue') {
          return;
        }
        let targetSession = get().sessions.find((s) => s.id === item.session_id);
        if (targetSession === undefined && activeClient !== undefined) {
          try {
            const loaded = await activeClient.getSession(item.session_id);
            set((state) => ({ sessions: putSessionRead(state.sessions, loaded) }));
            targetSession = loaded;
          } catch (err: unknown) {
            if (err instanceof Spec002ApiError && err.status === 409) {
              set({ errorMessage: null });
              useAttentionStore.getState().dropItem(item.id);
              return;
            }
            const msg = extractErrorMessage(err);
            set({ errorMessage: msg });
            throw new Error(msg, { cause: err });
          }
        }
        if (targetSession === undefined) {
          return;
        }
        if (activeClient !== undefined) {
          const targetTurn = targetSession.turns.find((t) => t.id === turnId);
          if (targetTurn === undefined) {
            return;
          }
          set({ errorMessage: null });
          try {
            const updated = await activeClient.updateSessionTurn(targetSession.id, turnId, {
              status: 'Done',
              add_output: null,
              add_activity: `Completed ${targetTurn.title}`,
            });
            set((state) => ({ sessions: upsertSessionInList(state.sessions, updated) }));
            useAttentionStore.getState().dropItem(item.id);
            return;
          } catch (err: unknown) {
            if (err instanceof Spec002ApiError && err.status === 409) {
              set({ errorMessage: null });
              useAttentionStore.getState().dropItem(item.id);
              if (isGateOpenConflict(err) && activeClient.decideGate !== undefined) {
                await get().loadGates(activeClient);
              }
              const fresh = await activeClient.getSession(targetSession.id).catch(() => null);
              if (fresh !== null) set((state) => ({ sessions: putSessionRead(state.sessions, fresh) }));
              return;
            }
            const msg = extractErrorMessage(err);
            set({ errorMessage: msg });
            throw new Error(msg, { cause: err });
          }
        }
        const updated = await get().executeOrAdvanceTurn(targetSession.id, turnId, null);
        if (updated !== null) {
          useAttentionStore.getState().dropItem(item.id);
        }
        return;
      }

      // A card is approved only at its gate, handled above; with none open nothing waits on it.
      if (item.card_code !== null && item.card_code !== undefined) {
        set({ errorMessage: `Nothing waits for your approval on ${item.card_code} now.` });
      }
    },

    async retryTurn(
      sessionId: SessionId,
      turnId: TurnId,
      client?: Spec003ApiClient,
    ): Promise<boolean> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient?.retrySessionTurn === undefined) {
        set({ errorMessage: 'Retrying a turn needs the Prometheon daemon.' });
        return false;
      }
      set({ errorMessage: null });
      try {
        await activeClient.retrySessionTurn(sessionId, turnId);
        const fresh = await activeClient.getSession(sessionId);
        set((state) => ({ sessions: putSessionRead(state.sessions, fresh) }));
        return true;
      } catch (err: unknown) {
        set({ errorMessage: extractErrorMessage(err) });
        return false;
      }
    },

    async answerSpecCheck(
      sessionId: SessionId,
      turnId: TurnId,
      answer: SpecCheckAnswer,
      client?: Spec003ApiClient,
    ): Promise<boolean> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient?.answerSpecCheck === undefined) {
        set({ errorMessage: 'Answering a check needs the Prometheon daemon.' });
        return false;
      }
      set({ errorMessage: null });
      try {
        const fresh = await activeClient.answerSpecCheck(sessionId, turnId, answer);
        set((state) => ({ sessions: upsertSessionInList(state.sessions, fresh) }));
        return true;
      } catch (err: unknown) {
        set({ errorMessage: extractErrorMessage(err) });
        return false;
      }
    },

    async controlSession(
      sessionId: SessionId,
      action: SessionControlAction,
      client?: Spec003ApiClient,
    ): Promise<boolean> {
      const activeClient = client ?? get().client ?? undefined;
      set({ errorMessage: null, lastControlConflict: false });
      if (activeClient?.controlSession !== undefined) {
        try {
          const fresh = await activeClient.controlSession(sessionId, action);
          set((state) => ({
            sessions: upsertSessionInList(state.sessions, fresh),
            // A session the person resumed, cancelled or finished no longer waits after the restart.
            recoveryBanner: state.recoveryBanner === null || action === 'pause' || action === 'stop-now'
              ? state.recoveryBanner
              : { ...state.recoveryBanner, sessions: state.recoveryBanner.sessions.filter((n) => n.session_id !== sessionId) },
          }));
          return true;
        } catch (err: unknown) {
          if (useDisclaimerStore.getState().promptIfRequired(err)) {
            return false;
          }
          const lastControlConflict = err instanceof Spec002ApiError && err.status === 409;
          set({ errorMessage: extractErrorMessage(err), lastControlConflict });
          return false;
        }
      }
      const target = get().sessions.find((s) => s.id === sessionId);
      if (target === undefined) return false;
      const next = applySessionControlLocally(target, action, Date.now());
      set((state) => ({ sessions: upsertSessionInList(state.sessions, next) }));
      return true;
    },

    watchSession(sessionId: SessionId): () => void {
      let released = false;
      const release = (): void => {
        const watch = sessionWatches.get(sessionId);
        if (released || watch === undefined) return;
        released = true;
        watch.count -= 1;
        if (watch.count === 0) {
          sessionWatches.delete(sessionId);
          watch.stop();
          // The list kept this session as last read while it was followed: read the list again.
          queueGlobalListRead?.();
        }
      };
      const existing = sessionWatches.get(sessionId);
      if (existing !== undefined) {
        existing.count += 1;
        return release;
      }
      const client = get().client;
      if (client === null || client.connectSessionEvents === undefined) {
        return (): void => {};
      }
      let stopped = false;
      let refreshing = false;
      let again = false;
      let refreshQueued = false;
      let cancelRefreshFrame: (() => void) | null = null;
      const refresh = async (): Promise<void> => {
        if (stopped) return;
        if (refreshing) {
          again = true;
          return;
        }
        refreshing = true;
        try {
          do {
            again = false;
            // Told its project, the daemon looks in that folder only: a 404 then means gone.
            const projectId = get().sessions.find((s) => s.id === sessionId)?.project_id ?? null;
            const fresh = await client.getSession(sessionId, projectId);
            if (stopped) return;
            set((state) => (state.sessions.some((s) => s.id === fresh.id) ? { sessions: putSessionRead(state.sessions, fresh) } : {}));
          } while (again);
        } catch (err: unknown) {
          if (stopped) return;
          if (err instanceof Spec002ApiError && err.status === 404) {
            // The session is gone (deleted elsewhere): it leaves the list, and its page closes.
            set((state) => ({ sessions: state.sessions.filter((s) => s.id !== sessionId) }));
            leaveGoneSession(sessionId);
            return;
          }
          // The session stays as last read; the reason shows, as a lasting failure would otherwise go unseen.
          set({ errorMessage: extractErrorMessage(err) });
        } finally {
          refreshing = false;
        }
      };
      // Every event of one frame (a burst of card moves, a step's run starting) makes one read.
      const queueRefresh = (): void => {
        if (stopped || refreshQueued) return;
        refreshQueued = true;
        cancelRefreshFrame = nextFrame(() => {
          cancelRefreshFrame = null;
          refreshQueued = false;
          if (!stopped) void refresh();
        });
      };
      let pendingMoves: Readonly<Record<CardId, CardMove>> | null = null;
      let cancelMovesFrame: (() => void) | null = null;
      const flushMoves = (): void => {
        cancelMovesFrame = null;
        const batch = pendingMoves;
        pendingMoves = null;
        if (!stopped && batch !== null) {
          set((state) => ({ cardMoves: { ...state.cardMoves, [sessionId]: { ...state.cardMoves[sessionId], ...batch } } }));
        }
      };
      const stop = client.connectSessionEvents(sessionId, {
        onEvent: (frame) => {
          if (stopped || frame.stream !== 'session') return;
          const change = frame.queue;
          if (change !== undefined || QUEUE_CLEARING_EVENT_TYPES.has(frame.type)) {
            set((state) => ({
              queuedNodes: {
                ...state.queuedNodes,
                [sessionId]: change === undefined ? [] : applyQueueChange(state.queuedNodes[sessionId] ?? [], change),
              },
            }));
          }
          const identity = frame.identityChanged;
          if (identity !== undefined) {
            set((state) => ({
              identityChanges: {
                ...state.identityChanges,
                [sessionId]: { ...state.identityChanges[sessionId], [identity.folderId]: identity.source },
              },
            }));
          }
          // The log read again on connect brings many moves: they reach the Board together, once a frame.
          const moved = frame.cardMoved;
          if (moved !== undefined) {
            if (pendingMoves === null) cancelMovesFrame = nextFrame(flushMoves);
            pendingMoves = { ...pendingMoves, [moved.cardId]: moved };
          }
          if (PIPELINE_EVENT_TYPES.has(frame.type)) set((state) => ({ treeEvents: { ...state.treeEvents, [sessionId]: (state.treeEvents[sessionId] ?? 0) + 1 } }));
          // A move in line changes nothing else of the session; every other event may.
          if (frame.type === 'node_queue_updated') return;
          queueRefresh();
          if (frame.type.startsWith('breakpoint_') || frame.type === 'session_finished') void get().loadHeldBreakpoints(sessionId, client);
          if (DELIVERY_EVENT_TYPES.has(frame.type) && get().deliveries[sessionId] !== undefined) void get().loadDeliveryStatus(sessionId, client);
        },
      });
      sessionWatches.set(sessionId, {
        count: 1,
        readAgain: queueRefresh,
        stop: (): void => {
          stopped = true;
          cancelRefreshFrame?.();
          cancelRefreshFrame = null;
          refreshQueued = false;
          cancelMovesFrame?.();
          cancelMovesFrame = null;
          pendingMoves = null;
          again = false;
          stop();
        },
      });
      return release;
    },

    focusBoardCard(sessionId: SessionId, code: string | null): void {
      set((state) => ({ boardCardFocus: { ...state.boardCardFocus, [sessionId]: code } }));
    },

    watchGlobalSessions(): () => void {
      let released = false;
      const release = (): void => {
        if (released || globalSessionWatch === null) return;
        released = true;
        globalSessionWatch.count -= 1;
        if (globalSessionWatch.count === 0) { const stop = globalSessionWatch.stop; globalSessionWatch = null; stop(); }
      };
      if (globalSessionWatch !== null) { globalSessionWatch.count += 1; return release; }
      const streamClient = get().eventStreamClient;
      if (streamClient === null) return (): void => {};
      let stopped = false;
      let refreshing = false, again = false, refreshQueued = false;
      let cancelRefreshFrame: (() => void) | null = null;
      // A quiet read: the list's loading and error stay as they are (pages do not blink for it),
      // and an answer older than a `loadSessions` started meanwhile, or than a reset, is dropped.
      const refreshAll = async (): Promise<void> => {
        const activeClient = get().client;
        if (stopped || activeClient === null) return;
        if (refreshing) { again = true; return; }
        refreshing = true;
        try {
          do {
            again = false;
            const started = nextReadTicket;
            const fetched = await activeClient.listSessions().catch(() => null);
            if (stopped) return;
            if (fetched !== null && sessionListRead <= started) {
              // The list answers again: the error a failed `loadSessions` left goes, only while it
              // is still the one shown.
              const listError = sessionListError;
              sessionListError = null;
              set((state) => {
                const cleared = listError !== null && state.errorMessage === listError ? { errorMessage: null } : {};
                const merged = mergeWatchedSessionList(state.sessions, fetched, (id) => sessionWatches.has(id));
                return merged === null ? cleared : { ...cleared, sessions: merged };
              });
              // A followed session the list left out may be gone (deleted elsewhere), or in a
              // folder that cannot be opened now: its own read tells (404 closes it).
              const listed = new Set(fetched.map((session) => session.id));
              for (const [id, watch] of sessionWatches) if (!listed.has(id)) watch.readAgain?.();
            }
          } while (again);
        }
        finally { refreshing = false; }
      };
      const queueGlobalRefresh = (): void => {
        if (stopped || get().client === null || refreshQueued) return;
        refreshQueued = true;
        cancelRefreshFrame = nextFrame(() => {
          cancelRefreshFrame = null;
          refreshQueued = false;
          if (!stopped) void refreshAll();
        });
      };
      const stop = streamClient.subscribeGlobal({
        onEvent: (frame): void => {
          if (stopped || frame.stream !== 'session') return;
          set((state) => { const patched = applyGlobalSessionEvent(state.sessions, frame); return patched === null ? {} : { sessions: patched }; });
          // An agent's start or end (for the watch wall) changes no session of the list.
          if (frame.eventType !== 'node_queue_updated' && frame.eventType !== 'invocation_started' && frame.eventType !== 'invocation_finished') queueGlobalRefresh();
        },
        onLagged: (): void => {
          if (!stopped) queueGlobalRefresh();
        },
      });
      // What waits for the person rides on the same socket (D2); the open gates follow its lists.
      const attentionReader: AttentionReader = {
        listAttention: () => get().client?.listAttention() ?? Promise.reject(new Error('No daemon client.')),
      };
      const stopAttention = useAttentionStore.getState().watch(attentionReader, streamClient);
      const stopGates = useAttentionStore.subscribe((next, prev) => {
        if (!stopped && next.loaded && next.items !== prev.items) set({ gates: openGatesOf(next.items) });
      });
      queueGlobalListRead = queueGlobalRefresh;
      globalSessionWatch = {
        count: 1,
        stop: (): void => {
          stopped = true;
          if (queueGlobalListRead === queueGlobalRefresh) queueGlobalListRead = null;
          cancelRefreshFrame?.();
          cancelRefreshFrame = null;
          refreshQueued = false;
          again = false;
          stopGates();
          stopAttention();
          stop();
        },
      };
      return release;
    },

    followInvocation(sessionId: SessionId, invocationId: string): () => void {
      const streamClient = get().eventStreamClient;
      if (streamClient === null) return (): void => {};
      const key = `${sessionId}\0${invocationId}`;
      const prev = invocationFollowCounts.get(key) ?? 0;
      invocationFollowCounts.set(key, prev + 1);
      if (prev === 0) streamClient.follow(sessionId, invocationId);
      let released = false;
      return (): void => {
        if (released) return;
        released = true;
        const current = invocationFollowCounts.get(key);
        if (current === undefined) return;
        if (current <= 1) { invocationFollowCounts.delete(key); streamClient.unfollow(sessionId, invocationId); }
        else invocationFollowCounts.set(key, current - 1);
      };
    },

    async loadGates(client?: Spec003ApiClient): Promise<boolean> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient === undefined) return false;
      // One read of what waits for the person: Home lists the same answer, unless a newer frame came first.
      if (!(await useAttentionStore.getState().read(activeClient))) {
        // A failed read keeps the gates shown; a decision on a moved gate answers 409 and reloads.
        set({ gatesReadFailed: true });
        return false;
      }
      const gates = openGatesOf(useAttentionStore.getState().items);
      // A notice about a gate that is no longer open has nothing left to explain.
      set((state) => ({
        gates,
        gatesReadFailed: false,
        gateNotice: state.gateNotice !== null && gates.some((g) => g.gate_id === state.gateNotice?.gateId) ? state.gateNotice : null,
      }));
      return true;
    },

    async decideGate(
      gate: OpenGate,
      decision: GateDecision,
      client?: Spec003ApiClient,
      options?: { readonly confirmOpenComments?: boolean | undefined },
    ): Promise<boolean> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient?.decideGate === undefined || activeClient.selectGateCards === undefined) {
        const msg = 'Deciding a gate needs the Prometheon daemon.';
        set({ errorMessage: msg, lastGateError: msg, lastGateConflictReason: null });
        return false;
      }
      set({ errorMessage: null, gateNotice: null, lastGateError: null, lastGateConflictReason: null });
      const expected_version = gate.version;
      // The round the person sees the session in: a decision from an earlier round is refused.
      const round = get().sessions.find((s) => s.id === gate.session_id)?.current_round;
      const seen = round === undefined ? {} : { round };
      let ok = true;
      let keepOpen = false;
      try {
        if (decision.decision === 'select') {
          await activeClient.selectGateCards(gate.session_id, gate.gate_id, { expected_version, card_ids: decision.item_ids, ...seen });
        } else {
          const req: GateDecisionRequest = options?.confirmOpenComments === true
            ? { expected_version, decision, confirm_open_comments: true, ...seen }
            : { expected_version, decision, ...seen };
          await activeClient.decideGate(gate.session_id, gate.gate_id, req);
        }
      } catch (err: unknown) {
        ok = false;
        if (!(err instanceof GateConflictError) || err.conflict.reason === 'wrong_kind') {
          const msg = extractErrorMessage(err);
          set({
            errorMessage: msg,
            lastGateError: msg,
            lastGateConflictReason: err instanceof GateConflictError ? err.conflict.reason : null,
          });
          return false;
        }
        const stale = err.conflict.reason === 'stale' || err.conflict.reason === 'gate_round_stale';
        keepOpen = stale || err.conflict.reason === 'open_comments';
        set({
          lastGateError: err.conflict.error,
          lastGateConflictReason: err.conflict.reason,
          ...(stale ? { gateNotice: { gateId: gate.gate_id, text: 'This decision changed while you were looking; here it is again.' } } : {}),
        });
      }
      if (!keepOpen) set((state) => ({ gates: (state.gates ?? []).filter((g) => g.gate_id !== gate.gate_id) }));
      await get().loadGates(activeClient);
      try {
        const fresh = await activeClient.getSession(gate.session_id);
        set((state) => ({ sessions: putSessionRead(state.sessions, fresh) }));
      } catch (err: unknown) {
        set({ errorMessage: extractErrorMessage(err) });
      }
      return ok;
    },

    clearGateNotice(): void {
      set({ gateNotice: null });
    },

    openCardDiff(sessionId: SessionId, cardId: CardId, path?: string): void {
      set({ cardDiff: { sessionId, cardId, expanded: false, ...(path === undefined ? {} : { path }) } });
    },

    expandCardDiff(expanded: boolean): void {
      set((state) => (state.cardDiff === null ? {} : { cardDiff: { ...state.cardDiff, expanded } }));
    },

    forgetCardDiffPath(): void {
      set((state) => {
        const open = state.cardDiff;
        return open?.path === undefined ? {} : { cardDiff: { sessionId: open.sessionId, cardId: open.cardId, expanded: open.expanded } };
      });
    },

    closeCardDiff(): void {
      set({ cardDiff: null });
    },

    async recoveryAction(action: RecoveryAction, client?: RecoveryClient): Promise<string | null> {
      const c = client ?? get().client ?? undefined;
      const refresh = async (call: (() => Promise<RecoveryBannerSummary>) | undefined): Promise<void> => {
        if (call === undefined) return;
        const banner = await call();
        const done = banner.sessions.length === 0 && !banner.triggers_suspended;
        set((s) => ({ recoveryBanner: banner, emergencyStopReport: done ? null : s.emergencyStopReport }));
      };
      if (action === 'emergency-stop') {
        if (c?.emergencyStop === undefined) return 'The daemon cannot be reached to stop everything.';
        try {
          set({ emergencyStopReport: await c.emergencyStop() });
        } catch (err: unknown) {
          return extractErrorMessage(err);
        }
        // The stop succeeded once the daemon answered: a strip or list that cannot be read
        // again now keeps its last copy, and the stop is not reported as failed.
        try {
          await refresh(c.getRecoveryBanner);
        } catch {
          // The strip reads the banner again on its next load.
        }
        await get().loadSessions();
        return null;
      }
      try {
        await refresh(action === 'resume-all' ? c?.resumeAllStopped
          : action === 'dismiss' ? c?.dismissRecoveryBanner
          : action === 'resume-triggers' ? c?.resumeTriggers
          : c?.getRecoveryBanner);
      } catch (err: unknown) {
        // The disclaimer dialog says it all; the strip adds no error line.
        return useDisclaimerStore.getState().promptIfRequired(err) ? null : extractErrorMessage(err);
      }
      // Resumed sessions changed status: the lists everywhere show them again.
      if (action === 'resume-all') await get().loadSessions();
      return null;
    },

    async setBreakpoints(sessionId: SessionId, targets: readonly BreakpointTarget[], stepMode?: boolean, client?: Spec003ApiClient): Promise<boolean> {
      const activeClient = client ?? get().client ?? undefined;
      const step = stepMode === undefined ? {} : { step_mode: stepMode };
      set({ errorMessage: null });
      if (activeClient?.setSessionBreakpoints === undefined) {
        set((state) => ({ sessions: state.sessions.map((s) => (s.id === sessionId ? { ...s, breakpoints: [...targets], ...step } : s)) }));
        return true;
      }
      try {
        const fresh = await activeClient.setSessionBreakpoints(sessionId, { breakpoints: [...targets], ...step });
        set((state) => ({ sessions: upsertSessionInList(state.sessions, fresh) }));
        return true;
      } catch (err: unknown) {
        set({ errorMessage: extractErrorMessage(err) });
        return false;
      }
    },

    async loadHeldBreakpoints(sessionId: SessionId, client?: Spec003ApiClient): Promise<void> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient?.listHeldBreakpoints === undefined) return;
      const read = ++nextReadTicket;
      heldBreakpointReads.set(sessionId, read);
      try {
        const held = await activeClient.listHeldBreakpoints(sessionId);
        if (heldBreakpointReads.get(sessionId) === read) {
          set((state) => ({ heldBreakpoints: { ...state.heldBreakpoints, [sessionId]: held } }));
        }
      } catch {
        // A failed read keeps the holds shown; a late decision answers 409 and reads again.
      }
    },

    async resolveBreakpoint(sessionId: SessionId, breakpointId: string, action: BreakpointActionRequest, client?: Spec003ApiClient): Promise<string | null> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient?.resolveBreakpoint === undefined) return 'Deciding at a pause needs the Prometheon daemon.';
      set({ breakpointNotice: null });
      try {
        await activeClient.resolveBreakpoint(sessionId, breakpointId, action);
        set((state) => ({
          heldBreakpoints: { ...state.heldBreakpoints, [sessionId]: (state.heldBreakpoints[sessionId] ?? []).filter((h) => h.breakpoint_id !== breakpointId) },
        }));
      } catch (err: unknown) {
        if (!(err instanceof Spec002ApiError) || err.status !== 409) return extractErrorMessage(err);
        set({ breakpointNotice: 'This step is no longer waiting here. Resume the session to decide, or look again below.' });
      }
      await get().loadHeldBreakpoints(sessionId, activeClient);
      return null;
    },

    focusBreakpoint(breakpointId: string | null): void {
      set({ focusedBreakpointId: breakpointId });
    },

    clearError(): void {
      set({ errorMessage: null, ownerRouteRefusal: null, lastControlConflict: false });
    },

    async loadDeliveryStatus(sessionId: SessionId, client?: Spec003ApiClient): Promise<void> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient?.getDeliveryStatus === undefined) {
        patchDelivery(sessionId, { error: NO_DAEMON });
        return;
      }
      // Known from the first ask on, so events during the first read already ask again.
      if (get().deliveries[sessionId] === undefined) patchDelivery(sessionId, {});
      // One read at a time: a read asked for meanwhile runs after it, so an older answer never lands last.
      const running = deliveryReads.get(sessionId);
      if (running !== undefined) {
        running.again = true;
        return running.done;
      }
      const getStatus = activeClient.getDeliveryStatus.bind(activeClient);
      const read = { again: false, done: Promise.resolve() };
      deliveryReads.set(sessionId, read);
      read.done = (async (): Promise<void> => {
        try {
          do {
            read.again = false;
            try {
              patchDelivery(sessionId, { folders: await getStatus(sessionId), error: null });
            } catch (err: unknown) {
              patchDelivery(sessionId, { error: extractErrorMessage(err) });
            }
          } while (read.again);
        } finally {
          // Only this read's own entry: after a reset a newer read may hold the session.
          if (deliveryReads.get(sessionId) === read) deliveryReads.delete(sessionId);
        }
      })();
      return read.done;
    },

    async deliverSession(sessionId: SessionId, client?: Spec003ApiClient): Promise<DeliveryActionResult> {
      const activeClient = client ?? get().client ?? undefined;
      return runDeliveryAction(sessionId, activeClient, async () => {
        if (activeClient?.deliverSession === undefined) throw new Error(NO_DAEMON);
        const resp = await activeClient.deliverSession(sessionId);
        const folders = get().deliveries[sessionId]?.folders ?? null;
        return deliverNotice(resp, folders === null ? null : new Set(folders.map((f) => f.folder_id)));
      });
    },

    async bringTargetIn(sessionId: SessionId, folderId: string, client?: Spec003ApiClient): Promise<void> {
      const activeClient = client ?? get().client ?? undefined;
      await runDeliveryAction(sessionId, activeClient, async () => {
        if (activeClient?.bringTargetIn === undefined) throw new Error(NO_DAEMON);
        const outcome = await activeClient.bringTargetIn(sessionId, folderId);
        return mergeNotice(outcome, get().sessions.find((s) => s.id === sessionId)?.delivery_policy);
      });
    },

    async setDeliveryTiming(sessionId: SessionId, policy: DeliveryPolicy, client?: Spec003ApiClient): Promise<void> {
      const activeClient = client ?? get().client ?? undefined;
      // The refusal is shown on the bar only, never also as the session-wide error.
      await runDeliveryAction(sessionId, activeClient, async () => {
        const target = get().sessions.find((s) => s.id === sessionId);
        const saved = activeClient === undefined
          ? (target === undefined ? undefined : { ...target, delivery_policy: policy })
          : await activeClient.updateSession(sessionId, { delivery_policy: policy });
        if (saved !== undefined) set((state) => ({ sessions: upsertSessionInList(state.sessions, saved) }));
        return null;
      });
    },

    async setCardsAtOnce(sessionId: SessionId, count: number | null, client?: Spec003ApiClient): Promise<string | null> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient === undefined) return 'Choosing how many cards run at once needs the Prometheon service.';
      try {
        const req = count === null ? { reset_max_parallel_cards: true } : { max_parallel_cards: count };
        const saved = await activeClient.updateSession(sessionId, req);
        set((state) => ({ sessions: upsertSessionInList(state.sessions, saved) }));
        return null;
      } catch (err: unknown) {
        return refusalSentence(err);
      }
    },

    async saveCard(sessionId: SessionId, cardId: CardId, req: UpdateSessionCardRequest, client?: Spec003ApiClient): Promise<string | null> {
      const activeClient = client ?? get().client ?? undefined;
      if (activeClient === undefined) return 'Changing a card needs the Prometheon service.';
      try {
        const saved = await activeClient.updateSessionCard(sessionId, cardId, req);
        set((state) => ({ sessions: upsertSessionInList(state.sessions, saved) }));
        return null;
      } catch (err: unknown) {
        return refusalSentence(err);
      }
    },

    setTakeBackClient(takeBackClient: TakeBackApiClient | null): void {
      set({ takeBackClient });
    },

    async takeBackDelivery(sessionId: SessionId, deliveryId: DeliveryId): Promise<RefusalText | null> {
      const takeBack = get().takeBackClient;
      if (takeBack === null) return { code: 'no_daemon', said: '', detail: null };
      try {
        await takeBack.takeBack(sessionId, deliveryId);
      } catch (err: unknown) {
        return refusalText(err, parseTakeBackRefusal(err));
      }
      const client = get().client;
      if (client !== null) {
        // The take-back happened: a failed read here only leaves the old board until the next event.
        await client.getSession(sessionId).then((fresh) => {
          set((state) => ({ sessions: putSessionRead(state.sessions, fresh) }));
        }).catch(() => undefined);
        if (client.getDeliveryStatus !== undefined) await get().loadDeliveryStatus(sessionId, client);
      }
      return null;
    },

    async sendTakenBackToBacklog(sessionId: SessionId, cardIds?: readonly CardId[]): Promise<RefusalText | null> {
      const takeBack = get().takeBackClient;
      if (takeBack === null) return { code: 'no_daemon', said: '', detail: null };
      try {
        const saved = await takeBack.requeueTakenBack(sessionId, cardIds);
        set((state) => ({ sessions: upsertSessionInList(state.sessions, saved) }));
        return null;
      } catch (err: unknown) {
        return refusalText(err, parseBackToBacklogRefusal(err));
      }
    },

    async loadPlan(sessionId: SessionId, client?: Spec003ApiClient): Promise<string | null> {
      const active = client ?? get().client;
      if (active?.getSessionPlan === undefined) return 'The plan needs the Prometheon daemon.';
      const read = ++nextReadTicket;
      planReads.set(sessionId, read);
      try {
        const plan = await active.getSessionPlan(sessionId);
        if (planReads.get(sessionId) === read) set((state) => ({ plans: { ...state.plans, [sessionId]: plan } }));
        return null;
      } catch (err: unknown) {
        return planReads.get(sessionId) === read ? extractErrorMessage(err) : null;
      }
    },

    async loadOwnerRoutes(sessionId: SessionId, folderId: string | null, client?: Spec003ApiClient): Promise<void> {
      const active = client ?? get().client;
      const key = ownerRoutesKey(sessionId, folderId);
      const read = ++nextReadTicket;
      ownerRouteReads.set(key, read);
      ownersCheckedReads.set(sessionId, read);
      const answer = await active?.getSessionRoutes?.(sessionId, folderId).then((r) => r, () => null) ?? null;
      const isLatestRoute = ownerRouteReads.get(key) === read;
      const isLatestChecked = ownersCheckedReads.get(sessionId) === read;
      if (!isLatestRoute && !isLatestChecked) return;
      if (answer === null) {
        if (isLatestRoute) {
          set((state) => ({ ownerRoutes: { ...state.ownerRoutes, [key]: [] } }));
        }
        return;
      }
      set((state) => ({
        ...(isLatestRoute ? { ownerRoutes: { ...state.ownerRoutes, [key]: answer.routes } } : {}),
        ...(isLatestChecked ? { ownersChecked: { ...state.ownersChecked, [sessionId]: answer.owners_checked === true } } : {}),
      }));
    },

    async editCardDependency(sessionId: SessionId, cardId: CardId, code: string, remove: boolean, client?: Spec003ApiClient): Promise<string | null> {
      const active = client ?? get().client;
      if (active?.addCardDependency === undefined || active.removeCardDependency === undefined) return 'Changing what a card waits for needs the Prometheon daemon.';
      try {
        const updated = remove ? await active.removeCardDependency(sessionId, cardId, code) : await active.addCardDependency(sessionId, cardId, code);
        set((state) => ({ sessions: upsertSessionInList(state.sessions, updated) }));
        return null;
      } catch (err: unknown) {
        // A generic detail ("Card group validation failed") says less than the field that failed.
        const first = err instanceof Spec002ApiError ? err.fields[0]?.message : undefined;
        return first !== undefined && first.trim() !== '' ? first : extractErrorMessage(err);
      }
    },

    reset(): void {
      for (const watch of sessionWatches.values()) watch.stop();
      sessionWatches.clear();
      if (globalSessionWatch !== null) {
        globalSessionWatch.stop();
        globalSessionWatch = null;
      }
      useAttentionStore.getState().reset();
      invocationFollowCounts.clear();
      deliveryReads.clear();
      sessionListRead = ++nextReadTicket;
      sessionListError = null;
      planReads.clear();
      heldBreakpointReads.clear();
      ownerRouteReads.clear();
      ownersCheckedReads.clear();
      set(createInitialData());
    },
    };
  });
