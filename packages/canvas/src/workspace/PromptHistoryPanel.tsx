import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { EntityVersionSummary, PromptTarget } from '@prometheon/contracts';
import {
  ActionMenu, AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, DropdownMenuItem, formatDateTime, formatNumber, getLocale, part, toast, translate, useI18n,
} from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';

type DiffLine = { readonly op: ' ' | '-' | '+'; readonly text: string };

/** The lines `b` removes from and adds to `a`, by longest common subsequence. */
function lineDiff(a: string, b: string): DiffLine[] {
  const x = a.split('\n');
  const y = b.split('\n');
  const w = y.length + 1;
  const t = new Array<number>((x.length + 1) * w).fill(0);
  const at = (i: number, j: number): number => t[i * w + j] ?? 0;
  for (let i = x.length - 1; i >= 0; i--) {
    for (let j = y.length - 1; j >= 0; j--) t[i * w + j] = x[i] === y[j] ? at(i + 1, j + 1) + 1 : Math.max(at(i + 1, j), at(i, j + 1));
  }
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && x[i] === y[j]) { out.push({ op: ' ', text: x[i] ?? '' }); i++; j++; }
    else if (i < x.length && (j === y.length || at(i + 1, j) >= at(i, j + 1))) { out.push({ op: '-', text: x[i] ?? '' }); i++; }
    else { out.push({ op: '+', text: y[j] ?? '' }); j++; }
  }
  return out;
}

export interface PromptHistoryClient {
  readonly promptHistory: (target: PromptTarget) => Promise<readonly EntityVersionSummary[]>;
  readonly restoreVersion: (target: PromptTarget, revision: number, ifMatch?: number) => Promise<void>;
}

export interface PromptHistoryPanelProps {
  readonly client: PromptHistoryClient;
  /** The prompts shown, merged newest first; all belong to one definition. */
  readonly targets: readonly PromptTarget[];
  /** Shows only the newest ones. */
  readonly limit?: number | undefined;
  /** Read again when it changes (after a write elsewhere). */
  readonly reloadKey?: number | undefined;
  /** After a restore, so the screen reads the current text again. */
  readonly onRestored?: (() => void) | undefined;
  readonly testId?: string | undefined;
}

/** One prompt's change in a version. */
type Change = { readonly target: PromptTarget; readonly version: EntityVersionSummary };
/** One version, with the change of each shown prompt it changed. */
type Row = Change & { readonly changes: readonly Change[] };

/** Where a version came from, in words. */
export function originWords(v: EntityVersionSummary, locale: Locale): string {
  const o = v.origin;
  if (o == null || o.kind === 'restore') {
    if (v.restored_from != null) return translate(locale, 'promptLab.origin.restoredFrom', { n: formatNumber(v.restored_from, locale) });
    return translate(locale, o == null ? 'promptLab.origin.byHand' : 'promptLab.origin.restored');
  }
  switch (o.kind) {
    case 'manual_edit': return translate(locale, 'promptLab.origin.byHand');
    case 'original': return translate(locale, 'promptLab.origin.original');
    case 'lab_experiment': return translate(locale, 'promptLab.origin.experiment');
    case 'accepted_proposal': return translate(locale, 'promptLab.origin.proposal');
    default: return o satisfies never;
  }
}

const TARGET_WORDS: Readonly<Record<PromptTarget['kind'], MessageKey>> = {
  agent_system_prompt: 'promptLab.target.system', agent_main_prompt: 'promptLab.target.task', flow_node_task: 'promptLab.target.step',
};
const message = (e: unknown): string => (e instanceof Error ? e.message : translate(getLocale(), 'promptLab.requestFailed'));

