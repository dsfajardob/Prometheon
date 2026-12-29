import type {
  DiagnosticCheckId,
  DiagnosticCheckItem,
  DiagnosticLanguagePackEntry,
  DiagnosticPluginEntry,
  DiagnosticSeverity,
  DiagnosticsExtensions,
  DiagnosticsReport,
  ExtensionCompatibility,
  LibrarySourceKind,
  PluginHostGrant,
  PluginState,
} from '@prometheon/contracts';
import {
  expectArray,
  expectBoolean,
  expectNullableNumber,
  expectNullableString,
  expectNumber,
  expectRecord,
  expectString,
  fetchJson,
  fetchVoid,
  normalizeBaseUrl,
} from './wireHelpers';

/**
 * The prerequisite checks the daemon serves (`GET /api/diagnostics`). The GET reads what the daemon
 * already holds: Git as probed at start, the cached harness detection and its own port.
 */
export interface DiagnosticsApiClient {
  /** `GET /api/diagnostics`. */
  readonly getDiagnostics: () => Promise<DiagnosticsReport>;
  /** `POST /api/harnesses/refresh` (detects the CLIs again), then `GET /api/diagnostics`. */
  readonly rerunChecks: () => Promise<DiagnosticsReport>;
}

/** Every value once: one added to the generated type and missing here fails to compile. */
const CHECK_IDS: Readonly<Record<DiagnosticCheckId, true>> = { git: true, harness: true, port: true, data_dir: true, server: true };
const SEVERITIES: Readonly<Record<DiagnosticSeverity, true>> = { ok: true, warning: true, error: true };
const SOURCE_KINDS: Readonly<Record<LibrarySourceKind, true>> = { GitHub: true, LocalFolder: true, LocalMcp: true, BuiltinPlugin: true };
const PLUGIN_STATES: Readonly<Record<PluginState, true>> = { needs_approval: true, incompatible: true, off: true, on: true };
const HOST_GRANTS: Readonly<Record<PluginHostGrant, true>> = { 'runs.start': true, 'records.read': true, 'definitions.propose': true };

function parseCheckId(value: unknown, field: string): DiagnosticCheckId {
  const id = Object.keys(CHECK_IDS).find((key): key is DiagnosticCheckId => key === value);
  if (id === undefined) throw new Error(`Invalid DiagnosticCheckId at ${field}`);
  return id;
}

function parseSeverity(value: unknown, field: string): DiagnosticSeverity {
  const severity = Object.keys(SEVERITIES).find((key): key is DiagnosticSeverity => key === value);
  if (severity === undefined) throw new Error(`Invalid DiagnosticSeverity at ${field}`);
  return severity;
}

function parseSourceKind(value: unknown, field: string): LibrarySourceKind {
  const kind = Object.keys(SOURCE_KINDS).find((key): key is LibrarySourceKind => key === value);
  if (kind === undefined) throw new Error(`Invalid LibrarySourceKind at ${field}`);
  return kind;
}

function parsePluginState(value: unknown, field: string): PluginState {
  const state = Object.keys(PLUGIN_STATES).find((key): key is PluginState => key === value);
  if (state === undefined) throw new Error(`Invalid PluginState at ${field}`);
  return state;
}

function parseHostGrant(value: unknown, field: string): PluginHostGrant {
  const grant = Object.keys(HOST_GRANTS).find((key): key is PluginHostGrant => key === value);
  if (grant === undefined) throw new Error(`Invalid PluginHostGrant at ${field}`);
  return grant;
}

function parseCompatibility(value: unknown, field: string): ExtensionCompatibility {
  const rec = expectRecord(value, field);
  switch (rec['status']) {
    case 'compatible': return { status: 'compatible' };
    case 'outdated': return { status: 'outdated', core: expectString(rec['core'], `${field}.core`), max: expectString(rec['max'], `${field}.max`) };
    case 'needs_newer_core': return { status: 'needs_newer_core', core: expectString(rec['core'], `${field}.core`), min: expectString(rec['min'], `${field}.min`) };
    case 'unsupported_schema_version': return { status: 'unsupported_schema_version', schema_version: expectNumber(rec['schema_version'], `${field}.schema_version`) };
    default: throw new Error(`Invalid ExtensionCompatibility at ${field}`);
  }
}

