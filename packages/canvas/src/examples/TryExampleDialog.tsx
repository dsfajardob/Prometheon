import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BrowseDirectoryResponse, CheckDirectoryResponse, CopyExampleResponse, ExampleSummary,
  HarnessOverview,
} from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import type { ExamplesApiClient } from '@prometheon/domain';
import {
  Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, FolderPickerModal, Input,
  getLocale, part, translate, useI18n,
} from '@prometheon/ui';
import type { CreateFolderOptions, MessageKey, MessageParams } from '@prometheon/ui';
import { isNativeFolderPickerAvailable, pickNativeFolder, resolveDefaultWorkspaceInitialPath } from '../projects/nativeFolderPicker';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** How long the folder name rests before the daemon is asked again what the copy would write. */
const PREVIEW_PAUSE_MS = 150;

export interface TryExampleDialogProps {
  readonly client: ExamplesApiClient;
  /** What `GET /api/harnesses` found; empty while it is not known, and then no row is dimmed for a CLI. */
  readonly harnesses: readonly HarnessOverview[];
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string, options?: CreateFolderOptions) => Promise<BrowseDirectoryResponse>)
    | undefined;
  /** The copy is made: the folder, its commits and its project. */
  readonly onCreated: (result: CopyExampleResponse) => void;
  readonly onClose: () => void;
}

/** "Claude Code and Antigravity", in the reader's language. */
function joinNames(names: readonly string[]): string {
  return new Intl.ListFormat(getLocale(), { type: 'conjunction' }).format(names);
}

function cliName(harnesses: readonly HarnessOverview[], id: string): string {
  return harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id;
}

/** Why the example cannot be chosen right now, in one sentence; null when it can. */
function blockedReason(example: ExampleSummary, harnesses: readonly HarnessOverview[]): string | null {
  if (harnesses.length > 0) {
    const missing = example.needs_clis.find((id) => harnesses.find((h) => h.descriptor.harness_id === id)?.detection.installed !== true);
    if (missing !== undefined) return tr('examples.cliMissing', { name: cliName(harnesses, missing) });
  }
  const app = example.missing_apps[0];
  if (app === undefined) return null;
  return app.env == null
    ? tr('examples.appMissing', { name: app.name })
    : tr('examples.appMissingHow', { name: app.name, variable: app.env });
}

/** "Claude Code · about 3 min · needs the internet · needs Blender". */
function quietLine(example: ExampleSummary, harnesses: readonly HarnessOverview[]): string {
  return [
    joinNames(example.needs_clis.map((id) => cliName(harnesses, id))),
    tr('examples.about', { n: example.usual_minutes }),
    ...(example.needs_internet ? [tr('examples.needsInternet')] : []),
    ...example.needs_apps.map((name) => tr('examples.needsApp', { name })),
  ].join(' · ');
}

function errorSentence(err: unknown): string {
  if (err instanceof Spec002ApiError) return err.fields[0]?.message ?? err.message;
  return err instanceof Error ? err.message : tr('examples.failed');
}

type Listing =
  | { readonly kind: 'loading' }
  | { readonly kind: 'ready'; readonly examples: readonly ExampleSummary[] }
  | { readonly kind: 'failed'; readonly message: string };

type Preview =
  | { readonly kind: 'none' }
  | { readonly kind: 'looking' }
  | { readonly kind: 'ready'; readonly preview: CopyExampleResponse }
  | { readonly kind: 'refused'; readonly message: string };

function ExampleRow(props: {
  readonly example: ExampleSummary;
  readonly harnesses: readonly HarnessOverview[];
  readonly onPick: (example: ExampleSummary) => void;
}): ReactElement {
  const { example, harnesses, onPick } = props;
  const reason = blockedReason(example, harnesses);
  const blocked = reason !== null;
  // A blocked row stays reachable and is read out with its reason; a click on it does nothing.
  const dim = blocked ? ' opacity-55' : '';
  return (
    <li>
      <button
        {...part('row', { state: { disabled: blocked } })}
        type="button"
        aria-disabled={blocked ? true : undefined}
        data-testid={`try-example-${example.id}`}
        onClick={(): void => { if (!blocked) onPick(example); }}
        className={`flex w-full flex-col gap-0.5 rounded-md px-3 py-2 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${blocked ? 'cursor-not-allowed' : 'cursor-pointer hover:bg-accent/60'}`}
      >
        <span className={`text-sm font-medium text-foreground${dim}`}>{example.name}</span>
        <span className={`text-xs text-muted-foreground${dim}`}>{example.pitch}</span>
        <span data-testid={`try-example-${example.id}-line`} className="text-2xs text-muted-foreground">
          {reason ?? quietLine(example, harnesses)}
        </span>
      </button>
    </li>
  );
}

