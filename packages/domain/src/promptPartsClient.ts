import type {
  InvocationPromptPartsResponse, PromptPartSourceCategory, PromptSourceBreakdownResponse, PromptSourceShare,
  RecordedPromptPart,
} from '@prometheon/contracts';
import { parsePromptPartOrigin } from './spec003ApiClient';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString,
  fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** What a prompt-parts summary covers: one session, agent or project, over the last `days`. */
export interface PromptPartsSummaryQuery {
  readonly session_id?: string | undefined;
  readonly agent_id?: string | undefined;
  readonly project_id?: string | undefined;
  readonly days?: number | undefined;
}

/** The daemon's prompt-parts routes: the tokens each source put into the prompts. */
export interface PromptPartsClient {
  /** `GET /api/invocations/{id}/prompt-parts`. */
  readonly invocationParts: (invocationId: string) => Promise<InvocationPromptPartsResponse>;
  /** `GET /api/runs/{id}/prompt-parts?node_id=`: each counted invocation of the run (of one node), in the order they ran. */
  readonly runParts: (runId: string, nodeId?: string) => Promise<readonly InvocationPromptPartsResponse[]>;
  /** `GET /api/prompt-parts/summary`. */
  readonly summary: (query: PromptPartsSummaryQuery) => Promise<PromptSourceBreakdownResponse>;
}

const CATEGORIES: readonly PromptPartSourceCategory[] = [
  'flow', 'agent', 'project', 'pinned_file', 'library_skill', 'plugin_skill', 'plugin_context', 'handoff', 'card',
  'runtime_context',
];

function parseCategory(value: unknown, field: string): PromptPartSourceCategory {
  const category = CATEGORIES.find((c) => c === value);
  if (category === undefined) throw new Error(`Invalid PromptPartSourceCategory for ${field}`);
  return category;
}

function parseShare(value: unknown, field: string): PromptSourceShare {
  const rec = expectRecord(value, field);
  return {
    category: parseCategory(rec['category'], `${field}.category`),
    item: expectNullableString(rec['item'], `${field}.item`),
    tokens: expectNumber(rec['tokens'], `${field}.tokens`),
    parts: expectNumber(rec['parts'], `${field}.parts`),
    percent: expectNullableNumber(rec['percent'], `${field}.percent`),
    estimated: expectBoolean(rec['estimated'], `${field}.estimated`),
  };
}

function parsePart(value: unknown, field: string): RecordedPromptPart {
  const rec = expectRecord(value, field);
  const section = rec['section'], method = rec['method'];
  if (section !== 'system' && section !== 'main') throw new Error(`Invalid PromptSection for ${field}.section`);
  if (method !== 'counted' && method !== 'estimated') throw new Error(`Invalid TokenCountMethod for ${field}.method`);
  return {
    section,
    origin: parsePromptPartOrigin(rec['origin'], `${field}.origin`),
    category: parseCategory(rec['category'], `${field}.category`),
    item: expectNullableString(rec['item'], `${field}.item`),
    tokens: expectNumber(rec['tokens'], `${field}.tokens`),
    method,
  };
}

const shares = (value: unknown, field: string): PromptSourceShare[] =>
  expectArray(value, field).map((s, i) => parseShare(s, `${field}[${String(i)}]`));

export function parseInvocationPromptParts(raw: unknown, field = 'prompt_parts'): InvocationPromptPartsResponse {
  const rec = expectRecord(raw, field);
  return {
    invocation_id: expectString(rec['invocation_id'], `${field}.invocation_id`),
    recorded: expectBoolean(rec['recorded'], `${field}.recorded`),
    parts: expectArray(rec['parts'], `${field}.parts`).map((p, i) => parsePart(p, `${field}.parts[${String(i)}]`)),
    shares: shares(rec['shares'], `${field}.shares`),
    total_tokens: expectNumber(rec['total_tokens'], `${field}.total_tokens`),
    tokenizer: expectNullableString(rec['tokenizer'], `${field}.tokenizer`),
  };
}

/** The run route's answer: one invocation's parts per counted invocation, in the order they ran. */
export function parseRunPromptParts(raw: unknown): InvocationPromptPartsResponse[] {
  return expectArray(raw, 'run_prompt_parts').map((one, i) => parseInvocationPromptParts(one, `run_prompt_parts[${String(i)}]`));
}

export function parsePromptSourceBreakdown(raw: unknown): PromptSourceBreakdownResponse {
  const rec = expectRecord(raw, 'prompt_sources');
  return {
    session_id: expectNullableString(rec['session_id'], 'prompt_sources.session_id'),
    invocations: expectNumber(rec['invocations'], 'prompt_sources.invocations'),
    shares: shares(rec['shares'], 'prompt_sources.shares'),
    total_tokens: expectNumber(rec['total_tokens'], 'prompt_sources.total_tokens'),
  };
}

export function createPromptPartsClient(baseUrl: string): PromptPartsClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  const get = <T>(path: string, parse: (raw: unknown) => T): Promise<T> => fetchJson(`${root}${path}`, { method: 'GET' }, parse);
  return {
    invocationParts: (id) => get(`/invocations/${encodeURIComponent(id)}/prompt-parts`, (raw) => parseInvocationPromptParts(raw)),
    runParts: (runId, nodeId) => get(
      `/runs/${encodeURIComponent(runId)}/prompt-parts${nodeId === undefined ? '' : `?node_id=${encodeURIComponent(nodeId)}`}`,
      parseRunPromptParts,
    ),
    summary: (query) => {
      const params = new URLSearchParams();
      for (const [key, value] of Object.entries(query)) {
        if (value !== undefined) params.set(key, String(value));
      }
      const qs = params.toString();
      return get(`/prompt-parts/summary${qs === '' ? '' : `?${qs}`}`, parsePromptSourceBreakdown);
    },
  };
}