function parsePluginEntry(value: unknown, field: string): DiagnosticPluginEntry {
  const rec = expectRecord(value, field);
  return {
    plugin_id: expectString(rec['plugin_id'], `${field}.plugin_id`),
    name: expectString(rec['name'], `${field}.name`),
    version: expectString(rec['version'], `${field}.version`),
    author: expectNullableString(rec['author'], `${field}.author`),
    source: parseSourceKind(rec['source'], `${field}.source`),
    state: parsePluginState(rec['state'], `${field}.state`),
    app_enabled: expectBoolean(rec['app_enabled'], `${field}.app_enabled`),
    projects_enabled: expectNumber(rec['projects_enabled'], `${field}.projects_enabled`),
    requested_grants: expectArray(rec['requested_grants'], `${field}.requested_grants`)
      .map((item, i) => parseHostGrant(item, `${field}.requested_grants[${String(i)}]`)),
    granted: expectArray(rec['granted'], `${field}.granted`)
      .map((item, i) => parseHostGrant(item, `${field}.granted[${String(i)}]`)),
    projects_with_own_grants: expectNullableNumber(rec['projects_with_own_grants'], `${field}.projects_with_own_grants`),
  };
}

function parseLanguagePackEntry(value: unknown, field: string): DiagnosticLanguagePackEntry {
  const rec = expectRecord(value, field);
  return {
    language: expectString(rec['language'], `${field}.language`),
    name: expectString(rec['name'], `${field}.name`),
    version: expectString(rec['version'], `${field}.version`),
    author: expectString(rec['author'], `${field}.author`),
    compatibility: parseCompatibility(rec['compatibility'], `${field}.compatibility`),
    translated: expectNumber(rec['translated'], `${field}.translated`),
    english_keys: expectNumber(rec['english_keys'], `${field}.english_keys`),
    active: expectBoolean(rec['active'], `${field}.active`),
  };
}

function parseExtensions(value: unknown, field: string): DiagnosticsExtensions {
  const rec = expectRecord(value, field);
  return {
    plugins: expectArray(rec['plugins'], `${field}.plugins`)
      .map((item, i) => parsePluginEntry(item, `${field}.plugins[${String(i)}]`)),
    language_packs: expectArray(rec['language_packs'], `${field}.language_packs`)
      .map((item, i) => parseLanguagePackEntry(item, `${field}.language_packs[${String(i)}]`)),
  };
}

function parseCheck(value: unknown, field: string): DiagnosticCheckItem {
  const rec = expectRecord(value, field);
  return {
    id: parseCheckId(rec['id'], `${field}.id`),
    subject: expectNullableString(rec['subject'], `${field}.subject`),
    severity: parseSeverity(rec['severity'], `${field}.severity`),
    summary: expectString(rec['summary'], `${field}.summary`),
    remediation: expectNullableString(rec['remediation'], `${field}.remediation`),
  };
}

/** A report that does not match the wire type is an error, never a report with made-up checks. */
export function parseDiagnosticsReport(value: unknown): DiagnosticsReport {
  const rec = expectRecord(value, 'DiagnosticsReport');
  return {
    overall: parseSeverity(rec['overall'], 'DiagnosticsReport.overall'),
    checks: expectArray(rec['checks'], 'DiagnosticsReport.checks').map((item, i) => parseCheck(item, `DiagnosticsReport.checks[${String(i)}]`)),
    remediation_steps: expectArray(rec['remediation_steps'], 'DiagnosticsReport.remediation_steps')
      .map((step, i) => expectString(step, `DiagnosticsReport.remediation_steps[${String(i)}]`)),
    extensions: rec['extensions'] == null ? null : parseExtensions(rec['extensions'], 'DiagnosticsReport.extensions'),
  };
}

export function createDiagnosticsApiClient(baseUrl: string): DiagnosticsApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const getDiagnostics = (): Promise<DiagnosticsReport> => fetchJson(`${base}/api/diagnostics`, { method: 'GET' }, parseDiagnosticsReport);
  return {
    getDiagnostics,
    rerunChecks: async () => {
      await fetchVoid(`${base}/api/harnesses/refresh`, { method: 'POST' });
      return getDiagnostics();
    },
  };
}
