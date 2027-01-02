import type {
  BigNumberDelta, DashboardBucketPoint, DashboardKpi, DashboardLevel, DashboardQueryParams, DashboardResponse,
  DashboardRow, DashboardRowKind, KpiValue, MoneyBreakdown, OmittedRunReason, OmittedRunSummary, RecentConsumptionSummary,
} from '@prometheon/contracts';
import { consumptionQuery } from './dashboardUrlState';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString,
  expectStringArray, fetchJson, normalizeBaseUrl, Spec002ApiError,
} from './wireHelpers';
import { parseMoney } from './plansStore';
import { parseTimeFigures } from './usageApiClient';

/** The consumption Dashboard (`GET /api/dashboard`, `/api/dashboard.csv`): what runs used, at one level. */
export interface DashboardApiClient {
  readonly dashboard: (params: DashboardQueryParams) => Promise<DashboardResponse>;
  /** The same rows as a CSV file, fetched so the request carries its Origin. */
  readonly dashboardCsv: (params: DashboardQueryParams) => Promise<Blob>;
  /** `GET /api/dashboard/recent`: the last `days` days (30) of all projects, a project or a folder. */
  readonly recent: (scope: { readonly days?: number; readonly project_id?: string; readonly folder_id?: string }) => Promise<RecentConsumptionSummary>;
  /** `POST /api/projects/{id}/forget`: a removed project's entry goes for good, its usage totals with it (its folder and files stay). */
  readonly forgetProject: (projectId: string) => Promise<void>;
}

const LEVELS: readonly DashboardLevel[] = ['all', 'project', 'folder', 'session'];
const ROW_KINDS: readonly DashboardRowKind[] = ['project', 'folder', 'shared_work', 'outside_sessions', 'session', 'run', 'deleted', 'cut'];
const REASONS: readonly OmittedRunReason[] = ['running', 'not_priced', 'tokens_not_reported', 'store_missing', 'store_unavailable'];

function oneOf<T extends string>(value: unknown, allowed: readonly T[], field: string): T {
  const found = allowed.find((a) => a === value);
  if (found === undefined) throw new Error(`${field}: unexpected value ${JSON.stringify(value)}`);
  return found;
}

function parseDelta(value: unknown, field: string): BigNumberDelta {
  const rec = expectRecord(value, field);
  const n = (key: string): number | null => expectNullableNumber(rec[key], `${field}.${key}`);
  return { current: expectNumber(rec['current'], `${field}.current`), previous: n('previous'), change_percent: n('change_percent') };
}

function parseKpiValue(value: unknown, field: string): KpiValue {
  const rec = expectRecord(value, field);
  const items = expectNumber(rec['items'], `${field}.items`);
  if (rec['kind'] === 'too_few_to_say') return { kind: 'too_few_to_say', items };
  oneOf(rec['kind'], ['value'], `${field}.kind`);
  return { kind: 'value', items, value: expectNumber(rec['value'], `${field}.value`), unit: expectNullableString(rec['unit'], `${field}.unit`) };
}

function parseKpi(value: unknown, field: string): DashboardKpi {
  const rec = expectRecord(value, field);
  return { key: expectString(rec['key'], `${field}.key`), label: expectString(rec['label'], `${field}.label`), value: parseKpiValue(rec['value'], `${field}.value`) };
}

function parsePoint(value: unknown, field: string): DashboardBucketPoint {
  const rec = expectRecord(value, field);
  return {
    start_day: expectString(rec['start_day'], `${field}.start_day`),
    parts: expectArray(rec['parts'], `${field}.parts`).map((raw, i) => {
      const part = expectRecord(raw, `${field}.parts[${String(i)}]`);
      return { key: expectString(part['key'], `${field}.key`), label: expectString(part['label'], `${field}.label`), value: expectNumber(part['value'], `${field}.value`) };
    }),
  };
}

const NO_MONEY: MoneyBreakdown = { billed_usd: 0, plan_api_equivalent_usd: 0, unpriced_runs: 0 };

