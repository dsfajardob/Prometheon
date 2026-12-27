import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BackupContentCounts, BlobSweepReport, CreateBackupResponse, DailyBackupSchedule, FieldValidationError, ProjectId,
  RestoreBackupResponse, RestorePreview, SettingsImportPreview, SettingsSectionProps, SettingsStorageInfo,
  StorageUsageCategory, StorageUsageResponse,
} from '@prometheon/contracts';
import {
  Spec002ApiError, createRetentionApiClient, findSecretPatternMatches, useAppSettingsStore, useNavigationStore, useProjectStore,
} from '@prometheon/domain';
import { formatBytes } from '@prometheon/inspectors';
import {
  ActionMenu, Alert, AlertDescription, AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle, AlertTitle, Button, Dialog, DialogContent, DialogDescription, DialogFooter,
  DialogHeader, DialogTitle, DropdownMenuItem, FieldErrorText, FolderPickerModal, Input, NativeSelect,
  SectionHeading, Separator, SettingRow, StatTile,
} from '@prometheon/ui';
import { FolderOpen } from 'lucide-react';
import { resolveApiBaseUrl } from '../origin';
import { RecentlyDeletedPanel } from './RecentlyDeletedPanel';
import { SettingsClientsContext } from './SettingsPage';

/** The daemon's reason codes in words; any other reason shows the daemon's own sentence. */
const REASONS: Readonly<Record<string, string>> = {
  unknown_setting: 'This version has no such setting.',
  out_of_range: 'The value is outside the allowed range.',
  invalid_field: 'The value is not valid for this setting.',
};

const COUNT_ROWS: readonly (readonly [keyof BackupContentCounts, string])[] = [
  ['sessions', 'Sessions'], ['runs', 'Runs'], ['cards', 'Cards'],
  ['agents', 'Agents'], ['documents', 'Documents'], ['assets', 'Assets'],
];

const USAGE_BUCKETS: readonly { readonly id: string; readonly label: string; readonly cats: readonly StorageUsageCategory[] }[] = [
  { id: 'sessions', label: 'Sessions', cats: ['database'] },
  { id: 'blobs', label: 'Blobs', cats: ['assets'] },
  { id: 'worktrees', label: 'Worktrees', cats: ['worktrees'] },
  { id: 'backups', label: 'Backups', cats: ['backups'] },
  { id: 'other', label: 'Runs & other', cats: ['runs', 'documents', 'other'] },
];

interface WorkspaceTarget {
  readonly key: string;
  readonly label: string;
  readonly projectId: ProjectId | null;
  readonly workspaceRoot: string;
}

function reasonText(refusal: FieldValidationError): string {
  return REASONS[refusal.code] ?? refusal.message;
}

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message.trim().length > 0 ? err.message : fallback;
}

/** One request body per send, all from the same text, so the dry run and the write are byte-identical. */
function jsonBody(text: string): Blob {
  return new Blob([text], { type: 'application/json' });
}

function count(n: number, one: string, many: string): string {
  return `${String(n)} ${n === 1 ? one : many}`;
}

function joinBackupFile(folder: string, label: string): string {
  const dir = folder.trim().replace(/[\\/]+$/, '');
  const slug = label.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '') || 'workspace';
  return `${dir}${dir.includes('\\') && !dir.includes('/') ? '\\' : '/'}${slug}-backup.prometheon-backup`;
}

function catTotals(usage: StorageUsageResponse | null, cats: readonly StorageUsageCategory[]): { readonly bytes: number; readonly files: number } {
  let bytes = 0;
  let files = 0;
  for (const e of usage?.categories ?? []) if (cats.includes(e.category)) { bytes += e.bytes; files += e.file_count; }
  return { bytes, files };
}

function targetPayload(t: WorkspaceTarget): { project_id?: ProjectId; workspace_root?: string } {
  return t.projectId !== null ? { project_id: t.projectId } : { workspace_root: t.workspaceRoot };
}

