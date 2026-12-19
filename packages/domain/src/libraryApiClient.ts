import type {
  InstallLibrarySourceRequest, LibraryCliSupport, LibraryItemId, LibraryItemKind,
  LibraryScanPreview, LibraryScannedItem, LibrarySourceId, LibrarySourceKind,
  LibrarySourceRecord, LibrarySupportLevel, LibraryUpdateDiff, LibraryWarningKind,
  LocalMcpServerConfig, PluginCapabilityKind, PluginInspectorTraceDef, PluginMcpServerDef,
  PluginSettingField, PluginSettingFieldType, PluginSettingScope, PreviewLibrarySourceRequest, ProjectId,
  PrometheonPluginManifest, UpdateLibrarySourceRequest, Value,
} from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNullableString, expectNumber,
  expectRecord, expectString, expectStringArray, isRecord, normalizeBaseUrl,
} from './wireHelpers';

export class LibraryHttpError extends Error {
  readonly status: number;
  readonly code: string;
  readonly referencingAgents?: readonly string[] | undefined;

  constructor(status: number, code: string, message: string, referencingAgents?: readonly string[]) {
    super(message);
    this.name = 'LibraryHttpError';
    this.status = status;
    this.code = code;
    if (referencingAgents !== undefined) this.referencingAgents = referencingAgents;
  }
}

export interface CreateLibraryApiClientOptions {
  readonly baseUrl: string;
  readonly fetchImpl?: typeof fetch | undefined;
}

export interface UpdatePluginSettingsPayload {
  readonly enabled?: boolean | undefined;
  readonly settings: Record<string, unknown>;
  readonly project_id?: ProjectId | undefined;
}

export interface LibraryApiClient {
  listSources(): Promise<readonly LibrarySourceRecord[]>;
  listLocalMcpServers(): Promise<readonly LocalMcpServerConfig[]>;
  saveLocalMcpServers(servers: readonly LocalMcpServerConfig[]): Promise<readonly LocalMcpServerConfig[]>;
  previewSource(req: PreviewLibrarySourceRequest): Promise<LibraryScanPreview>;
  installSource(sourceId: LibrarySourceId, req: InstallLibrarySourceRequest): Promise<LibrarySourceRecord>;
  updateSource(sourceId: LibrarySourceId, req: UpdateLibrarySourceRequest): Promise<LibraryUpdateDiff>;
  deleteSource(sourceId: LibrarySourceId): Promise<void>;
  listItems(projectId?: ProjectId): Promise<readonly LibraryScannedItem[]>;
  getItem(itemId: LibraryItemId, projectId?: ProjectId): Promise<LibraryScannedItem>;
  updatePluginSettings(pluginId: string, payload: UpdatePluginSettingsPayload): Promise<void>;
}

const SOURCE_KINDS: readonly LibrarySourceKind[] = ['GitHub', 'LocalFolder', 'LocalMcp', 'BuiltinPlugin'];
const ITEM_KINDS: readonly LibraryItemKind[] = ['Skill', 'McpServer', 'Plugin', 'Command', 'Rule', 'AgentTemplate', 'CustomAgent'];
const SUPPORT_LEVELS: readonly LibrarySupportLevel[] = ['Native', 'PromptFallback', 'None'];
const WARNING_KINDS: readonly LibraryWarningKind[] = ['RunsLocalProcess', 'ContainsScripts', 'UnsupportedHooks', 'UnsupportedForeignAdapter'];
const CAPABILITY_KINDS: readonly PluginCapabilityKind[] = ['mcp_tools', 'skill', 'commands', 'inspector_trace'];
const FIELD_TYPES: readonly PluginSettingFieldType[] = ['string', 'integer', 'boolean', 'number', 'enum'];
const SETTING_SCOPES: readonly PluginSettingScope[] = ['app', 'project', 'agent'];

function parseEnum<T extends string>(value: unknown, allowed: readonly T[], field: string): T {
  for (const candidate of allowed) {
    if (value === candidate) return candidate;
  }
  throw new Error(`Invalid enum value for ${field}`);
}

