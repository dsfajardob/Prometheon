import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  LoginState, ModelPrice, MoneyBreakdown, PlanCliFacts, PlanMeterThresholds, PlanPriceEntry, PlanWindowLevel,
  PlanWindowSample, PlanWindowState, PlanWorthOmitted, PlanWorthResponse, PlanWorthRow, PlanWorthSummary,
  PlansOverviewResponse, PriceSource, ProviderLimitEvent, SessionCostLimit, SessionCostLimitView, UsageTotals,
} from '@prometheon/contracts';
import {
  expectArray, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString, fetchJson,
  normalizeBaseUrl,
} from './wireHelpers';
import type { EventStreamClient } from './eventStreamClient';

/** The daemon's money routes: plan prices, plan worth, a model's price and a session's cost limit. */
export interface PlansApiClient {
  readonly planPrices: () => Promise<PlanPriceEntry[]>;
  /** Replaces the whole list; the daemon refuses a price below 0 or two for one CLI and day. */
  readonly savePlanPrices: (prices: readonly PlanPriceEntry[]) => Promise<PlanPriceEntry[]>;
  /** Each CLI's row, and how many known workspaces could not be read (their runs are left out). */
  readonly planWorth: (fromUtcMs: number, toUtcMs: number) => Promise<PlanWorthResponse>;
  /** Written to the user's harness file, dated today and marked as the user's price. */
  readonly saveModelPrice: (harnessId: string, modelId: string, price: ModelPrice) => Promise<ModelPrice>;
  /** The daemon refuses a limit at or below what the session has billed. */
  readonly saveSessionCostLimit: (sessionId: string, maxBilledUsd: number) => Promise<SessionCostLimit>;
  /** The limit the session is held to and what its billed runs cost so far. */
  readonly sessionCostLimit: (sessionId: string) => Promise<SessionCostLimitView>;
}

/** How money no record priced reads: never as $0. */
export const NOT_PRICED = 'not priced';

const OMITTED: readonly PlanWorthOmitted[] = ['not_whole_months', 'month_not_over', 'filtered', 'no_plan_price', 'not_priced'];
const SOURCES: readonly PriceSource[] = ['provider_list', 'user'];

const list = <T>(raw: unknown, field: string, parse: (v: unknown, f: string) => T): T[] =>
  expectArray(raw, field).map((item, i) => parse(item, `${field}[${String(i)}]`));

function parsePlanPrice(value: unknown, field: string): PlanPriceEntry {
  const rec = expectRecord(value, field);
  return {
    harness_id: expectString(rec['harness_id'], `${field}.harness_id`),
    plan_name: expectString(rec['plan_name'], `${field}.plan_name`),
    monthly_usd: expectNumber(rec['monthly_usd'], `${field}.monthly_usd`),
    effective_from: expectString(rec['effective_from'], `${field}.effective_from`),
  };
}

function parseModelPrice(value: unknown, field: string): ModelPrice {
  const rec = expectRecord(value, field);
  const source = SOURCES.find((s) => s === rec['source']) ?? null;
  return {
    input: expectNumber(rec['input'], `${field}.input`),
    output: expectNumber(rec['output'], `${field}.output`),
    cached_input: expectNullableNumber(rec['cached_input'], `${field}.cached_input`),
    effective_date: expectNullableString(rec['effective_date'], `${field}.effective_date`),
    source,
  };
}

function parseWorthSummary(value: unknown, field: string): PlanWorthSummary {
  const rec = expectRecord(value, field);
  return {
    harness_id: expectString(rec['harness_id'], `${field}.harness_id`),
    plan_usd: expectNullableNumber(rec['plan_usd'], `${field}.plan_usd`),
    api_equivalent_usd: expectNumber(rec['api_equivalent_usd'], `${field}.api_equivalent_usd`),
    unpriced_runs: expectNumber(rec['unpriced_runs'], `${field}.unpriced_runs`),
    period_from_utc_ms: expectNumber(rec['period_from_utc_ms'], `${field}.period_from_utc_ms`),
    period_to_utc_ms: expectNumber(rec['period_to_utc_ms'], `${field}.period_to_utc_ms`),
    multiplier: expectNullableNumber(rec['multiplier'], `${field}.multiplier`),
  };
}

