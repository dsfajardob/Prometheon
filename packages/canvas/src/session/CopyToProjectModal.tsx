import { useEffect, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type { LinkedFolder, Session, SessionDocumentItem, SessionDocumentKind } from '@prometheon/contracts';
import type { GitDeliveryApiClient } from '@prometheon/domain';
import { Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, FIELD_CLASS, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** Where copied documents go inside the folder unless the user names another subfolder. */
export const DEFAULT_COPY_SUBDIR = 'docs/factory/';

const KIND_LABELS: Readonly<Record<SessionDocumentKind, MessageKey>> = { spec: 'copyDocs.kind.spec', card: 'copyDocs.kind.card', report: 'copyDocs.kind.report' };
const KINDS: readonly SessionDocumentKind[] = ['spec', 'card', 'report'];

export interface CopyToProjectModalProps {
  readonly session: Session;
  /** The project's writable linked folders. */
  readonly folders: readonly LinkedFolder[];
  readonly client: GitDeliveryApiClient | undefined;
  readonly onClose: () => void;
  /** The copy is done; `text` says what was written where. */
  readonly onCopied: (text: string) => void;
}

/**
 * Copies the session's documents, cards and reports the user ticks into a linked folder, all or
 * nothing. Files that already exist are listed by the daemon and replaced only once the user
 * confirms exactly that list. Mounted while open, so each opening starts fresh.
 */
export function CopyToProjectModal(props: CopyToProjectModalProps): ReactElement {
  const { session, folders, client, onClose, onCopied } = props;
  useI18n();
  const [docs, setDocs] = useState<readonly SessionDocumentItem[] | null>(null);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [folderId, setFolderId] = useState<string>(() => {
    const bound = new Set((session.folder_bindings ?? []).map((b) => b.folder_id));
    return (folders.find((f) => bound.has(f.id)) ?? folders[0])?.id ?? '';
  });
  const [subdir, setSubdir] = useState<string>(DEFAULT_COPY_SUBDIR);
  // The existing files the daemon listed for exactly this choice; set, the next copy replaces them.
  const [existing, setExisting] = useState<readonly string[] | null>(null);
  const [busy, setBusy] = useState<boolean>(false);
  // An empty subfolder is refused rather than read as the daemon's default; '.' is the folder root.
  const target = subdir.trim();
  const [error, setError] = useState<string | null>(() => (client?.listSessionDocuments === undefined ? tr('copyDocs.noDaemon') : null));

  useEffect(() => {
    const list = client?.listSessionDocuments;
    if (list === undefined) return undefined;
    let cancelled = false;
    list(session.id).then((items) => {
      if (cancelled) return;
      setDocs(items);
      setSelected(new Set(items.map((d) => d.relative_path)));
    }, (err: unknown) => { if (!cancelled) setError(err instanceof Error ? err.message : tr('copyDocs.unread')); });
    return () => { cancelled = true; };
  }, [client, session.id]);

  const changed = (apply: () => void): void => { apply(); setExisting(null); setError(null); };
  const toggle = (path: string): void => changed(() => {
    setSelected((prev) => { const next = new Set(prev); if (next.has(path)) next.delete(path); else next.add(path); return next; });
  });

  const submit = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    const copy = client?.copySessionDocuments;
    if (busy || copy === undefined || folderId.length === 0 || selected.size === 0 || target.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const resp = await copy(session.id, {
        folder_id: folderId,
        relative_paths: [...selected],
        target_subdir: target,
        ...(existing !== null ? { confirm_overwrite: [...existing] } : {}),
      });
      // A conflict answer carries `existing_paths`, even empty: then the confirmed files are gone.
      if (resp.existing_paths != null) {
        setExisting(resp.existing_paths.length > 0 ? resp.existing_paths : null);
        if (resp.existing_paths.length === 0) setError(tr('copyDocs.folderChanged'));
        return;
      }
      const label = folders.find((f) => f.id === resp.folder_id)?.label ?? resp.folder_id;
      const n = resp.written_paths.length;
      onCopied(tr(n === 1 ? 'copyDocs.copied.one' : 'copyDocs.copied.other', { n, label }));
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : tr('copyDocs.failed'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogContent testId="copy-to-project-dialog">
        <DialogHeader>
          <DialogTitle>{tr('copyDocs.title')}</DialogTitle>
          <DialogDescription>{tr('copyDocs.body')}</DialogDescription>
        </DialogHeader>
        <form onSubmit={(e) => { void submit(e); }} className="space-y-4 px-5 py-4">
          {folders.length === 0 ? (
            <p data-testid="copy-to-project-no-folders" className="text-xs text-muted-foreground">{tr('copyDocs.noFolders')}</p>
          ) : (
            <div className="grid grid-cols-2 gap-3">
              <label className="flex flex-col gap-1">
                <span className="text-xs font-medium text-muted-foreground">{tr('dashboard.folder')}</span>
                <select {...part('field')} data-testid="copy-to-project-folder-select" disabled={busy} value={folderId} onChange={(e) => { const v = e.target.value; changed(() => setFolderId(v)); }} className={FIELD_CLASS}>
                  {folders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
                </select>
              </label>
              <label className="flex flex-col gap-1">
                <span className="text-xs font-medium text-muted-foreground">{tr('copyDocs.subfolder')}</span>
                <input {...part('field')} type="text" data-testid="copy-to-project-subdir-input" disabled={busy} value={subdir} onChange={(e) => { const v = e.target.value; changed(() => setSubdir(v)); }} className={FIELD_CLASS} />
                {target.length === 0 ? <span data-testid="copy-to-project-subdir-hint" className="text-2xs text-muted-foreground">{tr('copyDocs.subfolderHint')}</span> : null}
              </label>
            </div>
          )}
          {docs === null ? (
            error === null ? <p className="text-xs text-muted-foreground">{tr('copyDocs.reading')}</p> : null
          ) : docs.length === 0 ? (
            <p data-testid="copy-to-project-empty" className="text-xs text-muted-foreground">{tr('copyDocs.empty')}</p>
          ) : (
            <div data-testid="copy-to-project-checklist" className="max-h-64 space-y-3 overflow-y-auto">
              {KINDS.map((kind) => {
                const items = docs.filter((d) => d.kind === kind);
                if (items.length === 0) return null;
                return (
                  <fieldset key={kind} className="space-y-1">
                    <legend className="text-xs font-medium text-muted-foreground">{tr(KIND_LABELS[kind])}</legend>
                    {items.map((d) => (
                      <label key={d.relative_path} className="flex items-center gap-2 text-sm text-foreground">
                        <input {...part('checkbox', { state: { checked: selected.has(d.relative_path), disabled: busy } })} type="checkbox" disabled={busy} data-testid={`copy-to-project-item-${d.relative_path}`} checked={selected.has(d.relative_path)} onChange={() => toggle(d.relative_path)} className="size-4 accent-primary" />
                        <span className="min-w-0 truncate">{d.title}</span>
                      </label>
                    ))}
                  </fieldset>
                );
              })}
            </div>
          )}
          {existing !== null ? (
            <div data-testid="copy-to-project-overwrite" className="space-y-1 rounded-md bg-status-warning/14 px-3 py-2 text-xs text-foreground">
              <p>{tr(existing.length === 1 ? 'copyDocs.exists.one' : 'copyDocs.exists.other', { n: existing.length })}</p>
              <ul className="font-mono text-2xs text-muted-foreground">{existing.map((p) => <li key={p} className="truncate">{p}</li>)}</ul>
            </div>
          ) : null}
          {error !== null ? <p data-testid="copy-to-project-error" className="text-xs text-status-error">{error}</p> : null}
          <DialogFooter className="border-t-0 px-0 pb-0">
            <Button type="button" variant="ghost" size="sm" testId="copy-to-project-cancel" disabled={busy} onClick={onClose}>{tr('ui.common.cancel')}</Button>
            <Button type="submit" variant="primary" size="sm" testId="copy-to-project-confirm" disabled={busy || folderId.length === 0 || selected.size === 0 || target.length === 0}>
              {busy ? tr('copyDocs.copying') : existing !== null ? tr('copyDocs.replace') : tr(selected.size === 1 ? 'copyDocs.copy.one' : 'copyDocs.copy.other', { n: selected.size })}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
