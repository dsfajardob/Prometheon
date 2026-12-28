import type {
  EffectivePlugin, FieldValidationError, InstallPluginRequest, PluginGrantsView, PluginGrantSetting,
  PluginHostGrant, PluginLayer, PluginOverride, PluginScopeEntry, PluginScopesResponse,
  PluginThirdPartyNotice, PluginTraceList, PluginTraceQuery, SetPluginGrantsRequest, Value,
  InstalledPluginRecord, PluginApproval, PluginCapabilityKind, PluginCompatibility,
  PluginCopyFailure, PluginDataUsage, PluginEnablementResult, PluginIncompatibility, PluginListEntry,
  PluginPin, PluginPreview, PluginRefusal, PluginSourceRequest, PluginState, PluginTrustReview,
  PluginUpdatePreview, PluginsListResponse, SetPluginEnablementRequest, SetPluginSettingsRequest, UpdatePluginRequest,
  PluginActionRequest, PluginCallReason, PluginToolResult,
} from '@prometheon/contracts';
import { PLUGIN_VIEW_MAX_BYTES, PluginViewUnreadable, utf8ByteLength } from '@prometheon/contracts';
import { parseJsonValue, parsePluginManifest } from './libraryApiClient';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNumber, expectRecord, expectString,
  expectStringArray, isRecord, normalizeBaseUrl,
} from './wireHelpers';

/** A refusal of `/api/plugins*`: the envelope's detail and fields, plus the refusal codes the UI words itself. */
export class PluginsApiError extends Spec002ApiError {
  readonly refusal: PluginRefusal | null;
  constructor(status: number, detail: string, fields: readonly FieldValidationError[], refusal: PluginRefusal | null) {
    super(status, detail, fields);
    this.name = 'PluginsApiError';
    this.refusal = refusal;
  }
}

/** The plugin routes of the daemon. Nothing here runs plugin code: every call is a plain HTTP request. */
export interface PluginsApiClient {
  readonly list: () => Promise<PluginsListResponse>;
  readonly preview: (source: PluginSourceRequest) => Promise<PluginPreview>;
  readonly install: (req: InstallPluginRequest) => Promise<void>;
  readonly uninstall: (id: string, deleteData: boolean) => Promise<void>;
  readonly previewUpdate: (id: string) => Promise<PluginUpdatePreview>;
  /** The updated or rolled back plugin, whose `copy_failures` name projects left at the old pin. */
  readonly applyUpdate: (id: string, req: UpdatePluginRequest) => Promise<PluginListEntry>;
  readonly rollback: (id: string) => Promise<PluginListEntry>;
  readonly dataUsage: (id: string) => Promise<readonly PluginDataUsage[]>;
  /** A `204` answers `{}`; a `200` carries the projects where a Git plugin's copy failed. */
  readonly setEnablement: (id: string, req: SetPluginEnablementRequest) => Promise<PluginEnablementResult>;
  readonly setSettings: (id: string, req: SetPluginSettingsRequest) => Promise<void>;
  /** The host grants the plugin asks for, the user's answers for the app and one project, and what holds. */
  readonly getGrants: (id: string, projectId?: string) => Promise<PluginGrantsView>;
  /** Replaces the user's answers to host grants at one scope (`app` or `project`). */
  readonly setGrants: (id: string, req: SetPluginGrantsRequest) => Promise<PluginGrantsView>;
  /** Every installed plugin in one project (and agent): what is in force and each layer as saved. */
  readonly scopes: (projectId: string, agentId?: string) => Promise<PluginScopesResponse>;
  /** The trace files of a plugin that is on in the project, for one run and node. */
  readonly traces: (id: string, query: PluginTraceQuery) => Promise<PluginTraceList>;
  /**
   * Changes the project's change to one agent for one plugin, through the project's agent
   * overrides: `update` gets this plugin's raw entry as just read (`{}` when there is none) and
   * returns the new one (empty clears it); everything else is sent back as read, under the
   * revision read. A change made elsewhere meanwhile answers 409, which is thrown.
   */
  readonly setAgentPlugin: (
    projectId: string, agentId: string, pluginId: string, update: (raw: Readonly<Record<string, unknown>>) => Record<string, unknown>,
  ) => Promise<void>;
}

