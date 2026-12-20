import { afterEach, describe, expect, it, vi } from 'vitest';
import { Spec002ApiError, createStorageApiClient } from './index';

const COUNTS = { sessions: 2, runs: 3, cards: 4, agents: 1, documents: 1, assets: 2 };
const PREVIEW = {
  archive_version: 1, schema_version: 32, created_at_utc_ms: 1_700_000_000_000,
  payload_blake3: 'abcd1234', total_bytes: 2048, needs_schema_upgrade: false,
  creates_fallback_snapshot: true,
  replacements: { replaced: COUNTS, incoming: COUNTS, files_replaced: 2, files_added: 1, files_removed: 0 },
};

describe('createStorageApiClient', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it.each([
    {
      name: 'GET /api/storage/usage',
      url: 'http://127.0.0.1:9/api/storage/usage?project_id=prj_1',
      method: 'GET',
      payload: {
        total_bytes: 4096, total_files: 5,
        categories: [{ category: 'database', bytes: 2048, file_count: 1 }],
        workspaces: [{ project_id: 'prj_1', workspace_root: '/w/app', total_bytes: 4096, total_files: 5, categories: [], measured_at_utc_ms: 10 }],
        daily_backup: { enabled: false }, measured_at_utc_ms: 10,
      },
      call: (c: ReturnType<typeof createStorageApiClient>) => c.getUsage({ project_id: 'prj_1' }),
    },
    {
      name: 'POST /api/storage/backup',
      url: 'http://127.0.0.1:9/api/storage/backup',
      method: 'POST',
      payload: {
        archive_path: '/tmp/b.prometheon-backup',
        manifest: { archive_version: 1, schema_version: 32, created_at_utc_ms: 10, payload_blake3: 'aa', total_bytes: 512, counts: COUNTS, entries: [] },
      },
      call: (c: ReturnType<typeof createStorageApiClient>) => c.createBackup({ project_id: 'prj_1', destination: '/tmp/b.prometheon-backup' }),
    },
    {
      name: 'POST /api/storage/restore/preview',
      url: 'http://127.0.0.1:9/api/storage/restore/preview',
      method: 'POST',
      payload: PREVIEW,
      call: (c: ReturnType<typeof createStorageApiClient>) => c.previewRestore({ project_id: 'prj_1', archive_path: '/tmp/b.prometheon-backup' }),
    },
    {
      name: 'POST /api/storage/restore',
      url: 'http://127.0.0.1:9/api/storage/restore',
      method: 'POST',
      payload: { preview: PREVIEW, fallback_backup_path: '/w/app/.prometheon/backups/fb.prometheon-backup' },
      call: (c: ReturnType<typeof createStorageApiClient>) => c.restoreBackup({ project_id: 'prj_1', archive_path: '/tmp/b.prometheon-backup' }),
    },
    {
      name: 'PATCH /api/storage/settings',
      url: 'http://127.0.0.1:9/api/storage/settings',
      method: 'PATCH',
      payload: { daily_backup: { enabled: true } },
      call: (c: ReturnType<typeof createStorageApiClient>) => c.updateSettings({ daily_backup_enabled: true }),
    },
  ])('calls $name and parses typed response', async ({ url, method, payload, call }) => {
    const fetchMock = vi.fn(() => Promise.resolve(new Response(JSON.stringify(payload), { status: 200 })));
    vi.stubGlobal('fetch', fetchMock);
    const client = createStorageApiClient('http://127.0.0.1:9/');
    const result = await call(client);
    expect(result).toEqual(payload);
    expect(fetchMock).toHaveBeenCalledWith(url, expect.objectContaining({ method }));
  });

  it('surfaces 409 Conflict as Spec002ApiError with status 409', async () => {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(
      JSON.stringify({ status: 409, detail: 'Active runs executing', fields: [] }),
      { status: 409 },
    ))));
    const client = createStorageApiClient('http://127.0.0.1:9');
    await expect(client.restoreBackup({ project_id: 'prj_1', archive_path: '/tmp/a.prometheon-backup' }))
      .rejects.toSatisfy((err: unknown) => err instanceof Spec002ApiError && err.status === 409 && err.detail === 'Active runs executing');
  });
});