export function parseJsonValue(value: unknown, field: string): Value {
  if (value === null || typeof value === 'boolean' || typeof value === 'string') return value;
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new Error(`Expected finite number for ${field}`);
    return value;
  }
  if (Array.isArray(value)) return value.map((item, i) => parseJsonValue(item, `${field}[${String(i)}]`));
  if (isRecord(value)) {
    const out: { [key in string]: Value } = {};
    for (const [k, v] of Object.entries(value)) out[k] = parseJsonValue(v, `${field}.${k}`);
    return out;
  }
  throw new Error(`Invalid JSON value for ${field}`);
}

function parseSettingField(value: unknown, field: string): PluginSettingField {
  const r = expectRecord(value, field);
  const rawDefault = r['default_value'], rawMin = r['min'], rawMax = r['max'];
  const description = expectNullableString(r['description'], `${field}.description`);
  return {
    key: expectString(r['key'], `${field}.key`),
    label: expectString(r['label'], `${field}.label`),
    field_type: parseEnum(r['field_type'], FIELD_TYPES, `${field}.field_type`),
    ...(rawDefault !== undefined ? { default_value: rawDefault === null ? null : parseJsonValue(rawDefault, `${field}.default_value`) } : {}),
    ...(rawMin !== undefined ? { min: rawMin === null ? null : expectNumber(rawMin, `${field}.min`) } : {}),
    ...(rawMax !== undefined ? { max: rawMax === null ? null : expectNumber(rawMax, `${field}.max`) } : {}),
    ...(description !== null ? { description } : {}),
    ...(Array.isArray(r['options']) ? { options: expectStringArray(r['options'], `${field}.options`) } : {}),
    ...(Array.isArray(r['scopes']) ? { scopes: r['scopes'].map((x, i) => parseEnum(x, SETTING_SCOPES, `${field}.scopes[${String(i)}]`)) } : {}),
    ...(r['permission'] === true ? { permission: true } : {}),
  };
}

function parsePluginMcpServer(value: unknown, field: string): PluginMcpServerDef {
  const r = expectRecord(value, field);
  return { command: expectString(r['command'], `${field}.command`), args: expectStringArray(r['args'], `${field}.args`), transport: expectString(r['transport'], `${field}.transport`) };
}

function parseInspectorTrace(value: unknown, field: string): PluginInspectorTraceDef {
  const r = expectRecord(value, field);
  return { label: expectString(r['label'], `${field}.label`), relative_glob: expectString(r['relative_glob'], `${field}.relative_glob`) };
}

export function parsePluginManifest(value: unknown, field: string): PrometheonPluginManifest {
  const r = expectRecord(value, field);
  const author = expectNullableString(r['author'], `${field}.author`);
  const homepage = expectNullableString(r['homepage'], `${field}.homepage`);
  const license = expectNullableString(r['license'], `${field}.license`);
  const skillFile = expectNullableString(r['skill_file'], `${field}.skill_file`);
  const rawMcp = r['mcp_server'], rawTrace = r['inspector_trace'];
  return {
    schema_version: expectNumber(r['schema_version'], `${field}.schema_version`),
    plugin_id: expectString(r['plugin_id'], `${field}.plugin_id`),
    name: expectString(r['name'], `${field}.name`),
    version: expectString(r['version'], `${field}.version`),
    description: expectString(r['description'], `${field}.description`),
    ...(author !== null ? { author } : {}),
    ...(homepage !== null ? { homepage } : {}),
    ...(license !== null ? { license } : {}),
    capabilities: expectArray(r['capabilities'], `${field}.capabilities`).map((c, i) => parseEnum(c, CAPABILITY_KINDS, `${field}.capabilities[${String(i)}]`)),
    env_names: expectStringArray(r['env_names'], `${field}.env_names`),
    settings_schema: expectArray(r['settings_schema'], `${field}.settings_schema`).map((f, i) => parseSettingField(f, `${field}.settings_schema[${String(i)}]`)),
    ...(rawMcp !== undefined ? { mcp_server: rawMcp === null ? null : parsePluginMcpServer(rawMcp, `${field}.mcp_server`) } : {}),
    ...(skillFile !== null ? { skill_file: skillFile } : {}),
    ...(rawTrace !== undefined ? { inspector_trace: rawTrace === null ? null : parseInspectorTrace(rawTrace, `${field}.inspector_trace`) } : {}),
  };
}

