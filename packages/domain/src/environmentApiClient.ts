import type {
  DaemonHealth, EnvAuditSummary, EnvCatalogFile, EnvCliReadName, EnvHeldBack, EnvHeldBackReason, EnvNameRules,
  EnvStartPreview, HarnessEnvFacts, ProjectEnvPolicy, ProjectEnvironmentResponse, StartupWarning,
} from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNumber, expectRecord, expectString, expectStringArray, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/**
 * Which of the user's variables a project's processes are given, decided by NAMES: no route here
 * carries a value. A refused `PUT` is a `Spec002ApiError` (422) whose `fields` name the list
 * (`hold_back[0]`, `check.pass[1]`, `agents.<id>.pass[0]`, `billing_opt_in[0]`).
 */
export interface EnvironmentApiClient {
  /** `GET /api/projects/{id}/environment`. */
  readonly getEnvironment: (projectId: string) => Promise<ProjectEnvironmentResponse>;
  /** `PUT /api/projects/{id}/environment`: replaces the stored policy whole. */
  readonly putEnvironment: (projectId: string, policy: ProjectEnvPolicy) => Promise<ProjectEnvironmentResponse>;
  /** `GET /api/projects/{id}/environment/preview?harnesses=...`: what a session of these CLIs would not be given. */
  readonly getStartPreview: (projectId: string, harnessIds: readonly string[]) => Promise<EnvStartPreview>;
  /** `GET /api/health`: the daemon's start warnings. */
  readonly getHealth: () => Promise<DaemonHealth>;
  /** `GET /api/environment/harnesses`: what each CLI declares, app-wide (the Builder's ticks). */
  readonly getHarnessFacts: () => Promise<Record<string, HarnessEnvFacts>>;
}

/** Every reason, checked complete by the compiler. */
const REASONS: Readonly<Record<EnvHeldBackReason, true>> = {
  secret_name: true, password_url: true, billing: true, strict: true, project_rule: true,
};

/** A reason this client does not know yet (a newer daemon) reads as none. */
function parseReason(value: unknown): EnvHeldBackReason | null {
  return Object.keys(REASONS).find((r): r is EnvHeldBackReason => r === value) ?? null;
}

/** The wire leaves an empty list out. */
const names = (value: unknown, field: string): string[] => (value == null ? [] : expectStringArray(value, field));

function parseRules(value: unknown, field: string): EnvNameRules {
  const rec = expectRecord(value, field);
  return { pass: names(rec['pass'], `${field}.pass`), hold_back: names(rec['hold_back'], `${field}.hold_back`) };
}

function parseMap<T>(value: unknown, field: string, parse: (item: unknown, at: string) => T): Record<string, T> {
  const rec = value == null ? {} : expectRecord(value, field);
  return Object.fromEntries(Object.entries(rec).map(([key, item]) => [key, parse(item, `${field}.${key}`)]));
}

/** Keys this client does not know are kept as they came, so a whole-replace `PUT` does not drop them. */
export function parseProjectEnvPolicy(value: unknown, field = 'policy'): ProjectEnvPolicy {
  const { strict_mode: strict, pass, hold_back: holdBack, agents, check, preview, billing_opt_in: billing, ...unknownKeys } = expectRecord(value, field);
  return {
    ...unknownKeys,
    strict_mode: strict == null ? false : expectBoolean(strict, `${field}.strict_mode`),
    pass: names(pass, `${field}.pass`),
    hold_back: names(holdBack, `${field}.hold_back`),
    agents: parseMap(agents, `${field}.agents`, parseRules),
    check: check == null ? null : parseRules(check, `${field}.check`),
    preview: preview == null ? null : parseRules(preview, `${field}.preview`),
    billing_opt_in: names(billing, `${field}.billing_opt_in`),
  };
}

function parseCatalog(value: unknown, field: string): EnvCatalogFile {
  const rec = expectRecord(value, field);
  return {
    schema_version: expectNumber(rec['schema_version'], `${field}.schema_version`),
    secret_name_patterns: expectStringArray(rec['secret_name_patterns'], `${field}.secret_name_patterns`),
    secret_names: names(rec['secret_names'], `${field}.secret_names`),
    not_secret_names: names(rec['not_secret_names'], `${field}.not_secret_names`),
    strict_names: expectStringArray(rec['strict_names'], `${field}.strict_names`),
  };
}

