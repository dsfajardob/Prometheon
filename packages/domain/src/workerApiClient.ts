import type { AgentId, AgentProfile, AppSettings, LocalServerProbe } from '@prometheon/contracts';
import { parseAgentProfile } from './spec002ApiClient';
import {
  expectBoolean, expectNullableNumber, expectNullableString, expectRecord, expectString, expectStringArray,
  fetchJson, fetchVoid, normalizeBaseUrl,
} from './wireHelpers';

export interface WorkerApiClient {
  getSettings(): Promise<AppSettings>;
  /** Changes only the keys given; a key set to `null` is removed. */
  patchSettings(patch: AppSettings): Promise<AppSettings>;
  /** Asks the local model server for its models: the given address, or the saved one without it. */
  checkLocalModels(url?: string): Promise<LocalServerProbe>;
  uploadAgentAvatar(agentId: AgentId, file: Blob): Promise<AgentProfile>;
  deleteAgentAvatar(agentId: AgentId): Promise<void>;
  agentAvatarUrl(agentId: AgentId): string;
}

export function versionedAgentAvatarUrl(
  client: Pick<WorkerApiClient, 'agentAvatarUrl'>,
  agentId: AgentId,
  updatedAtUtcMs: number,
): string {
  return `${client.agentAvatarUrl(agentId)}?v=${String(updatedAtUtcMs)}`;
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
    ...(rec['local_model_server_url'] !== undefined ? { local_model_server_url: optStr('local_model_server_url') } : {}),
    ...(rec['stall_warn_minutes'] !== undefined ? { stall_warn_minutes: expectNullableNumber(rec['stall_warn_minutes'], `${field}.stall_warn_minutes`) } : {}),
    ...(rec['stall_stop_minutes'] !== undefined ? { stall_stop_minutes: expectNullableNumber(rec['stall_stop_minutes'], `${field}.stall_stop_minutes`) } : {}),
    ...(rec['keep_awake_while_running'] !== undefined
      ? { keep_awake_while_running: rec['keep_awake_while_running'] === null ? null : expectBoolean(rec['keep_awake_while_running'], `${field}.keep_awake_while_running`) }
      : {}),
  };
}

export function parseLocalServerProbe(value: unknown, field: string): LocalServerProbe {
  const rec = expectRecord(value, field);
  const status = rec['status'];
  switch (status) {
    case 'not_configured':
      return { status };
    case 'reachable':
      return {
        status,
        chat_models: expectStringArray(rec['chat_models'], `${field}.chat_models`),
        embedding_models: expectStringArray(rec['embedding_models'], `${field}.embedding_models`),
      };
    case 'unreachable':
    case 'invalid_response':
      return { status, message: expectString(rec['message'], `${field}.message`) };
    default:
      throw new Error(`Unknown status for ${field}`);
  }
}

export function createWorkerApiClient(baseUrl: string): WorkerApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const avatarPath = (id: AgentId): string => `${base}/api/agents/${encodeURIComponent(id)}/avatar`;
  return {
    getSettings: () => fetchJson(`${base}/api/settings`, { method: 'GET' }, (raw) => parseAppSettings(raw, 'settings')),
    patchSettings: (patch) =>
      fetchJson(
        `${base}/api/settings`,
        { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(patch) },
        (raw) => parseAppSettings(raw, 'settings'),
      ),
    checkLocalModels: (url) =>
      fetchJson(
        `${base}/api/local-models/check`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(url === undefined ? {} : { url }) },
        (raw) => parseLocalServerProbe(raw, 'probe'),
      ),
    uploadAgentAvatar: (agentId, file) =>
      fetchJson(
        avatarPath(agentId),
        { method: 'POST', headers: file.type.trim().length > 0 ? { 'Content-Type': file.type } : {}, body: file },
        (raw) => parseAgentProfile(raw, 'agent'),
      ),
    deleteAgentAvatar: (agentId) => fetchVoid(avatarPath(agentId), { method: 'DELETE' }),
    agentAvatarUrl: avatarPath,
  };
}
