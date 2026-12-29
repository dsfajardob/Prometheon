import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { GitInitPreview, LinkedFolder } from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import {
  Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, ErrorBanner, getLocale, part, translate, useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** How many of the preview's files the modal lists before "and N more". */
const SHOWN_FILES = 6;

const IDENTITY_COMMANDS = 'git config --global user.name "Your Name"\ngit config --global user.email "you@example.com"';

export interface GitInitConfirmModalProps {
  readonly folder: LinkedFolder;
  /** Asks the daemon what Git init would commit; writes nothing. */
  readonly onPreview: (folderId: string) => Promise<GitInitPreview>;
  /** Runs Git init with the `.gitignore` lines the person kept checked. */
  readonly onConfirm: (folderId: string, gitignore: readonly string[]) => Promise<LinkedFolder>;
  readonly onInitialized: (folder: LinkedFolder) => void;
  readonly onClose: () => void;
}

interface InitError {
  readonly message: string;
  /** The daemon answered `missing_git_identity`: show the `git config` commands. */
  readonly missingIdentity: boolean;
}

function toInitError(err: unknown): InitError {
  return {
    message: err instanceof Error ? err.message : tr('gitInit.failed'),
    missingIdentity: err instanceof Spec002ApiError && err.fields.some((f) => f.code === 'missing_git_identity'),
  };
}

/** Shows what Git init would commit and the proposed `.gitignore` before anything is written. */
export function GitInitConfirmModal(props: GitInitConfirmModalProps): ReactElement {
  const { folder, onPreview, onConfirm, onInitialized, onClose } = props;
  useI18n();
  const [preview, setPreview] = useState<GitInitPreview | null>(null);
  const [unchecked, setUnchecked] = useState<ReadonlySet<string>>(() => new Set());
  const [error, setError] = useState<InitError | null>(null);
  const [saving, setSaving] = useState<boolean>(false);

  useEffect(() => {
    let live = true;
    onPreview(folder.id).then(
      (p) => { if (live) setPreview(p); },
      (err: unknown) => { if (live) setError(toInitError(err)); },
    );
    return (): void => { live = false; };
  }, [folder.id, onPreview]);

  const proposal = preview?.proposed_gitignore ?? [];

  function toggleLine(line: string): void {
    setUnchecked((prev) => {
      const next = new Set(prev);
      if (next.has(line)) next.delete(line); else next.add(line);
      return next;
    });
  }

  async function confirm(): Promise<void> {
    setSaving(true);
    setError(null);
    try {
      onInitialized(await onConfirm(folder.id, proposal.filter((line) => !unchecked.has(line))));
    } catch (err: unknown) {
      setError(toInitError(err));
    } finally {
      setSaving(false);
    }
  }

  const moreFiles = preview === null ? 0 : preview.file_count - Math.min(preview.sample_files.length, SHOWN_FILES);

  return (
    <Dialog open onOpenChange={(open): void => { if (!open && !saving) onClose(); }}>
      <DialogContent testId="git-init-modal" className="max-w-lg">
        <DialogHeader>
          <DialogTitle>{tr('gitInit.title', { folder: folder.label })}</DialogTitle>
          <DialogDescription>{tr('gitInit.nothingYet')}</DialogDescription>
        </DialogHeader>
        <div className="space-y-4 px-5 py-4 text-xs text-foreground">
          {preview === null && error === null ? <p className="text-muted-foreground">{tr('gitInit.looking')}</p> : null}
          {preview !== null ? (
            <div data-testid="git-init-modal-files" className="space-y-2">
              <p className="tabular-nums">
                {tr('gitInit.firstCommit', { files: preview.file_count, branch: preview.proposed_branch, ignored: preview.ignored_count })}
              </p>
              {preview.sample_files.length > 0 ? (
                <ul className="space-y-0.5 font-mono text-2xs text-muted-foreground">
                  {preview.sample_files.slice(0, SHOWN_FILES).map((f) => <li key={f}>{f}</li>)}
                  {moreFiles > 0 ? <li className="font-sans tabular-nums">{tr('gitInit.more', { n: moreFiles })}</li> : null}
                </ul>
              ) : null}
            </div>
          ) : null}
          {proposal.length > 0 ? (
            <fieldset data-testid="git-init-modal-gitignore" className="space-y-1.5">
              <legend className="mb-1.5 font-medium">{tr('gitInit.gitignore')}</legend>
              {proposal.map((line) => (
                <label key={line} className="flex cursor-pointer items-center gap-2">
                  <input
                    {...part('checkbox')}
                    type="checkbox"
                    checked={!unchecked.has(line)}
                    disabled={saving}
                    data-testid={`git-init-gitignore-${line}`}
                    onChange={(): void => toggleLine(line)}
                    className="size-3.5 accent-primary"
                  />
                  <code className="font-mono text-2xs">{line}</code>
                </label>
              ))}
            </fieldset>
          ) : null}
          {error !== null ? <ErrorBanner title={tr('gitInit.notSetUp')} messages={[error.message]} testId="git-init-modal-error" /> : null}
          {error?.missingIdentity === true ? (
            <div className="space-y-1">
              <p className="text-muted-foreground">{tr('gitInit.identity')}</p>
              <pre {...part('code')} data-testid="git-init-identity-commands" className="select-all rounded-md bg-muted p-2 font-mono text-2xs">{IDENTITY_COMMANDS}</pre>
            </div>
          ) : null}
        </div>
        <DialogFooter>
          <Button type="button" variant="secondary" size="sm" disabled={saving} testId="git-init-modal-cancel" onClick={onClose}>{tr('ui.common.cancel')}</Button>
          <Button type="button" variant="primary" size="sm" disabled={saving || preview === null} testId="git-init-modal-confirm" onClick={(): void => { void confirm(); }}>
            {saving ? tr('gitInit.creating') : tr('gitInit.create')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