/** The examples the app carries: pick one, say where it goes, read what is written, then create it. */
export function TryExampleDialog(props: TryExampleDialogProps): ReactElement {
  const { client, harnesses, onBrowseDirectory, onCheckDirectory, onCreateDirectory, onCreated, onClose } = props;
  useI18n();
  const [listing, setListing] = useState<Listing>({ kind: 'loading' });
  const [chosen, setChosen] = useState<ExampleSummary | null>(null);
  const [parent, setParent] = useState<string | null>(() => resolveDefaultWorkspaceInitialPath() ?? null);
  const [folderName, setFolderName] = useState<string>('');
  const [answered, setAnswered] = useState<{ readonly key: string; readonly preview: Preview } | null>(null);
  const [pickerOpen, setPickerOpen] = useState<boolean>(false);
  const [creating, setCreating] = useState<boolean>(false);
  const [createError, setCreateError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    client.list().then(
      (res) => { if (live) setListing({ kind: 'ready', examples: res.examples }); },
      (err: unknown) => { if (live) setListing({ kind: 'failed', message: errorSentence(err) }); },
    );
    return (): void => { live = false; };
  }, [client]);

  // What the copy would write, asked again when the place changes; the daemon writes nothing for it.
  const name = folderName.trim();
  const previewKey = chosen === null || parent === null ? null : JSON.stringify([chosen.id, parent, name]);
  useEffect(() => {
    if (chosen === null || parent === null || previewKey === null) return undefined;
    let live = true;
    const timer = setTimeout(() => {
      client.copy(chosen.id, { parent_path: parent, ...(name.length > 0 ? { folder_name: name } : {}), confirm: false }).then(
        (p) => { if (live) setAnswered({ key: previewKey, preview: { kind: 'ready', preview: p } }); },
        (err: unknown) => { if (live) setAnswered({ key: previewKey, preview: { kind: 'refused', message: errorSentence(err) } }); },
      );
    }, PREVIEW_PAUSE_MS);
    return (): void => { live = false; clearTimeout(timer); };
  }, [client, chosen, parent, name, previewKey]);
  const preview: Preview = previewKey === null ? { kind: 'none' } : answered?.key === previewKey ? answered.preview : { kind: 'looking' };

  function pick(example: ExampleSummary): void {
    setChosen(example);
    setFolderName(example.id);
    setCreateError(null);
  }

  async function chooseParent(): Promise<void> {
    if (isNativeFolderPickerAvailable()) {
      const result = await pickNativeFolder({ initialPath: parent ?? undefined, title: tr('examples.pickParent') });
      if (result.kind === 'picked') { setParent(result.path); setCreateError(null); return; }
      if (result.kind !== 'fallback') return;
    }
    setPickerOpen(true);
  }

  async function create(): Promise<void> {
    if (chosen === null || parent === null || creating) return;
    setCreating(true);
    setCreateError(null);
    try {
      onCreated(await client.copy(chosen.id, { parent_path: parent, ...(name.length > 0 ? { folder_name: name } : {}), confirm: true }));
    } catch (err: unknown) {
      setCreateError(errorSentence(err));
      setCreating(false);
    }
  }

  const ready = preview.kind === 'ready' ? preview.preview : null;
  const commits = ready === null ? '' : ready.commit_count === 1 ? tr('examples.commits.one') : tr('examples.commits.count', { n: ready.commit_count });
  const files = ready === null ? '' : ready.files.length === 1 ? tr('examples.files.one') : tr('examples.files.count', { n: ready.files.length });
  const problem = createError ?? (preview.kind === 'refused' ? preview.message : null);

  return (
    <>
      {pickerOpen ? null : (
        <Dialog open onOpenChange={(open): void => { if (!open && !creating) onClose(); }}>
          <DialogContent testId="try-example-dialog" className="max-w-lg">
            <DialogHeader>
              <DialogTitle>{chosen?.name ?? tr('examples.title')}</DialogTitle>
              <DialogDescription>{chosen?.pitch ?? tr('examples.intro')}</DialogDescription>
            </DialogHeader>
            {chosen === null ? (
              <div className="max-h-[60vh] overflow-y-auto px-2 py-2">
                {listing.kind === 'loading' ? <p className="px-3 py-2 text-xs text-muted-foreground">{tr('examples.loading')}</p> : null}
                {listing.kind === 'failed' ? (
                  <p data-testid="try-example-load-error" className="px-3 py-2 text-xs text-status-error">{tr('examples.loadFailed', { message: listing.message })}</p>
                ) : null}
                {listing.kind === 'ready' && listing.examples.length === 0 ? <p className="px-3 py-2 text-xs text-muted-foreground">{tr('examples.empty')}</p> : null}
                {listing.kind === 'ready' && listing.examples.length > 0 ? (
                  <ul data-testid="try-example-list" className="space-y-0.5">
                    {listing.examples.map((example) => <ExampleRow key={example.id} example={example} harnesses={harnesses} onPick={pick} />)}
                  </ul>
                ) : null}
              </div>
            ) : (
              <div className="space-y-3 px-5 py-4 text-xs text-foreground">
                <div className="space-y-1.5">
                  <p className="font-medium">{tr('examples.putIn')}</p>
                  <div className="flex items-center gap-2">
                    <span data-testid="try-example-parent" className="min-w-0 flex-1 truncate font-mono text-2xs text-muted-foreground">
                      {parent ?? tr('examples.noFolder')}
                    </span>
                    <Button type="button" variant="secondary" size="sm" disabled={creating} testId="try-example-choose" onClick={(): void => { void chooseParent(); }}>
                      {parent === null ? tr('examples.choose') : tr('examples.change')}
                    </Button>
                  </div>
                </div>
                <label className="block space-y-1.5">
                  <span className="font-medium">{tr('examples.folderName')}</span>
                  <Input
                    key={parent ?? ''}
                    value={folderName}
                    autoFocus={true}
                    disabled={creating}
                    spellCheck={false}
                    autoComplete="off"
                    testId="try-example-folder-name"
                    onChange={(event): void => { setFolderName(event.target.value); setCreateError(null); }}
                  />
                </label>
                {preview.kind === 'looking' ? <p className="text-muted-foreground">{tr('examples.looking')}</p> : null}
                {ready !== null && createError === null ? (
                  <p data-testid="try-example-preview" className="tabular-nums">
                    {tr('examples.preview', { path: ready.root_path, files, commits })}
                  </p>
                ) : null}
                {problem !== null ? <p data-testid="try-example-problem" role="alert" className="text-status-error">{problem}</p> : null}
              </div>
            )}
            <DialogFooter>
              {chosen === null ? (
                <Button type="button" variant="secondary" size="sm" testId="try-example-cancel" onClick={onClose}>{tr('ui.common.cancel')}</Button>
              ) : (
                <>
                  <Button type="button" variant="secondary" size="sm" disabled={creating} testId="try-example-back" onClick={(): void => { setChosen(null); setCreateError(null); }}>
                    {tr('examples.back')}
                  </Button>
                  <Button type="button" variant="primary" size="sm" disabled={creating || ready === null || createError !== null} testId="try-example-create" onClick={(): void => { void create(); }}>
                    {creating ? tr('examples.creating') : tr('examples.create')}
                  </Button>
                </>
              )}
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
      <FolderPickerModal
        isOpen={pickerOpen}
        title={tr('examples.pickParent')}
        initialPath={parent ?? undefined}
        requireWritable={true}
        onBrowse={onBrowseDirectory ?? ((): Promise<BrowseDirectoryResponse> => Promise.reject(new Error(tr('home.newProject.noDaemon'))))}
        onCheckFolder={onCheckDirectory}
        onCreateFolder={onCreateDirectory}
        onSelect={(path): void => { setParent(path); setCreateError(null); setPickerOpen(false); }}
        onClose={(): void => { setPickerOpen(false); }}
      />
    </>
  );
}