function parseRow(value: unknown, field: string): DashboardRow {
  const rec = expectRecord(value, field);
  const n = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  const opens = rec['opens'] == null ? null : oneOf(rec['opens'], LEVELS, `${field}.opens`);
  return {
    key: expectString(rec['key'], `${field}.key`), label: expectString(rec['label'], `${field}.label`),
    kind: oneOf(rec['kind'], ROW_KINDS, `${field}.kind`), opens,
    runs: n('runs'), sessions: n('sessions'), input_tokens: n('input_tokens'), output_tokens: n('output_tokens'),
    cached_tokens: n('cached_tokens'), tokens_not_reported: expectNullableNumber(rec['tokens_not_reported'], `${field}.tokens_not_reported`),
    cached_not_reported: expectNullableNumber(rec['cached_not_reported'], `${field}.cached_not_reported`),
    money: parseMoney(rec['money'], `${field}.money`) ?? NO_MONEY,
    last_run_at_utc_ms: expectNullableNumber(rec['last_run_at_utc_ms'], `${field}.last_run_at_utc_ms`),
    removed: rec['removed'] === undefined ? false : expectBoolean(rec['removed'], `${field}.removed`),
  };
}

function parseOmitted(value: unknown, field: string): OmittedRunSummary {
  const rec = expectRecord(value, field);
  const runIds = rec['run_ids'] === undefined ? [] : expectStringArray(rec['run_ids'], `${field}.run_ids`);
  return { reason: oneOf(rec['reason'], REASONS, `${field}.reason`), runs: expectNumber(rec['runs'], `${field}.runs`), run_ids: runIds };
}

/** A `GET /api/dashboard` answer, checked field by field. */
export function parseDashboardResponse(raw: unknown): DashboardResponse {
  const rec = expectRecord(raw, 'dashboard');
  const list = <T>(key: string, parse: (v: unknown, f: string) => T): T[] =>
    expectArray(rec[key], `dashboard.${key}`).map((v, i) => parse(v, `dashboard.${key}[${String(i)}]`));
  return {
    level: oneOf(rec['level'], LEVELS, 'dashboard.level'),
    from_day: expectString(rec['from_day'], 'dashboard.from_day'),
    to_day: expectString(rec['to_day'], 'dashboard.to_day'),
    bucket: oneOf(rec['bucket'], ['day', 'week'], 'dashboard.bucket'),
    tokens: parseDelta(rec['tokens'], 'dashboard.tokens'),
    billed_usd: parseDelta(rec['billed_usd'], 'dashboard.billed_usd'),
    api_equivalent_usd: parseDelta(rec['api_equivalent_usd'], 'dashboard.api_equivalent_usd'),
    sessions: parseDelta(rec['sessions'], 'dashboard.sessions'),
    kpis: list('kpis', parseKpi),
    chart: list('chart', parsePoint),
    rows: list('rows', parseRow),
    omitted: list('omitted', parseOmitted),
    active_run_count: expectNumber(rec['active_run_count'], 'dashboard.active_run_count'),
    truncated: rec['truncated'] === true,
    money: parseMoney(rec['money'], 'dashboard.money') ?? null,
    runs: expectNullableNumber(rec['runs'], 'dashboard.runs'),
    tokens_not_reported: expectNullableNumber(rec['tokens_not_reported'], 'dashboard.tokens_not_reported'),
    times: parseTimeFigures(rec['times'], 'dashboard.times'),
  };
}

function parseRecent(raw: unknown): RecentConsumptionSummary {
  const rec = expectRecord(raw, 'recent');
  const n = (key: string): number => expectNumber(rec[key], `recent.${key}`);
  return {
    days: n('days'), tokens: n('tokens'), sessions: n('sessions'), runs: n('runs'), money: parseMoney(rec['money'], 'recent.money') ?? NO_MONEY,
    tokens_not_reported: expectNullableNumber(rec['tokens_not_reported'], 'recent.tokens_not_reported'),
  };
}

export function createDashboardApiClient(baseUrl: string): DashboardApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  return {
    dashboard: (params) => fetchJson(`${root}/dashboard${consumptionQuery(params)}`, { method: 'GET' }, parseDashboardResponse),
    async dashboardCsv(params) {
      const res = await fetch(`${root}/dashboard.csv${consumptionQuery(params)}`, { method: 'GET' });
      if (!res.ok) throw new Spec002ApiError(res.status, `The CSV could not be made (HTTP ${String(res.status)})`, []);
      return res.blob();
    },
    recent: (scope) => {
      const q = new URLSearchParams(Object.entries(scope).map(([k, v]) => [k, String(v)])).toString();
      return fetchJson(`${root}/dashboard/recent${q === '' ? '' : `?${q}`}`, { method: 'GET' }, parseRecent);
    },
    async forgetProject(projectId) {
      const res = await fetch(`${root}/projects/${encodeURIComponent(projectId)}/forget`, { method: 'POST' });
      if (!res.ok) throw new Spec002ApiError(res.status, `The project could not be forgotten (HTTP ${String(res.status)})`, []);
    },
  };
}
