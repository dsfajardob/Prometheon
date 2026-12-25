import { Suspense, lazy, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { CardDiffResponse, ChangeSetRecord, Session, SessionTurn } from '@prometheon/contracts';
import { createChangeSetsApiClient, useProjectStore } from '@prometheon/domain';
import type { ChangeSetsApiClient } from '@prometheon/domain';
import { loadCardDiffViewer } from '@prometheon/inspectors';
import { Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@prometheon/ui';
import { AlertTriangle, ChevronDown, ChevronRight, GitCommitHorizontal } from 'lucide-react';
import { resolveApiBaseUrl } from '../origin';

const CardDiffViewer = lazy(loadCardDiffViewer);

const plural = (n: number, one: string): string => `${String(n)} ${one}${n === 1 ? '' : 's'}`;
const short = (sha: string): string => sha.slice(0, 8);
const quiet = 'text-xs text-muted-foreground';

/**
 * The change sets of one unbroken run of a step's work in a folder share where their diff starts,
 * so each chain is one group, oldest first; its newest change set shows the whole change.
 */
function chainsOf(records: readonly ChangeSetRecord[]): readonly (readonly ChangeSetRecord[])[] {
  const chains = new Map<string, ChangeSetRecord[]>();
  for (const record of records) {
    const key = `${record.folder_id}\u0000${record.review_base_sha}`;
    const chain = chains.get(key);
    if (chain === undefined) chains.set(key, [record]);
    else chain.push(record);
  }
  return [...chains.values()];
}

interface ChangeSetDiffProps {
  readonly client: ChangeSetsApiClient;
  readonly session: Session;
  readonly turn: SessionTurn;
  readonly record: ChangeSetRecord;
  readonly folder: string;
}

/** The stored diff of one change set; a diff no longer kept shows the daemon's sentence with its two commits. */
function ChangeSetDiff({ client, session, turn, record, folder }: ChangeSetDiffProps): ReactElement {
  const [diff, setDiff] = useState<CardDiffResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    client.getChangeSetDiff(session.id, record.id).then(
      (read) => { if (live) setDiff(read); },
      (err: unknown) => { if (live) setError(err instanceof Error ? err.message : 'The diff could not be read.'); },
    );
    return (): void => { live = false; };
  }, [client, session.id, record.id]);
  return (
    <DialogContent className="h-[85vh] max-w-6xl" testId="change-set-diff">
      <DialogHeader>
        <DialogTitle>{`Changes of ${turn.title}`}</DialogTitle>
        <DialogDescription className="font-mono tabular-nums">
          {`${folder} · ${short(record.review_base_sha)}..${short(record.head_sha)}`}
        </DialogDescription>
      </DialogHeader>
      <div className="flex min-h-0 flex-1 flex-col gap-2 p-3">
        {error !== null ? <p role="alert" data-testid="change-set-diff-error" className="text-xs text-status-error">{error}</p> : null}
        {diff === null ? (error === null ? <p className={quiet}>Loading the changes…</p> : null) : (
          <>
            {record.diff_note != null ? <p data-testid="change-set-diff-note" className={quiet}>{record.diff_note}</p> : null}
            <div className="min-h-0 flex-1">
              <Suspense fallback={<p className={quiet}>Loading the changes…</p>}>
                <CardDiffViewer diff={diff} />
              </Suspense>
            </div>
          </>
        )}
      </div>
    </DialogContent>
  );
}

export interface ChangeSetReviewPanelProps {
  readonly session: Session;
  readonly turn: SessionTurn;
  readonly client?: ChangeSetsApiClient | undefined;
}

/**
 * What the turn's step put on the session branch this round, one calm line per chain with
 * Review changes; earlier change sets of a chain fold under one line. Nothing when there is none.
 */
