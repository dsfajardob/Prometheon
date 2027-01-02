import type {
  AgentId,
  AgentProfile,
  CustomAgentCodeResponse,
  CustomAgentContractInput,
  CustomAgentContractOutput,
  EnableCustomAgentRequest,
  ImportCustomAgentRequest,
  PrepareCustomAgentResponse,
  ProjectId,
} from '@prometheon/contracts';
import { parseAgentProfile } from './spec002ApiClient';
import {
  Spec002ApiError,
  expectArray,
  expectBoolean,
  expectNullableNumber,
  expectNullableString,
  expectNumber,
  expectRecord,
  expectString,
  expectStringArray,
  fetchJson,
  isRecord,
  normalizeBaseUrl,
} from './wireHelpers';

export interface CreateCustomAgentsApiClientOptions {
  readonly baseUrl: string;
  readonly fetchImpl?: typeof fetch | undefined;
}

export interface CustomAgentsApiClient {
  importCustomAgent(req: ImportCustomAgentRequest): Promise<AgentProfile>;
  getCustomAgentCode(agentId: AgentId, projectId?: ProjectId): Promise<CustomAgentCodeResponse>;
  enableCustomAgent(agentId: AgentId, req: EnableCustomAgentRequest, projectId?: ProjectId): Promise<AgentProfile>;
  prepareCustomAgent(agentId: AgentId, projectId?: ProjectId): Promise<PrepareCustomAgentResponse>;
  getFactoryAgentHelperUrl(): string;
}

export const parseContractInput = (v: unknown, f: string): CustomAgentContractInput => {
  const r = expectRecord(v, f);
  const desc = expectNullableString(r['description'], `${f}.description`);
  return { name: expectString(r['name'], `${f}.name`), field_type: expectString(r['field_type'], `${f}.field_type`), required: expectBoolean(r['required'], `${f}.required`), ...(r['description'] !== undefined ? { description: desc } : {}) };
};

export const parseContractOutput = (v: unknown, f: string): CustomAgentContractOutput => {
  const r = expectRecord(v, f);
  const desc = expectNullableString(r['description'], `${f}.description`);
  return { name: expectString(r['name'], `${f}.name`), field_type: expectString(r['field_type'], `${f}.field_type`), ...(r['description'] !== undefined ? { description: desc } : {}) };
};

function parseCustomAgentProfile(raw: unknown): AgentProfile {
  const base = parseAgentProfile(raw, 'AgentProfile');
  if (!isRecord(raw) || !isRecord(raw['runtime']) || base.runtime.runtime_kind !== 'custom_program') return base;
  const rt = raw['runtime'];
  const optList = <T>(k: string, fn: (v: unknown, f: string) => T): T[] | null | undefined =>
    rt[k] === undefined ? undefined : rt[k] === null ? null : expectArray(rt[k], k).map((v, i) => fn(v, `${k}[${String(i)}]`));
  const inputs = optList('declared_inputs', parseContractInput);
  const outputs = optList('declared_outputs', parseContractOutput);
  return {
    ...base,
    runtime: {
      ...base.runtime,
      ...(rt['library_item_id'] !== undefined ? { library_item_id: expectNullableString(rt['library_item_id'], 'library_item_id') } : {}),
      ...(rt['entry_rel_path'] !== undefined ? { entry_rel_path: expectNullableString(rt['entry_rel_path'], 'entry_rel_path') } : {}),
      ...(rt['declared_env_names'] !== undefined ? { declared_env_names: rt['declared_env_names'] === null ? null : expectStringArray(rt['declared_env_names'], 'declared_env_names') } : {}),
      ...(rt['declared_timeout_secs'] !== undefined ? { declared_timeout_secs: expectNullableNumber(rt['declared_timeout_secs'], 'declared_timeout_secs') } : {}),
      ...(rt['model_hint'] !== undefined ? { model_hint: expectNullableString(rt['model_hint'], 'model_hint') } : {}),
      ...(rt['declaration_hash'] !== undefined ? { declaration_hash: expectNullableString(rt['declaration_hash'], 'declaration_hash') } : {}),
      ...(inputs !== undefined ? { declared_inputs: inputs } : {}),
      ...(outputs !== undefined ? { declared_outputs: outputs } : {}),
    },
  };
}

