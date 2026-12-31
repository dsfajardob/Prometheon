import type {
  ActivityFeedItem, ActivityKind, AttentionChangedFrame, AttentionItem, AttentionKind, AttentionSnapshot,
} from '@prometheon/contracts';
import { expectArray, expectNullableString, expectNumber, expectRecord, expectString, expectStringArray } from './wireHelpers';
import { parseOpenGate } from './wireParsers';
import { parseFailureInfo } from './failureWire';

/**
 * A row of "Needs you" as the client holds it: the daemon's item, whose `kind` is null when a
 * newer daemon sent a kind this build does not know. Its sentence and its button word are the
 * daemon's, so such a row is still shown, never dropped.
 */
export type AttentionRow = Omit<AttentionItem, 'kind'> & { kind: AttentionKind | null };

/** A row of "What happened" as held: `kind` is null for a kind this build does not know. */
export type ActivityRow = Omit<ActivityFeedItem, 'kind'> & { kind: ActivityKind | null };

type Held<T> = T extends ActivityFeedItem ? ActivityRow : T extends AttentionItem ? AttentionRow : never;

/** `AttentionSnapshot` as held: the daemon's lists, in its order, with the rows above. */
export type AttentionLists = { readonly [K in keyof AttentionSnapshot]: readonly Held<AttentionSnapshot[K][number]>[] };

/** The `attention.changed` frame of `/ws/global` as held: the whole new snapshot. */
export type AttentionFrame = Omit<AttentionChangedFrame, 'attention'> & { readonly attention: AttentionLists };

function parseAttentionKind(value: unknown): AttentionKind | null {
  switch (value) {
    case 'HumanReviewGate':
    case 'TurnWaitingForYou':
    case 'BlockedCard':
    case 'FailedTurn':
    case 'AgentQuestion':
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
      return value;
    default:
      return null;
  }
}

const ATTENTION_OPTIONAL_TEXT = [
  'project_id', 'turn_id', 'card_code', 'trigger_id', 'breakpoint_id', 'reason', 'card_id', 'agent_id', 'harness_id', 'flow_id',
  'top_session_id',
] as const satisfies readonly (keyof AttentionItem)[];

/** One item as the daemon wrote it; a field it left out stays out (never "" or 0). */
export function parseAttentionItem(
  value: unknown,
  field: string = 'AttentionItem',
): AttentionRow {
  const rec = expectRecord(value, field);
  const item: AttentionRow = {
    id: expectString(rec['id'], `${field}.id`),
    kind: parseAttentionKind(rec['kind']),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    session_title: expectString(
      rec['session_title'],
      `${field}.session_title`,
    ),
    project_name: expectString(rec['project_name'], `${field}.project_name`),
    sentence: expectString(rec['sentence'], `${field}.sentence`),
    action_label: expectString(rec['action_label'], `${field}.action_label`),
    waiting_since_utc_ms: expectNumber(
      rec['waiting_since_utc_ms'],
      `${field}.waiting_since_utc_ms`,
    ),
  };
  for (const key of ATTENTION_OPTIONAL_TEXT) {
    if (rec[key] !== undefined) item[key] = expectNullableString(rec[key], `${field}.${key}`);
  }
  if (rec['gate'] !== undefined && rec['gate'] !== null) item.gate = parseOpenGate(rec['gate'], `${field}.gate`);
  // The titles above a session inside, the top first (its path in "Needs you").
  const path = rec['session_path_titles'];
  if (path !== undefined && path !== null) item.session_path_titles = expectStringArray(path, `${field}.session_path_titles`);
  // Why a failed turn failed, for the row to say it in plain words.
  const failure = parseFailureInfo(rec['failure']);
  if (failure !== null) item.failure = failure;
  return item;
}

/** The kind of a row of "What happened", or null for a word this build does not know. */
function parseActivityKind(value: unknown): ActivityKind | null {
  switch (value) {
    case 'session_ended':
    case 'appetite_exceeded':
    case 'delivered':
    case 'decided_for_you':
      return value;
    default:
      return null;
  }
}

const ACTIVITY_OPTIONAL_IDS = ['session_id', 'project_id', 'turn_id'] as const satisfies readonly (keyof ActivityFeedItem)[];

export function parseActivityFeedItem(value: unknown, field: string = 'ActivityFeedItem'): ActivityRow {
  const rec = expectRecord(value, field);
  const row: ActivityRow = {
    id: expectString(rec['id'], `${field}.id`),
    kind: parseActivityKind(rec['kind']),
    sentence: expectString(rec['sentence'], `${field}.sentence`),
    session_title: expectString(rec['session_title'], `${field}.session_title`),
    project_name: expectString(rec['project_name'], `${field}.project_name`),
    at_utc_ms: expectNumber(rec['at_utc_ms'], `${field}.at_utc_ms`),
  };
  // A field the daemon left out stays out: never an empty id.
  for (const key of ACTIVITY_OPTIONAL_IDS) {
    if (rec[key] !== undefined) row[key] = expectNullableString(rec[key], `${field}.${key}`);
  }
  const failure = parseFailureInfo(rec['failure']);
  if (failure !== null) row.failure = failure;
  return row;
}

/** What `GET /api/attention` answers, by hand: each list as sent, in the daemon's order. */
export function parseAttentionSnapshot(value: unknown, field: string = 'AttentionSnapshot'): AttentionLists {
  const rec = expectRecord(value, field);
  const rows = (key: 'items' | 'notices'): AttentionRow[] =>
    expectArray(rec[key], `${field}.${key}`).map((item, i) => parseAttentionItem(item, `${field}.${key}[${String(i)}]`));
  return {
    items: rows('items'),
    notices: rows('notices'),
    activity: expectArray(rec['activity'], `${field}.activity`).map((item, i) => parseActivityFeedItem(item, `${field}.activity[${String(i)}]`)),
  };
}

export function parseAttentionChangedFrame(value: unknown, field: string = 'AttentionChangedFrame'): AttentionFrame {
  const rec = expectRecord(value, field);
  return {
    seq: expectNumber(rec['seq'], `${field}.seq`),
    ts_utc_ms: expectNumber(rec['ts_utc_ms'], `${field}.ts_utc_ms`),
    attention: parseAttentionSnapshot(rec['attention'], `${field}.attention`),
  };
}
