import type {
  AfterRestartPolicy, AgentId, AgentProfile, AppSettings, ConcurrencySettings, ConfirmableAction, DateStyle, DefaultCli,
  DefaultCliResolution, DefaultCliStatus, DensityPreference, EffectivePreferences, EffectsPreference, HourCycle, LocalServerProbe,
  MotionPreference, NotificationKind, ProjectId, SettingSource, SettingsExportFile, SettingsImportPreview,
  SettingsStorageInfo, StartPage, ThemePreference, YoloConfig,
} from '@prometheon/contracts';
import { parseGateKind } from './apiClient';
import { parseAgentProfile, parseEffortId, parseHarnessId } from './spec002ApiClient';
import {
  expectBoolean, expectRecord, expectString, expectStringArray, fetchJson, fetchVoid, normalizeBaseUrl, expectArray, expectNumber, parseFieldValidationError,
} from './wireHelpers';

/** Structural extension of `AppSettings` carrying optional `setup_completed` cleanly before and after bindings regeneration. */
export type AppSettingsWithSetup = AppSettings & {
  setup_completed?: boolean | null;
};

export interface WorkerApiClient {
  getSettings(): Promise<AppSettingsWithSetup>;
  /** Changes only the keys given; a key set to `null` is removed. */
  patchSettings(patch: AppSettingsWithSetup): Promise<AppSettingsWithSetup>;
  /** Every preference in force with its source: the user's, or one project's with `projectId`. */
  getEffectivePreferences(projectId: ProjectId | null): Promise<EffectivePreferences>;
  /** Asks the local model server for its models: the given address, or the saved one without it. */
  checkLocalModels(url?: string): Promise<LocalServerProbe>;
  uploadAgentAvatar(agentId: AgentId, file: Blob): Promise<AgentProfile>;
  deleteAgentAvatar(agentId: AgentId): Promise<void>;
  agentAvatarUrl(agentId: AgentId): string;
  /** The user's settings file as `prometheon-settings.json` carries it. */
  exportSettings(): Promise<SettingsExportFile>;
  /** Sends an export file as it is; with `dryRun` nothing is written and the answer is the preview. */
  importSettings(file: Blob, dryRun: boolean): Promise<SettingsImportPreview>;
  /** Puts every setting back to its app default; projects, agents and flows are untouched. */
  resetSettings(): Promise<AppSettingsWithSetup>;
  getSettingsStorage(): Promise<SettingsStorageInfo>;
}

export function versionedAgentAvatarUrl(
  client: Pick<WorkerApiClient, 'agentAvatarUrl'>,
  agentId: AgentId,
  updatedAtUtcMs: number,
): string {
  return `${client.agentAvatarUrl(agentId)}?v=${String(updatedAtUtcMs)}`;
}

type Parse<T> = (value: unknown, field: string) => T;

function orNull<T>(parse: Parse<T>): Parse<T | null> {
  return (value, field) => (value === null ? null : parse(value, field));
}

function listOf<T>(parse: Parse<T>): Parse<T[]> {
  return (value, field) => expectArray(value, field).map((item, i) => parse(item, `${field}[${String(i)}]`));
}

function oneOf<T extends string>(name: string, values: Readonly<Record<T, true>>): Parse<T> {
  const isMember = (value: string): value is T => Object.hasOwn(values, value);
  return (value, field) => {
    if (typeof value === 'string' && isMember(value)) return value;
    throw new Error(`Invalid ${name} for ${field}`);
  };
}

/** `{}` when the key is missing, else the key with its parsed value. */
function opt<K extends string, T>(rec: Record<string, unknown>, key: K, path: string, parse: Parse<T>): { [P in K]?: T } {
  const out: { [P in K]?: T } = {};
  const value = rec[key];
  if (value !== undefined) out[key] = parse(value, `${path}.${key}`);
  return out;
}

