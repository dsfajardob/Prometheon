import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { ChosenBranch, DeleteImpactCounts, RetentionItemKind, UndeliveredBranch } from '@prometheon/contracts';
import type { DeletePreview, RetentionApiClient } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Button,
  Protected, formatNumber, part, translate, useI18n,
} from '@prometheon/ui';
import type { Locale, MessageKey, UseI18nResult } from '@prometheon/ui';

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

/**
 * A refused delete in plain words: what stops it, what to do, an action that does it and the
 * daemon's own words, kept behind "Details". Thrown by `onConfirm`; any other error shows its
 * message as it is.
 */
export class DeleteRefusal extends Error {
  readonly next: string | null;
  readonly action: { readonly label: string; readonly run: () => void } | null;
  readonly raw: string | null;

  constructor(message: string, next: string | null, action: DeleteRefusal['action'], raw: string | null) {
    super(message);
    this.name = 'DeleteRefusal';
    this.next = next;
    this.action = action;
    this.raw = raw;
  }
}

type Failure = { readonly message: string; readonly refusal: DeleteRefusal | null };

const COUNT_WORDS: readonly (readonly [keyof DeleteImpactCounts, MessageKey, MessageKey])[] = [
  ['sessions', 'deleteImpact.count.session.one', 'deleteImpact.count.session.other'],
  ['runs', 'deleteImpact.count.run.one', 'deleteImpact.count.run.other'],
  ['cards', 'deleteImpact.count.card.one', 'deleteImpact.count.card.other'],
  ['flows', 'deleteImpact.count.flow.one', 'deleteImpact.count.flow.other'],
  ['agents', 'deleteImpact.count.agent.one', 'deleteImpact.count.agent.other'],
  ['assets', 'deleteImpact.count.asset.one', 'deleteImpact.count.asset.other'],
];

const plural = (locale: Locale, n: number, one: MessageKey, many: MessageKey): string =>
  translate(locale, n === 1 ? one : many, { n: formatNumber(n, locale) });
/** The non-zero counts of `removed`, one line each ("2 sessions"). */
export const countLines = (removed: DeleteImpactCounts, locale: Locale): string[] =>
  COUNT_WORDS.filter(([k]) => removed[k] > 0).map(([k, one, many]) => plural(locale, removed[k], one, many));
const branchKey = (b: UndeliveredBranch): string => `${b.folder}\n${b.branch}`;
const folderName = (path: string): string => path.split(/[\\/]/).filter((p) => p.length > 0).pop() ?? path;
/** A chosen branch and the folder it is deleted from: the same name in another folder stays. */
export const branchInFolder = (b: ChosenBranch, locale: Locale): string =>
  translate(locale, 'deleteImpact.branchInFolder', { branch: b.branch, folder: folderName(b.folder) });
const HEADING = 'text-xs font-medium text-muted-foreground';

