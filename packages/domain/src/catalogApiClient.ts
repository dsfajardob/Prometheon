import type {
  CatalogDiffModelEntry, CatalogEntryProvenance, CatalogHarnessEntry, CatalogRefreshDiff,
  HarnessId, HarnessModelDef, LoginProbeStatus, ModelCatalogOverridesFile,
} from '@prometheon/contracts';
import { parseHarnessId } from './spec002ApiClient';
import {
  expectArray, expectNumber, expectRecord, expectString, expectStringArray,
  fetchJson, isRecord, normalizeBaseUrl, parseHarnessModelDef,
} from './wireHelpers';

/** `GET`/`PUT /api/catalog` and the dry-run `POST /api/catalog/refresh`. */
export interface CatalogApiClient {
  getCatalog(): Promise<ModelCatalogOverridesFile>;
  putCatalog(file: ModelCatalogOverridesFile): Promise<ModelCatalogOverridesFile>;
  /** Asks the local CLIs for their model lists and returns one diff per harness. Saves nothing. */
  refreshCatalog(): Promise<readonly CatalogRefreshDiff[]>;
}

const PROVENANCES: readonly CatalogEntryProvenance[] = ['shipped', 'cli', 'user'];
const LOGIN_STATUSES: readonly LoginProbeStatus[] = ['logged_in', 'logged_out', 'unknown'];

function optionalHarnessId(value: unknown, field: string): HarnessId | null {
  return value === undefined || value === null ? null : parseHarnessId(value, field);
}

function parseDiffEntry(value: unknown, field: string): CatalogDiffModelEntry {
  const rec = expectRecord(value, field);
  const provenance = PROVENANCES.find((p) => p === rec['provenance']) ?? null;
  return {
    harness_id: optionalHarnessId(rec['harness_id'], `${field}.harness_id`),
    model: parseHarnessModelDef(rec['model'], `${field}.model`),
    provenance,
  };
}

export function parseCatalogRefreshDiff(value: unknown, field: string): CatalogRefreshDiff {
  const rec = expectRecord(value, field);
  return {
    harness_id: optionalHarnessId(rec['harness_id'], `${field}.harness_id`),
    added: expectArray(rec['added'], `${field}.added`).map((v, i) => parseDiffEntry(v, `${field}.added[${String(i)}]`)),
    changed: expectArray(rec['changed'], `${field}.changed`).map((v, i) => {
      const change = expectRecord(v, `${field}.changed[${String(i)}]`);
      return {
        harness_id: optionalHarnessId(change['harness_id'], `${field}.changed.harness_id`),
        before: parseHarnessModelDef(change['before'], `${field}.changed.before`),
        after: parseHarnessModelDef(change['after'], `${field}.changed.after`),
      };
    }),
    removed: expectArray(rec['removed'], `${field}.removed`).map((v, i) => parseDiffEntry(v, `${field}.removed[${String(i)}]`)),
  };
}

function parseModels(value: unknown, field: string): HarnessModelDef[] {
  return value === undefined || value === null
    ? []
    : expectArray(value, field).map((v, i) => parseHarnessModelDef(v, `${field}[${String(i)}]`));
}

function parseHarnessEntry(value: unknown, field: string): CatalogHarnessEntry {
  const rec = expectRecord(value, field);
  const str = (key: string): string | null => (typeof rec[key] === 'string' ? expectString(rec[key], `${field}.${key}`) : null);
  return {
    harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`),
    cli_models: parseModels(rec['cli_models'], `${field}.cli_models`),
    user_overrides: parseModels(rec['user_overrides'], `${field}.user_overrides`),
    removed_model_ids: rec['removed_model_ids'] === undefined ? [] : [...expectStringArray(rec['removed_model_ids'], `${field}.removed_model_ids`)],
    default_model: str('default_model'),
    refreshed_at_utc_ms: typeof rec['refreshed_at_utc_ms'] === 'number' ? expectNumber(rec['refreshed_at_utc_ms'], `${field}.refreshed_at_utc_ms`) : null,
    login_status: LOGIN_STATUSES.find((s) => s === rec['login_status']) ?? null,
    cli_version: str('cli_version'),
  };
}

export function parseModelCatalogOverridesFile(value: unknown): ModelCatalogOverridesFile {
  const rec = expectRecord(value, 'catalog');
  const harnesses: Record<HarnessId, CatalogHarnessEntry> = {};
  const raw = rec['harnesses'];
  if (isRecord(raw)) {
    for (const [id, entry] of Object.entries(raw)) harnesses[id] = parseHarnessEntry(entry, `catalog.harnesses.${id}`);
  }
  return { schema_version: expectNumber(rec['schema_version'], 'catalog.schema_version'), harnesses };
}

export function createCatalogApiClient(baseUrl: string): CatalogApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api/catalog`;
  const json = { 'Content-Type': 'application/json' };
  return {
    getCatalog: () => fetchJson(root, { method: 'GET' }, parseModelCatalogOverridesFile),
    putCatalog: (file) => fetchJson(root, { method: 'PUT', headers: json, body: JSON.stringify(file) }, parseModelCatalogOverridesFile),
    refreshCatalog: () => fetchJson(`${root}/refresh`, { method: 'POST' }, (raw) =>
      expectArray(raw, 'diffs').map((v, i) => parseCatalogRefreshDiff(v, `diffs[${String(i)}]`))),
  };
}
