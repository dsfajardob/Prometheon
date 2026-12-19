import { useContext, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { FieldValidationError, SettingsImportPreview, SettingsSectionProps, SettingsStorageInfo } from '@prometheon/contracts';
import { findSecretPatternMatches, useAppSettingsStore, useNavigationStore } from '@prometheon/domain';
import {
  ActionMenu, AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DropdownMenuItem, FieldErrorText, SettingRow,
} from '@prometheon/ui';
import { SettingsClientsContext } from './SettingsPage';

/** The daemon's reason codes in words; any other reason shows the daemon's own sentence. */
const REASONS: Readonly<Record<string, string>> = {
  unknown_setting: 'This version has no such setting.',
  out_of_range: 'The value is outside the allowed range.',
  invalid_field: 'The value is not valid for this setting.',
};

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

/** Data and storage: where settings live, export and import of the settings file, and reset. */
export default function DataStorageSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient } = useContext(SettingsClientsContext);
  const fileInput = useRef<HTMLInputElement>(null);
  const [storage, setStorage] = useState<SettingsStorageInfo | null>(null);
  /** The file's text, read once: the secret scan, the dry run and the write all use this same text. */
  const [pending, setPending] = useState<{ readonly text: string; readonly preview: SettingsImportPreview } | null>(null);
  const [applied, setApplied] = useState<SettingsImportPreview | null>(null);
  /** The last failure, shown under the row that failed. */
  const [error, setError] = useState<{ readonly at: 'export' | 'import'; readonly text: string } | null>(null);
  const [resetOpen, setResetOpen] = useState<boolean>(false);
  const [busy, setBusy] = useState<boolean>(false);

  useEffect((): (() => void) => {
    let live = true;
    void workerClient?.getSettingsStorage().then((info): void => { if (live) setStorage(info); }).catch((): void => undefined);
    return (): void => { live = false; };
  }, [workerClient]);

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

  const preview = pending?.preview ?? null;
  const disabled = workerClient == null || busy;
  /** The import write is in flight: the dialog stays open until it settles. */
  const writing = busy && preview !== null;
  const closePreview = (): void => {
    if (writing) return;
    setPending(null);
    setError(null);
  };

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-data">
      <div className="flex justify-end">
        <ActionMenu ariaLabel="More actions for data and storage" testId="settings-data-actions">
          <DropdownMenuItem destructive disabled={disabled} testId="settings-data-reset" onSelect={(): void => { setResetOpen(true); }}>
            Reset all settings
          </DropdownMenuItem>
        </ActionMenu>
      </div>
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
