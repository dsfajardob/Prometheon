import type {
  AgentId, AgentProfile, AppSettings, ContextMode, DataFieldDef, DataFieldType,
} from '@prometheon/contracts';
import { parseAgentProfile } from './spec002ApiClient';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString,
  expectRecord, expectString, expectStringArray, fetchJson, fetchVoid,
  isRecord, normalizeBaseUrl,
} from './wireHelpers';

export interface WorkerApiClient {
  getSettings(): Promise<AppSettings>;
  putSettings(settings: AppSettings): Promise<AppSettings>;
  uploadAgentAvatar(agentId: AgentId, file: Blob): Promise<AgentProfile>;
  deleteAgentAvatar(agentId: AgentId): Promise<void>;
  agentAvatarUrl(agentId: AgentId): string;
}

function parseContextMode(value: unknown, field: string): ContextMode | null {
  if (value === undefined || value === null) return null;
  if (value === 'resume' || value === 'fresh') return value;
  throw new Error(`Invalid ContextMode for ${field}`);
}

function parseDataFieldType(value: unknown, field: string): DataFieldType {
  switch (value) {
    case 'number': case 'text': case 'yes_no': case 'list': case 'object': case 'date_time':
      return value;
    default:
      throw new Error(`Invalid DataFieldType for ${field}`);
  }
}

function parseDataFieldDef(value: unknown, field: string): DataFieldDef {
  const rec = expectRecord(value, field);
  return {
    name: expectString(rec['name'], `${field}.name`),
    field_type: parseDataFieldType(rec['field_type'], `${field}.field_type`),
    ...(rec['required'] !== undefined ? { required: expectBoolean(rec['required'], `${field}.required`) } : {}),
    ...(rec['description'] !== undefined ? { description: expectNullableString(rec['description'], `${field}.description`) } : {}),
  };
}

export function parseAppSettings(value: unknown, field: string): AppSettings {
  const rec = expectRecord(value, field);
  const optStr = (key: string): string | null =>
    expectNullableString(rec[key], `${field}.${key}`);
  return {
    ...(rec['default_orchestrator_harness'] !== undefined ? { default_orchestrator_harness: optStr('default_orchestrator_harness') } : {}),
    ...(rec['workspace_root'] !== undefined ? { workspace_root: optStr('workspace_root') } : {}),
    ...(rec['default_max_parallel_cards'] !== undefined
      ? { default_max_parallel_cards: expectNullableNumber(rec['default_max_parallel_cards'], `${field}.default_max_parallel_cards`) }
      : {}),
    ...(rec['skill_library_path'] !== undefined ? { skill_library_path: optStr('skill_library_path') } : {}),
    ...(rec['legacy_code_check_command'] !== undefined ? { legacy_code_check_command: optStr('legacy_code_check_command') } : {}),
  };
}

function parseAgentProfileWithV2(value: unknown, field: string): AgentProfile {
  const parsed = parseAgentProfile(value, field);
  if (!isRecord(value)) return parsed;
  const rawContract = value['output_contract'];
  const outputContract =
    parsed.output_contract.kind === 'data' && isRecord(rawContract) && rawContract['fields'] !== undefined
      ? {
          ...parsed.output_contract,
          fields: rawContract['fields'] === null
            ? null
            : expectArray(rawContract['fields'], `${field}.output_contract.fields`).map((item, idx) =>
                parseDataFieldDef(item, `${field}.output_contract.fields[${String(idx)}]`),
              ),
        }
      : parsed.output_contract;
  const rawUi = value['ui_meta'];
  const uiMeta =
    parsed.ui_meta != null && isRecord(rawUi)
      ? {
          ...parsed.ui_meta,
          ...(rawUi['context_mode'] !== undefined ? { context_mode: parseContextMode(rawUi['context_mode'], `${field}.ui_meta.context_mode`) } : {}),
          ...(rawUi['env_names'] !== undefined ? { env_names: rawUi['env_names'] === null ? null : expectStringArray(rawUi['env_names'], `${field}.ui_meta.env_names`) } : {}),
          ...(rawUi['sort_index'] !== undefined ? { sort_index: expectNullableNumber(rawUi['sort_index'], `${field}.ui_meta.sort_index`) } : {}),
          ...(rawUi['avatar_file'] !== undefined ? { avatar_file: expectNullableString(rawUi['avatar_file'], `${field}.ui_meta.avatar_file`) } : {}),
        }
      : parsed.ui_meta ?? null;
  return { ...parsed, output_contract: outputContract, ui_meta: uiMeta };
}

export function createWorkerApiClient(baseUrl: string): WorkerApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const avatarPath = (id: AgentId): string => `${base}/api/agents/${encodeURIComponent(id)}/avatar`;
  return {
    getSettings: () => fetchJson(`${base}/api/settings`, { method: 'GET' }, (raw) => parseAppSettings(raw, 'settings')),
    putSettings: (settings) =>
      fetchJson(
        `${base}/api/settings`,
        { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(settings) },
        (raw) => parseAppSettings(raw, 'settings'),
      ),
    uploadAgentAvatar: (agentId, file) =>
      fetchJson(
        avatarPath(agentId),
        { method: 'POST', headers: file.type.trim().length > 0 ? { 'Content-Type': file.type } : {}, body: file },
        (raw) => parseAgentProfileWithV2(raw, 'agent'),
      ),
    deleteAgentAvatar: (agentId) => fetchVoid(avatarPath(agentId), { method: 'DELETE' }),
    agentAvatarUrl: avatarPath,
  };
}