function parseFacts(value: unknown, field: string): HarnessEnvFacts {
  const rec = expectRecord(value, field);
  const billing = rec['billing_env_vars'] == null ? [] : expectArray(rec['billing_env_vars'], `${field}.billing_env_vars`);
  return {
    login_env_names: names(rec['login_env_names'], `${field}.login_env_names`),
    billing_env_vars: billing.map((item, i) => {
      const at = `${field}.billing_env_vars[${String(i)}]`, b = expectRecord(item, at);
      return { name: expectString(b['name'], `${at}.name`), effect: expectString(b['effect'], `${at}.effect`) };
    }),
    isolation_limits: names(rec['isolation_limits'], `${field}.isolation_limits`),
    ...(rec['billing_undeclared'] === true ? { billing_undeclared: true } : {}),
  };
}

export function parseProjectEnvironmentResponse(raw: unknown): ProjectEnvironmentResponse {
  const rec = expectRecord(raw, 'environment');
  return {
    policy: parseProjectEnvPolicy(rec['policy'], 'environment.policy'),
    catalog: parseCatalog(rec['catalog'], 'environment.catalog'),
    harnesses: parseMap(rec['harnesses'], 'environment.harnesses', parseFacts),
  };
}

function parseStartPreview(raw: unknown): EnvStartPreview {
  const rec = expectRecord(raw, 'preview');
  const read = rec['cli_read'] == null ? [] : expectArray(rec['cli_read'], 'preview.cli_read');
  return {
    strict_mode: expectBoolean(rec['strict_mode'], 'preview.strict_mode'),
    held_back_count: expectNumber(rec['held_back_count'], 'preview.held_back_count'),
    cli_read: read.flatMap((item, i): EnvCliReadName[] => {
      const at = `preview.cli_read[${String(i)}]`, c = expectRecord(item, at), reason = parseReason(c['reason']);
      return reason === null ? [] : [{ harness_id: expectString(c['harness_id'], `${at}.harness_id`), name: expectString(c['name'], `${at}.name`), reason }];
    }),
  };
}

/** `InvocationDetailResponse.env_audit`: names only. A held-back name with a reason this client does not know is left out. */
export function parseEnvAuditSummary(value: unknown, field: string): EnvAuditSummary {
  const rec = expectRecord(value, field);
  const scope = rec['scope'] === 'check' || rec['scope'] === 'preview' ? rec['scope'] : 'agent';
  return {
    scope,
    strict_mode: expectBoolean(rec['strict_mode'], `${field}.strict_mode`),
    passed: names(rec['passed'], `${field}.passed`),
    held_back: (rec['held_back'] == null ? [] : expectArray(rec['held_back'], `${field}.held_back`)).flatMap((item, i): EnvHeldBack[] => {
      const at = `${field}.held_back[${String(i)}]`, h = expectRecord(item, at), reason = parseReason(h['reason']);
      return reason === null ? [] : [{ name: expectString(h['name'], `${at}.name`), reason }];
    }),
    billing_passed: names(rec['billing_passed'], `${field}.billing_passed`),
  };
}

/** A warning of a kind this client does not know yet is not shown. */
function parseHealth(raw: unknown): DaemonHealth {
  const rec = expectRecord(raw, 'health');
  const warnings = rec['startup_warnings'] == null ? [] : expectArray(rec['startup_warnings'], 'health.startup_warnings');
  const version = rec['version'];
  return {
    status: expectString(rec['status'], 'health.status'),
    ...(typeof version === 'string' ? { version } : {}),
    startup_warnings: warnings.flatMap((item, i): StartupWarning[] => {
      const at = `health.startup_warnings[${String(i)}]`, w = expectRecord(item, at), path = w['path'];
      if (w['kind'] !== 'data_dir_in_git_repo') return [];
      return [{ kind: w['kind'], message: expectString(w['message'], `${at}.message`), ...(path != null ? { path: expectString(path, `${at}.path`) } : {}) }];
    }),
  };
}

export function createEnvironmentApiClient(baseUrl: string): EnvironmentApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const route = (projectId: string): string => `${base}/api/projects/${encodeURIComponent(projectId)}/environment`;
  return {
    getEnvironment: (projectId) => fetchJson(route(projectId), { method: 'GET' }, parseProjectEnvironmentResponse),
    putEnvironment: (projectId, policy) => fetchJson(route(projectId), { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(policy) }, parseProjectEnvironmentResponse),
    getStartPreview: (projectId, harnessIds) => fetchJson(`${route(projectId)}/preview?harnesses=${harnessIds.map((id) => encodeURIComponent(id)).join(',')}`, { method: 'GET' }, parseStartPreview),
    getHealth: () => fetchJson(`${base}/api/health`, { method: 'GET' }, parseHealth),
    getHarnessFacts: () => fetchJson(`${base}/api/environment/harnesses`, { method: 'GET' }, (raw) => parseMap(raw, 'harnesses', parseFacts)),
  };
}
