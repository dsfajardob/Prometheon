import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  AgentCardMove,
  AgentId,
  AgentLevelInfo,
  AgentLevelTier,
  AgentPerformanceCardPayload,
  AgentPerformanceRecord,
  ProjectId,
  SampledMetric,
  TightestPlanHealth,
} from '@prometheon/contracts';
import { parseAgentCategory } from './spec002ApiClient';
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
  normalizeBaseUrl,
  parseOutputKind,
} from './wireHelpers';

export interface CreateAgentCardsApiClientOptions {
  readonly baseUrl: string;
  readonly fetchImpl?: typeof fetch | undefined;
}

export interface AgentCardsApiClient {
  listAgentCards(
    projectId?: ProjectId,
  ): Promise<readonly AgentPerformanceCardPayload[]>;
  getAgentCard(
    agentId: AgentId,
    projectId?: ProjectId,
  ): Promise<AgentPerformanceCardPayload>;
}

function parseSampledMetric(
  value: unknown,
  field: string,
): SampledMetric | null {
  if (value === undefined || value === null) {
    return null;
  }
  const rec = expectRecord(value, field);
  return {
    value: expectNumber(rec['value'], `${field}.value`),
    sample_count: expectNumber(rec['sample_count'], `${field}.sample_count`),
  };
}

function parseLevelTier(value: unknown, field: string): AgentLevelTier {
  const rec = expectRecord(value, field);
  const maxRuns = expectNullableNumber(rec['max_runs'], `${field}.max_runs`);
  return {
    level: expectNumber(rec['level'], `${field}.level`),
    title: expectString(rec['title'], `${field}.title`),
    min_runs: expectNumber(rec['min_runs'], `${field}.min_runs`),
    ...(rec['max_runs'] !== undefined ? { max_runs: maxRuns } : {}),
  };
}

function parseLevelInfo(value: unknown, field: string): AgentLevelInfo {
  const rec = expectRecord(value, field);
  const nextLevelAt = expectNullableNumber(
    rec['next_level_at_runs'],
    `${field}.next_level_at_runs`,
  );
  return {
    level: expectNumber(rec['level'], `${field}.level`),
    title: expectString(rec['title'], `${field}.title`),
    completed_real_runs: expectNumber(
      rec['completed_real_runs'],
      `${field}.completed_real_runs`,
    ),
    ...(rec['next_level_at_runs'] !== undefined
      ? { next_level_at_runs: nextLevelAt }
      : {}),
    scale_tiers: expectArray(rec['scale_tiers'], `${field}.scale_tiers`).map(
      (tier, idx) => parseLevelTier(tier, `${field}.scale_tiers[${String(idx)}]`),
    ),
  };
}

function parsePerformanceRecord(
  value: unknown,
  field: string,
): AgentPerformanceRecord {
  const rec = expectRecord(value, field);
  return {
    total_real_runs: expectNumber(
      rec['total_real_runs'],
      `${field}.total_real_runs`,
    ),
    excluded_demo_runs: expectNumber(
      rec['excluded_demo_runs'],
      `${field}.excluded_demo_runs`,
    ),
    threshold_met: expectBoolean(
      rec['threshold_met'],
      `${field}.threshold_met`,
    ),
    min_runs_threshold: expectNumber(
      rec['min_runs_threshold'],
      `${field}.min_runs_threshold`,
    ),
    ...(rec['success_rate_pct'] !== undefined
      ? {
          success_rate_pct: parseSampledMetric(
            rec['success_rate_pct'],
            `${field}.success_rate_pct`,
          ),
        }
      : {}),
    ...(rec['median_duration_ms'] !== undefined
      ? {
          median_duration_ms: parseSampledMetric(
            rec['median_duration_ms'],
            `${field}.median_duration_ms`,
          ),
        }
      : {}),
    ...(rec['median_total_tokens'] !== undefined
      ? {
          median_total_tokens: parseSampledMetric(
            rec['median_total_tokens'],
            `${field}.median_total_tokens`,
          ),
        }
      : {}),
    ...(rec['median_cost_usd'] !== undefined
      ? {
          median_cost_usd: parseSampledMetric(
            rec['median_cost_usd'],
            `${field}.median_cost_usd`,
          ),
        }
      : {}),
  };
}

function parsePlanHealth(value: unknown, field: string): TightestPlanHealth {
  const rec = expectRecord(value, field);
  return {
    reported: expectBoolean(rec['reported'], `${field}.reported`),
    ...(rec['window_label'] !== undefined
      ? {
          window_label: expectNullableString(
            rec['window_label'],
            `${field}.window_label`,
          ),
        }
      : {}),
    ...(rec['remaining_percent'] !== undefined
      ? {
          remaining_percent: expectNullableNumber(
            rec['remaining_percent'],
            `${field}.remaining_percent`,
          ),
        }
      : {}),
    ...(rec['resets_at_label'] !== undefined
      ? {
          resets_at_label: expectNullableString(
            rec['resets_at_label'],
            `${field}.resets_at_label`,
          ),
        }
      : {}),
  };
}

function parseCardMove(value: unknown, field: string): AgentCardMove {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    label: expectString(rec['label'], `${field}.label`),
    kind: expectString(rec['kind'], `${field}.kind`),
  };
}

