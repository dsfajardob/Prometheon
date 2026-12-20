import type {
  CardActual, CardEstimate, CardId, CardSize, EstimateProvenance, EstimateRange, FlowAppetitePolicy, PreRunEstimateResponse,
  SessionEstimate, SessionEstimateResponse, UsdMissing,
} from '@prometheon/contracts';
import { parseHarnessId } from './spec002ApiClient';
import {
  expectArray, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectStringArray, fetchJson,
  normalizeBaseUrl,
} from './wireHelpers';

/** `GET /api/flows/{id}/pre-run-estimate` and `GET /api/sessions/{id}/estimate`. */
export interface EstimateApiClient {
  /** One card of each size the daemon can estimate, S first; empty when nothing can be said yet. */
  readonly preRun: (flowId: string, projectId: string) => Promise<PreRunEstimateResponse>;
  readonly session: (sessionId: string) => Promise<SessionEstimateResponse>;
}

function parseRange(value: unknown, field: string): EstimateRange {
  const rec = expectRecord(value, field);
  return { min: expectNumber(rec['min'], `${field}.min`), max: expectNumber(rec['max'], `${field}.max`) };
}

const optionalRange = (value: unknown, field: string): EstimateRange | null =>
  value == null ? null : parseRange(value, field);

function parseUsdMissing(value: unknown, field: string): UsdMissing | null {
  if (value == null) return null;
  const rec = expectRecord(value, field);
  if (rec['reason'] === 'usage_missing') {
    return { reason: 'usage_missing', run_ids: expectStringArray(rec['run_ids'], `${field}.run_ids`) };
  }
  if (rec['reason'] === 'no_price') return { reason: 'no_price', model: expectNullableString(rec['model'], `${field}.model`) };
  throw new Error(`${field}.reason is not a known reason`);
}

function parseProvenance(value: unknown, field: string): EstimateProvenance {
  const rec = expectRecord(value, field);
  if (rec['source'] === 'harness_defaults') {
    return { source: 'harness_defaults', harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`) };
  }
  if (rec['source'] === 'history') {
    return {
      source: 'history',
      sample_count: expectNumber(rec['sample_count'], `${field}.sample_count`),
      model: expectNullableString(rec['model'], `${field}.model`),
    };
  }
  throw new Error(`${field}.source is not a known source`);
}

const SIZES: readonly CardSize[] = ['S', 'M', 'L'];

function parseCardEstimate(value: unknown, field: string): CardEstimate {
  const rec = expectRecord(value, field);
  const size = SIZES.find((s) => s === rec['size']);
  if (size === undefined) throw new Error(`${field}.size is not a card size`);
  return {
    size,
    duration_secs: parseRange(rec['duration_secs'], `${field}.duration_secs`),
    tokens: optionalRange(rec['tokens'], `${field}.tokens`),
    usd: optionalRange(rec['usd'], `${field}.usd`),
    usd_missing: parseUsdMissing(rec['usd_missing'], `${field}.usd_missing`),
    provenance: parseProvenance(rec['provenance'], `${field}.provenance`),
  };
}

function parseById<T>(value: unknown, field: string, parse: (v: unknown, f: string) => T): Record<CardId, T> {
  const out: Record<CardId, T> = {};
  for (const [id, v] of Object.entries(expectRecord(value, field))) out[id] = parse(v, `${field}.${id}`);
  return out;
}

/** Reads a `SessionEstimate`, as the session's `current_estimate` and the estimate route carry it. */
export function parseSessionEstimate(value: unknown, field: string = 'SessionEstimate'): SessionEstimate {
  const rec = expectRecord(value, field);
  return {
    duration_secs: parseRange(rec['duration_secs'], `${field}.duration_secs`),
    tokens: optionalRange(rec['tokens'], `${field}.tokens`),
    usd: optionalRange(rec['usd'], `${field}.usd`),
    cards: parseById(rec['cards'], `${field}.cards`, parseCardEstimate),
    unestimated_card_ids: rec['unestimated_card_ids'] == null
      ? [] : expectStringArray(rec['unestimated_card_ids'], `${field}.unestimated_card_ids`),
    computed_at_utc_ms: expectNumber(rec['computed_at_utc_ms'], `${field}.computed_at_utc_ms`),
  };
}

function parseCardActual(value: unknown, field: string): CardActual {
  const rec = expectRecord(value, field);
  const usd = expectNullableNumber(rec['usd'], `${field}.usd`);
  return {
    active_secs: expectNumber(rec['active_secs'], `${field}.active_secs`),
    input_tokens: expectNumber(rec['input_tokens'], `${field}.input_tokens`),
    output_tokens: expectNumber(rec['output_tokens'], `${field}.output_tokens`),
    cache_read_tokens: expectNumber(rec['cache_read_tokens'], `${field}.cache_read_tokens`),
    usd,
    usd_missing: parseUsdMissing(rec['usd_missing'], `${field}.usd_missing`),
    runs_missing_usage: rec['runs_missing_usage'] == null
      ? [] : expectStringArray(rec['runs_missing_usage'], `${field}.runs_missing_usage`),
  };
}

/** The minutes each appetite allows, as a flow file and both estimate answers carry them. */
export function parseFlowAppetitePolicy(value: unknown, field: string): FlowAppetitePolicy {
  const rec = expectRecord(value, field);
  return {
    small_minutes: expectNumber(rec['small_minutes'], `${field}.small_minutes`),
    medium_minutes: expectNumber(rec['medium_minutes'], `${field}.medium_minutes`),
    large_minutes: expectNumber(rec['large_minutes'], `${field}.large_minutes`),
    overflow_ratio: expectNumber(rec['overflow_ratio'], `${field}.overflow_ratio`),
  };
}

/** The policy of an estimate answer: kept only when present. */
function appetitePolicy(value: unknown): { appetite_policy?: FlowAppetitePolicy | null } {
  if (value === undefined) return {};
  return { appetite_policy: value === null ? null : parseFlowAppetitePolicy(value, 'appetite_policy') };
}

export function createEstimateApiClient(baseUrl: string): EstimateApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  return {
    preRun: (flowId, projectId) => fetchJson(
      `${root}/flows/${encodeURIComponent(flowId)}/pre-run-estimate?${new URLSearchParams({ project_id: projectId }).toString()}`,
      { method: 'GET' },
      (raw) => {
        const rec = expectRecord(raw, 'PreRunEstimateResponse');
        return {
          sizes: expectArray(rec['sizes'], 'sizes').map((v, i) => parseCardEstimate(v, `sizes[${String(i)}]`)),
          ...appetitePolicy(rec['appetite_policy']),
        };
      },
    ),
    session: (sessionId) => fetchJson(`${root}/sessions/${encodeURIComponent(sessionId)}/estimate`, { method: 'GET' }, (raw) => {
      const rec = expectRecord(raw, 'SessionEstimateResponse');
      return {
        estimate: parseSessionEstimate(rec['estimate'], 'estimate'),
        actuals: parseById(rec['actuals'], 'actuals', parseCardActual),
        ...appetitePolicy(rec['appetite_policy']),
      };
    }),
  };
}
