import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { ChosenBranch, DeleteImpactCounts, RetentionItemKind, UndeliveredBranch } from '@prometheon/contracts';
import type { DeletePreview, RetentionApiClient } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Button,
} from '@prometheon/ui';

export interface DeleteTarget {
  readonly kind: RetentionItemKind;
  readonly id: string;
  readonly name: string;
  /** Deleted for good, with no Recently Deleted (a project agent, a flow never saved). */
  readonly permanent?: boolean | undefined;
  /** A project's folder, where its sessions and files stay. */
  readonly folder?: string | undefined;
  /** The open flow has edits not saved yet: the delete loses them. */
  readonly unsavedEdits?: boolean | undefined;
  /** A session that has not ended: the delete stops it. */
  readonly stops?: boolean | undefined;
}

export interface DeleteImpactDialogProps {
  readonly target: DeleteTarget | null;
  /** Reads the preview; without one only the delete itself is described. */
  readonly client: RetentionApiClient | null;
  readonly onCancel: () => void;
  /** Deletes the target; `branches` are the undelivered branches the person ticked, each in its own folder only. */
  readonly onConfirm: (branches: readonly UndeliveredBranch[]) => Promise<void>;
}

const COUNT_WORDS: readonly (readonly [keyof DeleteImpactCounts, string, string])[] = [
  ['sessions', 'session', 'sessions'], ['runs', 'run', 'runs'], ['cards', 'card', 'cards'],
  ['flows', 'flow', 'flows'], ['agents', 'agent', 'agents'], ['assets', 'asset kept by the app', 'assets kept by the app'],
];

const plural = (n: number, one: string, many: string): string => `${String(n)} ${n === 1 ? one : many}`;
/** The non-zero counts of `removed`, one line each ("2 sessions"). */
export const countLines = (removed: DeleteImpactCounts): string[] =>
  COUNT_WORDS.filter(([k]) => removed[k] > 0).map(([k, one, many]) => plural(removed[k], one, many));
const branchKey = (b: UndeliveredBranch): string => `${b.folder}\n${b.branch}`;
const folderName = (path: string): string => path.split(/[\\/]/).filter((p) => p.length > 0).pop() ?? path;
/** A chosen branch and the folder it is deleted from: the same name in another folder stays. */
export const branchInFolder = (b: ChosenBranch): string => `${b.branch} in ${folderName(b.folder)}`;
const HEADING = 'text-xs font-medium text-muted-foreground';

/** What the delete does, in a sentence or two. A project only leaves the app: its records stay in its folder. */
function describe(target: DeleteTarget): string {
  if (target.kind === 'project') {
    return `Prometheon forgets this project. Its sessions and files stay in ${target.folder ?? 'its folder'}/.prometheon and come back if you add the folder again. Recently Deleted keeps it for 7 days.`;
  }
  if (target.permanent === true) {
    return target.kind === 'flow'
      ? 'This flow was never saved, so it is deleted for good. It does not go to Recently Deleted.'
      : 'This project agent is deleted for good. It does not go to Recently Deleted and cannot be restored.';
  }
  return 'It waits 7 days in Recently Deleted, where you can restore it. After that it is gone for good.';
}

type Loaded = { readonly key: string; readonly preview: DeletePreview | null; readonly error: string | null };

/**
 * What a delete takes from the app and what stays the person's, before they confirm. Every
 * undelivered branch is listed with its own box, unticked: a branch goes only when ticked.
 */