/** What a plugin's surfaces read and run: its data files and its actions. */
export interface PluginSurfaceApiClient {
  /**
   * One declared data file of a plugin that is on in the project, as JSON. A read only: it never
   * starts the plugin. A file over 2 MiB, or one that is not JSON, throws `PluginViewUnreadable`.
   */
  readonly readData: (id: string, relPath: string, projectId: string) => Promise<unknown>;
  /** Runs a declared action once, on an explicit click; bounded and logged by the daemon. */
  readonly runAction: (id: string, actionId: string, req: PluginActionRequest) => Promise<PluginToolResult>;
}

const STATES: readonly PluginState[] = ['needs_approval', 'incompatible', 'off', 'on'];
const CAPABILITIES: readonly PluginCapabilityKind[] = ['mcp_tools', 'skill', 'commands', 'inspector_trace'];
const HOST_GRANTS: readonly PluginHostGrant[] = ['runs.start', 'records.read', 'definitions.propose'];
const str = (r: Record<string, unknown>, k: string, f: string): string => expectString(r[k], `${f}.${k}`);
const strs = (r: Record<string, unknown>, k: string, f: string): string[] => (r[k] == null ? [] : expectStringArray(r[k], `${f}.${k}`));
const num = (r: Record<string, unknown>, k: string, f: string): number => expectNumber(r[k], `${f}.${k}`);

function parseHostGrant(v: unknown, f: string): PluginHostGrant {
  const grant = HOST_GRANTS.find((g) => g === v);
  if (grant === undefined) throw new Error(`Invalid PluginHostGrant for ${f}`);
  return grant;
}

function parseGrantSetting(v: unknown, f: string): PluginGrantSetting {
  const r = expectRecord(v, f);
  return { grant: parseHostGrant(r['grant'], `${f}.grant`), allowed: expectBoolean(r['allowed'], `${f}.allowed`) };
}

function parseGrantsView(v: unknown, f: string): PluginGrantsView {
  const r = expectRecord(v, f);
  const grants = (k: string): PluginHostGrant[] => expectArray(r[k], `${f}.${k}`).map((g, i) => parseHostGrant(g, `${f}.${k}[${String(i)}]`));
  const settings = (k: string): PluginGrantSetting[] => expectArray(r[k], `${f}.${k}`).map((s, i) => parseGrantSetting(s, `${f}.${k}[${String(i)}]`));
  return {
    requested: grants('requested'),
    app: r['app'] == null ? [] : settings('app'),
    ...(r['project'] != null ? { project: settings('project') } : {}),
    effective: grants('effective'),
  };
}

function parseNotice(v: unknown, f: string): PluginThirdPartyNotice {
  const r = expectRecord(v, f);
  const requested = r['requested_grants'] == null ? []
    : expectArray(r['requested_grants'], `${f}.requested_grants`).map((g, i) => parseHostGrant(g, `${f}.requested_grants[${String(i)}]`));
  return {
    plugin_id: str(r, 'plugin_id', f), name: str(r, 'name', f), version: str(r, 'version', f),
    ...(typeof r['author'] === 'string' ? { author: r['author'] } : {}),
    ...(typeof r['homepage'] === 'string' ? { homepage: r['homepage'] } : {}),
    runs_programs: strs(r, 'runs_programs', f), requested_grants: requested,
    spends_quota: r['spends_quota'] === true,
    ...(r['reads_records'] === true ? { reads_records: true } : {}),
    reviewed_by_prometheon: expectBoolean(r['reviewed_by_prometheon'], `${f}.reviewed_by_prometheon`),
    notice_hash: str(r, 'notice_hash', f),
  };
}