function parseCliSupport(value: unknown, field: string): LibraryCliSupport {
  const r = expectRecord(value, field);
  return { harness_id: expectString(r['harness_id'], `${field}.harness_id`), level: parseEnum(r['level'], SUPPORT_LEVELS, `${field}.level`) };
}

function parseScannedItem(value: unknown, field: string): LibraryScannedItem {
  const r = expectRecord(value, field);
  const rawManifest = r['plugin_manifest'];
  const contentPreview = expectNullableString(r['content_preview'], `${field}.content_preview`);
  return {
    id: expectString(r['id'], `${field}.id`),
    source_id: expectString(r['source_id'], `${field}.source_id`),
    kind: parseEnum(r['kind'], ITEM_KINDS, `${field}.kind`),
    name: expectString(r['name'], `${field}.name`),
    description: expectString(r['description'], `${field}.description`),
    rel_path: expectString(r['rel_path'], `${field}.rel_path`),
    env_names: expectStringArray(r['env_names'], `${field}.env_names`),
    warnings: expectArray(r['warnings'], `${field}.warnings`).map((w, i) => parseEnum(w, WARNING_KINDS, `${field}.warnings[${String(i)}]`)),
    enabled: expectBoolean(r['enabled'], `${field}.enabled`),
    usage_count: expectNumber(r['usage_count'], `${field}.usage_count`),
    cli_support: expectArray(r['cli_support'], `${field}.cli_support`).map((c, i) => parseCliSupport(c, `${field}.cli_support[${String(i)}]`)),
    ...(rawManifest !== undefined ? { plugin_manifest: rawManifest === null ? null : parsePluginManifest(rawManifest, `${field}.plugin_manifest`) } : {}),
    ...(contentPreview !== null ? { content_preview: contentPreview } : {}),
  };
}

function parseSourceRecord(value: unknown, field: string): LibrarySourceRecord {
  const r = expectRecord(value, field);
  const subpath = expectNullableString(r['subpath'], `${field}.subpath`);
  const gitRef = expectNullableString(r['git_ref'], `${field}.git_ref`);
  const pinnedCommit = expectNullableString(r['pinned_commit'], `${field}.pinned_commit`);
  return {
    id: expectString(r['id'], `${field}.id`),
    kind: parseEnum(r['kind'], SOURCE_KINDS, `${field}.kind`),
    location: expectString(r['location'], `${field}.location`),
    ...(subpath !== null ? { subpath } : {}),
    ...(gitRef !== null ? { git_ref: gitRef } : {}),
    ...(pinnedCommit !== null ? { pinned_commit: pinnedCommit } : {}),
    enabled_item_ids: expectStringArray(r['enabled_item_ids'], `${field}.enabled_item_ids`),
    added_at_utc_ms: expectNumber(r['added_at_utc_ms'], `${field}.added_at_utc_ms`),
  };
}

function parseLocalMcpServer(value: unknown, field: string): LocalMcpServerConfig {
  const r = expectRecord(value, field);
  const rawOneAtATime = r['one_at_a_time'];
  return {
    id: expectString(r['id'], `${field}.id`),
    name: expectString(r['name'], `${field}.name`),
    command: expectString(r['command'], `${field}.command`),
    args: expectStringArray(r['args'], `${field}.args`),
    env_names: expectStringArray(r['env_names'], `${field}.env_names`),
    enabled: expectBoolean(r['enabled'], `${field}.enabled`),
    ...(rawOneAtATime !== undefined ? { one_at_a_time: rawOneAtATime === null ? null : expectBoolean(rawOneAtATime, `${field}.one_at_a_time`) } : {}),
  };
}