function parseWorthRow(value: unknown, field: string): PlanWorthRow {
  const rec = expectRecord(value, field);
  return {
    harness_id: expectString(rec['harness_id'], `${field}.harness_id`),
    summary: rec['summary'] == null ? null : parseWorthSummary(rec['summary'], `${field}.summary`),
    omitted: OMITTED.find((o) => o === rec['omitted']) ?? null,
  };
}

function parseWorth(value: unknown, field: string): PlanWorthResponse {
  const rec = expectRecord(value, field);
  return {
    rows: list(rec['rows'], `${field}.rows`, parseWorthRow),
    workspaces_left_out: expectNumber(rec['workspaces_left_out'], `${field}.workspaces_left_out`),
  };
}

function parseLimitView(value: unknown, field: string): SessionCostLimitView {
  const rec = expectRecord(value, field);
  return {
    max_billed_usd: expectNullableNumber(rec['max_billed_usd'], `${field}.max_billed_usd`),
    own: rec['own'] === true,
    billed_usd: expectNumber(rec['billed_usd'], `${field}.billed_usd`),
    billed_unpriced_runs: expectNumber(rec['billed_unpriced_runs'], `${field}.billed_unpriced_runs`),
  };
}

/** A totals row's money, as the daemon sums it; a row from an older daemon has none. */
export function parseMoney(value: unknown, field: string): MoneyBreakdown | undefined {
  if (value == null) return undefined;
  const rec = expectRecord(value, field);
  const count = (key: 'billed_priced_runs' | 'billed_unpriced_runs' | 'plan_priced_runs' | 'plan_unpriced_runs'): number =>
    rec[key] == null ? 0 : expectNumber(rec[key], `${field}.${key}`);
  return {
    billed_usd: expectNumber(rec['billed_usd'], `${field}.billed_usd`),
    plan_api_equivalent_usd: expectNumber(rec['plan_api_equivalent_usd'], `${field}.plan_api_equivalent_usd`),
    unpriced_runs: expectNumber(rec['unpriced_runs'], `${field}.unpriced_runs`),
    billed_priced_runs: count('billed_priced_runs'),
    billed_unpriced_runs: count('billed_unpriced_runs'),
    plan_priced_runs: count('plan_priced_runs'),
    plan_unpriced_runs: count('plan_unpriced_runs'),
  };
}


const json = (method: string, body: unknown): RequestInit => ({
  method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
});

export function createPlansApiClient(baseUrl: string): PlansApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  return {
    planPrices: () => fetchJson(`${root}/plans/prices`, { method: 'GET' }, (raw) => list(raw, 'plan_prices', parsePlanPrice)),
    savePlanPrices: (prices) => fetchJson(`${root}/plans/prices`, json('PUT', prices), (raw) => list(raw, 'plan_prices', parsePlanPrice)),
    planWorth: (fromUtcMs, toUtcMs) => fetchJson(
      `${root}/plans/worth?from_utc_ms=${String(fromUtcMs)}&to_utc_ms=${String(toUtcMs)}`,
      { method: 'GET' },
      (raw) => parseWorth(raw, 'plan_worth'),
    ),
    saveModelPrice: (harnessId, modelId, price) => fetchJson(
      `${root}/harnesses/${encodeURIComponent(harnessId)}/models/${encodeURIComponent(modelId)}/price`,
      json('PUT', price),
      (raw) => parseModelPrice(raw, 'price'),
    ),
    saveSessionCostLimit: (sessionId, maxBilledUsd) => fetchJson(
      `${root}/sessions/${encodeURIComponent(sessionId)}/cost-limit`,
      json('PUT', { max_billed_usd: maxBilledUsd }),
      (raw) => ({ max_billed_usd: expectNumber(expectRecord(raw, 'limit')['max_billed_usd'], 'limit.max_billed_usd') }),
    ),
    sessionCostLimit: (sessionId) => fetchJson(
      `${root}/sessions/${encodeURIComponent(sessionId)}/cost-limit`,
      { method: 'GET' },
      (raw) => parseLimitView(raw, 'cost_limit'),
    ),
  };
}

