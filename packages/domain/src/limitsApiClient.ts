import type { FallbackEntry, HarnessId, LimitHoldReason, LimitHoldSummary } from '@prometheon/contracts';
import { parseHarnessId } from './spec002ApiClient';
import {
  expectArray, expectNumber, expectRecord, expectString, expectStringArray, fetchJson, fetchVoid, normalizeBaseUrl,
} from './wireHelpers';

/** `GET /api/limits`, `POST /api/limits/{harness}/try-now` and `POST /api/invocations/{id}/switch-model`. */
export interface LimitsApiClient {
  readonly list: () => Promise<readonly LimitHoldSummary[]>;
  /** Tries the held CLI at once and answers the holds as they stand afterwards. */
  readonly tryNow: (harnessId: HarnessId) => Promise<readonly LimitHoldSummary[]>;
  /** Moves one waiting invocation to another model. A model id that looks like a CLI option answers 422. */
  readonly switchModel: (invocationId: string, entry: FallbackEntry) => Promise<void>;
}

const REASONS: readonly LimitHoldReason[] = ['quota', 'outage', 'login_gone'];

export function parseLimitHoldSummary(value: unknown, field: string): LimitHoldSummary {
  const rec = expectRecord(value, field);
  const why = REASONS.find((r) => r === rec['why']);
  if (why === undefined) throw new Error(`${field}.why is not a known hold reason`);
  const reset = rec['reset_at_utc_ms'];
  return {
    harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`),
    workspace_root: expectString(rec['workspace_root'], `${field}.workspace_root`),
    why,
    reset_at_utc_ms: typeof reset === 'number' ? reset : null,
    next_try_at_utc_ms: expectNumber(rec['next_try_at_utc_ms'], `${field}.next_try_at_utc_ms`),
    retry_in_ms: expectNumber(rec['retry_in_ms'], `${field}.retry_in_ms`),
    tries: expectNumber(rec['tries'], `${field}.tries`),
    affected_agents: expectStringArray(rec['affected_agents'], `${field}.affected_agents`),
    moved_agents: expectStringArray(rec['moved_agents'], `${field}.moved_agents`),
    waiting: expectArray(rec['waiting'], `${field}.waiting`).map((v, i) => {
      const w = expectRecord(v, `${field}.waiting[${String(i)}]`);
      return {
        invocation_id: expectString(w['invocation_id'], `${field}.waiting.invocation_id`),
        agent_id: expectString(w['agent_id'], `${field}.waiting.agent_id`),
      };
    }),
  };
}

const parseList = (raw: unknown): LimitHoldSummary[] =>
  expectArray(raw, 'limits').map((v, i) => parseLimitHoldSummary(v, `limits[${String(i)}]`));

export function createLimitsApiClient(baseUrl: string): LimitsApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  return {
    list: () => fetchJson(`${root}/limits`, { method: 'GET' }, parseList),
    tryNow: (harnessId) => fetchJson(`${root}/limits/${encodeURIComponent(harnessId)}/try-now`, { method: 'POST' }, parseList),
    switchModel: (invocationId, entry) => fetchVoid(`${root}/invocations/${encodeURIComponent(invocationId)}/switch-model`, {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(entry),
    }),
  };
}
