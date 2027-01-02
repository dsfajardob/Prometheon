import { useEffect, useRef, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import type { ContextFileRecord, Project } from '@prometheon/contracts';
import { CONTEXT_FILE_ACCEPT, CONTEXT_FILE_MAX_BYTES, useProjectStore } from '@prometheon/domain';
import type { ContextFilesApiClient, Spec002ApiClient } from '@prometheon/domain';
import {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  DropdownMenuItem,
  ErrorBanner,
  Icon,
  Panel,
  TermHint,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface ContextFilesSectionProps {
  readonly project: Project;
  readonly client: ContextFilesApiClient;
  /** Saves the project's specs-as-context setting; without one the switch only shows it. */
  readonly spec002Client: Spec002ApiClient | null;
}

const TYPE_LABEL: Readonly<Record<ContextFileRecord['file_type'], string>> = {
  markdown: 'Markdown', text: 'Text', pdf: 'PDF', code: 'Code', csv: 'CSV', json: 'JSON',
};

/** Bytes as a short size: `812 B`, `14 KB`, `3.2 MB`. */
export function formatContextBytes(bytes: number): string {
  if (bytes < 1024) return `${String(bytes)} B`;
  if (bytes < 1024 * 1024) return `${String(Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** The pinned text a worker's prompt carries: CLIs take the prompt as one argument, and Windows
 * holds a command line to 32 K characters (the daemon's `PINNED_PROMPT_MAX_BYTES`). */
const PROMPT_PINNED_KB = '96 KB (24 KB on Windows)';

/** Context files in the Instruction tab: attach, pin (up to 200 KB of text kept, the first
 * {@link PROMPT_PINNED_KB} of it in each worker's prompt), remove. */
export function ContextFilesSection({ project, client: files, spec002Client: projects }: ContextFilesSectionProps): ReactElement {
  useI18n();
  const listing = useProjectStore((s) => s.contextFiles);
  const error = useProjectStore((s) => s.contextFilesError);
  const busy = useProjectStore((s) => s.contextFilesBusy);
  const store = useProjectStore.getState;
  const picker = useRef<HTMLInputElement | null>(null);
  const [localErrors, setLocalErrors] = useState<readonly string[]>([]);
  const [attaching, setAttaching] = useState<{ readonly at: number; readonly of: number } | null>(null);
  const [removing, setRemoving] = useState<ContextFileRecord | null>(null);

  useEffect(() => {
    void useProjectStore.getState().loadContextFiles(files, project.id);
  }, [files, project.id]);

  const onPick = async (event: ChangeEvent<HTMLInputElement>): Promise<void> => {
    const picked = Array.from(event.currentTarget.files ?? []);
    event.currentTarget.value = '';
    store().clearContextFilesError();
    const failed: string[] = [];
    for (const [index, file] of picked.entries()) {
      if (file.size > CONTEXT_FILE_MAX_BYTES) {
        failed.push(`${file.name} is larger than 20 MB.`);
        continue;
      }
      setAttaching({ at: index + 1, of: picked.length });
      const saved = await store().uploadContextFile(files, project.id, file, file.name);
      if (saved === null) failed.push(`${file.name}: ${store().contextFilesError ?? tr('contextFiles.notAttached')}`);
      store().clearContextFilesError();
    }
    setAttaching(null);
    setLocalErrors(failed);
  };

  const current = listing !== null && listing.projectId === project.id ? listing.response : null;
  const pinnedKb = current === null ? 0 : Math.ceil(current.pinned_text_bytes / 1024);
  const capKb = current === null ? 200 : Math.round(current.pinned_text_cap_bytes / 1024);
  const shownErrors = error === null ? localErrors : [...localErrors, error];

  return (
    <Panel title={tr('contextFiles.title')} testId="context-files-section">
      <div className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-xs text-muted-foreground">
            {tr('contextFiles.intro', { size: PROMPT_PINNED_KB })}
          </p>
          <div className="flex items-center gap-3">
            <span data-testid="context-files-pinned-size" className="text-xs tabular-nums text-muted-foreground">
              {tr('contextFiles.pinnedSize', { used: pinnedKb, cap: capKb })}
            </span>
            <input
              {...part('field')}
              ref={picker} type="file" multiple accept={CONTEXT_FILE_ACCEPT} className="hidden"
              data-testid="context-files-input" onChange={(e): void => { void onPick(e); }}
            />
            <Button type="button" variant="secondary" size="sm" disabled={busy || attaching !== null} testId="context-files-attach" onClick={(): void => { picker.current?.click(); }}>
              <Icon name="paperclip" className="h-3.5 w-3.5" aria-hidden="true" />
              <span aria-live="polite">
                {attaching === null ? tr('contextFiles.attach') : attaching.of === 1 ? tr('contextFiles.attaching') : tr('contextFiles.attachingOf', { at: attaching.at, of: attaching.of })}
              </span>
            </Button>
          </div>
        </div>

        <ErrorBanner
          title={tr('contextFiles.title')}
          messages={shownErrors}
          onDismiss={(): void => { setLocalErrors([]); store().clearContextFilesError(); }}
          testId="context-files-error"
        />

        {current !== null && current.files.length > 0 ? (
          <table data-testid="context-files-table" className="w-full text-left text-xs">
            <thead className="text-muted-foreground">
              <tr className="border-b border-border">
                <th className="py-1.5 font-medium">{tr('contextFiles.name')}</th>
                <th className="py-1.5 font-medium">{tr('contextFiles.type')}</th>
                <th className="py-1.5 text-right font-medium">{tr('planCard.size')}</th>
                <th className="py-1.5 font-medium">{tr('contextFiles.text')}</th>
                <th className="py-1.5 font-medium"><TermHint term="pin">{tr('contextFiles.pinned')}</TermHint></th>
                <th className="py-1.5"><span className="sr-only">{tr('contextFiles.actions')}</span></th>
              </tr>
            </thead>
            <tbody>
              {current.files.map((f) => (
                <tr key={f.id} data-testid={`context-file-${f.id}`} className="border-b border-border last:border-b-0">
                  <td className="max-w-64 truncate py-1.5 font-mono text-foreground" title={f.filename}>{f.filename}</td>
                  <td className="py-1.5 text-muted-foreground">{TYPE_LABEL[f.file_type]}</td>
                  <td className="py-1.5 text-right tabular-nums text-muted-foreground">{formatContextBytes(f.size_bytes)}</td>
                  <td className="py-1.5">
                    {f.extraction_error != null ? (
                      <Badge tone="warning" testId={`context-file-${f.id}-status`}>{f.extraction_error}</Badge>
                    ) : (
                      <span data-testid={`context-file-${f.id}-status`} className="tabular-nums text-muted-foreground">{tr('contextFiles.read', { size: formatContextBytes(f.text_bytes) })}</span>
                    )}
                  </td>
                  <td className="py-1.5">
                    <label className="inline-flex cursor-pointer items-center gap-1.5 text-muted-foreground">
                      <input
                        {...part('switch')}
                        type="checkbox" role="switch" aria-checked={f.pinned} checked={f.pinned} disabled={busy || f.text_bytes === 0}
                        aria-label={tr('contextFiles.pin', { name: f.filename })} data-testid={`context-file-${f.id}-pin`} className="size-4 shrink-0 cursor-pointer accent-primary"
                        onChange={(e): void => { void store().updateContextFile(files, project.id, f.id, { pinned: e.currentTarget.checked }); }}
                      />
                      {f.pinned ? <Icon name="pin" className="h-3 w-3 text-foreground" aria-hidden="true" /> : null}
                    </label>
                  </td>
                  <td className="py-1.5 text-right">
                    <ActionMenu ariaLabel={tr('contextFiles.more', { name: f.filename })} testId={`context-file-${f.id}-menu`} align="end">
                      <DropdownMenuItem destructive testId={`context-file-${f.id}-remove`} onSelect={(): void => { setRemoving(f); }}>
                        {tr('project.remove')}
                      </DropdownMenuItem>
                    </ActionMenu>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <p data-testid="context-files-empty" className="text-xs text-muted-foreground">
            {current === null ? tr('contextFiles.loading') : tr('contextFiles.none')}
          </p>
        )}

        <label className="flex items-center justify-between gap-3 border-t border-border pt-3 text-xs">
          <span className="space-y-0.5">
            <span className="block font-medium text-foreground">{tr('contextFiles.specs')}</span>
            <span className="block text-muted-foreground">{tr('contextFiles.specsHint')}</span>
          </span>
          <input
            {...part('switch')}
            type="checkbox" role="switch" data-testid="context-files-specs-switch" className="size-4 shrink-0 cursor-pointer accent-primary"
            checked={current?.include_specs_as_context ?? project.settings?.include_specs_as_context ?? true}
            aria-checked={current?.include_specs_as_context ?? project.settings?.include_specs_as_context ?? true}
            disabled={busy || projects === null}
            onChange={(e): void => { if (projects !== null) void store().setIncludeSpecsAsContext(projects, files, project, e.currentTarget.checked); }}
          />
        </label>
      </div>
      <AlertDialog open={removing !== null} onOpenChange={(open): void => { if (!open) setRemoving(null); }}>
        <AlertDialogContent testId="context-file-remove-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{tr('contextFiles.removeTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{tr('contextFiles.removeBody', { name: removing?.filename ?? '' })}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="ghost" size="sm" onClick={(): void => { setRemoving(null); }}>{tr('ui.common.cancel')}</Button>
            <Button
              variant="destructive" size="sm" testId="context-file-remove-confirm"
              onClick={(): void => { const f = removing; setRemoving(null); if (f !== null) void store().removeContextFile(files, project.id, f.id); }}
            >
              {tr('project.remove')}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Panel>
  );
}
