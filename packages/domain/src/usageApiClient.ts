import type {
  BoardColumn, ColumnDuration, ConsultCell, GateWaitTime, InvocationRecord, ReportedTokens, SessionUsageReport, UsageTotals,
} from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString,
  expectStringArray, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** `GET /api/sessions/{id}/usage`: a session's usage, summed in SQL by the daemon. */
export interface UsageApiClient {
  readonly sessionUsage: (sessionId: string) => Promise<SessionUsageReport>;
}

/** How a count no CLI reported reads: never as 0. */
export const NOT_REPORTED = 'not reported';

/** A reported count in `format`, or "not reported". */
export function formatReported(value: number | null | undefined, format: (n: number) => string): string {
  return value == null ? NOT_REPORTED : format(value);
}

/**
 * The tokens a run counted, for a line that shows one total: what it counted when above 0, and
 * `null` ("not reported") when it counted none and its record says a count was never reported.
 * A record without reported counts (`undefined`) keeps the count as it is.
 */
export function shownTotal(counted: number, reported: ReportedTokens | null | undefined): number | null {
  return counted === 0 && reported != null && reportedTotal(reported) === null ? null : counted;
}

/** One count as a record keeps it: what it counted, or `null` when it counted none and the CLI never reported it. */
export function shownCount(counted: number, reported: number | null | undefined): number | null {
  return counted === 0 && reported === null ? null : counted;
}

/**
 * An invocation's tokens for one total: as {@link shownTotal} reads its usage record; a record kept before usage
 * records were says "not reported" only when it is incomplete and counted none.
 */
export function invocationTotal(inv: InvocationRecord): number | null {
  const counted = inv.input_tokens + inv.output_tokens;
  return inv.reported_tokens === undefined
    ? (counted === 0 && inv.incomplete_metrics ? null : counted)
    : shownTotal(counted, inv.reported_tokens);
}

/** Input plus output, when both were reported; with one missing the sum would fall short. */
export function reportedTotal(tokens: ReportedTokens): number | null {
  return tokens.input_tokens == null || tokens.output_tokens == null ? null : tokens.input_tokens + tokens.output_tokens;
}

/** The counts a record reported, each `null` when not reported. */
export function parseReportedTokens(value: unknown, field: string): ReportedTokens {
  const rec = expectRecord(value, field);
  return {
    input_tokens: expectNullableNumber(rec['input_tokens'], `${field}.input_tokens`),
    output_tokens: expectNullableNumber(rec['output_tokens'], `${field}.output_tokens`),
    cached_tokens: expectNullableNumber(rec['cached_tokens'], `${field}.cached_tokens`),
  };
}

function parseTotals(value: unknown, field: string): UsageTotals {
  const rec = expectRecord(value, field);
  const n = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  return {
    key: expectNullableString(rec['key'], `${field}.key`),
    invocations: n('invocations'),
    tokens: parseReportedTokens(rec['tokens'], `${field}.tokens`),
    input_not_reported: n('input_not_reported'),
    output_not_reported: n('output_not_reported'),
    cached_not_reported: n('cached_not_reported'),
    duration_ms: n('duration_ms'),
    tool_calls: expectNullableNumber(rec['tool_calls'], `${field}.tool_calls`),
    checked_outputs: n('checked_outputs'),
    valid_outputs: n('valid_outputs'),
    limit_hits: n('limit_hits'),
  };
}

const COLUMNS: readonly BoardColumn[] = ['Backlog', 'InProgress', 'ToTest', 'HumanReview', 'Done', 'Blocked'];

function parseColumn(value: unknown, field: string): ColumnDuration {
  const rec = expectRecord(value, field);
  const column = COLUMNS.find((c) => c === rec['column']);
  if (column === undefined) throw new Error(`${field}.column is not a board column`);
  return { column, duration_ms: expectNumber(rec['duration_ms'], `${field}.duration_ms`), cards: expectNumber(rec['cards'], `${field}.cards`) };
}

function parseConsult(value: unknown, field: string): ConsultCell {
  const rec = expectRecord(value, field);
  return {
    asker_agent_id: expectString(rec['asker_agent_id'], `${field}.asker_agent_id`),
    target_agent_id: expectString(rec['target_agent_id'], `${field}.target_agent_id`),
    consults: expectNumber(rec['consults'], `${field}.consults`),
    tokens: parseReportedTokens(rec['tokens'], `${field}.tokens`),
  };
}

function parseGate(value: unknown, field: string): GateWaitTime {
  const rec = expectRecord(value, field);
  return {
    gate_id: expectString(rec['gate_id'], `${field}.gate_id`),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    card_id: expectNullableString(rec['card_id'], `${field}.card_id`),
    waited_ms: expectNumber(rec['waited_ms'], `${field}.waited_ms`),
    open: expectBoolean(rec['open'], `${field}.open`),
  };
}

export function parseSessionUsageReport(raw: unknown, field = 'SessionUsageReport'): SessionUsageReport {
  const rec = expectRecord(raw, field);
  const list = <T,>(key: string, parse: (v: unknown, f: string) => T): T[] =>
    expectArray(rec[key], `${field}.${key}`).map((v, i) => parse(v, `${field}.${key}[${String(i)}]`));
  return {
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    totals: parseTotals(rec['totals'], `${field}.totals`),
    incomplete_agents: expectStringArray(rec['incomplete_agents'], `${field}.incomplete_agents`),
    by_agent: list('by_agent', parseTotals),
    by_harness: list('by_harness', parseTotals),
    by_turn: list('by_turn', parseTotals),
    by_round: list('by_round', parseTotals),
    top_cards: list('top_cards', parseTotals),
    consults: list('consults', parseConsult),
    column_durations: list('column_durations', parseColumn),
    gate_waits: list('gate_waits', parseGate),
  };
}

export function createUsageApiClient(baseUrl: string): UsageApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  return {
    sessionUsage: (sessionId) => fetchJson(
      `${root}/sessions/${encodeURIComponent(sessionId)}/usage`, { method: 'GET' }, (raw) => parseSessionUsageReport(raw),
    ),
  };
}
