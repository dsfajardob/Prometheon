import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { Project, RetentionDeletedItem, StorageUsageResponse } from '@prometheon/contracts';
import { createRetentionApiClient, createSpec002ApiClient, useProjectStore } from '@prometheon/domain';
import type { RetentionApiClient, StorageApiClient } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import DataStorageSection from './DataStorageSection';
import { goesForGoodIn } from './RecentlyDeletedPanel';
import { SettingsClientsContext } from './SettingsPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const DAY = 86_400_000;

const PROJECT: Project = {
  id: 'prj_a', name: 'Alpha', description: '', root_path: '/Users/dev/app', asset_output_subdir: 'outputs',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 2,
};

const USAGE: StorageUsageResponse = {
  total_bytes: 2048, total_files: 4, categories: [], workspaces: [], daily_backup: { enabled: false }, measured_at_utc_ms: 1,
};

function deleted(kind: RetentionDeletedItem['kind'], id: string, name: string, daysLeft: number): RetentionDeletedItem {
  const until = Date.now() + daysLeft * DAY - 60_000;
  return { kind, id, name, deleted_at_utc_ms: until - 7 * DAY, restorable_until_utc_ms: until };
}

function renderData(retention: RetentionApiClient, listProjects = vi.fn(() => Promise.resolve([PROJECT]))): { getUsage: ReturnType<typeof vi.fn> } {
  const getUsage = vi.fn(() => Promise.resolve(USAGE));
  const storageClient: StorageApiClient = { getUsage, createBackup: vi.fn(), previewRestore: vi.fn(), restoreBackup: vi.fn(), updateSettings: vi.fn() };
  const spec002Client = { ...createSpec002ApiClient('http://127.0.0.1:1'), listProjects };
  render(
    <SettingsClientsContext.Provider value={{ storageClient, retentionClient: retention, spec002Client }}>
      <DataStorageSection onDirtyChange={vi.fn()} focusedEntryId={null} />
    </SettingsClientsContext.Provider>,
  );
  return { getUsage };
}

