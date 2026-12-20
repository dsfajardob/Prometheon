import type {
  BackupArchiveEntry, BackupArchiveManifest, BackupContentCounts, CreateBackupRequest, CreateBackupResponse,
  DailyBackupSchedule, ProjectId, RestoreBackupRequest, RestoreBackupResponse, RestorePreview,
  RestoreReplacementCounts, StorageSettingsResponse, StorageUsageBreakdown, StorageUsageCategory,
  StorageUsageCategoryEntry, StorageUsageResponse, UpdateStorageSettingsRequest,
} from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString,
  fetchJson, normalizeBaseUrl,
} from './wireHelpers';

export interface StorageUsageQuery {
  readonly project_id?: ProjectId | undefined;
  readonly workspace_root?: string | undefined;
}

/** `GET /api/storage/usage`, `POST /api/storage/{backup,restore/preview,restore}`, `PATCH /api/storage/settings`. */
export interface StorageApiClient {
  readonly getUsage: (query?: StorageUsageQuery) => Promise<StorageUsageResponse>;
  readonly createBackup: (req: CreateBackupRequest) => Promise<CreateBackupResponse>;
  readonly previewRestore: (req: RestoreBackupRequest) => Promise<RestorePreview>;
  readonly restoreBackup: (req: RestoreBackupRequest) => Promise<RestoreBackupResponse>;
  readonly updateSettings: (req: UpdateStorageSettingsRequest) => Promise<StorageSettingsResponse>;
}

const CATEGORIES: readonly StorageUsageCategory[] = ['database', 'assets', 'runs', 'worktrees', 'documents', 'backups', 'other'];

function parseCategory(value: unknown, field: string): StorageUsageCategory {
  const matched = CATEGORIES.find((c) => c === value);
  if (matched === undefined) throw new Error(`Invalid StorageUsageCategory for ${field}`);
  return matched;
}

function parseCategoryEntry(value: unknown, field: string): StorageUsageCategoryEntry {
  const r = expectRecord(value, field);
  return { category: parseCategory(r['category'], `${field}.category`), bytes: expectNumber(r['bytes'], `${field}.bytes`), file_count: expectNumber(r['file_count'], `${field}.file_count`) };
}

function parseUsageBreakdown(value: unknown, field: string): StorageUsageBreakdown {
  const r = expectRecord(value, field);
  const projectId = expectNullableString(r['project_id'], `${field}.project_id`);
  return {
    ...(projectId !== null ? { project_id: projectId } : {}),
    workspace_root: expectString(r['workspace_root'], `${field}.workspace_root`),
    total_bytes: expectNumber(r['total_bytes'], `${field}.total_bytes`),
    total_files: expectNumber(r['total_files'], `${field}.total_files`),
    categories: expectArray(r['categories'], `${field}.categories`).map((e, i) => parseCategoryEntry(e, `${field}.categories[${String(i)}]`)),
    measured_at_utc_ms: expectNumber(r['measured_at_utc_ms'], `${field}.measured_at_utc_ms`),
  };
}

function parseDailyBackup(value: unknown, field: string): DailyBackupSchedule {
  const r = expectRecord(value, field);
  const enabled = r['enabled'] === undefined ? false : expectBoolean(r['enabled'], `${field}.enabled`);
  const lastMs = expectNullableNumber(r['last_backup_at_utc_ms'], `${field}.last_backup_at_utc_ms`);
  return { enabled, ...(lastMs !== null ? { last_backup_at_utc_ms: lastMs } : {}) };
}

function parseCounts(value: unknown, field: string): BackupContentCounts {
  const r = expectRecord(value, field);
  return {
    sessions: expectNumber(r['sessions'], `${field}.sessions`), runs: expectNumber(r['runs'], `${field}.runs`),
    cards: expectNumber(r['cards'], `${field}.cards`), agents: expectNumber(r['agents'], `${field}.agents`),
    documents: expectNumber(r['documents'], `${field}.documents`), assets: expectNumber(r['assets'], `${field}.assets`),
  };
}

function parseArchiveEntry(value: unknown, field: string): BackupArchiveEntry {
  const r = expectRecord(value, field);
  return {
    path: expectString(r['path'], `${field}.path`), category: parseCategory(r['category'], `${field}.category`),
    blake3_hash: expectString(r['blake3_hash'], `${field}.blake3_hash`), size_bytes: expectNumber(r['size_bytes'], `${field}.size_bytes`),
  };
}

function parseOptionalMeta(r: Record<string, unknown>, field: string): { app_version?: string; project_id?: ProjectId; workspace_name?: string } {
  const app = expectNullableString(r['app_version'], `${field}.app_version`);
  const pid = expectNullableString(r['project_id'], `${field}.project_id`);
  const name = expectNullableString(r['workspace_name'], `${field}.workspace_name`);
  return { ...(app !== null ? { app_version: app } : {}), ...(pid !== null ? { project_id: pid } : {}), ...(name !== null ? { workspace_name: name } : {}) };
}