/** Dollars as a screen shows them: cents, or four places under a cent. */
export function formatDollars(amount: number): string {
  if (amount > 0 && amount < 0.01) return `$${amount.toFixed(4)}`;
  return `$${amount.toFixed(2)}`;
}

/** What a totals row's money reads: "not priced" when no record of it was priced, never $0. */
export interface MoneyShown {
  readonly billed: string;
  readonly apiEquivalent: string;
  /** The short notes under the figures: runs left unpriced, billing not confirmed, library tools. */
  readonly notes: readonly string[];
  /** `priced as of <day>` when a catalog price was used. */
  readonly pricedAsOf: string | null;
}

const runs = (n: number): string => (n === 1 ? '1 run' : `${String(n)} runs`);

/** What a money breakdown over `counted` runs reads, with its notes on what it leaves out. */
export interface MoneyFigures {
  readonly billed: string;
  readonly apiEquivalent: string;
  readonly notes: readonly string[];
  /** `false` when runs ran and none of them has a figure: both read "not priced". */
  readonly priced: boolean;
}

/** One figure before it is put in words: an amount, a floor ("at least"), or none at all. */
export type FigureParts =
  | { readonly kind: 'value'; readonly amount: number }
  | { readonly kind: 'at_least'; readonly amount: number }
  | { readonly kind: 'not_priced' }
  | { readonly kind: 'not_reported' };

/** A note under the money figures, before it is put in words: what kind of runs, and how many. */
export interface MoneyNoteParts {
  readonly kind: 'billed_not_fully_priced' | 'plan_not_fully_priced' | 'not_priced';
  readonly runs: number;
}

/** What `moneyFigures` says, as codes and amounts, so a screen can say it in its own language. */
export interface MoneyFigureParts {
  readonly billed: FigureParts;
  readonly apiEquivalent: FigureParts;
  readonly notes: readonly MoneyNoteParts[];
  readonly priced: boolean;
}

/**
 * Money as every screen shows it: $0.00 when nothing ran, "not priced" when runs ran and none has a figure (never $0),
 * "at least" when some runs have none.
 */
export function moneyFigureParts(money: MoneyBreakdown | null | undefined, counted: number): MoneyFigureParts {
  const zero: FigureParts = { kind: 'value', amount: 0 };
  if (money != null && counted === 0) return { billed: zero, apiEquivalent: zero, notes: [], priced: true };
  const noFigure = money != null && money.unpriced_runs >= counted && money.billed_usd <= 0 && money.plan_api_equivalent_usd <= 0;
  if (money == null || counted === 0 || noFigure) {
    return { billed: { kind: 'not_priced' }, apiEquivalent: { kind: 'not_priced' }, notes: [], priced: false };
  }
  const billedUnpriced = money.billed_unpriced_runs ?? 0;
  const planUnpriced = money.plan_unpriced_runs ?? 0;
  // No figure at all: no sum to show. Some runs left out (or only a floor): "at least". An older
  // daemon gives no counts.
  const figure = (usd: number, priced: number | undefined, unpriced: number): FigureParts => {
    if ((priced ?? 0) === 0 && unpriced > 0 && usd <= 0) return { kind: 'not_priced' };
    return unpriced > 0 ? { kind: 'at_least', amount: usd } : { kind: 'value', amount: usd };
  };
  const split = money.billed_unpriced_runs != null || money.plan_unpriced_runs != null;
  const notes: MoneyNoteParts[] = [];
  if (split && billedUnpriced > 0) notes.push({ kind: 'billed_not_fully_priced', runs: billedUnpriced });
  if (split && planUnpriced > 0) notes.push({ kind: 'plan_not_fully_priced', runs: planUnpriced });
  if (!split && money.unpriced_runs > 0) notes.push({ kind: 'not_priced', runs: money.unpriced_runs });
  return {
    billed: figure(money.billed_usd, money.billed_priced_runs, billedUnpriced),
    apiEquivalent: figure(money.plan_api_equivalent_usd, money.plan_priced_runs, planUnpriced),
    notes,
    priced: true,
  };
}