function parsePin(v: unknown, f: string): PluginPin {
  const r = expectRecord(v, f);
  if (r['kind'] === 'commit') return { kind: 'commit', commit: str(r, 'commit', f) };
  if (r['kind'] === 'content_hash') return { kind: 'content_hash', hash: str(r, 'hash', f) };
  throw new Error(`Invalid PluginPin for ${f}`);
}

function parseReview(v: unknown, f: string): PluginTrustReview {
  const r = expectRecord(v, f);
  const kv = r['permission_settings'] == null ? [] : expectArray(r['permission_settings'], f);
  return {
    runs: strs(r, 'runs', f), reads_env: strs(r, 'reads_env', f), writes: strs(r, 'writes', f),
    network_hosts: strs(r, 'network_hosts', f), uses_grants: strs(r, 'uses_grants', f),
    spends_quota: r['spends_quota'] === true, script_files: strs(r, 'script_files', f),
    permission_settings: kv.map((e) => { const p = expectRecord(e, f); return { label: str(p, 'label', f), value: str(p, 'value', f) }; }),
    ...(r['host_module'] != null ? { host_module: str(r, 'host_module', f) } : {}),
    ...(r['ui_module'] != null ? { ui_module: str(r, 'ui_module', f) } : {}),
    ...(r['tools'] != null ? { tools: strs(r, 'tools', f) } : {}),
    ...(r['definition_files'] != null ? { definition_files: strs(r, 'definition_files', f) } : {}),
    ...(r['data_globs'] != null ? { data_globs: strs(r, 'data_globs', f) } : {}),
    ...(r['skill_file'] != null ? { skill_file: str(r, 'skill_file', f) } : {}),
    ...(r['capabilities'] != null ? { capabilities: strs(r, 'capabilities', f).map((c) => {
      const kind = CAPABILITIES.find((k) => k === c);
      if (kind === undefined) throw new Error(`Invalid PluginCapabilityKind for ${f}`);
      return kind;
    }) } : {}),
  };
}

function parseIncompatibility(v: unknown, f: string): PluginIncompatibility {
  const r = expectRecord(v, f);
  switch (r['reason']) {
    case 'unsupported_schema_version': return { reason: 'unsupported_schema_version', schema_version: num(r, 'schema_version', f) };
    case 'host_api_out_of_range': return { reason: 'host_api_out_of_range', min: num(r, 'min', f), max: num(r, 'max', f), host: num(r, 'host', f) };
    case 'unknown_host_module': return { reason: 'unknown_host_module', host_module: str(r, 'host_module', f) };
    case 'unknown_capability': return { reason: 'unknown_capability', capability: str(r, 'capability', f) };
    case 'package_unreadable': return { reason: 'package_unreadable', detail: str(r, 'detail', f) };
    case 'host_module_taken': return { reason: 'host_module_taken', host_module: str(r, 'host_module', f), plugin_id: str(r, 'plugin_id', f) };
    default: throw new Error(`Invalid PluginIncompatibility for ${f}`);
  }
}

function parseCompatibility(v: unknown, f: string): PluginCompatibility {
  const r = expectRecord(v, f);
  if (r['status'] === 'compatible') return { status: 'compatible' };
  return { status: 'incompatible', reason: parseIncompatibility(r['reason'], `${f}.reason`) };
}

function parseApproval(v: unknown, f: string): PluginApproval {
  const r = expectRecord(v, f);
  if (r['status'] === 'pending') return { status: 'pending' };
  return {
    status: 'approved', review: parseReview(r['review'], `${f}.review`),
    review_hash: str(r, 'review_hash', f), approved_at_utc_ms: num(r, 'approved_at_utc_ms', f),
  };
}