function RefusedList(props: { readonly refused: readonly FieldValidationError[]; readonly testId: string }): ReactElement | null {
  const { refused, testId } = props;
  if (refused.length === 0) return null;
  return (
    <ul className="flex flex-col gap-1 text-xs" data-testid={testId}>
      {refused.map((r) => (
        <li key={`${r.field}:${r.code}`}>
          <span className="font-mono text-foreground">{r.field}</span>{' '}
          <span className="text-muted-foreground">{reasonText(r)}</span>
        </li>
      ))}
    </ul>
  );
}

function PathRow(props: { readonly label: string; readonly description: string; readonly path: string | null; readonly testId: string }): ReactElement {
  const { label, description, path, testId } = props;
  const copy = (): void => {
    if (path !== null && navigator.clipboard !== undefined) void navigator.clipboard.writeText(path).catch((): void => undefined);
  };
  return (
    <SettingRow label={label} description={description} source="app_default" testId={testId}>
      <span className="max-w-80 truncate font-mono text-xs text-foreground" title={path ?? undefined} data-testid={`${testId}-path`}>{path ?? '…'}</span>
      <Button variant="ghost" size="xs" disabled={path === null} testId={`${testId}-copy`} ariaLabel={`Copy ${label.toLowerCase()}`} onClick={copy}>Copy</Button>
    </SettingRow>
  );
}

function TargetSelector(props: { readonly id: string; readonly targets: readonly WorkspaceTarget[]; readonly active: WorkspaceTarget | null; readonly disabled?: boolean; readonly onChange: (key: string) => void }): ReactElement | null {
  const { id, targets, active, disabled = false, onChange } = props;
  if (active === null) return null;
  if (targets.length === 1) return <p className="text-muted-foreground">Project: <span className="font-medium text-foreground">{active.label}</span></p>;
  return <NativeSelect id={id} label="Project" value={active.key} disabled={disabled} testId={id} options={targets.map((t) => ({ value: t.key, label: t.label }))} onChange={onChange} />;
}