describe('Settings > Data and storage: Recently deleted and cleanup (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useProjectStore.setState({ projects: [], activeProjectId: null });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('counts the days left: several, within a day, today', () => {
    const now = 1_000 * DAY;
    for (const [until, text] of [[now + 3 * DAY, 'in 3 days'], [now + 2 * DAY - 1, 'in 2 days'], [now + 1, 'within a day'], [now - 1, 'today']] as const) {
      expect(goesForGoodIn(until, now, 'en')).toBe(text);
    }
  });

  it('lists each kind with its days left, restores back into the active lists and deletes for good only after confirming', async () => {
    const fetchMock = vi.fn((url: string, init?: RequestInit) => {
      if (url.endsWith('/api/retention/recently-deleted')) {
        return Promise.resolve(new Response(JSON.stringify([
          deleted('project', 'prj_a', 'Alpha', 6), deleted('session', 'ses_1', 'Fix login', 3),
          deleted('flow', 'flw_1', 'Review loop', 2), deleted('agent', 'agt_1', 'Reviewer', 1),
        ]), { status: 200 }));
      }
      return Promise.resolve(new Response(null, { status: init?.method === 'GET' ? 404 : 204 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    const listProjects = vi.fn(() => Promise.resolve([PROJECT]));
    renderData(createRetentionApiClient('http://daemon.test/'), listProjects);

    const list = await screen.findByTestId('settings-recently-deleted-list');
    expect(list.querySelectorAll('li')).toHaveLength(4);
    expect(screen.getByTestId('settings-recently-deleted-project-prj_a').textContent).toContain('Forgotten in 6 days');
    expect(screen.getByTestId('settings-recently-deleted-session-ses_1').textContent).toContain('in 3 days');
    expect(screen.getByTestId('settings-recently-deleted-flow-flw_1').textContent).toContain('in 2 days');
    expect(screen.getByTestId('settings-recently-deleted-agent-agt_1').textContent).toContain('within a day');
    expect(screen.getByTestId('settings-recently-deleted').textContent).toContain('Project agents are deleted for good');

    fireEvent.click(screen.getByTestId('settings-recently-deleted-restore-prj_a'));
    await waitFor(() => { expect(useProjectStore.getState().projects.map((p) => p.id)).toEqual(['prj_a']); });
    expect(fetchMock).toHaveBeenCalledWith('http://daemon.test/api/retention/restore/project/prj_a', { method: 'POST' });
    expect(screen.queryByTestId('settings-recently-deleted-project-prj_a')).toBeNull();

    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-ses_1'));
    expect(screen.getByTestId('settings-recently-deleted-purge-dialog').textContent).toContain('Delete Fix login for good?');
    expect(fetchMock.mock.calls.some(([, init]) => init?.method === 'DELETE')).toBe(false);
    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-confirm'));
    await waitFor(() => { expect(screen.queryByTestId('settings-recently-deleted-session-ses_1')).toBeNull(); });
    expect(fetchMock).toHaveBeenCalledWith('http://daemon.test/api/retention/purge/session/ses_1', { method: 'DELETE' });
    expect(screen.getByTestId('settings-section-data').querySelectorAll('button.bg-primary-solid')).toHaveLength(1);
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('a project purge only forgets it, and a purge shows the branches ticked at delete, kept by the daemon (B3)', async () => {
    const fetchMock = vi.fn((url: string, init?: RequestInit) => {
      if (url.endsWith('/api/retention/recently-deleted')) {
        return Promise.resolve(new Response(JSON.stringify([
          deleted('project', 'prj_a', 'Alpha', 6), { ...deleted('session', 'ses_1', 'Fix login', 3), delete_branches: [{ folder: '/Users/dev/app', branch: 'prometheon/session-aa' }] },
        ]), { status: 200 }));
      }
      return Promise.resolve(new Response(null, { status: init?.method === 'GET' ? 404 : 204 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    renderData(createRetentionApiClient('http://daemon.test/'));

    fireEvent.click(await screen.findByTestId('settings-recently-deleted-purge-prj_a'));
    const dialog = screen.getByTestId('settings-recently-deleted-purge-dialog').textContent ?? '';
    expect(dialog).toContain('Forget Alpha?');
    expect(dialog).toContain('come back if you add the folder again');
    expect(dialog).not.toMatch(/for good|cannot be restored/);
    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-cancel'));

    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-ses_1'));
    expect(screen.getByTestId('settings-recently-deleted-purge-branches').textContent).toContain('prometheon/session-aa in app');
    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-confirm'));
    await waitFor(() => { expect(screen.queryByTestId('settings-recently-deleted-session-ses_1')).toBeNull(); });
    // The daemon purges with the choice it kept: the client sends no body.
    expect(fetchMock).toHaveBeenCalledWith('http://daemon.test/api/retention/purge/session/ses_1', { method: 'DELETE' });
  });

  it('a project purge keeps its records unless the person ticks the choice and confirms once more (FIX-018-RECORDS)', async () => {
    const preview = { removed: { sessions: 2, runs: 3, cards: 0, flows: 0, agents: 1, assets: 0 }, kept_folders: ['/Users/dev/b'], kept_delivered_commits: 0, undelivered_branches: [], restorable_until_utc_ms: 1 };
    const fetchMock = vi.fn((url: string, init?: RequestInit) => {
      if (url.endsWith('/api/retention/recently-deleted')) {
        return Promise.resolve(new Response(JSON.stringify([
          { ...deleted('project', 'prj_a', 'Alpha', 6), folder: '/Users/dev/app' }, { ...deleted('project', 'prj_b', 'Beta', 5), folder: '/Users/dev/b' },
        ]), { status: 200 }));
      }
      if (url.includes('/delete-preview/')) return Promise.resolve(new Response(JSON.stringify(preview), { status: 200 }));
      return Promise.resolve(new Response(null, { status: init?.method === 'GET' ? 404 : 204 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    renderData(createRetentionApiClient('http://daemon.test/'));
    const deletes = (): unknown[][] => fetchMock.mock.calls.filter(([, init]) => init?.method === 'DELETE');

    // Off by default: a plain Forget sends no body, so the records stay.
    fireEvent.click(await screen.findByTestId('settings-recently-deleted-purge-prj_a'));
    const choice = screen.getByTestId('settings-recently-deleted-purge-records');
    if (!(choice instanceof HTMLInputElement)) throw new Error('the choice is a checkbox');
    expect(choice.checked).toBe(false);
    expect(screen.getByTestId('settings-recently-deleted-purge-dialog').textContent).toContain('Also delete its records in /Users/dev/app/.prometheon');
    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-confirm'));
    await waitFor(() => { expect(screen.queryByTestId('settings-recently-deleted-project-prj_a')).toBeNull(); });
    expect(deletes()).toEqual([['http://daemon.test/api/retention/purge/project/prj_a', { method: 'DELETE' }]]);

    // Ticked: the next step lists what goes, and only its own confirm sends the flag.
    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-prj_b'));
    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-records'));
    expect(screen.getByTestId('settings-recently-deleted-purge-dialog').textContent).not.toContain('stay in .prometheon');
    fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-confirm'));
    // A double click's second click lands before the list is shown: the confirm is not yet enabled.
    const confirm = screen.getByTestId('settings-recently-deleted-records-confirm');
    fireEvent.click(confirm, { detail: 2 });
    fireEvent.click(confirm);
    expect(deletes()).toHaveLength(1);
    // The focus is on Cancel, and Enter never presses the destructive button.
    expect(document.activeElement).toBe(screen.getByTestId('settings-recently-deleted-records-cancel'));
    const gone = await screen.findByTestId('settings-recently-deleted-records-gone');
    await waitFor(() => { expect(gone.textContent).toContain('2 sessions'); });
    await waitFor(() => { expect(confirm).toHaveProperty('disabled', false); });
    expect(gone.textContent).toContain('3 runs');
    expect(gone.textContent).toContain('Work left in run folders inside .prometheon is lost.');
    expect(screen.getByTestId('settings-recently-deleted-purge-dialog').textContent).toContain('cannot be undone');
    expect(fireEvent.keyDown(confirm, { key: 'Enter' })).toBe(false);
    fireEvent.click(confirm, { detail: 2 });
    expect(deletes()).toHaveLength(1);
    fireEvent.click(confirm, { detail: 1 });
    fireEvent.click(confirm, { detail: 1 });
    await waitFor(() => { expect(screen.queryByTestId('settings-recently-deleted-project-prj_b')).toBeNull(); });
    expect(deletes()).toHaveLength(2);
    expect(deletes()[1]).toEqual(['http://daemon.test/api/retention/purge/project/prj_b', {
      method: 'DELETE', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ delete_records: true }),
    }]);
  });

  it('asks about deleting a project\'s records in plain Spanish', async () => {
    setLocale('es');
    try {
      const preview = { removed: { sessions: 2, runs: 0, cards: 0, flows: 0, agents: 0, assets: 0 }, kept_folders: [], kept_delivered_commits: 0, undelivered_branches: [], restorable_until_utc_ms: 1 };
      vi.stubGlobal('fetch', vi.fn((url: string) => Promise.resolve(new Response(
        url.endsWith('/api/retention/recently-deleted') ? JSON.stringify([{ ...deleted('project', 'prj_a', 'Alpha', 6), folder: '/Users/dev/app' }]) : JSON.stringify(preview),
        { status: 200 },
      ))));
      renderData(createRetentionApiClient('http://daemon.test/'));
      fireEvent.click(await screen.findByTestId('settings-recently-deleted-purge-prj_a'));
      const dialog = screen.getByTestId('settings-recently-deleted-purge-dialog');
      expect(dialog.textContent).toContain('Eliminar también sus registros en /Users/dev/app/.prometheon');
      fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-records'));
      expect(screen.getByTestId('settings-recently-deleted-purge-confirm').textContent).toBe('Continuar');
      fireEvent.click(screen.getByTestId('settings-recently-deleted-purge-confirm'));
      const gone = await screen.findByTestId('settings-recently-deleted-records-gone');
      await waitFor(() => { expect(gone.textContent).toContain('2 sesiones'); });
      expect(gone.textContent).toContain('Lo que se elimina de /Users/dev/app/.prometheon');
      expect(dialog.textContent).toContain('¿Eliminar para siempre los registros de Alpha?');
      expect(dialog.textContent).toContain('Esto no se puede deshacer.');
      expect(screen.getByTestId('settings-recently-deleted-records-confirm').textContent).toBe('Eliminar registros');
    } finally {
      setLocale(null);
    }
  });

  it('cleans up unused files from the storage menu and shows what went', async () => {
    const fetchMock = vi.fn((url: string) => Promise.resolve(new Response(
      url.endsWith('/api/storage/gc') ? JSON.stringify({ blobs_removed: 2, bytes_removed: 3072 }) : '[]', { status: 200 },
    )));
    vi.stubGlobal('fetch', fetchMock);
    const { getUsage } = renderData(createRetentionApiClient('http://daemon.test'));
    await screen.findByTestId('settings-recently-deleted-empty');
    fireEvent.click(screen.getByTestId('settings-data-usage-actions'));
    fireEvent.click(screen.getByTestId('settings-data-cleanup'));
    const result = await screen.findByTestId('settings-data-cleanup-result');
    expect(result.textContent).toBe('Removed 2 unused files (3.0 KB).');
    expect(fetchMock).toHaveBeenCalledWith('http://daemon.test/api/storage/gc', { method: 'POST' });
    await waitFor(() => { expect(getUsage).toHaveBeenCalledTimes(2); });
  });
});
