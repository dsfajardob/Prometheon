import type {
  AgentId, AgentOverride, ContextMode, DisabledImpactSeverity, DisabledNodeEffect,
  FieldProvenance, FlowId, NodeId, OverrideLayer, PredictDisabledEffectsRequest,
  ProjectAgentOverrideRow, ProjectAgentOverridesResponse, ProjectId,
  ResolvedAgentSettings, UpsertProjectAgentOverridesRequest,
} from '@prometheon/contracts';
import {
  Spec002ApiError, parseContextMode, parseHarnessId,
  parseInvocationBudgets, parseNullableEffortId, parseToolPermissions,
} from './spec002ApiClient';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString,
  expectNumber, expectRecord, expectString, expectStringArray,
  fetchJson, isRecord, normalizeBaseUrl,
} from './wireHelpers';

export interface ResolvedAgentScope {
  readonly flowId?: FlowId | undefined;
  readonly nodeId?: NodeId | undefined;
}

export class OverridesConflictError extends Spec002ApiError {
  readonly scopeKey: string;
  readonly expectedRevision: number;
  readonly currentRevision: number;
  readonly currentRow: ProjectAgentOverrideRow | null;

  constructor(
    detail: string, scopeKey: string, expectedRevision: number,
    currentRevision: number, currentRow: ProjectAgentOverrideRow | null,
  ) {
    super(409, detail, []);
    this.name = 'OverridesConflictError';
    this.scopeKey = scopeKey;
    this.expectedRevision = expectedRevision;
    this.currentRevision = currentRevision;
    this.currentRow = currentRow;
  }
}

export interface OverridesApiClient {
  getProjectAgentOverrides(projectId: ProjectId): Promise<ProjectAgentOverridesResponse>;
  upsertProjectAgentOverrides(
    projectId: ProjectId,
    req: UpsertProjectAgentOverridesRequest,
  ): Promise<ProjectAgentOverridesResponse>;
  getResolvedAgentSettings(
    projectId: ProjectId,
    agentId: AgentId,
    scope?: ResolvedAgentScope,
  ): Promise<ResolvedAgentSettings>;
  predictDisabledEffects(
    flowId: FlowId,
    req: PredictDisabledEffectsRequest,
  ): Promise<readonly DisabledNodeEffect[]>;
}

const VALID_LAYERS: readonly OverrideLayer[] = [
  'agent', 'flow_node', 'project_all_agents', 'project', 'session',
];
const VALID_SEVERITIES: readonly DisabledImpactSeverity[] = [
  'no_effect', 'changes_flow', 'breaks_flow',
];

function parseOverrideLayer(value: unknown, field: string): OverrideLayer {
  const matched = VALID_LAYERS.find((entry) => entry === value);
  if (matched !== undefined) return matched;
  throw new Error(`Invalid OverrideLayer for ${field}`);
}

function parseDisabledImpactSeverity(value: unknown, field: string): DisabledImpactSeverity {
  const matched = VALID_SEVERITIES.find((entry) => entry === value);
  if (matched !== undefined) return matched;
  throw new Error(`Invalid DisabledImpactSeverity for ${field}`);
}

function parseNullable<T>(value: unknown, parse: (v: unknown) => T): T | null {
  return value === undefined || value === null ? null : parse(value);
}

function parseNullableBoolean(value: unknown, field: string): boolean | null {
  return parseNullable(value, (v) => expectBoolean(v, field));
}

function parseFieldProvenance(value: unknown, field: string): FieldProvenance {
  const r = expectRecord(value, field);
  return {
    layer: parseOverrideLayer(r['layer'], `${field}.layer`),
    supported: expectBoolean(r['supported'], `${field}.supported`),
    ...(r['unsupported_reason'] !== undefined
      ? { unsupported_reason: expectNullableString(r['unsupported_reason'], `${field}.unsupported_reason`) }
      : {}),
  };
}

