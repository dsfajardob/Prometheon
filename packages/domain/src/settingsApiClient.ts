import type {
  AgentAttribution, AgentNotRunnableReason, CoordinatorSettings, CoordinatorSettingsResponse, CoordinatorUnavailable,
} from '@prometheon/contracts';
import { parseFallbackEntry } from './apiClient';
import { parseCoordinatorCommands, parseEffortId, parseHarnessId } from './spec002ApiClient';
import {
  Spec002ApiError, expectArray, expectNullableString, expectRecord, expectString, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** `GET` and `PATCH /api/settings/orchestrator`: who answers a session's plain chat messages. */
export interface SettingsApiClient {
  readonly getCoordinatorSettings: () => Promise<CoordinatorSettingsResponse>;
  /** Replaces the stored settings with `settings` as a whole (a key left out is unset); a bad value answers 422. */
  readonly updateCoordinatorSettings: (settings: CoordinatorSettings) => Promise<CoordinatorSettingsResponse>;
}

/** One key of `CoordinatorSettings`; a refused write is shown at the key it names. */
export type CoordinatorSettingsField = keyof CoordinatorSettings;
export type CoordinatorFieldErrors = Readonly<Partial<Record<CoordinatorSettingsField, string>>>;

const FIELDS = ['agent_id', 'default_harness_id', 'model_override', 'effort_override', 'fallback_models'] as const satisfies readonly CoordinatorSettingsField[];

/** The settings with every `null` key left out, as the `PATCH` body is read: a missing key is unset. */
export function compactCoordinatorSettings(s: CoordinatorSettings): CoordinatorSettings {
  return {
    ...(s.agent_id != null ? { agent_id: s.agent_id } : {}),
    ...(s.default_harness_id != null ? { default_harness_id: s.default_harness_id } : {}),
    ...(s.model_override != null ? { model_override: s.model_override } : {}),
    ...(s.effort_override != null ? { effort_override: s.effort_override } : {}),
    ...(s.fallback_models != null ? { fallback_models: s.fallback_models } : {}),
  };
}

/** A refused write by settings key: a 422's fields at their keys, else its message at the key that changed. */
export function coordinatorFieldErrors(err: unknown, changed: CoordinatorSettingsField): CoordinatorFieldErrors {
  const refused = err instanceof Spec002ApiError && err.status === 422 ? err.fields : [];
  const named = refused.flatMap((f) => {
    const key = FIELDS.find((k) => f.field === k || f.field.startsWith(`${k}.`) || f.field.startsWith(`${k}[`));
    return key === undefined ? [] : [[key, f.message] as const];
  });
  if (named.length > 0) return Object.fromEntries(named);
  const message = err instanceof Error && err.message.trim().length > 0 ? err.message : 'The change was not saved.';
  return { [changed]: message };
}

const optional = <T>(value: unknown, parse: (v: unknown) => T): T | null => (value === undefined || value === null ? null : parse(value));

function parseNotRunnable(value: unknown, field: string): AgentNotRunnableReason {
  if (value === 'CustomProgram') return 'CustomProgram';
  const r = expectRecord(value, field);
  const idOf = (v: unknown, name: string): string => parseHarnessId(expectRecord(v, `${field}.${name}`)['harness_id'], `${field}.${name}.harness_id`);
  if (r['HarnessNotInstalled'] !== undefined) return { HarnessNotInstalled: { harness_id: idOf(r['HarnessNotInstalled'], 'HarnessNotInstalled') } };
  if (r['UnknownHarness'] !== undefined) return { UnknownHarness: { harness_id: idOf(r['UnknownHarness'], 'UnknownHarness') } };
  throw new Error(`Invalid AgentNotRunnableReason for ${field}`);
}

function parseUnavailable(value: unknown, field: string): CoordinatorUnavailable {
  const r = expectRecord(value, field);
  switch (r['kind']) {
    case 'no_agent': return { kind: 'no_agent' };
    case 'unknown_agent': return { kind: 'unknown_agent', agent_id: expectString(r['agent_id'], `${field}.agent_id`) };
    case 'not_runnable': return { kind: 'not_runnable', reason: parseNotRunnable(r['reason'], `${field}.reason`) };
    case 'no_tool_server': return { kind: 'no_tool_server', harness_id: parseHarnessId(r['harness_id'], `${field}.harness_id`) };
    default: throw new Error(`Invalid CoordinatorUnavailable for ${field}`);
  }
}

function parseSettings(value: unknown, field: string): CoordinatorSettings {
  const r = expectRecord(value, field);
  return compactCoordinatorSettings({
    agent_id: expectNullableString(r['agent_id'], `${field}.agent_id`),
    default_harness_id: optional(r['default_harness_id'], (v) => parseHarnessId(v, `${field}.default_harness_id`)),
    model_override: expectNullableString(r['model_override'], `${field}.model_override`),
    effort_override: optional(r['effort_override'], (v) => parseEffortId(v, `${field}.effort_override`)),
    fallback_models: optional(r['fallback_models'], (v) => expectArray(v, `${field}.fallback_models`)
      .map((e, i) => parseFallbackEntry(e, `${field}.fallback_models[${String(i)}]`))),
  });
}

function parseAttribution(value: unknown, field: string): AgentAttribution {
  const r = expectRecord(value, field);
  const model = expectNullableString(r['model_id'], `${field}.model_id`);
  return {
    agent_id: expectString(r['agent_id'], `${field}.agent_id`),
    agent_name: expectString(r['agent_name'], `${field}.agent_name`),
    harness_id: parseHarnessId(r['harness_id'], `${field}.harness_id`),
    harness_display_name: expectString(r['harness_display_name'], `${field}.harness_display_name`),
    ...(model !== null ? { model_id: model } : {}),
  };
}

function parseResponse(raw: unknown): CoordinatorSettingsResponse {
  const r = expectRecord(raw, 'CoordinatorSettingsResponse');
  const resolved = optional(r['resolved'], (v) => parseAttribution(v, 'resolved'));
  const effort = optional(r['resolved_effort'], (v) => parseEffortId(v, 'resolved_effort'));
  const unavailable = optional(r['unavailable'], (v) => parseUnavailable(v, 'unavailable'));
  return {
    settings: parseSettings(r['settings'], 'settings'),
    ...(resolved !== null ? { resolved } : {}),
    ...(effort !== null ? { resolved_effort: effort } : {}),
    // A name that is no command is refused, so the screen never shows an action it cannot name.
    commands: parseCoordinatorCommands(expectArray(r['commands'], 'commands'), 'commands') ?? [],
    ...(unavailable !== null ? { unavailable } : {}),
  };
}

export function createSettingsApiClient(baseUrl: string): SettingsApiClient {
  const url = `${normalizeBaseUrl(baseUrl)}/api/settings/orchestrator`;
  return {
    getCoordinatorSettings: () => fetchJson(url, { method: 'GET' }, parseResponse),
    updateCoordinatorSettings: (settings) => fetchJson(url, {
      method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(compactCoordinatorSettings(settings)),
    }, parseResponse),
  };
}