/** A figure in English, the words of the daemon-facing screens: an amount through `format`. */
function figureInEnglish(figure: FigureParts, format: (amount: number) => string): string {
  switch (figure.kind) {
    case 'value': return format(figure.amount);
    case 'at_least': return `at least ${format(figure.amount)}`;
    case 'not_priced': return NOT_PRICED;
    case 'not_reported': return 'not reported';
    default: return figure satisfies never;
  }
}

const NOTE_ENGLISH: Readonly<Record<MoneyNoteParts['kind'], string>> = {
  billed_not_fully_priced: 'billed, not fully priced', plan_not_fully_priced: 'on the plan, not fully priced', not_priced: 'not priced',
};

/** `moneyFigureParts` in English. */
export function moneyFigures(money: MoneyBreakdown | null | undefined, counted: number): MoneyFigures {
  const parts = moneyFigureParts(money, counted);
  return {
    billed: figureInEnglish(parts.billed, formatDollars),
    apiEquivalent: figureInEnglish(parts.apiEquivalent, formatDollars),
    notes: parts.notes.map((note) => `${runs(note.runs)} ${NOTE_ENGLISH[note.kind]}`),
    priced: parts.priced,
  };
}

/** A token count over `counted` runs, `notReported` of which gave none: "not reported" when none did, never 0; "at least" when some did not. */
export function tokensShownParts(tokens: number, counted: number, notReported: number | null | undefined): FigureParts {
  const silent = notReported ?? 0;
  if (counted > 0 && silent >= counted) return { kind: 'not_reported' };
  return silent > 0 ? { kind: 'at_least', amount: tokens } : { kind: 'value', amount: tokens };
}

/** `tokensShownParts` in English. */
export function tokensShown(tokens: number, counted: number, notReported: number | null | undefined): string {
  return figureInEnglish(tokensShownParts(tokens, counted, notReported), (n) => n.toLocaleString());
}

/** What `moneyShown` says, as codes and counts: the figures, then runs of unknown billing and runs that used a library tool. */
export interface MoneyShownParts {
  readonly figures: MoneyFigureParts;
  readonly unknownBilling: number;
  readonly libraryRuns: number;
  /** The day of the catalog prices used, `null` when none was. */
  readonly pricedAsOf: string | null;
}

export function moneyShownParts(totals: UsageTotals | null | undefined): MoneyShownParts {
  const figures = moneyFigureParts(totals?.money, totals?.invocations ?? 0);
  if (totals == null || !figures.priced) {
    return { figures: { ...figures, notes: [] }, unknownBilling: 0, libraryRuns: 0, pricedAsOf: null };
  }
  return {
    figures,
    unknownBilling: totals.unknown_billing ?? 0,
    libraryRuns: totals.library_tool_runs ?? 0,
    pricedAsOf: totals.priced_as_of ?? null,
  };
}

/** `moneyShownParts` in English. */
export function moneyShown(totals: UsageTotals | null | undefined): MoneyShown {
  const parts = moneyShownParts(totals);
  const figures = moneyFigures(totals?.money, totals?.invocations ?? 0);
  const notes = [
    ...(parts.figures.priced ? figures.notes : []),
    parts.unknownBilling > 0 ? `${runs(parts.unknownBilling)}: billing not confirmed` : null,
    parts.libraryRuns > 0 ? `${runs(parts.libraryRuns)} used a tool from your library` : null,
  ].filter((n): n is string => n !== null);
  return {
    billed: figures.billed,
    apiEquivalent: figures.apiEquivalent,
    notes,
    pricedAsOf: parts.pricedAsOf == null ? null : `priced as of ${parts.pricedAsOf}`,
  };
}

/** Why a plan's worth is not shown, in a sentence. */
export const PLAN_WORTH_OMITTED_TEXT: Readonly<Record<PlanWorthOmitted, string>> = {
  not_whole_months: 'Plan worth is shown for whole calendar months only.',
  month_not_over: 'This month is not over yet.',
  filtered: 'Plan worth is shown for one CLI with no other filter.',
  no_plan_price: 'No plan price is set for this CLI.',
  not_priced: 'None of its plan runs this month has a price.',
};