/** A prompt's versions, newest first, with their origin, the change to the one before and Restore. */
export function PromptHistoryPanel(props: PromptHistoryPanelProps): ReactElement {
  const { client, targets, limit, reloadKey = 0, onRestored, testId = 'prompt-history' } = props;
  // Kept while the targets read the same, so a new array with the same prompts reads nothing again.
  const [wanted, setWanted] = useState(targets);
  if (JSON.stringify(wanted) !== JSON.stringify(targets)) setWanted(targets);
  const [loaded, setLoaded] = useState<{ readonly wanted: readonly PromptTarget[]; readonly generation: number; readonly rows: readonly Row[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<Row | null>(null);
  const [tick, setTick] = useState(0);
  const { locale, t } = useI18n();

  useEffect(() => {
    let on = true;
    // Each restore here or write elsewhere is a new read.
    const generation = reloadKey + tick;
    Promise.all(wanted.map(async (target) => (await client.promptHistory(target)).map((version) => ({ target, version })))).then(
      (lists) => {
        if (!on) return;
        // One save can change two prompts of a definition: one row with both changes.
        const byRevision = new Map<number, Change[]>();
        for (const c of lists.flat()) byRevision.set(c.version.revision, [...(byRevision.get(c.version.revision) ?? []), c]);
        const rows = [...byRevision.values()].flatMap((changes): Row[] => (changes[0] === undefined ? [] : [{ ...changes[0], changes }]))
          .sort((a, b) => b.version.revision - a.version.revision);
        setLoaded({ wanted, generation, rows: limit === undefined ? rows : rows.slice(0, limit) });
        setError(null);
      },
      (e: unknown) => { if (on) setError(message(e)); },
    );
    return (): void => { on = false; };
  }, [client, wanted, limit, reloadKey, tick]);

  const restore = (row: Row): void => {
    setConfirm(null);
    const n = row.version.revision;
    client.restoreVersion(row.target, n).then(
      () => { toast.success(translate(getLocale(), 'promptLab.restoredToast', { n: formatNumber(n, getLocale()) })); setTick((k) => k + 1); onRestored?.(); },
      (e: unknown) => { setError(message(e)); },
    );
  };
  const rows = loaded?.wanted === wanted ? loaded.rows : [];

  return (
    <div className="space-y-2" data-testid={testId}>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
      {loaded?.wanted === wanted && rows.length === 0 && error === null ? <p className="text-xs text-muted-foreground">{t('promptLab.noVersions')}</p> : null}
      {rows.map((row) => {
        const v = row.version;
        return (
          <div key={v.revision} className="space-y-1 rounded-md border border-border p-2" data-testid="prompt-version">
            <div className="flex items-center gap-2 text-xs">
              <span className="font-medium tabular-nums">{t('promptLab.version', { n: formatNumber(v.revision, locale) })}</span>
              <span data-testid="prompt-version-origin">{originWords(v, locale)}</span>
              <span className="ml-auto text-muted-foreground tabular-nums">{formatDateTime(v.saved_at_utc_ms, locale)}</span>
              <ActionMenu ariaLabel={t('promptLab.versionActions', { n: formatNumber(v.revision, locale) })} testId={`prompt-version-menu-${String(v.revision)}`}>
                <DropdownMenuItem testId={`prompt-version-restore-${String(v.revision)}`} onSelect={(): void => { setConfirm(row); }}>{t('promptLab.restore')}</DropdownMenuItem>
              </ActionMenu>
            </div>
            {row.changes.map((c) => (
              <div key={JSON.stringify(c.target)} className="space-y-1">
                {targets.length > 1 ? <p className="text-xs text-muted-foreground" data-testid="prompt-version-target">{t(TARGET_WORDS[c.target.kind])}</p> : null}
                <pre {...part('code')} className="max-h-32 overflow-auto rounded-md bg-muted/50 p-2 text-xs" data-testid="prompt-version-diff">
                  {lineDiff(c.version.prompt_change?.before ?? '', c.version.prompt_change?.after ?? '').filter((l) => l.op !== ' ').map((l, i) => (
                    <div key={i} className={l.op === '+' ? 'text-status-success' : 'text-status-error'}>{`${l.op} ${l.text}`}</div>
                  ))}
                </pre>
              </div>
            ))}
          </div>
        );
      })}
      <AlertDialog open={confirm !== null} onOpenChange={(open): void => { if (!open) setConfirm(null); }}>
        <AlertDialogContent testId="prompt-restore-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('promptLab.restoreTitle', { n: confirm === null ? '' : formatNumber(confirm.version.revision, locale) })}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('promptLab.restoreBody')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus onClick={(): void => { setConfirm(null); }}>{t('ui.common.cancel')}</Button>
            <Button variant="primary" size="sm" testId="prompt-restore-confirm" onClick={(): void => { if (confirm !== null) restore(confirm); }}>{t('promptLab.restore')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