const parseAfterRestart = oneOf<AfterRestartPolicy>('AfterRestartPolicy', { wait_paused: true, auto_resume: true });
const parseStartPage = oneOf<StartPage>('StartPage', {
  home: true, flows: true, builder: true, agents: true, library: true, watch: true, dashboard: true,
});
const parseHourCycle = oneOf<HourCycle>('HourCycle', { system: true, h24: true, h12: true });
const parseDateStyle = oneOf<DateStyle>('DateStyle', { system: true, day_month_year: true, month_day_year: true, iso: true });
const parseTheme = oneOf<ThemePreference>('ThemePreference', { light: true, dark: true, system: true });
const parseDensity = oneOf<DensityPreference>('DensityPreference', { comfortable: true, compact: true });
const parseMotion = oneOf<MotionPreference>('MotionPreference', { system: true, reduced: true });
const parseEffects = oneOf<EffectsPreference>('EffectsPreference', { auto: true, full: true, reduced: true });
const parseNotificationKind = oneOf<NotificationKind>('NotificationKind', { needs_you: true, session_ended: true, quota_exhausted: true });
const parseConfirmable = oneOf<ConfirmableAction>('ConfirmableAction', { duplicate_flow: true, delete_flow: true, delete_nodes: true });
const parseSource = oneOf<SettingSource>('SettingSource', { app_default: true, user: true, project: true });
const parseCliStatus = oneOf<DefaultCliStatus>('DefaultCliStatus', {
  ready: true, not_set: true, not_installed: true, model_unavailable: true, none_installed: true,
});

function parseConcurrency(value: unknown, field: string): ConcurrencySettings {
  const rec = expectRecord(value, field);
  const caps = rec['per_harness_caps'];
  return {
    ...opt(rec, 'global_max_workers', field, expectNumber),
    ...opt(rec, 'local_model_max_workers', field, expectNumber),
    ...(caps !== undefined
      ? { per_harness_caps: Object.fromEntries(Object.entries(expectRecord(caps, `${field}.per_harness_caps`)).map(([id, n]) => [id, expectNumber(n, `${field}.per_harness_caps.${id}`)])) }
      : {}),
  };
}