function parseScanPreview(value: unknown, field: string): LibraryScanPreview {
  const r = expectRecord(value, field);
  const normalizedUrl = expectNullableString(r['normalized_url'], `${field}.normalized_url`);
  const gitRef = expectNullableString(r['git_ref'], `${field}.git_ref`);
  const subpath = expectNullableString(r['subpath'], `${field}.subpath`);
  const pinnedCommit = expectNullableString(r['pinned_commit'], `${field}.pinned_commit`);
  return {
    source_location: expectString(r['source_location'], `${field}.source_location`),
    kind: parseEnum(r['kind'], SOURCE_KINDS, `${field}.kind`),
    ...(normalizedUrl !== null ? { normalized_url: normalizedUrl } : {}),
    ...(gitRef !== null ? { git_ref: gitRef } : {}),
    ...(subpath !== null ? { subpath } : {}),
    ...(pinnedCommit !== null ? { pinned_commit: pinnedCommit } : {}),
    items: expectArray(r['items'], `${field}.items`).map((item, i) => parseScannedItem(item, `${field}.items[${String(i)}]`)),
    warnings: expectArray(r['warnings'], `${field}.warnings`).map((w, i) => parseEnum(w, WARNING_KINDS, `${field}.warnings[${String(i)}]`)),
    truncated: expectBoolean(r['truncated'], `${field}.truncated`),
  };
}

function parseUpdateDiff(value: unknown, field: string): LibraryUpdateDiff {
  const r = expectRecord(value, field);
  const oldCommit = expectNullableString(r['old_commit'], `${field}.old_commit`);
  const newCommit = expectNullableString(r['new_commit'], `${field}.new_commit`);
  return {
    source_id: expectString(r['source_id'], `${field}.source_id`),
    ...(oldCommit !== null ? { old_commit: oldCommit } : {}),
    ...(newCommit !== null ? { new_commit: newCommit } : {}),
    added: expectArray(r['added'], `${field}.added`).map((item, i) => parseScannedItem(item, `${field}.added[${String(i)}]`)),
    removed_ids: expectStringArray(r['removed_ids'], `${field}.removed_ids`),
    unchanged_count: expectNumber(r['unchanged_count'], `${field}.unchanged_count`),
  };
}

function extractStringList(raw: unknown): readonly string[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  return raw.filter((e): e is string => typeof e === 'string').map((e) => e.trim()).filter((e) => e.length > 0);
}

function extractReferencingAgents(parsed: Record<string, unknown>, status: number, message: string): readonly string[] | undefined {
  const rawFields = parsed['fields'];
  if (isRecord(rawFields)) {
    const fromField = extractStringList(rawFields['referencing_agents']);
    if (fromField !== undefined) return fromField;
  }
  const topLevel = extractStringList(parsed['referencing_agents']);
  if (topLevel !== undefined) return topLevel;
  if (Array.isArray(rawFields)) {
    for (const entry of rawFields) {
      if (isRecord(entry) && entry['field'] === 'referencing_agents' && typeof entry['message'] === 'string') {
        return entry['message'].split(',').map((p) => p.trim()).filter((p) => p.length > 0);
      }
    }
  }
  if (status === 409) {
    const listText = /(?:referencing\s+agents?|referenced\s+by(?:\s+agents?)?)\s*:\s*([^.;\n]+)/i.exec(message)?.[1];
    if (listText !== undefined) {
      const names = listText.split(',').map((p) => p.trim()).filter((p) => p.length > 0);
      if (names.length > 0) return names;
    }
  }
  return undefined;
}

async function throwLibraryHttpError(response: Response): Promise<never> {
  const status = response.status;
  const fallbackMessage = response.statusText || `HTTP ${String(status)}`;
  const defaultCode = `HTTP_${String(status)}`;
  let rawText = '';
  try { rawText = await response.text(); } catch { throw new LibraryHttpError(status, defaultCode, fallbackMessage); }
  if (rawText.trim().length > 0) {
    try {
      const parsed: unknown = JSON.parse(rawText);
      if (isRecord(parsed)) {
        const code = typeof parsed['code'] === 'string' && parsed['code'].trim().length > 0 ? parsed['code'] : defaultCode;
        const message = typeof parsed['message'] === 'string' ? parsed['message'] : typeof parsed['detail'] === 'string' ? parsed['detail'] : rawText;
        throw new LibraryHttpError(status, code, message, extractReferencingAgents(parsed, status, message));
      }
    } catch (err: unknown) {
      if (err instanceof LibraryHttpError) throw err;
    }
    throw new LibraryHttpError(status, defaultCode, rawText);
  }
  throw new LibraryHttpError(status, defaultCode, fallbackMessage);
}