/** The whole calendar months (UTC) that are over, the latest first: `[from, to)` each. */
export function pastWholeMonths(nowUtcMs: number, count: number): readonly { readonly label: string; readonly fromUtcMs: number; readonly toUtcMs: number }[] {
  const now = new Date(nowUtcMs);
  return Array.from({ length: count }, (_, i) => {
    const from = Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - 1 - i, 1);
    const to = Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - i, 1);
    const label = new Date(from).toLocaleString('en-US', { month: 'long', year: 'numeric', timeZone: 'UTC' });
    return { label, fromUtcMs: from, toUtcMs: to };
  });
}

// ── Plan windows (FTR-METER): only what the CLIs printed, as the daemon keeps it ──

/** The daemon's plan-window routes: the overview over the known workspaces and the thresholds. */
export interface PlanMeterClient {
  readonly plans: () => Promise<PlansOverviewResponse>;
  /** The daemon refuses anything but 0 < warning < critical <= 100. */
  readonly savePlanThresholds: (thresholds: PlanMeterThresholds) => Promise<PlanMeterThresholds>;
}

const LEVELS: readonly PlanWindowLevel[] = ['ok', 'warning', 'critical', 'exhausted', 'unknown'];
const LOGINS: readonly LoginState[] = ['signed_in', 'signed_out', 'unknown'];

function parseThresholds(value: unknown, field: string): PlanMeterThresholds {
  const rec = expectRecord(value, field);
  return {
    warn_percent: expectNumber(rec['warn_percent'], `${field}.warn_percent`),
    critical_percent: expectNumber(rec['critical_percent'], `${field}.critical_percent`),
  };
}

function parseSample(value: unknown, field: string): PlanWindowSample {
  const rec = expectRecord(value, field);
  return {
    window_key: expectString(rec['window_key'], `${field}.window_key`),
    label: expectString(rec['label'], `${field}.label`),
    used_percent: expectNullableNumber(rec['used_percent'], `${field}.used_percent`),
    resets_at_utc_ms: expectNullableNumber(rec['resets_at_utc_ms'], `${field}.resets_at_utc_ms`),
  };
}

function parseWindow(value: unknown, field: string): PlanWindowState {
  const rec = expectRecord(value, field);
  return {
    harness_id: expectString(rec['harness_id'], `${field}.harness_id`),
    sample: parseSample(rec['sample'], `${field}.sample`),
    read_at_utc_ms: expectNumber(rec['read_at_utc_ms'], `${field}.read_at_utc_ms`),
    level: LEVELS.find((l) => l === rec['level']) ?? 'unknown',
    stale: rec['stale'] === true,
    reset_since: rec['reset_since'] === true,
    exhausted_until_utc_ms: expectNullableNumber(rec['exhausted_until_utc_ms'], `${field}.exhausted_until_utc_ms`),
  };
}

function parseHit(value: unknown, field: string): ProviderLimitEvent {
  const rec = expectRecord(value, field);
  return {
    harness_id: expectString(rec['harness_id'], `${field}.harness_id`),
    window_key: expectNullableString(rec['window_key'], `${field}.window_key`),
    message: expectNullableString(rec['message'], `${field}.message`),
    resets_at_utc_ms: expectNullableNumber(rec['resets_at_utc_ms'], `${field}.resets_at_utc_ms`),
    hit_at_utc_ms: expectNumber(rec['hit_at_utc_ms'], `${field}.hit_at_utc_ms`),
    session_id: expectNullableString(rec['session_id'], `${field}.session_id`),
    tokens_before: expectNullableNumber(rec['tokens_before'], `${field}.tokens_before`),
  };
}