function parseDefaultCli(value: unknown, field: string): DefaultCli {
  const rec = expectRecord(value, field);
  return {
    harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`),
    ...opt(rec, 'model', field, orNull(expectString)),
    ...opt(rec, 'effort', field, orNull(parseEffortId)),
  };
}

function parseYolo(value: unknown, field: string): YoloConfig {
  const rec = expectRecord(value, field);
  return {
    ...opt(rec, 'auto_resolve_gates', field, orNull(listOf(parseGateKind))),
    ...opt(rec, 'auto_answer_questions', field, orNull(expectBoolean)),
  };
}

/** Parses every key of the settings file; a missing key stays missing, `null` stays `null`. */
export function parseAppSettings(value: unknown, field: string): AppSettingsWithSetup {
  const rec = expectRecord(value, field);
  const str = orNull(expectString);
  const num = orNull(expectNumber);
  const sub = <T>(parse: (r: Record<string, unknown>, path: string) => T): Parse<T | null> =>
    orNull((v, f) => parse(expectRecord(v, f), f));
  return {
    ...opt(rec, 'default_orchestrator_harness', field, str),
    ...opt(rec, 'workspace_root', field, str),
    ...opt(rec, 'default_max_parallel_cards', field, num),
    ...opt(rec, 'skill_library_path', field, str),
    ...opt(rec, 'legacy_code_check_command', field, str),
    ...opt(rec, 'local_model_server_url', field, str),
    ...opt(rec, 'stall_warn_minutes', field, num),
    ...opt(rec, 'stall_stop_minutes', field, num),
    ...opt(rec, 'after_restart', field, orNull(parseAfterRestart)),
    ...opt(rec, 'concurrency', field, orNull(parseConcurrency)),
    ...opt(rec, 'keep_awake_while_running', field, orNull(expectBoolean)),
    ...opt(rec, 'profile', field, sub((r, p) => ({ ...opt(r, 'display_name', p, str) }))),
    ...opt(rec, 'locale', field, sub((r, p) => ({
      // A language tag; the daemon checks its shape and keeps a tag whose pack is not installed.
      ...opt(r, 'language', p, str),
      ...opt(r, 'hour_cycle', p, orNull(parseHourCycle)),
      ...opt(r, 'date_style', p, orNull(parseDateStyle)),
    }))),
    ...opt(rec, 'start_page', field, orNull(parseStartPage)),
    ...opt(rec, 'default_cli', field, orNull(parseDefaultCli)),
    ...opt(rec, 'default_yolo', field, orNull(parseYolo)),
    ...opt(rec, 'appearance', field, sub((r, p) => ({
      ...opt(r, 'theme', p, orNull(parseTheme)),
      ...opt(r, 'density', p, orNull(parseDensity)),
      ...opt(r, 'motion', p, orNull(parseMotion)),
      ...opt(r, 'theme_pack', p, str),
      ...opt(r, 'effects', p, orNull(parseEffects)),
      ...opt(r, 'raw_theme_css', p, orNull(expectBoolean)),
    }))),
    ...opt(rec, 'notifications', field, sub((r, p) => ({
      ...opt(r, 'enabled', p, orNull(expectBoolean)),
      ...opt(r, 'kinds', p, orNull(listOf(parseNotificationKind))),
      ...opt(r, 'sound', p, orNull(expectBoolean)),
    }))),
    ...opt(rec, 'confirmations', field, sub((r, p) => ({ ...opt(r, 'skip', p, orNull(listOf(parseConfirmable))) }))),
    ...opt(rec, 'builder_billing_opt_in', field, orNull(expectStringArray)),
    ...opt(rec, 'kept_rounds', field, num),
    ...opt(rec, 'setup_completed', field, orNull(expectBoolean)),
  };
}

function parseDefaultCliResolution(value: unknown, field: string): DefaultCliResolution {
  const rec = expectRecord(value, field);
  return {
    ...opt(rec, 'chosen', field, orNull(parseDefaultCli)),
    ...opt(rec, 'effective', field, orNull(parseDefaultCli)),
    status: parseCliStatus(rec['status'], `${field}.status`),
    source: parseSource(rec['source'], `${field}.source`),
    can_run_builder: expectBoolean(rec['can_run_builder'], `${field}.can_run_builder`),
  };
}

export function parseEffectivePreferences(value: unknown, field: string): EffectivePreferences {
  const rec = expectRecord(value, field);
  return {
    settings: parseAppSettings(rec['settings'], `${field}.settings`),
    sources: Object.fromEntries(
      Object.entries(expectRecord(rec['sources'], `${field}.sources`)).map(([key, src]) => [key, parseSource(src, `${field}.sources.${key}`)]),
    ),
    default_cli: parseDefaultCliResolution(rec['default_cli'], `${field}.default_cli`),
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

export function parseSettingsExportFile(value: unknown, field: string): SettingsExportFile {
  const rec = expectRecord(value, field);
  return {
    schema_version: expectNumber(rec['schema_version'], `${field}.schema_version`),
    kind: expectString(rec['kind'], `${field}.kind`),
    exported_at_utc_ms: expectNumber(rec['exported_at_utc_ms'], `${field}.exported_at_utc_ms`),
    settings: parseAppSettings(rec['settings'], `${field}.settings`),
  };
}

export function parseSettingsImportPreview(value: unknown, field: string): SettingsImportPreview {
  const rec = expectRecord(value, field);
  return {
    changed: expectStringArray(rec['changed'], `${field}.changed`),
    unchanged: expectStringArray(rec['unchanged'], `${field}.unchanged`),
    refused: listOf(parseFieldValidationError)(rec['refused'], `${field}.refused`),
  };
}

export function parseSettingsStorageInfo(value: unknown, field: string): SettingsStorageInfo {
  const rec = expectRecord(value, field);
  return {
    data_dir: expectString(rec['data_dir'], `${field}.data_dir`),
    settings_file: expectString(rec['settings_file'], `${field}.settings_file`),
    daemon_version: expectString(rec['daemon_version'], `${field}.daemon_version`),
    known_workspace_count: expectNumber(rec['known_workspace_count'], `${field}.known_workspace_count`),
  };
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
    getEffectivePreferences: (projectId) =>
      fetchJson(
        `${base}/api/settings/effective${projectId === null ? '' : `?project_id=${encodeURIComponent(projectId)}`}`,
        { method: 'GET' },
        (raw) => parseEffectivePreferences(raw, 'effective'),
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
    exportSettings: () => fetchJson(`${base}/api/settings/export`, { method: 'GET' }, (raw) => parseSettingsExportFile(raw, 'export')),
    importSettings: (file, dryRun) =>
      fetchJson(
        `${base}/api/settings/import?dry_run=${String(dryRun)}`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: file },
        (raw) => parseSettingsImportPreview(raw, 'preview'),
      ),
    resetSettings: () =>
      fetchJson(
        `${base}/api/settings`,
        { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: '{}' },
        (raw) => parseAppSettings(raw, 'settings'),
      ),
    getSettingsStorage: () => fetchJson(`${base}/api/settings/storage`, { method: 'GET' }, (raw) => parseSettingsStorageInfo(raw, 'storage')),
  };
}