export function parseAgentPerformanceCardPayload(
  value: unknown,
  field: string = 'AgentPerformanceCardPayload',
): AgentPerformanceCardPayload {
  const rec = expectRecord(value, field);
  return {
    agent_id: expectString(rec['agent_id'], `${field}.agent_id`),
    name: expectString(rec['name'], `${field}.name`),
    role: expectString(rec['role'], `${field}.role`),
    category: parseAgentCategory(rec['category'], `${field}.category`),
    provider_label: expectString(
      rec['provider_label'],
      `${field}.provider_label`,
    ),
    ...(rec['model_label'] !== undefined
      ? {
          model_label: expectNullableString(
            rec['model_label'],
            `${field}.model_label`,
          ),
        }
      : {}),
    ...(rec['effort_label'] !== undefined
      ? {
          effort_label: expectNullableString(
            rec['effort_label'],
            `${field}.effort_label`,
          ),
        }
      : {}),
    output_kind: parseOutputKind(rec['output_kind'], `${field}.output_kind`),
    ...(rec['icon_glyph'] !== undefined
      ? {
          icon_glyph: expectNullableString(
            rec['icon_glyph'],
            `${field}.icon_glyph`,
          ),
        }
      : {}),
    ...(rec['icon_color'] !== undefined
      ? {
          icon_color: expectNullableString(
            rec['icon_color'],
            `${field}.icon_color`,
          ),
        }
      : {}),
    ...(rec['avatar_file'] !== undefined
      ? {
          avatar_file: expectNullableString(
            rec['avatar_file'],
            `${field}.avatar_file`,
          ),
        }
      : {}),
    level_info: parseLevelInfo(rec['level_info'], `${field}.level_info`),
    record: parsePerformanceRecord(rec['record'], `${field}.record`),
    plan_health: parsePlanHealth(rec['plan_health'], `${field}.plan_health`),
    moves: expectArray(rec['moves'], `${field}.moves`).map((move, idx) =>
      parseCardMove(move, `${field}.moves[${String(idx)}]`),
    ),
    fallback_models: expectStringArray(
      rec['fallback_models'],
      `${field}.fallback_models`,
    ),
  };
}

function buildScopeQuery(projectId?: ProjectId): string {
  if (projectId === undefined || projectId.trim().length === 0) {
    return '';
  }
  return `?project_id=${encodeURIComponent(projectId.trim())}`;
}

async function getCardJson<T>(
  fetchImpl: typeof fetch | undefined,
  url: string,
  parser: (raw: unknown) => T,
): Promise<T> {
  if (fetchImpl === undefined) {
    return fetchJson(url, { method: 'GET' }, parser);
  }
  const response = await fetchImpl(url, { method: 'GET' });
  if (!response.ok) {
    throw new Spec002ApiError(
      response.status,
      response.statusText || `HTTP ${String(response.status)}`,
      [],
    );
  }
  const parsed: unknown = JSON.parse(await response.text());
  return parser(parsed);
}

export function createAgentCardsApiClient(
  options: CreateAgentCardsApiClientOptions,
): AgentCardsApiClient {
  const base = normalizeBaseUrl(options.baseUrl);
  const { fetchImpl } = options;

  return {
    listAgentCards: (projectId?: ProjectId) =>
      getCardJson(
        fetchImpl,
        `${base}/api/agents/cards${buildScopeQuery(projectId)}`,
        (raw) =>
          expectArray(raw, 'cards').map((item, idx) =>
            parseAgentPerformanceCardPayload(item, `cards[${String(idx)}]`),
          ),
      ),
    getAgentCard: (agentId: AgentId, projectId?: ProjectId) =>
      getCardJson(
        fetchImpl,
        `${base}/api/agents/${encodeURIComponent(agentId)}/card${buildScopeQuery(projectId)}`,
        (raw) => parseAgentPerformanceCardPayload(raw, 'card'),
      ),
  };
}

export interface AgentCardsStoreState {
  readonly cardsByAgentId: Readonly<Record<string, AgentPerformanceCardPayload>>;
  readonly loading: boolean;
  readonly loadAgentCards: (
    client: AgentCardsApiClient,
    projectId?: ProjectId,
  ) => Promise<readonly AgentPerformanceCardPayload[]>;
  readonly loadAgentCard: (
    client: AgentCardsApiClient,
    agentId: AgentId,
    projectId?: ProjectId,
  ) => Promise<AgentPerformanceCardPayload | null>;
  readonly reset: () => void;
}

export const useAgentCardsStore: UseBoundStore<StoreApi<AgentCardsStoreState>> =
  create<AgentCardsStoreState>((set) => ({
    cardsByAgentId: {},
    loading: false,

    async loadAgentCards(
      client: AgentCardsApiClient,
      projectId?: ProjectId,
    ): Promise<readonly AgentPerformanceCardPayload[]> {
      set({ loading: true });
      try {
        const cards = await client.listAgentCards(projectId);
        const nextMap: Record<string, AgentPerformanceCardPayload> = {};
        for (const card of cards) {
          nextMap[card.agent_id] = card;
        }
        set({ cardsByAgentId: nextMap, loading: false });
        return cards;
      } catch {
        set({ loading: false });
        return [];
      }
    },

    async loadAgentCard(
      client: AgentCardsApiClient,
      agentId: AgentId,
      projectId?: ProjectId,
    ): Promise<AgentPerformanceCardPayload | null> {
      set({ loading: true });
      try {
        const card = await client.getAgentCard(agentId, projectId);
        set((state) => ({
          cardsByAgentId: {
            ...state.cardsByAgentId,
            [card.agent_id]: card,
          },
          loading: false,
        }));
        return card;
      } catch {
        set({ loading: false });
        return null;
      }
    },

    reset(): void {
      set({ cardsByAgentId: {}, loading: false });
    },
  }));
