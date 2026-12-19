import type {
  FieldValidationError, InstallPluginRequest, InstalledPluginRecord, PluginApproval, PluginCapabilityKind, PluginCompatibility,
  PluginCopyFailure, PluginDataUsage, PluginEnablementResult, PluginIncompatibility, PluginListEntry,
  PluginPin, PluginPreview, PluginRefusal, PluginSourceRequest, PluginState, PluginTrustReview,
  PluginUpdatePreview, PluginsListResponse, SetPluginEnablementRequest, SetPluginSettingsRequest, UpdatePluginRequest,
} from '@prometheon/contracts';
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
}

const STATES: readonly PluginState[] = ['needs_approval', 'incompatible', 'off', 'on'];
const CAPABILITIES: readonly PluginCapabilityKind[] = ['mcp_tools', 'skill', 'commands', 'inspector_trace'];
const str = (r: Record<string, unknown>, k: string, f: string): string => expectString(r[k], `${f}.${k}`);
const strs = (r: Record<string, unknown>, k: string, f: string): string[] => (r[k] == null ? [] : expectStringArray(r[k], `${f}.${k}`));
const num = (r: Record<string, unknown>, k: string, f: string): number => expectNumber(r[k], `${f}.${k}`);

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
  };
}

function parseRefusal(v: unknown): PluginRefusal | null {
  if (!isRecord(v)) return null;
  if (v['code'] === 'run_in_progress') return { code: 'run_in_progress' };
  if (v['code'] === 'in_use') {
    const templates = strs(v, 'session_templates', 'refusal');
    return { code: 'in_use', agents: strs(v, 'agents', 'refusal'), flows: strs(v, 'flows', 'refusal'), ...(templates.length > 0 ? { session_templates: templates } : {}) };
  }
  return null;
}

function parseFields(v: unknown): FieldValidationError[] {
  if (!Array.isArray(v)) return [];
  return v.flatMap((e): FieldValidationError[] => (isRecord(e) && typeof e['field'] === 'string' && typeof e['message'] === 'string'
    ? [{ field: e['field'], code: typeof e['code'] === 'string' ? e['code'] : 'invalid', message: e['message'] }] : []));
}

export function createPluginsApiClient(baseUrl: string): PluginsApiClient {
  const base = `${normalizeBaseUrl(baseUrl)}/api/plugins`;
  const at = (id: string): string => `${base}/${encodeURIComponent(id)}`;
  const send = async (url: string, method: string, body?: unknown): Promise<unknown> => {
    const init: RequestInit = body === undefined ? { method } : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
    const res = await fetch(url, init);
    const text = await res.text();
    let parsed: unknown = null;
    try { parsed = text.trim().length > 0 ? JSON.parse(text) : null; } catch { parsed = null; }
    if (res.ok) return parsed;
    const env = isRecord(parsed) ? parsed : {};
    const detail = typeof env['detail'] === 'string' ? env['detail'] : res.statusText || `HTTP ${String(res.status)}`;
    throw new PluginsApiError(res.status, detail, parseFields(env['fields']), parseRefusal(env['plugin_refusal']));
  };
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
  };
}
