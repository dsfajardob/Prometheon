import type {
  ActivityFeedItem, ActivityKind, AttentionChangedFrame, AttentionItem, AttentionKind, AttentionSnapshot,
} from '@prometheon/contracts';
// spec003ApiClient's `listAttention` reads through `parseAttentionSnapshot` below: the two call
// each other only from inside functions.
import { parseAttentionItem } from './spec003ApiClient';
import { expectArray, expectNullableString, expectNumber, expectRecord, expectString } from './wireHelpers';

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