function parseFullAgentOverride(value: unknown, field: string): AgentOverride {
  const r = expectRecord(value, field);
  const out: AgentOverride = {};
  if (r['provider'] !== undefined) out.provider = parseNullable(r['provider'], (v) => parseHarnessId(v, `${field}.provider`));
  if (r['model'] !== undefined) out.model = expectNullableString(r['model'], `${field}.model`);
  if (r['effort'] !== undefined) out.effort = parseNullableEffortId(r['effort'], `${field}.effort`);
  if (r['temperature'] !== undefined) out.temperature = expectNullableNumber(r['temperature'], `${field}.temperature`);
  if (r['system_prompt'] !== undefined) out.system_prompt = expectNullableString(r['system_prompt'], `${field}.system_prompt`);
  if (r['main_prompt'] !== undefined) out.main_prompt = expectNullableString(r['main_prompt'], `${field}.main_prompt`);
  if (r['tools'] !== undefined) out.tools = parseNullable(r['tools'], (v) => parseToolPermissions(v, `${field}.tools`));
  if (r['sub_agents'] !== undefined) out.sub_agents = parseNullableBoolean(r['sub_agents'], `${field}.sub_agents`);
  if (r['items_added'] !== undefined) out.items_added = parseNullable(r['items_added'], (v) => expectStringArray(v, `${field}.items_added`));
  if (r['items_removed'] !== undefined) out.items_removed = parseNullable(r['items_removed'], (v) => expectStringArray(v, `${field}.items_removed`));
  if (r['knowledge_enabled'] !== undefined) out.knowledge_enabled = parseNullableBoolean(r['knowledge_enabled'], `${field}.knowledge_enabled`);
  if (r['brain_write'] !== undefined) out.brain_write = parseNullableBoolean(r['brain_write'], `${field}.brain_write`);
  if (r['budgets'] !== undefined) out.budgets = parseNullable(r['budgets'], (v) => parseInvocationBudgets(v, `${field}.budgets`));
  if (r['fallback_models'] !== undefined) out.fallback_models = parseNullable(r['fallback_models'], (v) => expectStringArray(v, `${field}.fallback_models`));
  if (r['context_mode'] !== undefined) out.context_mode = parseContextMode(r['context_mode'], `${field}.context_mode`);
  if (r['env_names'] !== undefined) out.env_names = parseNullable(r['env_names'], (v) => expectStringArray(v, `${field}.env_names`));
  if (r['enabled'] !== undefined) out.enabled = parseNullableBoolean(r['enabled'], `${field}.enabled`);
  return out;
}

function parseProjectAgentOverrideRow(value: unknown, field: string): ProjectAgentOverrideRow {
  const r = expectRecord(value, field);
  return {
    scope_key: expectString(r['scope_key'], `${field}.scope_key`),
    ...(r['agent_id'] !== undefined ? { agent_id: expectNullableString(r['agent_id'], `${field}.agent_id`) } : {}),
    override_patch: parseFullAgentOverride(r['override_patch'], `${field}.override_patch`),
    revision: expectNumber(r['revision'], `${field}.revision`),
    updated_at_utc_ms: expectNumber(r['updated_at_utc_ms'], `${field}.updated_at_utc_ms`),
  };
}

function parseRequiredContextMode(value: unknown, field: string): ContextMode {
  const parsed = parseContextMode(value, field);
  if (parsed === null) throw new Error(`Expected non-null ContextMode for ${field}`);
  return parsed;
}

function parseResolvedAgentSettings(value: unknown, field = 'ResolvedAgentSettings'): ResolvedAgentSettings {
  const r = expectRecord(value, field);
  const provRec = expectRecord(r['provenance'], `${field}.provenance`);
  const provenance: { [key in string]: FieldProvenance } = {};
  for (const [key, item] of Object.entries(provRec)) {
    provenance[key] = parseFieldProvenance(item, `${field}.provenance.${key}`);
  }
  return {
    agent_id: expectString(r['agent_id'], `${field}.agent_id`),
    provider: parseHarnessId(r['provider'], `${field}.provider`),
    ...(r['model'] !== undefined ? { model: expectNullableString(r['model'], `${field}.model`) } : {}),
    ...(r['effort'] !== undefined ? { effort: parseNullableEffortId(r['effort'], `${field}.effort`) } : {}),
    ...(r['temperature'] !== undefined ? { temperature: expectNullableNumber(r['temperature'], `${field}.temperature`) } : {}),
    system_prompt: expectString(r['system_prompt'], `${field}.system_prompt`),
    main_prompt: expectString(r['main_prompt'], `${field}.main_prompt`),
    tools: parseToolPermissions(r['tools'], `${field}.tools`),
    sub_agents: expectBoolean(r['sub_agents'], `${field}.sub_agents`),
    library_item_ids: expectStringArray(r['library_item_ids'], `${field}.library_item_ids`),
    knowledge_enabled: expectBoolean(r['knowledge_enabled'], `${field}.knowledge_enabled`),
    brain_write: expectBoolean(r['brain_write'], `${field}.brain_write`),
    budgets: parseInvocationBudgets(r['budgets'], `${field}.budgets`),
    fallback_models: expectStringArray(r['fallback_models'], `${field}.fallback_models`),
    context_mode: parseRequiredContextMode(r['context_mode'], `${field}.context_mode`),
    env_names: expectStringArray(r['env_names'], `${field}.env_names`),
    enabled: expectBoolean(r['enabled'], `${field}.enabled`),
    runnable: expectBoolean(r['runnable'], `${field}.runnable`),
    ...(r['not_runnable_reason'] !== undefined
      ? { not_runnable_reason: expectNullableString(r['not_runnable_reason'], `${field}.not_runnable_reason`) }
      : {}),
    provenance,
  };
}