function parseRecord(v: unknown, f: string): InstalledPluginRecord {
  const r = expectRecord(v, f);
  return {
    plugin_id: str(r, 'plugin_id', f), source_id: str(r, 'source_id', f), version: str(r, 'version', f),
    pin: parsePin(r['pin'], `${f}.pin`), approval: parseApproval(r['approval'], `${f}.approval`),
    app_enabled: expectBoolean(r['app_enabled'], `${f}.app_enabled`),
    ...(r['previous_pin'] != null ? { previous_pin: parsePin(r['previous_pin'], `${f}.previous_pin`) } : {}),
    ...(r['manifest'] != null ? { manifest: parsePluginManifest(r['manifest'], `${f}.manifest`) } : {}),
    ...(typeof r['confirmed_notice_hash'] === 'string' ? { confirmed_notice_hash: r['confirmed_notice_hash'] } : {}),
    ...(typeof r['previous_confirmed_notice_hash'] === 'string' ? { previous_confirmed_notice_hash: r['previous_confirmed_notice_hash'] } : {}),
  };
}

function parseCopyFailures(v: unknown, f: string): PluginCopyFailure[] {
  return expectArray(v, f).map((e) => { const r = expectRecord(e, f); return { workspace: str(r, 'workspace', f), detail: str(r, 'detail', f) }; });
}

function parseEntry(v: unknown, f: string): PluginListEntry {
  const r = expectRecord(v, f);
  const state = STATES.find((s) => s === r['state']);
  if (state === undefined) throw new Error(`Invalid PluginState for ${f}`);
  const update = r['update_available'], reason = r['state_reason'];
  return {
    manifest: parsePluginManifest(r['manifest'], `${f}.manifest`),
    ...(r['record'] != null ? { record: parseRecord(r['record'], `${f}.record`) } : {}),
    state, compatibility: parseCompatibility(r['compatibility'], `${f}.compatibility`),
    trust_review: parseReview(r['trust_review'], `${f}.trust_review`), review_hash: str(r, 'review_hash', f),
    env: expectArray(r['env'], `${f}.env`).map((e) => { const x = expectRecord(e, f); return { name: str(x, 'name', f), is_set: expectBoolean(x['is_set'], f) }; }),
    ...(typeof update === 'string' ? { update_available: update } : {}),
    ...(typeof reason === 'string' ? { state_reason: reason } : {}),
    ...(r['copy_failures'] != null ? { copy_failures: parseCopyFailures(r['copy_failures'], `${f}.copy_failures`) } : {}),
    ...(isRecord(r['app_settings']) ? { app_settings: Object.fromEntries(Object.entries(r['app_settings']).map(([k, x]) => [k, parseJsonValue(x, `${f}.app_settings.${k}`)])) } : {}),
    ...(r['notice'] != null ? { notice: parseNotice(r['notice'], `${f}.notice`) } : {}),
    ...(r['grants'] != null ? { grants: parseGrantsView(r['grants'], `${f}.grants`) } : {}),
  };
}

const LAYERS: readonly PluginLayer[] = ['app', 'project', 'agent', 'flow_node', 'session'];
const values = (v: unknown, f: string): Record<string, Value> =>
  Object.fromEntries(Object.entries(expectRecord(v, f)).map(([k, x]) => [k, parseJsonValue(x, `${f}.${k}`)]));

const switchesMap = (v: unknown, f: string): Record<string, boolean> =>
  Object.fromEntries(Object.entries(expectRecord(v, f)).map(([k, x]) => [k, expectBoolean(x, `${f}.${k}`)]));

function parseOverride(v: unknown, f: string): PluginOverride | null {
  if (v == null) return null;
  const r = expectRecord(v, f);
  return {
    ...(r['enabled'] != null ? { enabled: expectBoolean(r['enabled'], `${f}.enabled`) } : {}),
    ...(r['settings'] != null ? { settings: values(r['settings'], `${f}.settings`) } : {}),
    ...(r['context_providers'] != null ? { context_providers: strs(r, 'context_providers', f) } : {}),
    ...(r['switches'] != null ? { switches: switchesMap(r['switches'], `${f}.switches`) } : {}),
  };
}