function parseCli(value: unknown, field: string): PlanCliFacts {
  const rec = expectRecord(value, field);
  const ids = (key: string): string[] => list(rec[key] ?? [], `${field}.${key}`, expectString);
  return {
    harness_id: expectString(rec['harness_id'], `${field}.harness_id`),
    login: LOGINS.find((l) => l === rec['login']) ?? 'unknown',
    active_sessions: ids('active_sessions'),
    active_agents: ids('active_agents'),
    last_limit_at_utc_ms: expectNullableNumber(rec['last_limit_at_utc_ms'], `${field}.last_limit_at_utc_ms`),
    tokens_since_last_limit: expectNullableNumber(rec['tokens_since_last_limit'], `${field}.tokens_since_last_limit`),
    at_limit_until_utc_ms: expectNullableNumber(rec['at_limit_until_utc_ms'], `${field}.at_limit_until_utc_ms`),
  };
}

export function parsePlansOverview(value: unknown): PlansOverviewResponse {
  const rec = expectRecord(value, 'plans');
  return {
    windows: list(rec['windows'], 'plans.windows', parseWindow),
    limit_events: list(rec['limit_events'], 'plans.limit_events', parseHit),
    thresholds: parseThresholds(rec['thresholds'], 'plans.thresholds'),
    clis: list(rec['clis'] ?? [], 'plans.clis', parseCli),
    stores_left_out: typeof rec['stores_left_out'] === 'number' ? rec['stores_left_out'] : 0,
  };
}

export function createPlanMeterClient(baseUrl: string): PlanMeterClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api/plans`;
  return {
    plans: () => fetchJson(root, { method: 'GET' }, parsePlansOverview),
    savePlanThresholds: (thresholds) => fetchJson(`${root}/thresholds`, json('PUT', thresholds), (raw) => parseThresholds(raw, 'thresholds')),
  };
}

/** Why the thresholds cannot be saved, or `null`. */
export function thresholdsError(t: PlanMeterThresholds): string | null {
  const whole = Number.isInteger(t.warn_percent) && Number.isInteger(t.critical_percent);
  return whole && t.warn_percent > 0 && t.warn_percent < t.critical_percent && t.critical_percent <= 100
    ? null
    : 'The warning comes before critical, both whole percents from 1 to 100.';
}

/** Saves that come together (a stream's windows, then its hit) are read once, this long after the first. */
export const PLANS_READ_JOIN_MS = 750;

export interface PlanMeterStoreState {
  readonly overview: PlansOverviewResponse | null;
  readonly error: string | null;
  /** Reads the overview again. */
  readonly load: (client: PlanMeterClient) => Promise<void>;
  /**
   * Reads it now, again whenever the daemon says readings or a hit were saved (bursts joined
   * into one read) and when the global socket comes back. Returns the stop.
   */
  readonly watch: (client: PlanMeterClient, stream: Pick<EventStreamClient, 'subscribeGlobal'> | null) => () => void;
  readonly setThresholds: (thresholds: PlanMeterThresholds) => void;
}

export const usePlanMeterStore: UseBoundStore<StoreApi<PlanMeterStoreState>> = create<PlanMeterStoreState>()((set, get) => ({
  overview: null,
  error: null,
  async load(client: PlanMeterClient): Promise<void> {
    try {
      set({ overview: await client.plans(), error: null });
    } catch (err: unknown) {
      set({ error: err instanceof Error ? err.message : 'The plan windows could not be read.' });
    }
  },
  watch(client: PlanMeterClient, stream: Pick<EventStreamClient, 'subscribeGlobal'> | null): () => void {
    void get().load(client);
    if (stream === null) return (): void => {};
    let joined: ReturnType<typeof setTimeout> | null = null;
    const readSoon = (): void => {
      if (joined !== null) return;
      joined = setTimeout((): void => { joined = null; void get().load(client); }, PLANS_READ_JOIN_MS);
    };
    // The first connect is covered by the read above; a reconnect may have missed saves.
    let connected = false;
    const stop = stream.subscribeGlobal({
      onPlansChanged: readSoon,
      onStateChange: (state) => {
        if (state !== 'connected') return;
        if (connected) readSoon();
        connected = true;
      },
    });
    return (): void => {
      if (joined !== null) clearTimeout(joined);
      stop();
    };
  },
  setThresholds(thresholds: PlanMeterThresholds): void {
    const { overview } = get();
    if (overview !== null) set({ overview: { ...overview, thresholds } });
  },
}));
