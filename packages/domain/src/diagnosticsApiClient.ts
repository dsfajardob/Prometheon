import type { DiagnosticCheckId, DiagnosticCheckItem, DiagnosticSeverity, DiagnosticsReport } from '@prometheon/contracts';
import { expectArray, expectNullableString, expectRecord, expectString, fetchJson, fetchVoid, normalizeBaseUrl } from './wireHelpers';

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
