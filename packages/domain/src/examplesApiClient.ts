import type {
  CopyExampleRequest, CopyExampleResponse, ExampleMissingApp, ExampleSummary, ExamplesResponse,
} from '@prometheon/contracts';
import { parseProject } from './spec002ApiClient';
import { parseHarnessId } from './wireParsers';
import {
  expectArray, expectBoolean, expectNullableString, expectNumber, expectRecord, expectString, expectStringArray, fetchJson,
  normalizeBaseUrl,
} from './wireHelpers';

/** `GET /api/examples` and `POST /api/examples/{id}/copy`: the examples people can try. */
export interface ExamplesApiClient {
  /** The examples the daemon carries, in their order; whether each one's apps are installed is read fresh. */
  readonly list: () => Promise<ExamplesResponse>;
  /** With `confirm: false`, what the copy would write (nothing is written); with `confirm: true`, the copy. */
  readonly copy: (id: string, req: CopyExampleRequest) => Promise<CopyExampleResponse>;
}

function parseMissingApp(value: unknown, field: string): ExampleMissingApp {
  const rec = expectRecord(value, field);
  return { name: expectString(rec['name'], `${field}.name`), env: expectNullableString(rec['env'], `${field}.env`) };
}

function parseExampleSummary(value: unknown, field: string): ExampleSummary {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    name: expectString(rec['name'], `${field}.name`),
    pitch: expectString(rec['pitch'], `${field}.pitch`),
    shows: expectStringArray(rec['shows'], `${field}.shows`),
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    needs_clis: expectArray(rec['needs_clis'], `${field}.needs_clis`).map((id, i) => parseHarnessId(id, `${field}.needs_clis[${String(i)}]`)),
    needs_programs: expectStringArray(rec['needs_programs'], `${field}.needs_programs`),
    needs_internet: expectBoolean(rec['needs_internet'], `${field}.needs_internet`),
    needs_apps: expectStringArray(rec['needs_apps'], `${field}.needs_apps`),
    missing_apps: expectArray(rec['missing_apps'], `${field}.missing_apps`).map((a, i) => parseMissingApp(a, `${field}.missing_apps[${String(i)}]`)),
    usual_minutes: expectNumber(rec['usual_minutes'], `${field}.usual_minutes`),
    cap_minutes: expectNumber(rec['cap_minutes'], `${field}.cap_minutes`),
    brief: expectString(rec['brief'], `${field}.brief`),
    file_count: expectNumber(rec['file_count'], `${field}.file_count`),
    commit_count: expectNumber(rec['commit_count'], `${field}.commit_count`),
    sort_index: expectNumber(rec['sort_index'], `${field}.sort_index`),
  };
}

/** Reads `GET /api/examples`. */
export function parseExamplesResponse(value: unknown, field: string = 'ExamplesResponse'): ExamplesResponse {
  const rec = expectRecord(value, field);
  return {
    examples: expectArray(rec['examples'], `${field}.examples`).map((e, i) => parseExampleSummary(e, `${field}.examples[${String(i)}]`)),
  };
}

/** Reads what `POST /api/examples/{id}/copy` answers. */
export function parseCopyExampleResponse(value: unknown, field: string = 'CopyExampleResponse'): CopyExampleResponse {
  const rec = expectRecord(value, field);
  return {
    root_path: expectString(rec['root_path'], `${field}.root_path`),
    files: expectStringArray(rec['files'], `${field}.files`),
    commit_count: expectNumber(rec['commit_count'], `${field}.commit_count`),
    written: expectBoolean(rec['written'], `${field}.written`),
    project: rec['project'] == null ? null : parseProject(rec['project'], `${field}.project`),
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    brief: expectString(rec['brief'], `${field}.brief`),
  };
}

export function createExamplesApiClient(baseUrl: string): ExamplesApiClient {
  const base = normalizeBaseUrl(baseUrl);
  return {
    list: () => fetchJson(`${base}/api/examples`, { method: 'GET' }, (raw) => parseExamplesResponse(raw)),
    copy: (id, req) =>
      fetchJson(
        `${base}/api/examples/${encodeURIComponent(id)}/copy`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
        (raw) => parseCopyExampleResponse(raw),
      ),
  };
}