function parseCodeResponse(raw: unknown): CustomAgentCodeResponse {
  const r = expectRecord(raw, 'CustomAgentCodeResponse');
  const envPresent: { [k in string]: boolean } | undefined = r['env_present'] == null ? undefined : {};
  if (envPresent !== undefined) {
    for (const [k, v] of Object.entries(expectRecord(r['env_present'], 'env_present'))) envPresent[k] = expectBoolean(v, `env_present.${k}`);
  }
  return {
    agent_id: expectString(r['agent_id'], 'agent_id'),
    source_path: expectString(r['source_path'], 'source_path'),
    source_code: expectString(r['source_code'], 'source_code'),
    current_hash: expectString(r['current_hash'], 'current_hash'),
    ...(r['approved_hash'] !== undefined ? { approved_hash: expectNullableString(r['approved_hash'], 'approved_hash') } : {}),
    hash_matches: expectBoolean(r['hash_matches'], 'hash_matches'),
    ...(envPresent !== undefined ? { env_present: envPresent } : {}),
    ...(r['recognized_framework'] !== undefined ? { recognized_framework: expectNullableString(r['recognized_framework'], 'recognized_framework') } : {}),
  };
}

function parsePrepareResponse(raw: unknown): PrepareCustomAgentResponse {
  const r = expectRecord(raw, 'PrepareCustomAgentResponse');
  return {
    agent_id: expectString(r['agent_id'], 'agent_id'),
    uv_version: expectString(r['uv_version'], 'uv_version'),
    exit_code: expectNumber(r['exit_code'], 'exit_code'),
    stdout: expectString(r['stdout'], 'stdout'),
    stderr: expectString(r['stderr'], 'stderr'),
    duration_ms: expectNumber(r['duration_ms'], 'duration_ms'),
  };
}

async function requestJson<T>(fetchImpl: typeof fetch | undefined, url: string, init: RequestInit, parser: (raw: unknown) => T): Promise<T> {
  if (fetchImpl === undefined) return fetchJson(url, init, parser);
  const res = await fetchImpl(url, init);
  if (!res.ok) {
    const text = await res.text().catch(() => '');
    let detail = res.statusText || `HTTP ${String(res.status)}`;
    try {
      const parsed: unknown = JSON.parse(text);
      if (isRecord(parsed) && typeof parsed['detail'] === 'string') detail = parsed['detail'];
      else if (isRecord(parsed) && typeof parsed['message'] === 'string') detail = parsed['message'];
      else if (text.trim().length > 0) detail = text;
    } catch { if (text.trim().length > 0) detail = text; }
    throw new Spec002ApiError(res.status, detail, []);
  }
  return parser(JSON.parse(await res.text()));
}

export function createCustomAgentsApiClient(options: CreateCustomAgentsApiClientOptions | string): CustomAgentsApiClient {
  const baseUrl = typeof options === 'string' ? options : options.baseUrl;
  const fetchImpl = typeof options === 'string' ? undefined : options.fetchImpl;
  const base = normalizeBaseUrl(baseUrl);
  return {
    importCustomAgent: (req) => requestJson(fetchImpl, `${base}/api/agents/custom`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) }, parseCustomAgentProfile),
    getCustomAgentCode: (agentId, _projectId) => requestJson(fetchImpl, `${base}/api/agents/${encodeURIComponent(agentId)}/code`, { method: 'GET' }, parseCodeResponse),
    enableCustomAgent: (agentId, req, _projectId) => requestJson(fetchImpl, `${base}/api/agents/${encodeURIComponent(agentId)}/enable`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) }, parseCustomAgentProfile),
    prepareCustomAgent: (agentId, _projectId) => requestJson(fetchImpl, `${base}/api/agents/${encodeURIComponent(agentId)}/prepare`, { method: 'POST' }, parsePrepareResponse),
    getFactoryAgentHelperUrl: () => `${base}/api/agents/custom/helper/factory_agent.py`,
  };
}