function parseManifest(value: unknown, field: string): BackupArchiveManifest {
  const r = expectRecord(value, field);
  return {
    archive_version: expectNumber(r['archive_version'], `${field}.archive_version`),
    schema_version: expectNumber(r['schema_version'], `${field}.schema_version`),
    ...parseOptionalMeta(r, field),
    created_at_utc_ms: expectNumber(r['created_at_utc_ms'], `${field}.created_at_utc_ms`),
    payload_blake3: expectString(r['payload_blake3'], `${field}.payload_blake3`),
    total_bytes: expectNumber(r['total_bytes'], `${field}.total_bytes`),
    counts: parseCounts(r['counts'], `${field}.counts`),
    entries: expectArray(r['entries'], `${field}.entries`).map((e, i) => parseArchiveEntry(e, `${field}.entries[${String(i)}]`)),
  };
}

function parseReplacements(value: unknown, field: string): RestoreReplacementCounts {
  const r = expectRecord(value, field);
  return {
    replaced: parseCounts(r['replaced'], `${field}.replaced`), incoming: parseCounts(r['incoming'], `${field}.incoming`),
    files_replaced: expectNumber(r['files_replaced'], `${field}.files_replaced`),
    files_added: expectNumber(r['files_added'], `${field}.files_added`),
    files_removed: expectNumber(r['files_removed'], `${field}.files_removed`),
  };
}

function parseRestorePreview(value: unknown, field: string): RestorePreview {
  const r = expectRecord(value, field);
  return {
    archive_version: expectNumber(r['archive_version'], `${field}.archive_version`),
    schema_version: expectNumber(r['schema_version'], `${field}.schema_version`),
    ...parseOptionalMeta(r, field),
    created_at_utc_ms: expectNumber(r['created_at_utc_ms'], `${field}.created_at_utc_ms`),
    payload_blake3: expectString(r['payload_blake3'], `${field}.payload_blake3`),
    total_bytes: expectNumber(r['total_bytes'], `${field}.total_bytes`),
    needs_schema_upgrade: expectBoolean(r['needs_schema_upgrade'], `${field}.needs_schema_upgrade`),
    creates_fallback_snapshot: expectBoolean(r['creates_fallback_snapshot'], `${field}.creates_fallback_snapshot`),
    replacements: parseReplacements(r['replacements'], `${field}.replacements`),
  };
}

export function createStorageApiClient(baseUrl: string): StorageApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api/storage`;
  const headers = { 'Content-Type': 'application/json' };
  const send = <T>(path: string, method: 'POST' | 'PATCH', body: unknown, parse: (raw: unknown) => T): Promise<T> =>
    fetchJson(`${root}${path}`, { method, headers, body: JSON.stringify(body) }, parse);

  return {
    getUsage: (query) => {
      const params = new URLSearchParams();
      if (query?.project_id?.trim()) params.set('project_id', query.project_id);
      if (query?.workspace_root?.trim()) params.set('workspace_root', query.workspace_root);
      const qs = params.toString();
      return fetchJson(`${root}/usage${qs ? `?${qs}` : ''}`, { method: 'GET' }, (raw) => {
        const r = expectRecord(raw, 'StorageUsageResponse');
        return {
          total_bytes: expectNumber(r['total_bytes'], 'total_bytes'), total_files: expectNumber(r['total_files'], 'total_files'),
          categories: expectArray(r['categories'], 'categories').map((e, i) => parseCategoryEntry(e, `categories[${String(i)}]`)),
          workspaces: expectArray(r['workspaces'], 'workspaces').map((w, i) => parseUsageBreakdown(w, `workspaces[${String(i)}]`)),
          daily_backup: parseDailyBackup(r['daily_backup'], 'daily_backup'),
          measured_at_utc_ms: expectNumber(r['measured_at_utc_ms'], 'measured_at_utc_ms'),
        };
      });
    },
    createBackup: (req) => send('/backup', 'POST', req, (raw) => {
      const r = expectRecord(raw, 'CreateBackupResponse');
      return { archive_path: expectString(r['archive_path'], 'archive_path'), manifest: parseManifest(r['manifest'], 'manifest') };
    }),
    previewRestore: (req) => send('/restore/preview', 'POST', req, (raw) => parseRestorePreview(raw, 'RestorePreview')),
    restoreBackup: (req) => send('/restore', 'POST', req, (raw) => {
      const r = expectRecord(raw, 'RestoreBackupResponse');
      const fallback = expectNullableString(r['fallback_backup_path'], 'fallback_backup_path');
      return { preview: parseRestorePreview(r['preview'], 'preview'), ...(fallback !== null ? { fallback_backup_path: fallback } : {}) };
    }),
    updateSettings: (req) => send('/settings', 'PATCH', req, (raw) => ({
      daily_backup: parseDailyBackup(expectRecord(raw, 'StorageSettingsResponse')['daily_backup'], 'daily_backup'),
    })),
  };
}