function projectQuerySuffix(projectId: ProjectId | undefined): string {
  return projectId === undefined || projectId.trim().length === 0
    ? ''
    : `?${new URLSearchParams({ project_id: projectId }).toString()}`;
}

export function createLibraryApiClient(options: CreateLibraryApiClientOptions): LibraryApiClient {
  const base = normalizeBaseUrl(options.baseUrl);
  const doFetch = options.fetchImpl ?? fetch;
  const jsonHeaders = { 'Content-Type': 'application/json' };

  async function requestJson<T>(url: string, init: RequestInit, parser: (raw: unknown) => T): Promise<T> {
    const response = await doFetch(url, init);
    if (!response.ok) return throwLibraryHttpError(response);
    const text = await response.text();
    try {
      return parser(JSON.parse(text));
    } catch (err: unknown) {
      throw new LibraryHttpError(response.status, 'INVALID_JSON', err instanceof Error ? err.message : 'Failed to parse JSON response');
    }
  }

  async function requestVoid(url: string, init: RequestInit): Promise<void> {
    const response = await doFetch(url, init);
    if (!response.ok) return throwLibraryHttpError(response);
  }

  return {
    listSources: () => requestJson(`${base}/api/library/sources`, { method: 'GET' }, (raw) =>
      expectArray(raw, 'LibrarySourceRecord[]').map((item, i) => parseSourceRecord(item, `sources[${String(i)}]`)),
    ),
    listLocalMcpServers: () => requestJson(`${base}/api/library/local-mcp`, { method: 'GET' }, (raw) =>
      expectArray(raw, 'LocalMcpServerConfig[]').map((item, i) => parseLocalMcpServer(item, `localMcp[${String(i)}]`)),
    ),
    saveLocalMcpServers: (servers) => requestJson(
      `${base}/api/library/local-mcp`,
      { method: 'PUT', headers: jsonHeaders, body: JSON.stringify(servers) },
      (raw) => expectArray(raw, 'LocalMcpServerConfig[]').map((item, i) => parseLocalMcpServer(item, `localMcp[${String(i)}]`)),
    ),
    previewSource: (req) => requestJson(
      `${base}/api/library/sources`,
      { method: 'POST', headers: jsonHeaders, body: JSON.stringify(req) },
      (raw) => parseScanPreview(raw, 'LibraryScanPreview'),
    ),
    installSource: (sourceId, req) => requestJson(
      `${base}/api/library/sources/${encodeURIComponent(sourceId)}/install`,
      { method: 'POST', headers: jsonHeaders, body: JSON.stringify(req) },
      (raw) => parseSourceRecord(raw, 'LibrarySourceRecord'),
    ),
    updateSource: (sourceId, req) => requestJson(
      `${base}/api/library/sources/${encodeURIComponent(sourceId)}/update`,
      { method: 'POST', headers: jsonHeaders, body: JSON.stringify(req) },
      (raw) => parseUpdateDiff(raw, 'LibraryUpdateDiff'),
    ),
    deleteSource: (sourceId) =>
      requestVoid(`${base}/api/library/sources/${encodeURIComponent(sourceId)}`, { method: 'DELETE' }),
    listItems: (projectId) => requestJson(
      `${base}/api/library/items${projectQuerySuffix(projectId)}`,
      { method: 'GET' },
      (raw) => expectArray(raw, 'LibraryScannedItem[]').map((item, i) => parseScannedItem(item, `items[${String(i)}]`)),
    ),
    getItem: (itemId, projectId) => requestJson(
      `${base}/api/library/items/${encodeURIComponent(itemId)}${projectQuerySuffix(projectId)}`,
      { method: 'GET' },
      (raw) => parseScannedItem(raw, 'LibraryScannedItem'),
    ),
    updatePluginSettings: (pluginId, payload) => requestVoid(
      `${base}/api/library/plugins/${encodeURIComponent(pluginId)}/settings`,
      { method: 'PUT', headers: jsonHeaders, body: JSON.stringify(payload) },
    ),
  };
}
