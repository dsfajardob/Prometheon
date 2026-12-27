import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { DeleteImpactCounts, DeleteImpactPreview, RetentionItemKind, UndeliveredBranch } from '@prometheon/contracts';
import type { RetentionApiClient } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Button,
} from '@prometheon/ui';

export interface DeleteTarget {
  readonly kind: RetentionItemKind;
  readonly id: string;
  readonly name: string;
  /** Deleted for good, with no Recently Deleted (a project agent). */
  readonly permanent?: boolean | undefined;
}

export interface DeleteImpactDialogProps {
  readonly target: DeleteTarget | null;
  /** Reads the preview; without one only the delete itself is described. */
  readonly client: RetentionApiClient | null;
  readonly onCancel: () => void;
  /** Deletes the target; `branches` are the undelivered branches the person ticked. */
  readonly onConfirm: (branches: readonly UndeliveredBranch[]) => Promise<void>;
}

const COUNT_WORDS: readonly (readonly [keyof DeleteImpactCounts, string, string])[] = [
  ['sessions', 'session', 'sessions'], ['runs', 'run', 'runs'], ['cards', 'card', 'cards'],
  ['flows', 'flow', 'flows'], ['agents', 'agent', 'agents'], ['assets', 'asset kept by the app', 'assets kept by the app'],
];

const plural = (n: number, one: string, many: string): string => `${String(n)} ${n === 1 ? one : many}`;
const branchKey = (b: UndeliveredBranch): string => `${b.folder}\n${b.branch}`;
const HEADING = 'text-xs font-medium text-muted-foreground';

type Loaded = { readonly key: string; readonly preview: DeleteImpactPreview | null; readonly error: string | null };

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
    const done = (preview: DeleteImpactPreview | null, error: string | null): void => {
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
  const removed = preview === null ? [] : COUNT_WORDS.filter(([k]) => preview.removed[k] > 0).map(([k, one, many]) => plural(preview.removed[k], one, many));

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
            <AlertDialogDescription>
              {target.permanent === true
                ? 'This project agent is deleted for good. It does not go to Recently Deleted and cannot be restored.'
                : 'It waits 7 days in Recently Deleted, where you can restore it. After that it is gone for good.'}
            </AlertDialogDescription>
          </AlertDialogHeader>
          {client !== null && current === null ? <p className="text-xs text-muted-foreground">Checking what this removes…</p> : null}
          {current?.error != null ? <p role="alert" className="text-xs text-status-error">{`What this removes could not be read: ${current.error}`}</p> : null}
          {preview !== null ? (
            <div className="space-y-3 text-[13px]">
              <section data-testid="delete-impact-removed" className="space-y-1">
                <h3 className={HEADING}>Goes from the app</h3>
                <ul className="space-y-0.5 tabular-nums text-foreground">
                  {removed.length > 0 ? removed.map((line) => <li key={line}>{line}</li>) : <li>{target.name}</li>}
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
                    return (
                      <label key={k} title={b.folder} className="flex cursor-pointer items-center gap-2">
                        <input
                          type="checkbox"
                          className="size-4 accent-primary"
                          data-testid={`delete-impact-branch-${b.branch}`}
                          checked={ticked.has(k)}
                          onChange={(e): void => {
                            const on = e.currentTarget.checked;
                            setTicked((prev) => { const next = new Set(prev); if (on) next.add(k); else next.delete(k); return next; });
                          }}
                        />
                        <span className="min-w-0 truncate font-mono text-xs text-foreground">{`Delete ${b.branch}`}</span>
                        <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{plural(b.undelivered_commits, 'commit', 'commits')}</span>
                      </label>
                    );
                  })}
                </fieldset>
              ) : null}
            </div>
          ) : null}
          {failure !== null ? <p role="alert" className="text-xs text-status-error">{failure}</p> : null}
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" testId="delete-impact-cancel" disabled={busy} onClick={close}>Cancel</Button>
            <Button variant="destructive" size="sm" testId="delete-impact-confirm" disabled={busy} onClick={confirm}>
              {busy ? 'Deleting…' : 'Delete'}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      ) : null}
    </AlertDialog>
  );
}