/** What the delete does, in a sentence or two. A project only leaves the app: its records stay in its folder. */
function describe(target: DeleteTarget, t: UseI18nResult['t']): string {
  if (target.kind === 'project') {
    return target.folder === undefined
      ? t('deleteImpact.describe.projectNoFolder')
      : t('deleteImpact.describe.project', { folder: target.folder });
  }
  if (target.permanent === true) {
    return target.kind === 'flow' ? t('deleteImpact.describe.unsavedFlow') : t('deleteImpact.describe.projectAgent');
  }
  return t('deleteImpact.describe.waits');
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
  const [failure, setFailure] = useState<Failure | null>(null);
  const [detailsOpen, setDetailsOpen] = useState<boolean>(false);
  const { locale, t } = useI18n();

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
  const removed = preview === null || target?.kind === 'project' ? [] : countLines(preview.removed, locale);
  const usedBy = preview?.used_by_flows ?? [];
  // A project only leaves the app (its files and records stay): it is removed, not deleted.
  const isProject = target?.kind === 'project';

  const close = (): void => {
    if (busy) return;
    setTicked(new Set());
    setFailure(null);
    setDetailsOpen(false);
    onCancel();
  };
  const confirm = (): void => {
    setBusy(true);
    setFailure(null);
    setDetailsOpen(false);
    onConfirm(branches.filter((b) => ticked.has(branchKey(b)))).then(
      () => { setBusy(false); setTicked(new Set()); },
      (err: unknown) => {
        setBusy(false);
        setFailure({ message: err instanceof Error ? err.message : String(err), refusal: err instanceof DeleteRefusal ? err : null });
      },
    );
  };
  const refusal = failure?.refusal ?? null;

  return (
    <AlertDialog open={target !== null} onOpenChange={(open): void => { if (!open) close(); }}>
      {target !== null ? (
        // Guarded (D-099), inside the open gate; box-less, and the dialog is a fixed overlay.
        <Protected level="guarded" as="div">
        <AlertDialogContent testId="delete-impact-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{t(isProject ? 'deleteImpact.titleProject' : 'deleteImpact.title', { name: target.name })}</AlertDialogTitle>
            <AlertDialogDescription>{describe(target, t)}</AlertDialogDescription>
          </AlertDialogHeader>
          {/* The body keeps the header's gutter: nothing in it touches the dialog's edge. */}
          <div data-testid="delete-impact-body" className="flex min-h-0 flex-col gap-3 overflow-y-auto px-5 py-4 text-mid empty:hidden">
          {target.unsavedEdits === true && target.permanent !== true ? (
            <p data-testid="delete-impact-unsaved" className="text-xs text-status-warning">{t('deleteImpact.unsaved')}</p>
          ) : null}
          {target.stops === true ? <p data-testid="delete-impact-stops" className="text-xs text-status-warning">{t('deleteImpact.stops')}</p> : null}
          {client !== null && current === null ? <p className="text-xs text-muted-foreground">{t('deleteImpact.checking')}</p> : null}
          {current?.error != null ? <p role="alert" className="text-xs text-status-error">{t('deleteImpact.readFailed', { error: current.error })}</p> : null}
          {preview !== null ? (
            <div className="space-y-3">
              <section data-testid="delete-impact-removed" className="space-y-1">
                <h3 className={HEADING}>{t('deleteImpact.removed')}</h3>
                <ul className="space-y-0.5 tabular-nums text-foreground">
                  {removed.length > 0 ? removed.map((line) => <li key={line}>{line}</li>) : <li>{target.kind === 'project' ? t('deleteImpact.fromProjectList', { name: target.name }) : target.name}</li>}
                </ul>
              </section>
              {preview.kept_folders.length > 0 || preview.kept_delivered_commits > 0 ? (
                <section data-testid="delete-impact-kept" className="space-y-1">
                  <h3 className={HEADING}>{t('deleteImpact.kept')}</h3>
                  <ul className="space-y-0.5 text-muted-foreground">
                    {preview.kept_folders.map((folder) => (
                      <li key={folder} title={folder} className="truncate font-mono text-xs">{folder}</li>
                    ))}
                    {preview.kept_delivered_commits > 0 ? (
                      <li className="tabular-nums">{plural(locale, preview.kept_delivered_commits, 'deleteImpact.keptCommits.one', 'deleteImpact.keptCommits.other')}</li>
                    ) : null}
                  </ul>
                </section>
              ) : null}
              {branches.length > 0 ? (
                <fieldset data-testid="delete-impact-branches" className="space-y-1">
                  <legend className={HEADING}>{t('deleteImpact.undelivered')}</legend>
                  <p className="text-xs text-muted-foreground">{t('deleteImpact.undeliveredHint')}</p>
                  {branches.map((b) => {
                    const k = branchKey(b);
                    // A session's branch has one name in every Git folder: such rows name their folder.
                    const shared = branches.some((o) => o.branch === b.branch && o.folder !== b.folder);
                    return (
                      <label key={k} title={b.folder} className="flex cursor-pointer items-center gap-2">
                        <input
                          {...part('checkbox', { state: { checked: ticked.has(k) } })}
                          type="checkbox"
                          className="size-4 accent-primary"
                          data-testid={shared ? `delete-impact-branch-${b.branch}@${b.folder}` : `delete-impact-branch-${b.branch}`}
                          checked={ticked.has(k)}
                          onChange={(e): void => {
                            const on = e.currentTarget.checked;
                            setTicked((prev) => { const next = new Set(prev); if (on) next.add(k); else next.delete(k); return next; });
                          }}
                        />
                        <span className="min-w-0 truncate font-mono text-xs text-foreground">{t('deleteImpact.deleteBranch', { branch: shared ? branchInFolder(b, locale) : b.branch })}</span>
                        <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{plural(locale, b.undelivered_commits, 'deleteImpact.count.commit.one', 'deleteImpact.count.commit.other')}</span>
                      </label>
                    );
                  })}
                </fieldset>
              ) : null}
            </div>
          ) : null}
          {usedBy.length > 0 ? (
            <p role="alert" data-testid="delete-impact-used-by" className="text-xs text-status-error">
              {t(usedBy.length === 1 ? 'deleteImpact.usedBy.one' : 'deleteImpact.usedBy.other', { flows: usedBy.join(', ') })}
            </p>
          ) : null}
          {failure !== null && refusal === null ? <p role="alert" data-testid="delete-impact-failure" className="text-xs text-status-error">{failure.message}</p> : null}
          {refusal !== null ? (
            <div role="alert" data-testid="delete-impact-refusal" className="space-y-1.5 text-xs">
              <p data-testid="delete-impact-failure" className="text-status-error">{refusal.message}</p>
              {refusal.next !== null ? (
                <p data-testid="delete-impact-refusal-next" className="text-foreground"><span className="font-medium">{t('failure.nextLabel')}: </span>{refusal.next}</p>
              ) : null}
              {refusal.action !== null || refusal.raw !== null ? (
                <div className="flex flex-wrap items-center gap-2">
                  {refusal.action !== null ? (
                    <Button variant="secondary" size="xs" testId="delete-impact-refusal-action" onClick={(): void => { const run = refusal.action?.run; close(); run?.(); }}>{refusal.action.label}</Button>
                  ) : null}
                  {refusal.raw !== null ? (
                    <Button variant="ghost" size="xs" ariaPressed={detailsOpen} testId="delete-impact-refusal-details-toggle" onClick={(): void => { setDetailsOpen((was) => !was); }}>
                      {t(detailsOpen ? 'failure.hideDetails' : 'failure.details')}
                    </Button>
                  ) : null}
                </div>
              ) : null}
              {detailsOpen && refusal.raw !== null ? (
                <pre {...part('well')} data-testid="delete-impact-refusal-details" className="whitespace-pre-wrap break-words rounded-md bg-muted/50 p-2.5 font-mono text-2xs text-muted-foreground">{refusal.raw}</pre>
              ) : null}
            </div>
          ) : null}
          </div>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" testId="delete-impact-cancel" disabled={busy} onClick={close}>{t('ui.common.cancel')}</Button>
            {usedBy.length > 0 ? null : (
              <Button variant="destructive" size="sm" testId="delete-impact-confirm" disabled={busy} onClick={confirm}>
                {busy ? t(isProject ? 'home.projects.removing' : 'deleteImpact.deleting') : t(isProject ? 'home.projects.remove' : 'retention.delete')}
              </Button>
            )}
          </AlertDialogFooter>
        </AlertDialogContent>
        </Protected>
      ) : null}
    </AlertDialog>
  );
}