function parseEffective(v: unknown, f: string): EffectivePlugin {
  const r = expectRecord(v, f);
  const layer = LAYERS.find((l) => l === r['deciding_layer']);
  return {
    plugin_id: str(r, 'plugin_id', f), enabled: expectBoolean(r['enabled'], `${f}.enabled`),
    ...(layer !== undefined ? { deciding_layer: layer } : {}),
    settings: values(r['settings'] ?? {}, `${f}.settings`), defaulted_keys: strs(r, 'defaulted_keys', f), forced_safe_keys: strs(r, 'forced_safe_keys', f),
    ...(r['switches'] != null ? { switches: switchesMap(r['switches'], `${f}.switches`) } : {}),
    ...(r['forced_safe_switches'] != null ? { forced_safe_switches: strs(r, 'forced_safe_switches', f) } : {}),
  };
}

function parseScopeEntry(v: unknown, f: string): PluginScopeEntry {
  const r = expectRecord(v, f);
  const layer = (k: string): PluginOverride | null => parseOverride(r[k], `${f}.${k}`);
  const [app, project, all, agent, file] = [layer('app'), layer('project'), layer('project_all_agents'), layer('agent'), layer('agent_file')];
  return {
    plugin_id: str(r, 'plugin_id', f), effective: parseEffective(r['effective'], `${f}.effective`),
    ...(app !== null ? { app } : {}), ...(project !== null ? { project } : {}), ...(all !== null ? { project_all_agents: all } : {}),
    ...(agent !== null ? { agent } : {}), ...(file !== null ? { agent_file: file } : {}),
  };
}

function parseRefusal(v: unknown): PluginRefusal | null {
  if (!isRecord(v)) return null;
  if (v['code'] === 'run_in_progress') return { code: 'run_in_progress' };
  if (v['code'] === 'plugin_uninstalling') return { code: 'plugin_uninstalling' };
  if (v['code'] === 'notice_not_confirmed') return { code: 'notice_not_confirmed' };
  if (v['code'] === 'grant_not_requested') {
    const grant = HOST_GRANTS.find((g) => g === v['grant']);
    return grant !== undefined ? { code: 'grant_not_requested', grant } : null;
  }
  if (v['code'] === 'in_use') {
    const templates = strs(v, 'session_templates', 'refusal');
    return { code: 'in_use', agents: strs(v, 'agents', 'refusal'), flows: strs(v, 'flows', 'refusal'), ...(templates.length > 0 ? { session_templates: templates } : {}) };
  }
  return null;
}

const REASONS: readonly PluginCallReason[] = ['action', 'context_provider', 'tool_relay', 'host_event'];

/** The recorded result of one host-to-plugin call. */
export function parsePluginToolResult(v: unknown): PluginToolResult {
  const f = 'PluginToolResult';
  const r = expectRecord(v, f);
  const reason = REASONS.find((x) => x === r['reason']);
  if (reason === undefined) throw new Error(`Invalid PluginCallReason for ${f}.reason`);
  const base = { plugin_id: str(r, 'plugin_id', f), tool: str(r, 'tool', f), duration_ms: num(r, 'duration_ms', f), reason };
  switch (r['outcome']) {
    case 'ok': return { ...base, outcome: 'ok', content: parseJsonValue(r['content'] ?? null, `${f}.content`), is_error: r['is_error'] === true };
    case 'failed': return { ...base, outcome: 'failed', message: str(r, 'message', f) };
    case 'timed_out': return { ...base, outcome: 'timed_out' };
    case 'cancelled': return { ...base, outcome: 'cancelled' };
    case 'output_too_large': return { ...base, outcome: 'output_too_large' };
    default: throw new Error(`Invalid PluginToolOutcome for ${f}.outcome`);
  }
}

function parseFields(v: unknown): FieldValidationError[] {
  if (!Array.isArray(v)) return [];
  return v.flatMap((e): FieldValidationError[] => (isRecord(e) && typeof e['field'] === 'string' && typeof e['message'] === 'string'
    ? [{ field: e['field'], code: typeof e['code'] === 'string' ? e['code'] : 'invalid', message: e['message'] }] : []));
}