function parseProjectAgentOverridesResponse(value: unknown, field = 'ProjectAgentOverridesResponse'): ProjectAgentOverridesResponse {
  const r = expectRecord(value, field);
  const rawAll = r['all_agents'];
  const rawResolved = r['resolved_agents'];
  return {
    ...(rawAll !== undefined
      ? { all_agents: rawAll === null ? null : parseProjectAgentOverrideRow(rawAll, `${field}.all_agents`) }
      : {}),
    agent_overrides: expectArray(r['agent_overrides'], `${field}.agent_overrides`).map((item, idx) =>
      parseProjectAgentOverrideRow(item, `${field}.agent_overrides[${String(idx)}]`),
    ),
    ...(rawResolved !== undefined
      ? {
          resolved_agents: expectArray(rawResolved, `${field}.resolved_agents`).map((item, idx) =>
            parseResolvedAgentSettings(item, `${field}.resolved_agents[${String(idx)}]`),
          ),
        }
      : {}),
  };
}

function parseDisabledNodeEffect(value: unknown, field: string): DisabledNodeEffect {
  const r = expectRecord(value, field);
  return {
    node_id: expectString(r['node_id'], `${field}.node_id`),
    severity: parseDisabledImpactSeverity(r['severity'], `${field}.severity`),
    summary: expectString(r['summary'], `${field}.summary`),
    affected_downstream: expectStringArray(r['affected_downstream'], `${field}.affected_downstream`),
    validation_errors: expectStringArray(r['validation_errors'], `${field}.validation_errors`),
  };
}

function parseOverridesConflict(rawText: string): OverridesConflictError | null {
  try {
    const parsed: unknown = JSON.parse(rawText);
    if (!isRecord(parsed)) return null;
    const detail = typeof parsed['detail'] === 'string' ? parsed['detail'] : 'Override revision conflict';
    const scopeKey = typeof parsed['scope_key'] === 'string' ? parsed['scope_key'] : '';
    const expected = typeof parsed['expected_revision'] === 'number' ? parsed['expected_revision'] : 0;
    const current = typeof parsed['current_revision'] === 'number' ? parsed['current_revision'] : 0;
    const rawRow = parsed['current_row'];
    const currentRow = rawRow !== undefined && rawRow !== null ? parseProjectAgentOverrideRow(rawRow, 'current_row') : null;
    return new OverridesConflictError(detail, scopeKey, expected, current, currentRow);
  } catch {
    return null;
  }
}

export function createOverridesApiClient(baseUrl: string): OverridesApiClient {
  const base = normalizeBaseUrl(baseUrl);
  return {
    getProjectAgentOverrides: (projectId) =>
      fetchJson(`${base}/api/projects/${encodeURIComponent(projectId)}/agent-overrides`, { method: 'GET' }, parseProjectAgentOverridesResponse),

    upsertProjectAgentOverrides: async (projectId, req) => {
      const response = await fetch(`${base}/api/projects/${encodeURIComponent(projectId)}/agent-overrides`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(req),
      });
      const rawText = await response.text();
      if (!response.ok) {
        if (response.status === 409) {
          throw parseOverridesConflict(rawText) ?? new OverridesConflictError(rawText || 'Override revision conflict', '', 0, 0, null);
        }
        let detail = response.statusText || `HTTP ${String(response.status)}`;
        try {
          const parsed: unknown = JSON.parse(rawText);
          if (isRecord(parsed) && typeof parsed['detail'] === 'string') detail = parsed['detail'];
        } catch {
          if (rawText.trim().length > 0) detail = rawText;
        }
        throw new Spec002ApiError(response.status, detail, []);
      }
      return parseProjectAgentOverridesResponse(JSON.parse(rawText));
    },

    getResolvedAgentSettings: (projectId, agentId, scope) => {
      const params = new URLSearchParams();
      if (scope?.flowId !== undefined) params.set('flow_id', scope.flowId);
      if (scope?.nodeId !== undefined) params.set('node_id', scope.nodeId);
      const qs = params.toString();
      return fetchJson(
        `${base}/api/projects/${encodeURIComponent(projectId)}/agents/${encodeURIComponent(agentId)}/resolved${qs.length > 0 ? `?${qs}` : ''}`,
        { method: 'GET' },
        parseResolvedAgentSettings,
      );
    },

    predictDisabledEffects: (flowId, req) =>
      fetchJson(
        `${base}/api/flows/${encodeURIComponent(flowId)}/disabled-effects`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => expectArray(raw, 'DisabledNodeEffect[]').map((item, idx) => parseDisabledNodeEffect(item, `DisabledNodeEffect[${String(idx)}]`)),
      ),
  };
}