/** Data and storage: disk usage, workspace backup/restore, settings export/import, and reset. */
export default function DataStorageSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient, storageClient, retentionClient, spec002Client, onBrowseDirectory, onCheckDirectory, onCreateDirectory } = useContext(SettingsClientsContext);
  const retention = useMemo(() => retentionClient ?? (storageClient == null ? null : createRetentionApiClient(resolveApiBaseUrl())), [retentionClient, storageClient]);
  const [cleanup, setCleanup] = useState<{ readonly busy: boolean; readonly result: BlobSweepReport | null; readonly error: string | null }>({ busy: false, result: null, error: null });
  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  const fileInput = useRef<HTMLInputElement>(null);
  const [storage, setStorage] = useState<SettingsStorageInfo | null>(null);
  const [usage, setUsage] = useState<StorageUsageResponse | null>(null);
  const [dailyBackup, setDailyBackup] = useState<DailyBackupSchedule>({ enabled: false });
  const [dailyState, setDailyState] = useState<{ readonly busy: boolean; readonly error: string | null }>({ busy: false, error: null });
  const [selectedKey, setSelectedKey] = useState<string>('');
  const [backup, setBackup] = useState<{ readonly open: boolean; readonly dest: string; readonly picker: boolean; readonly busy: boolean; readonly error: string | null; readonly result: CreateBackupResponse | null }>({ open: false, dest: '', picker: false, busy: false, error: null, result: null });
  const [restore, setRestore] = useState<{ readonly open: boolean; readonly path: string; readonly preview: RestorePreview | null; readonly busy: boolean; readonly error: string | null; readonly conflict: string | null; readonly result: RestoreBackupResponse | null }>({ open: false, path: '', preview: null, busy: false, error: null, conflict: null, result: null });
  /** The file's text, read once: the secret scan, the dry run and the write all use this same text. */
  const [pending, setPending] = useState<{ readonly text: string; readonly preview: SettingsImportPreview } | null>(null);
  const [applied, setApplied] = useState<SettingsImportPreview | null>(null);
  /** The last failure, shown under the row that failed. */
  const [error, setError] = useState<{ readonly at: 'export' | 'import'; readonly text: string } | null>(null);
  const [resetOpen, setResetOpen] = useState<boolean>(false);
  const [busy, setBusy] = useState<boolean>(false);

  const refreshUsage = useCallback(async (): Promise<void> => {
    if (storageClient == null) return;
    const next = await storageClient.getUsage();
    setUsage(next);
    setDailyBackup(next.daily_backup);
  }, [storageClient]);

  useEffect((): (() => void) => {
    let live = true;
    void workerClient?.getSettingsStorage().then((info): void => { if (live) setStorage(info); }).catch((): void => undefined);
    void storageClient?.getUsage().then((next): void => { if (live) { setUsage(next); setDailyBackup(next.daily_backup); } }).catch((): void => undefined);
    return (): void => { live = false; };
  }, [workerClient, storageClient]);

  const targets = useMemo<readonly WorkspaceTarget[]>(() => {
    const map = new Map<string, WorkspaceTarget>(projects.map((p) => [p.id, { key: p.id, label: p.name, projectId: p.id, workspaceRoot: p.root_path }]));
    for (const ws of usage?.workspaces ?? []) {
      const key = ws.project_id ?? ws.workspace_root;
      if (!map.has(key)) {
        const parts = ws.workspace_root.trim().replace(/[\\/]+$/, '').split(/[\\/]/).filter(Boolean);
        map.set(key, { key, label: parts[parts.length - 1] ?? ws.workspace_root, projectId: ws.project_id ?? null, workspaceRoot: ws.workspace_root });
      }
    }
    return Array.from(map.values());
  }, [projects, usage]);

  const activeTarget = targets.find((t) => t.key === selectedKey) ?? (activeProjectId !== null ? targets.find((t) => t.projectId === activeProjectId) : undefined) ?? targets[0] ?? null;

  const run = async (at: 'export' | 'import', work: () => Promise<void>, fallback: string): Promise<void> => {
    setBusy(true);
    setError(null);
    try { await work(); } catch (err: unknown) { setError({ at, text: errorText(err, fallback) }); } finally { setBusy(false); }
  };

  // Export never does nothing: a window that cannot save a file says so, in words, under the button.
  const exportFile = (): Promise<void> => run('export', async () => {
    if (workerClient == null) return;
    const file = await workerClient.exportSettings();
    if (typeof URL.createObjectURL !== 'function') throw new Error('The export could not be saved here: this window cannot download files.');
    try {
      const url = URL.createObjectURL(new Blob([`${JSON.stringify(file, null, 2)}\n`], { type: 'application/json' }));
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = 'prometheon-settings.json';
      document.body.appendChild(anchor);
      try {
        anchor.click();
      } finally {
        anchor.remove();
      }
      // Defer revoke so WKWebView / WebKit can read the blob URL before it is released.
      window.setTimeout((): void => { URL.revokeObjectURL(url); }, 1000);
    } catch {
      throw new Error('The export could not be saved here: this window refused the download.');
    }
  }, 'The settings could not be exported.');

  // The file is read once. The secret scan runs on that text first; a file it refuses is never
  // sent. The write later sends the very text the preview showed, even if the file changed since.
  const previewFile = (file: File): Promise<void> => run('import', async () => {
    setApplied(null);
    if (workerClient == null) return;
    const text = await file.text();
    if (findSecretPatternMatches(text).length > 0) {
      setError({ at: 'import', text: 'This file holds what looks like a key or token, so it was not sent. Remove it and try again.' });
      return;
    }
    setPending({ text, preview: await workerClient.importSettings(jsonBody(text), true) });
  }, 'The file could not be read as settings.');

  const confirmImport = (): Promise<void> => run('import', async () => {
    if (workerClient == null || pending === null) return;
    const result = await workerClient.importSettings(jsonBody(pending.text), false);
    setPending(null);
    setApplied(result);
    await useAppSettingsStore.getState().load(workerClient);
  }, 'The settings were not imported.');

  const reset = (): Promise<void> => run('import', async () => {
    setResetOpen(false);
    setApplied(null);
    if (workerClient == null) return;
    await workerClient.resetSettings();
    await useAppSettingsStore.getState().load(workerClient);
  }, 'The settings were not reset.');

  const cleanUp = async (): Promise<void> => {
    if (retention === null) return;
    setCleanup({ busy: true, result: null, error: null });
    try {
      setCleanup({ busy: false, result: await retention.cleanUpBlobs(), error: null });
      await refreshUsage().catch((): void => undefined);
    } catch (err: unknown) { setCleanup({ busy: false, result: null, error: errorText(err, 'Unused files could not be cleaned up.') }); }
  };

  const toggleDailyBackup = async (enabled: boolean): Promise<void> => {
    if (storageClient == null) return;
    setDailyState({ busy: true, error: null });
    try {
      setDailyBackup((await storageClient.updateSettings({ daily_backup_enabled: enabled })).daily_backup);
      setDailyState({ busy: false, error: null });
    } catch (err: unknown) { setDailyState({ busy: false, error: errorText(err, 'Could not update daily backup setting.') }); }
  };

  const confirmBackup = async (): Promise<void> => {
    if (storageClient == null || activeTarget === null) return;
    setBackup((b) => ({ ...b, busy: true, error: null }));
    try {
      const dest = backup.dest.trim();
      const created = await storageClient.createBackup({ ...targetPayload(activeTarget), ...(dest ? { destination: dest } : {}) });
      setBackup({ open: false, dest: '', picker: false, busy: false, error: null, result: created });
      await refreshUsage().catch((): void => undefined);
    } catch (err: unknown) { setBackup((b) => ({ ...b, busy: false, error: errorText(err, 'The backup could not be created.') })); }
  };

  const runRestorePreview = async (): Promise<void> => {
    if (storageClient == null || activeTarget === null || !restore.path.trim()) return;
    setRestore((r) => ({ ...r, busy: true, error: null, conflict: null }));
    try {
      const next = await storageClient.previewRestore({ ...targetPayload(activeTarget), archive_path: restore.path.trim() });
      setRestore((r) => ({ ...r, busy: false, preview: next }));
    } catch (err: unknown) { setRestore((r) => ({ ...r, busy: false, preview: null, error: errorText(err, 'The backup archive could not be verified.') })); }
  };

  const confirmRestore = async (): Promise<void> => {
    if (storageClient == null || activeTarget === null || restore.preview === null) return;
    setRestore((r) => ({ ...r, busy: true, error: null, conflict: null }));
    try {
      const restored = await storageClient.restoreBackup({ ...targetPayload(activeTarget), archive_path: restore.path.trim() });
      setRestore({ open: false, path: '', preview: null, busy: false, error: null, conflict: null, result: restored });
      await refreshUsage().catch((): void => undefined);
    } catch (err: unknown) {
      const conflict = err instanceof Spec002ApiError && err.status === 409;
      setRestore((r) => ({ ...r, busy: false, conflict: conflict ? errorText(err, 'Cannot restore while runs are actively executing.') : null, error: conflict ? null : errorText(err, 'The backup could not be restored.') }));
    }
  };

  const preview = pending?.preview ?? null;
  const disabled = workerClient == null || busy;
  const backupDisabled = storageClient == null || activeTarget === null || backup.busy || restore.busy;
  const dailyEnabled = dailyBackup.enabled === true;
  /** The import write is in flight: the dialog stays open until it settles. */
  const writing = busy && preview !== null;
  const closePreview = (): void => {
    if (writing) return;
    setPending(null);
    setError(null);
  };
  const closeBackup = (): void => { if (!backup.busy) setBackup((b) => ({ ...b, open: false, error: null })); };
  const closeRestore = (): void => { if (!restore.busy) setRestore((r) => ({ ...r, open: false, preview: null, error: null, conflict: null })); };
  const fmtUsage = (bytes: number): string => (storageClient == null ? '—' : usage === null ? '…' : formatBytes(bytes));

  return (
    <div className="flex max-w-2xl flex-col gap-6" data-testid="settings-section-data">
      <div className="flex flex-col gap-3" data-testid="settings-data-usage">
        <SectionHeading
          title="Storage usage" testId="settings-data-usage-heading" hint={usage === null ? undefined : `${count(usage.workspaces.length, 'project', 'projects')} · ${count(usage.total_files, 'file', 'files')}`}
          actions={(
            <ActionMenu ariaLabel="More actions for storage" testId="settings-data-usage-actions">
              <DropdownMenuItem disabled={retention === null || cleanup.busy} testId="settings-data-cleanup" onSelect={(): void => { void cleanUp(); }}>
                Clean up unused files
              </DropdownMenuItem>
            </ActionMenu>
          )}
        />
        <div className="grid grid-cols-3 gap-3" data-testid="settings-data-usage-grid">
          <StatTile label="Projects" value={fmtUsage(usage?.total_bytes ?? 0)} hint={usage === null ? undefined : `${count(usage.workspaces.length, 'project', 'projects')} · ${count(usage.total_files, 'file', 'files')}`} testId="settings-data-usage-projects" valueTestId="settings-data-usage-projects-value" />
          {USAGE_BUCKETS.map((b) => {
            const totals = catTotals(usage, b.cats);
            return <StatTile key={b.id} label={b.label} value={fmtUsage(totals.bytes)} hint={usage === null ? undefined : count(totals.files, 'file', 'files')} testId={`settings-data-usage-${b.id}`} valueTestId={`settings-data-usage-${b.id}-value`} />;
          })}
        </div>
        {cleanup.result !== null ? (
          <p className="text-xs text-muted-foreground tabular-nums" role="status" data-testid="settings-data-cleanup-result">
            {cleanup.result.blobs_removed === 0 ? 'No unused files to remove.' : `Removed ${count(cleanup.result.blobs_removed, 'unused file', 'unused files')} (${formatBytes(cleanup.result.bytes_removed)}).`}
          </p>
        ) : null}
        <FieldErrorText message={cleanup.error} testId="settings-data-cleanup-error" />
      </div>

      <div className="flex flex-col gap-2" data-testid="settings-data-backups">
        <SectionHeading
          title="Backups and restore" testId="settings-data-backups-heading"
          actions={(
            <>
              <Button variant="secondary" size="sm" disabled={backupDisabled} testId="settings-restore-open" onClick={(): void => { setRestore((r) => ({ ...r, open: true, preview: null, error: null, conflict: null })); }}>Restore…</Button>
              <Button variant="primary" size="sm" disabled={backupDisabled} testId="settings-backup-open" onClick={(): void => { setBackup((b) => ({ ...b, open: true, error: null })); }}>Back up now</Button>
            </>
          )}
        />
        <SettingRow label="Daily automatic backup" description="Saves a credential-free backup for each project once every 24 hours. Off until you turn it on." source={dailyEnabled ? 'user' : 'app_default'} error={dailyState.error} testId="settings-data-daily-backup" focused={focusedEntryId === 'data-daily-backup'}>
          {(control) => (
            <input {...control} type="checkbox" role="switch" aria-checked={dailyEnabled} checked={dailyEnabled} disabled={storageClient == null || dailyState.busy} data-testid="settings-data-daily-backup-switch" className="size-4 accent-primary disabled:opacity-50" onChange={(e): void => { void toggleDailyBackup(e.currentTarget.checked); }} />
          )}
        </SettingRow>
        {backup.result !== null ? (
          <Alert variant="success" testId="settings-backup-result">
            <AlertTitle>Backup saved</AlertTitle>
            <AlertDescription><span className="font-mono">{backup.result.archive_path}</span> <span className="tabular-nums text-muted-foreground">({formatBytes(backup.result.manifest.total_bytes)})</span></AlertDescription>
          </Alert>
        ) : null}
        {restore.result !== null ? (
          <Alert variant="success" testId="settings-restore-result">
            <AlertTitle>Workspace restored</AlertTitle>
            <AlertDescription>{restore.result.fallback_backup_path != null ? <>Fallback snapshot kept at <span className="font-mono">{restore.result.fallback_backup_path}</span>.</> : 'Workspace files have been restored from the backup.'}</AlertDescription>
          </Alert>
        ) : null}
      </div>

      <RecentlyDeletedPanel
        client={retention}
        onRestored={(item): void => {
          if (item.kind === 'project' && spec002Client !== undefined) void useProjectStore.getState().loadProjects(spec002Client).catch((): void => undefined);
          void refreshUsage().catch((): void => undefined);
        }}
      />

      <Separator />

      <div className="flex flex-col">
      <SectionHeading title="Settings and locations" actions={(
        <ActionMenu ariaLabel="More actions for data and storage" testId="settings-data-actions">
          <DropdownMenuItem destructive disabled={disabled} testId="settings-data-reset" onSelect={(): void => { setResetOpen(true); }}>
            Reset all settings
          </DropdownMenuItem>
        </ActionMenu>
      )} />
      <PathRow label="Settings folder" description="Where the app keeps its settings, agents and flows." path={storage?.data_dir ?? null} testId="settings-data-folder" />
      <PathRow label="Settings file" description="Your preferences from this screen, as one file." path={storage?.settings_file ?? null} testId="settings-data-file" />
      <SettingRow
        label="Project work" description="Each project keeps its sessions, runs and outputs in its own .prometheon folder."
        source="app_default" testId="settings-data-projects" focused={focusedEntryId === 'data-projects'}
      >
        <span className="text-sm text-muted-foreground tabular-nums" data-testid="settings-data-project-count">
          {storage === null ? '…' : count(storage.known_workspace_count, 'known project', 'known projects')}
        </span>
        <Button variant="link" size="xs" testId="settings-data-open-projects" onClick={(): void => { useNavigationStore.getState().openSettings('projects'); }}>
          Projects
        </Button>
      </SettingRow>
      <SettingRow
        label="Export settings" description="Saves your preferences as prometheon-settings.json to move them to another machine."
        source="app_default" error={error?.at === 'export' ? error.text : null} testId="settings-data-export" focused={focusedEntryId === 'data-export'}
      >
        <Button variant="secondary" size="sm" disabled={disabled} testId="settings-data-export-button" onClick={(): void => { void exportFile(); }}>Export</Button>
      </SettingRow>
      <SettingRow
        label="Import settings" description="Shows what would change before anything is written."
        source="app_default" error={error?.at === 'import' && preview === null ? error.text : null} testId="settings-data-import" focused={focusedEntryId === 'data-import'}
      >
        <input
          ref={fileInput} type="file" accept="application/json,.json" className="sr-only" tabIndex={-1} aria-hidden="true"
          data-testid="settings-data-import-file"
          onChange={(e): void => { const file = e.currentTarget.files?.[0]; e.currentTarget.value = ''; if (file !== undefined) void previewFile(file); }}
        />
        <Button variant="secondary" size="sm" disabled={disabled} testId="settings-data-import-button" onClick={(): void => { fileInput.current?.click(); }}>Import…</Button>
      </SettingRow>
      {applied !== null ? (
        <div className="flex flex-col gap-2 py-3 text-sm" role="status" data-testid="settings-data-import-result">
          <p className="text-foreground">
            {applied.changed.length === 0 ? 'Nothing changed.' : `${count(applied.changed.length, 'setting', 'settings')} imported.`}
            {applied.refused.length > 0 ? ` ${count(applied.refused.length, 'setting was', 'settings were')} left as they were:` : ''}
          </p>
          <RefusedList refused={applied.refused} testId="settings-data-import-result-refused" />
        </div>
      ) : null}
      </div>

      <Dialog open={backup.open} onOpenChange={(open): void => { if (!open) closeBackup(); }}>
        <DialogContent testId="settings-backup-dialog" showCloseButton={!backup.busy}>
          <DialogHeader>
            <DialogTitle>Back up workspace</DialogTitle>
            <DialogDescription>Writes a single BLAKE3-verified archive with workspace state only — no credentials or environment values.</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3 px-5 py-4 text-xs">
            <TargetSelector id="settings-backup-workspace" targets={targets} active={activeTarget} disabled={backup.busy} onChange={setSelectedKey} />
            <div className="flex flex-col gap-1">
              <label htmlFor="settings-backup-destination" className="text-xs font-medium text-foreground">Destination file</label>
              <div className="flex items-center gap-2">
                <Input id="settings-backup-destination" value={backup.dest} disabled={backup.busy} testId="settings-backup-destination" placeholder="Default (.prometheon/backups/)" className="font-mono" onChange={(e): void => { const v = e.currentTarget.value; setBackup((b) => ({ ...b, dest: v })); }} />
                {onBrowseDirectory !== undefined ? (
                  <Button variant="secondary" size="sm" disabled={backup.busy} testId="settings-backup-browse" onClick={(): void => { setBackup((b) => ({ ...b, picker: true })); }}><FolderOpen className="size-3.5" aria-hidden="true" /><span>Browse</span></Button>
                ) : null}
              </div>
              <p className="text-muted-foreground">Leave blank to save inside the project&apos;s .prometheon/backups folder.</p>
            </div>
            <FieldErrorText message={backup.error} testId="settings-backup-error" />
          </div>
          <DialogFooter>
            <Button variant="secondary" size="sm" disabled={backup.busy} testId="settings-backup-cancel" onClick={closeBackup}>Cancel</Button>
            <Button variant="primary" size="sm" disabled={backup.busy || activeTarget === null} testId="settings-backup-confirm" onClick={(): void => { void confirmBackup(); }}>Create backup</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={backup.picker} title="Select backup destination folder" initialPath={activeTarget?.workspaceRoot} requireWritable
          onBrowse={onBrowseDirectory} onCheckFolder={onCheckDirectory} onCreateFolder={onCreateDirectory}
          onSelect={(dir): void => { setBackup((b) => ({ ...b, picker: false, dest: joinBackupFile(dir, activeTarget?.label ?? 'workspace') })); }}
          onClose={(): void => { setBackup((b) => ({ ...b, picker: false })); }}
        />
      ) : null}

      <Dialog open={restore.open} onOpenChange={(open): void => { if (!open) closeRestore(); }}>
        <DialogContent testId="settings-restore-dialog" showCloseButton={!restore.busy}>
          <DialogHeader>
            <DialogTitle>Restore workspace backup</DialogTitle>
            <DialogDescription>Previews every replaced record and file before modifying the workspace.</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3 px-5 py-4 text-xs">
            <TargetSelector id="settings-restore-workspace" targets={targets} active={activeTarget} disabled={restore.busy} onChange={(v): void => { setSelectedKey(v); setRestore((r) => ({ ...r, preview: null, error: null, conflict: null })); }} />
            <div className="flex flex-col gap-1">
              <label htmlFor="settings-restore-path" className="text-xs font-medium text-foreground">Backup archive path</label>
              <div className="flex items-center gap-2">
                <Input id="settings-restore-path" value={restore.path} disabled={restore.busy} testId="settings-restore-path" placeholder="/path/to/backup.prometheon-backup" className="font-mono" onChange={(e): void => { const v = e.currentTarget.value; setRestore((r) => ({ ...r, path: v, preview: null, error: null, conflict: null })); }} />
                <Button variant="secondary" size="sm" disabled={restore.busy || !restore.path.trim()} testId="settings-restore-preview-button" onClick={(): void => { void runRestorePreview(); }}>Preview</Button>
              </div>
            </div>
            {restore.preview !== null ? (
              <>
                <div className="flex flex-col gap-2 rounded-md border border-border bg-muted/40 p-3" data-testid="settings-restore-preview-counts">
                  <div className="flex items-center justify-between gap-2 text-muted-foreground tabular-nums">
                    <span>Archive size: <strong className="font-medium text-foreground">{formatBytes(restore.preview.total_bytes)}</strong></span>
                    <span>{String(restore.preview.replacements.files_replaced)} files replaced, {String(restore.preview.replacements.files_added)} added, {String(restore.preview.replacements.files_removed)} removed</span>
                  </div>
                  <dl className="grid grid-cols-2 gap-x-4 gap-y-1 tabular-nums">
                    {COUNT_ROWS.map(([key, label]) => (
                      <div key={key} className="flex items-center justify-between gap-2">
                        <dt className="text-muted-foreground">{label}</dt>
                        <dd className="text-foreground">{String(restore.preview?.replacements.replaced[key] ?? 0)} replaced → {String(restore.preview?.replacements.incoming[key] ?? 0)}</dd>
                      </div>
                    ))}
                  </dl>
                  {restore.preview.needs_schema_upgrade ? <p className="text-muted-foreground">Older backup schema will upgrade automatically on next write.</p> : null}
                </div>
                <Alert variant="default" testId="settings-restore-fallback-note">
                  <AlertTitle>{restore.preview.creates_fallback_snapshot ? 'Fallback snapshot protection enabled' : 'No existing workspace files to snapshot'}</AlertTitle>
                  <AlertDescription>{restore.preview.creates_fallback_snapshot ? 'A safety fallback snapshot of the current workspace is saved automatically before replacing files and restored on failure.' : 'The workspace has no managed files yet; backup files will be unpacked directly.'}</AlertDescription>
                </Alert>
              </>
            ) : null}
            {restore.conflict !== null ? (
              <Alert variant="warning" testId="settings-restore-conflict"><AlertTitle>Restore blocked by active runs</AlertTitle><AlertDescription>{restore.conflict}</AlertDescription></Alert>
            ) : <FieldErrorText message={restore.error} testId="settings-restore-error" />}
          </div>
          <DialogFooter>
            <Button variant="secondary" size="sm" disabled={restore.busy} testId="settings-restore-cancel" onClick={closeRestore}>Cancel</Button>
            <Button variant="danger" size="sm" disabled={restore.busy || restore.preview === null} testId="settings-restore-confirm" onClick={(): void => { void confirmRestore(); }}>Restore backup</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={preview !== null} onOpenChange={(open): void => { if (!open) closePreview(); }}>
        <DialogContent testId="settings-data-preview" showCloseButton={!writing}>
          <DialogHeader>
            <DialogTitle>Import these settings?</DialogTitle>
            <DialogDescription>Nothing is written until you confirm. Projects, agents and flows are not touched.</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3 px-5 py-4 text-sm">
            <p className="text-foreground tabular-nums" data-testid="settings-data-preview-counts">
              {count(preview?.changed.length ?? 0, 'change', 'changes')}, {String(preview?.unchanged.length ?? 0)} unchanged, {String(preview?.refused.length ?? 0)} refused
            </p>
            {(preview?.changed.length ?? 0) > 0 ? (
              <ul className="flex flex-col gap-1 font-mono text-xs text-foreground" data-testid="settings-data-preview-changed">
                {preview?.changed.map((path) => <li key={path}>{path}</li>)}
              </ul>
            ) : null}
            <RefusedList refused={preview?.refused ?? []} testId="settings-data-preview-refused" />
            <FieldErrorText message={error?.at === 'import' ? error.text : null} testId="settings-data-preview-error" />
          </div>
          <DialogFooter>
            <Button variant="secondary" size="sm" disabled={writing} testId="settings-data-preview-cancel" onClick={closePreview}>Cancel</Button>
            <Button
              variant="primary" size="sm" disabled={busy || (preview?.changed.length ?? 0) === 0} testId="settings-data-preview-confirm"
              onClick={(): void => { void confirmImport(); }}
            >
              Import
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <AlertDialog open={resetOpen} onOpenChange={setResetOpen}>
        <AlertDialogContent testId="settings-data-reset-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>Reset all settings?</AlertDialogTitle>
            <AlertDialogDescription>
              Every preference on this screen goes back to its default: personal, defaults, appearance, notifications, runtime and limits.
              Your projects, agents and flows are kept as they are.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus testId="settings-data-reset-cancel" onClick={(): void => { setResetOpen(false); }}>Cancel</Button>
            <Button variant="danger" size="sm" testId="settings-data-reset-confirm" onClick={(): void => { void reset(); }}>Reset settings</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