export function DeleteImpactDialog(props: DeleteImpactDialogProps): ReactElement {
  const { target, client, onCancel, onConfirm } = props;
  const key = target === null ? '' : `${target.kind}/${target.id}`;
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [ticked, setTicked] = useState<ReadonlySet<string>>(() => new Set());
  const [busy, setBusy] = useState<boolean>(false);
  const [failure, setFailure] = useState<string | null>(null);

  useEffect(() => {
    if (target === null || client === null) return undefined;
    let cancelled = false;
    const done = (preview: DeletePreview | null, error: string | null): void => {
      if (!cancelled) setLoaded({ key, preview, error });
    };
    client.previewDelete(target.kind, target.id).then(
      (preview) => { done(preview, null); },
      (err: unknown) => { done(null, err instanceof Error ? err.message : String(err)); },
    );
    return (): void => { cancelled = true; };
  }, [client, key, target]);

  const current = loaded !== null && loaded.key === key ? loaded : null;
  const preview = current?.preview ?? null;
  const branches = preview?.undelivered_branches ?? [];
  // A project's records stay in its folder: only its place in the app goes.
  const removed = preview === null || target?.kind === 'project' ? [] : countLines(preview.removed);
  const usedBy = preview?.used_by_flows ?? [];

  const close = (): void => {
    if (busy) return;
    setTicked(new Set());
    setFailure(null);
    onCancel();
  };
  const confirm = (): void => {
    setBusy(true);
    setFailure(null);
    onConfirm(branches.filter((b) => ticked.has(branchKey(b)))).then(
      () => { setBusy(false); setTicked(new Set()); },
      (err: unknown) => { setBusy(false); setFailure(err instanceof Error ? err.message : String(err)); },
    );
  };

  return (
    <AlertDialog open={target !== null} onOpenChange={(open): void => { if (!open) close(); }}>
      {target !== null ? (
        <AlertDialogContent testId="delete-impact-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{`Delete ${target.name}?`}</AlertDialogTitle>
            <AlertDialogDescription>{describe(target)}</AlertDialogDescription>
          </AlertDialogHeader>
          {target.unsavedEdits === true && target.permanent !== true ? (
            <p data-testid="delete-impact-unsaved" className="text-xs text-status-warning">Your unsaved edits are lost. Only the saved copy can be restored.</p>
          ) : null}
          {target.stops === true ? <p data-testid="delete-impact-stops" className="text-xs text-status-warning">This session has not ended. Deleting it stops it.</p> : null}
          {client !== null && current === null ? <p className="text-xs text-muted-foreground">Checking what this removes…</p> : null}
          {current?.error != null ? <p role="alert" className="text-xs text-status-error">{`What this removes could not be read: ${current.error}`}</p> : null}
          {preview !== null ? (
            <div className="space-y-3 text-[13px]">
              <section data-testid="delete-impact-removed" className="space-y-1">
                <h3 className={HEADING}>Goes from the app</h3>
                <ul className="space-y-0.5 tabular-nums text-foreground">
                  {removed.length > 0 ? removed.map((line) => <li key={line}>{line}</li>) : <li>{target.kind === 'project' ? `${target.name}, from the list of projects` : target.name}</li>}
                </ul>
              </section>
              {preview.kept_folders.length > 0 || preview.kept_delivered_commits > 0 ? (
                <section data-testid="delete-impact-kept" className="space-y-1">
                  <h3 className={HEADING}>Stays as it is</h3>
                  <ul className="space-y-0.5 text-muted-foreground">
                    {preview.kept_folders.map((folder) => (
                      <li key={folder} title={folder} className="truncate font-mono text-xs">{folder}</li>
                    ))}
                    {preview.kept_delivered_commits > 0 ? (
                      <li className="tabular-nums">{`${plural(preview.kept_delivered_commits, 'delivered commit stays', 'delivered commits stay')} in your branches`}</li>
                    ) : null}
                  </ul>
                </section>
              ) : null}
              {branches.length > 0 ? (
                <fieldset data-testid="delete-impact-branches" className="space-y-1">
                  <legend className={HEADING}>Work not delivered</legend>
                  <p className="text-xs text-muted-foreground">These branches stay unless you tick them.</p>
                  {branches.map((b) => {
                    const k = branchKey(b);
                    // A session's branch has one name in every Git folder: such rows name their folder.
                    const shared = branches.some((o) => o.branch === b.branch && o.folder !== b.folder);
                    return (
                      <label key={k} title={b.folder} className="flex cursor-pointer items-center gap-2">
                        <input
                          type="checkbox"
                          className="size-4 accent-primary"
                          data-testid={shared ? `delete-impact-branch-${b.branch}@${b.folder}` : `delete-impact-branch-${b.branch}`}
                          checked={ticked.has(k)}
                          onChange={(e): void => {
                            const on = e.currentTarget.checked;
                            setTicked((prev) => { const next = new Set(prev); if (on) next.add(k); else next.delete(k); return next; });
                          }}
                        />
                        <span className="min-w-0 truncate font-mono text-xs text-foreground">{`Delete ${shared ? branchInFolder(b) : b.branch}`}</span>
                        <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{plural(b.undelivered_commits, 'commit', 'commits')}</span>
                      </label>
                    );
                  })}
                </fieldset>
              ) : null}
            </div>
          ) : null}
          {usedBy.length > 0 ? (
            <p role="alert" data-testid="delete-impact-used-by" className="text-xs text-status-error">
              {`${usedBy.join(', ')} ${usedBy.length === 1 ? 'runs' : 'run'} this flow. The delete is refused until ${usedBy.length === 1 ? 'that flow no longer runs' : 'those flows no longer run'} it.`}
            </p>
          ) : null}
          {failure !== null ? <p role="alert" className="text-xs text-status-error">{failure}</p> : null}
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" testId="delete-impact-cancel" disabled={busy} onClick={close}>Cancel</Button>
            {usedBy.length > 0 ? null : (
              <Button variant="destructive" size="sm" testId="delete-impact-confirm" disabled={busy} onClick={confirm}>
                {busy ? 'Deleting…' : 'Delete'}
              </Button>
            )}
          </AlertDialogFooter>
        </AlertDialogContent>
      ) : null}
    </AlertDialog>
  );
}
