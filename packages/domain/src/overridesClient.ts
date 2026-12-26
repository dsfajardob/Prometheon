import type {
  AgentId, ContextMode, DisabledImpactSeverity, DisabledNodeEffect,
  FieldProvenance, FlowId, NodeId, OverrideLayer, PredictDisabledEffectsRequest,
  ProjectAgentOverrideRow, ProjectAgentOverridesResponse, ProjectId,
  ResolvedAgentSettings, UpsertProjectAgentOverridesRequest,
} from '@prometheon/contracts';
import { parseAgentOverride } from './apiClient';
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

function parseProjectAgentOverrideRow(value: unknown, field: string): ProjectAgentOverrideRow {
  const r = expectRecord(value, field);
  return {
    scope_key: expectString(r['scope_key'], `${field}.scope_key`),
    ...(r['agent_id'] !== undefined ? { agent_id: expectNullableString(r['agent_id'], `${field}.agent_id`) } : {}),
    override_patch: parseAgentOverride(r['override_patch'], `${field}.override_patch`),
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
    ...(r['asset_output_path'] !== undefined
      ? { asset_output_path: expectNullableString(r['asset_output_path'], `${field}.asset_output_path`) }
      : {}),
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
