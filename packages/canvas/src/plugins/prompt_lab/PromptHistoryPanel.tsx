import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { EntityVersionSummary, PromptTarget } from '@prometheon/contracts';
import {
  ActionMenu, AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, DropdownMenuItem, toast,
} from '@prometheon/ui';
import { lineDiff } from './PromptLabPage';
import type { PromptLabClient } from './PromptLabPage';

export interface PromptHistoryPanelProps {
  readonly client: Pick<PromptLabClient, 'promptHistory' | 'restoreVersion'>;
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
export function originWords(v: EntityVersionSummary): string {
  const o = v.origin;
  if (o == null || o.kind === 'restore') {
    if (v.restored_from != null) return `Restored from version ${String(v.restored_from)}`;
    return o == null ? 'Edited by hand' : 'Restored';
  }
  switch (o.kind) {
    case 'manual_edit': return 'Edited by hand';
    case 'original': return 'Original';
    case 'lab_experiment': return 'From an experiment';
    case 'accepted_proposal': return 'From an accepted proposal';
    default: return o satisfies never;
  }
}

const TARGET_WORDS: Readonly<Record<PromptTarget['kind'], string>> = {
  agent_system_prompt: 'System prompt', agent_main_prompt: 'Task prompt', flow_node_task: 'Step task',
};
const message = (e: unknown): string => (e instanceof Error ? e.message : 'The request failed.');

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
      () => { toast.success(`Version ${String(n)} restored as a new version`); setTick((t) => t + 1); onRestored?.(); },
      (e: unknown) => { setError(message(e)); },
    );
  };
  const rows = loaded?.wanted === wanted ? loaded.rows : [];

  return (
    <div className="space-y-2" data-testid={testId}>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
      {loaded?.wanted === wanted && rows.length === 0 && error === null ? <p className="text-xs text-muted-foreground">No saved version changed this prompt yet.</p> : null}
      {rows.map((row) => {
        const v = row.version;
        return (
          <div key={v.revision} className="space-y-1 rounded-md border border-border p-2" data-testid="prompt-version">
            <div className="flex items-center gap-2 text-xs">
              <span className="font-medium tabular-nums">{`Version ${String(v.revision)}`}</span>
              <span data-testid="prompt-version-origin">{originWords(v)}</span>
              <span className="ml-auto text-muted-foreground tabular-nums">{new Date(v.saved_at_utc_ms).toLocaleString()}</span>
              <ActionMenu ariaLabel={`More actions for version ${String(v.revision)}`} testId={`prompt-version-menu-${String(v.revision)}`}>
                <DropdownMenuItem testId={`prompt-version-restore-${String(v.revision)}`} onSelect={(): void => { setConfirm(row); }}>Restore</DropdownMenuItem>
              </ActionMenu>
            </div>
            {row.changes.map((c) => (
              <div key={JSON.stringify(c.target)} className="space-y-1">
                {targets.length > 1 ? <p className="text-xs text-muted-foreground" data-testid="prompt-version-target">{TARGET_WORDS[c.target.kind]}</p> : null}
                <pre className="max-h-32 overflow-auto rounded-md bg-muted/50 p-2 text-xs" data-testid="prompt-version-diff">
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
            <AlertDialogTitle>{`Restore version ${String(confirm?.version.revision ?? '')}?`}</AlertDialogTitle>
            <AlertDialogDescription>
              The whole definition goes back to how it was saved in that version, saved as a new version. The versions after it are kept.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus onClick={(): void => { setConfirm(null); }}>Cancel</Button>
            <Button variant="primary" size="sm" testId="prompt-restore-confirm" onClick={(): void => { if (confirm !== null) restore(confirm); }}>Restore</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