export function ChangeSetReviewPanel(props: ChangeSetReviewPanelProps): ReactElement | null {
  const { session, turn, client: clientProp } = props;
  const client = useMemo(() => clientProp ?? createChangeSetsApiClient(resolveApiBaseUrl()), [clientProp]);
  const folders = useProjectStore((s) => s.projects.find((p) => p.id === session.project_id)?.linked_folders);
  const [records, setRecords] = useState<readonly ChangeSetRecord[]>([]);
  const [unfolded, setUnfolded] = useState<ReadonlySet<string>>(() => new Set());
  const [open, setOpen] = useState<ChangeSetRecord | null>(null);

  useEffect(() => {
    let live = true;
    // A read that fails keeps what was shown: the delivery bar still counts the work.
    client.listChangeSets(session.id, turn.id, turn.round).then(
      (entries) => { if (live) setRecords(entries.map((e) => e.record)); },
      () => undefined,
    );
    return (): void => { live = false; };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- read again when the step runs or the session changes
  }, [client, session.id, turn.id, turn.round, turn.status, session.updated_at_utc_ms]);

  const chains = chainsOf(records);
  if (chains.length === 0) return null;
  const labelOf = (id: string): string => folders?.find((f) => f.id === id)?.label ?? id;

  const line = (record: ChangeSetRecord): ReactElement => {
    const files = record.summary.files.length + (record.files_left_out ?? 0);
    const secrets = record.secrets_removed ?? 0;
    return (
      <li key={record.id} data-testid={`change-set-${record.id}`} className="space-y-0.5">
        <div className={`flex min-w-0 items-center gap-2 ${quiet}`}>
          <GitCommitHorizontal className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="min-w-0 truncate font-medium text-foreground">{labelOf(record.folder_id)}</span>
          <span className="tabular-nums">{plural(files, 'file')}</span>
          <span className="tabular-nums">
            <span className="text-status-success">{`+${String(record.summary.insertions)}`}</span>{' '}
            <span className="text-status-error">{`-${String(record.summary.deletions)}`}</span>
          </span>
          <span className="tabular-nums">{plural(record.commit_count, 'commit')}</span>
          <Button variant="ghost" size="xs" className="ml-auto" testId={`change-set-review-${record.id}`} onClick={() => { setOpen(record); }}>
            Review changes
          </Button>
        </div>
        {secrets > 0 ? (
          <p data-testid={`change-set-secrets-${record.id}`} className="flex items-center gap-1.5 pl-5 text-xs text-status-warning">
            <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" />
            {`${plural(secrets, 'secret')} hidden here. The commits on ${record.branch} still hold ${secrets === 1 ? 'it' : 'them'}.`}
          </p>
        ) : null}
      </li>
    );
  };

  return (
    <section data-testid="turn-change-sets" aria-label="Changes" className="space-y-1">
      <ul className="space-y-1">
        {chains.map((chain) => {
          const newest = chain[chain.length - 1];
          const first = chain[0];
          if (newest === undefined || first === undefined) return null;
          const earlier = chain.slice(0, -1).reverse();
          const shown = unfolded.has(first.id);
          return [
            line(newest),
            earlier.length > 0 ? (
              <li key={`${first.id}:earlier`} className="pl-4">
                <button
                  type="button"
                  data-testid={`change-set-earlier-${first.id}`}
                  aria-expanded={shown}
                  onClick={() => {
                    setUnfolded((was) => { const next = new Set(was); if (shown) next.delete(first.id); else next.add(first.id); return next; });
                  }}
                  className="flex items-center gap-1 rounded-sm px-1 py-0.5 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                >
                  {shown ? <ChevronDown className="size-3.5" aria-hidden="true" /> : <ChevronRight className="size-3.5" aria-hidden="true" />}
                  <span className="tabular-nums">{plural(earlier.length, 'earlier change')}</span>
                </button>
                {shown ? <ul className="space-y-1">{earlier.map(line)}</ul> : null}
              </li>
            ) : null,
          ];
        })}
      </ul>
      <Dialog open={open !== null} onOpenChange={(next) => { if (!next) setOpen(null); }}>
        {open !== null ? <ChangeSetDiff key={open.id} client={client} session={session} turn={turn} record={open} folder={labelOf(open.folder_id)} /> : null}
      </Dialog>
    </section>
  );
}
