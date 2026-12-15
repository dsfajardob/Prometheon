import type {
  AgentId,
  AgentProfile,
  AppSettings,
  ContextMode,
  DataFieldDef,
  DataFieldType,
} from '@prometheon/contracts';
import { parseAgentProfile } from './spec002ApiClient';
import {
  expectArray,
  expectBoolean,
  expectNullableNumber,
  expectNullableString,
  expectRecord,
  expectString,
  expectStringArray,
  fetchJson,
  fetchVoid,
  isRecord,
  normalizeBaseUrl,
} from './wireHelpers';

export interface WorkerApiClient {
  getSettings(): Promise<AppSettings>;
  putSettings(settings: AppSettings): Promise<AppSettings>;
  uploadAgentAvatar(agentId: AgentId, file: Blob): Promise<AgentProfile>;
  deleteAgentAvatar(agentId: AgentId): Promise<void>;
  agentAvatarUrl(agentId: AgentId): string;
}

function parseNullableContextMode(
  value: unknown,
  field: string,
): ContextMode | null {
  if (value === undefined || value === null) {
    return null;
  }
  if (value === 'resume' || value === 'fresh') {
    return value;
  }
  throw new Error(`Invalid ContextMode for ${field}`);
}

function parseDataFieldType(value: unknown, field: string): DataFieldType {
  switch (value) {
    case 'number':
    case 'text':
    case 'yes_no':
    case 'list':
    case 'object':
    case 'date_time':
      return value;
    default:
      throw new Error(`Invalid DataFieldType for ${field}`);
  }
}

function parseDataFieldDef(value: unknown, field: string): DataFieldDef {
  const rec = expectRecord(value, field);
  const rawRequired = rec['required'];
  const rawDescription = rec['description'];
  return {
    name: expectString(rec['name'], `${field}.name`),
    field_type: parseDataFieldType(rec['field_type'], `${field}.field_type`),
    ...(rawRequired !== undefined
      ? { required: expectBoolean(rawRequired, `${field}.required`) }
      : {}),
    ...(rawDescription !== undefined
      ? {
          description: expectNullableString(
            rawDescription,
            `${field}.description`,
          ),
        }
      : {}),
  };
}

export function parseAppSettings(value: unknown, field: string): AppSettings {
  const rec = expectRecord(value, field);
  return {
    ...(rec['default_orchestrator_harness'] !== undefined
      ? {
          default_orchestrator_harness: expectNullableString(
            rec['default_orchestrator_harness'],
            `${field}.default_orchestrator_harness`,
          ),
        }
      : {}),
    ...(rec['workspace_root'] !== undefined
      ? {
          workspace_root: expectNullableString(
            rec['workspace_root'],
            `${field}.workspace_root`,
          ),
        }
      : {}),
    ...(rec['default_max_parallel_cards'] !== undefined
      ? {
          default_max_parallel_cards: expectNullableNumber(
            rec['default_max_parallel_cards'],
            `${field}.default_max_parallel_cards`,
          ),
        }
      : {}),
    ...(rec['skill_library_path'] !== undefined
      ? {
          skill_library_path: expectNullableString(
            rec['skill_library_path'],
            `${field}.skill_library_path`,
          ),
        }
      : {}),
    ...(rec['legacy_code_check_command'] !== undefined
      ? {
          legacy_code_check_command: expectNullableString(
            rec['legacy_code_check_command'],
            `${field}.legacy_code_check_command`,
          ),
        }
      : {}),
  };
}

function parseAgentProfileWithV2(value: unknown, field: string): AgentProfile {
  const parsed = parseAgentProfile(value, field);
  if (!isRecord(value)) {
    return parsed;
  }

  let outputContract = parsed.output_contract;
  const rawContract = value['output_contract'];
  if (
    outputContract.kind === 'data' &&
    isRecord(rawContract) &&
    rawContract['fields'] !== undefined
  ) {
    const rawFields = rawContract['fields'];
    outputContract = {
      ...outputContract,
      fields:
        rawFields === null
          ? null
          : expectArray(rawFields, `${field}.output_contract.fields`).map(
              (item, idx) =>
                parseDataFieldDef(
                  item,
                  `${field}.output_contract.fields[${String(idx)}]`,
                ),
            ),
    };
  }

  let uiMeta = parsed.ui_meta ?? null;
  const rawUiMeta = value['ui_meta'];
  if (uiMeta !== null && isRecord(rawUiMeta)) {
    uiMeta = {
      ...uiMeta,
      ...(rawUiMeta['context_mode'] !== undefined
        ? {
            context_mode: parseNullableContextMode(
              rawUiMeta['context_mode'],
              `${field}.ui_meta.context_mode`,
            ),
          }
        : {}),
      ...(rawUiMeta['env_names'] !== undefined
        ? {
            env_names:
              rawUiMeta['env_names'] === null
                ? null
                : expectStringArray(
                    rawUiMeta['env_names'],
                    `${field}.ui_meta.env_names`,
                  ),
          }
        : {}),
      ...(rawUiMeta['sort_index'] !== undefined
        ? {
            sort_index: expectNullableNumber(
              rawUiMeta['sort_index'],
              `${field}.ui_meta.sort_index`,
            ),
          }
        : {}),
      ...(rawUiMeta['avatar_file'] !== undefined
        ? {
            avatar_file: expectNullableString(
              rawUiMeta['avatar_file'],
              `${field}.ui_meta.avatar_file`,
            ),
          }
        : {}),
    };
  }

  return {
    ...parsed,
    output_contract: outputContract,
    ui_meta: uiMeta,
  };
}

export function createWorkerApiClient(baseUrl: string): WorkerApiClient {
  const base = normalizeBaseUrl(baseUrl);

  return {
    getSettings(): Promise<AppSettings> {
      return fetchJson(
        `${base}/api/settings`,
        { method: 'GET' },
        (raw) => parseAppSettings(raw, 'settings'),
      );
    },

    putSettings(settings: AppSettings): Promise<AppSettings> {
      return fetchJson(
        `${base}/api/settings`,
        {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(settings),
        },
        (raw) => parseAppSettings(raw, 'settings'),
      );
    },

    uploadAgentAvatar(agentId: AgentId, file: Blob): Promise<AgentProfile> {
      const headers: Record<string, string> =
        file.type.trim().length > 0 ? { 'Content-Type': file.type } : {};
      return fetchJson(
        `${base}/api/agents/${encodeURIComponent(agentId)}/avatar`,
        {
          method: 'POST',
          headers,
          body: file,
        },
        (raw) => parseAgentProfileWithV2(raw, 'agent'),
      );
    },

    deleteAgentAvatar(agentId: AgentId): Promise<void> {
      return fetchVoid(
        `${base}/api/agents/${encodeURIComponent(agentId)}/avatar`,
        { method: 'DELETE' },
      );
    },

    agentAvatarUrl(agentId: AgentId): string {
      return `${base}/api/agents/${encodeURIComponent(agentId)}/avatar`;
    },
  };
}