function refused(res: Response, parsed: unknown): PluginsApiError {
  const env = isRecord(parsed) ? parsed : {};
  const detail = typeof env['detail'] === 'string' ? env['detail'] : res.statusText || `HTTP ${String(res.status)}`;
  return new PluginsApiError(res.status, detail, parseFields(env['fields']), parseRefusal(env['plugin_refusal']));
}

function readJson(text: string): unknown {
  try { return text.trim().length > 0 ? JSON.parse(text) : null; } catch { return null; }
}

async function sendTo(url: string, method: string, body?: unknown): Promise<unknown> {
  const init: RequestInit = body === undefined ? { method } : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
  const res = await fetch(url, init);
  const parsed = readJson(await res.text());
  if (res.ok) return parsed;
  throw refused(res, parsed);
}

export function createPluginsApiClient(baseUrl: string): PluginsApiClient {
  const base = `${normalizeBaseUrl(baseUrl)}/api/plugins`;
  const at = (id: string): string => `${base}/${encodeURIComponent(id)}`;
  const send = sendTo;
  return {
    list: async () => {
      const r = expectRecord(await send(base, 'GET'), 'PluginsListResponse');
      const entries = (k: string): PluginListEntry[] => expectArray(r[k], k).map((e, i) => parseEntry(e, `${k}[${String(i)}]`));
      return { installed: entries('installed'), available: entries('available') };
    },
    preview: async (source) => {
      const r = expectRecord(await send(`${base}/preview`, 'POST', source), 'PluginPreview');
      return {
        manifest: parsePluginManifest(r['manifest'], 'manifest'), compatibility: parseCompatibility(r['compatibility'], 'compatibility'),
        trust_review: parseReview(r['trust_review'], 'trust_review'), review_hash: str(r, 'review_hash', 'PluginPreview'),
        ...(r['pin'] != null ? { pin: parsePin(r['pin'], 'pin') } : {}),
        ...(r['notice'] != null ? { notice: parseNotice(r['notice'], 'notice') } : {}),
      };
    },
    install: async (req) => { await send(`${base}/install`, 'POST', req); },
    uninstall: async (id, deleteData) => { await send(`${at(id)}${deleteData ? '?delete_data=true' : ''}`, 'DELETE'); },
    previewUpdate: async (id) => {
      const r = expectRecord(await send(`${at(id)}/update`, 'POST', { apply: false }), 'PluginUpdatePreview');
      const diff = expectRecord(r['diff'], 'diff');
      return {
        from_version: str(r, 'from_version', 'update'), to_version: str(r, 'to_version', 'update'),
        from_pin: parsePin(r['from_pin'], 'from_pin'), to_pin: parsePin(r['to_pin'], 'to_pin'),
        diff: { added: parseReview(diff['added'], 'diff.added'), removed: parseReview(diff['removed'], 'diff.removed'), widens: diff['widens'] === true },
        compatibility: parseCompatibility(r['compatibility'], 'compatibility'),
        ...(typeof r['review_hash'] === 'string' ? { review_hash: r['review_hash'] } : {}),
        ...(r['notice'] != null ? { notice: parseNotice(r['notice'], 'notice') } : {}),
      };
    },
    applyUpdate: async (id, req) => parseEntry(await send(`${at(id)}/update`, 'POST', req), 'PluginListEntry'),
    rollback: async (id) => parseEntry(await send(`${at(id)}/rollback`, 'POST'), 'PluginListEntry'),
    dataUsage: async (id) => expectArray(await send(`${at(id)}/data-usage`, 'GET'), 'PluginDataUsage[]')
      .map((e) => { const r = expectRecord(e, 'usage'); return { workspace: str(r, 'workspace', 'usage'), bytes: num(r, 'bytes', 'usage') }; }),
    setEnablement: async (id, req) => {
      const r = await send(`${at(id)}/enablement`, 'PUT', req);
      return isRecord(r) && r['copy_failures'] != null ? { copy_failures: parseCopyFailures(r['copy_failures'], 'copy_failures') } : {};
    },
    setSettings: async (id, req) => { await send(`${at(id)}/settings`, 'PUT', req); },
    getGrants: async (id, projectId) => {
      const q = projectId === undefined ? '' : `?project_id=${encodeURIComponent(projectId)}`;
      return parseGrantsView(await send(`${at(id)}/grants${q}`, 'GET'), 'PluginGrantsView');
    },
    setGrants: async (id, req) => parseGrantsView(await send(`${at(id)}/grants`, 'PUT', req), 'PluginGrantsView'),
    scopes: async (projectId, agentId) => {
      const q = `project_id=${encodeURIComponent(projectId)}${agentId === undefined ? '' : `&agent_id=${encodeURIComponent(agentId)}`}`;
      const r = expectRecord(await send(`${base}/scopes?${q}`, 'GET'), 'PluginScopesResponse');
      return {
        project_id: str(r, 'project_id', 'scopes'), ...(typeof r['agent_id'] === 'string' ? { agent_id: r['agent_id'] } : {}),
        plugins: expectArray(r['plugins'], 'plugins').map((e, i) => parseScopeEntry(e, `plugins[${String(i)}]`)),
      };
    },
    traces: async (id, query) => {
      const q = Object.entries(query).flatMap(([k, v]) => (typeof v === 'string' ? [`${k}=${encodeURIComponent(v)}`] : [])).join('&');
      const r = expectRecord(await send(`${at(id)}/traces?${q}`, 'GET'), 'PluginTraceList');
      return {
        traces: expectArray(r['traces'], 'traces').map((t) => { const x = expectRecord(t, 'trace'); return { path: str(x, 'path', 'trace'), content: parseJsonValue(x['content'] ?? null, 'trace.content') }; }),
        truncated: r['truncated'] === true,
      };
    },
    setAgentPlugin: async (projectId, agentId, pluginId, update) => {
      const url = `${normalizeBaseUrl(baseUrl)}/api/projects/${encodeURIComponent(projectId)}/agent-overrides`;
      const read = expectRecord(await send(url, 'GET'), 'ProjectAgentOverridesResponse');
      const row = expectArray(read['agent_overrides'], 'agent_overrides').filter(isRecord).find((o) => o['agent_id'] === agentId);
      const patch: Record<string, unknown> = isRecord(row?.['override_patch']) ? { ...row['override_patch'] } : {};
      const plugins: Record<string, unknown> = isRecord(patch['plugins']) ? { ...patch['plugins'] } : {};
      const raw = plugins[pluginId];
      const next = update(isRecord(raw) ? raw : {});
      if (Object.keys(next).length === 0) delete plugins[pluginId]; else plugins[pluginId] = next;
      if (Object.keys(plugins).length > 0) patch['plugins'] = plugins; else delete patch['plugins'];
      const revision = typeof row?.['revision'] === 'number' ? row['revision'] : 0;
      await send(url, 'PUT', { updates: [{ agent_id: agentId, override_patch: patch, expected_revision: revision, replace: true }] });
    },
  };
}

export function createPluginSurfaceApiClient(baseUrl: string): PluginSurfaceApiClient {
  const at = (id: string): string => `${normalizeBaseUrl(baseUrl)}/api/plugins/${encodeURIComponent(id)}`;
  return {
    readData: async (id, relPath, projectId) => {
      const path = relPath.split('/').map(encodeURIComponent).join('/');
      const res = await fetch(`${at(id)}/data/${path}?project_id=${encodeURIComponent(projectId)}`, { method: 'GET' });
      const text = await res.text();
      // The daemon answers 413 over the cap; a body over it is refused here all the same.
      if (res.status === 413 || utf8ByteLength(text) > PLUGIN_VIEW_MAX_BYTES) throw new PluginViewUnreadable('too_large', relPath);
      if (!res.ok) throw refused(res, readJson(text));
      try { return JSON.parse(text); } catch { throw new PluginViewUnreadable('shape', relPath); }
    },
    runAction: async (id, actionId, req) => parsePluginToolResult(await sendTo(`${at(id)}/actions/${encodeURIComponent(actionId)}`, 'POST', req)),
  };
}
