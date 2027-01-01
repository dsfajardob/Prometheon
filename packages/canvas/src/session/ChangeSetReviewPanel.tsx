import { Suspense, lazy, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  CardDiffResponse, ChangeSetRecord, NewReviewComment, ReviewComment, ReviewCommentId, ReviewCommentPatch, Session, SessionTurn,
} from '@prometheon/contracts';
import { createChangeSetsApiClient, diffRefusal, singleKeyShortcutsEnabled, useProjectStore } from '@prometheon/domain';
import type { ChangeSetsApiClient } from '@prometheon/domain';
import { loadCardDiffViewer } from '@prometheon/inspectors';
import type { DiffSide } from '@prometheon/inspectors';
import { Button, Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { REVIEWER_LAYOUT_KEY, ReviewerOverlay } from './ReviewerOverlay';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

const CardDiffViewer = lazy(loadCardDiffViewer);

/** `{n} …` with the key's `.one` or `.other` form. */
const count = (n: number, key: 'settings.storage.count.file' | 'deleteImpact.count.commit' | 'changeSets.secrets' | 'changeSets.earlier', params?: MessageParams): string =>
  tr(n === 1 ? `${key}.one` : `${key}.other`, { ...params, n });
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
  /** The step's comments of this round in this folder (never matched by commit: a moved comment keeps its first). */
  readonly comments: readonly ReviewComment[];
  readonly onCreateComment: (comment: NewReviewComment) => Promise<void>;
  readonly onUpdateComment: (commentId: ReviewCommentId, patch: ReviewCommentPatch) => Promise<void>;
  readonly onDeleteComment: (commentId: ReviewCommentId) => Promise<void>;
  readonly onClose: () => void;
}

/**
 * The stored diff of one change set in the reviewer; a diff no longer kept shows the daemon's
 * sentence with its two commits. More lines and the whole file are read from Git at the change
 * set's two commits, when the daemon offers it.
 */
function ChangeSetDiff(props: ChangeSetDiffProps): ReactElement {
  const { client, session, turn, record, folder, comments, onCreateComment, onUpdateComment, onDeleteComment, onClose } = props;
  const [diff, setDiff] = useState<CardDiffResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    client.getChangeSetDiff(session.id, record.id).then(
      (read) => { if (live) setDiff(read); },
      (err: unknown) => { if (live) setError(err instanceof Error ? err.message : translate(getLocale(), 'cardDiff.unread')); },
    );
    return (): void => { live = false; };
  }, [client, session.id, record.id]);
  const getLines = client.getChangeSetDiffLines;
  const readLines = getLines === undefined ? undefined : (path: string, side: DiffSide, start: number, lines: number) =>
    getLines(session.id, record.id, { path, commit: side === 'base' ? record.review_base_sha : record.head_sha }, start, lines).catch((err: unknown) => {
      throw new Error(diffRefusal(err).sentence);
    });
  return (
    <ReviewerOverlay
      title={tr('cardDiff.changesOf', { code: turn.title })}
      subtitle={`${folder} · ${short(record.review_base_sha)}..${short(record.head_sha)}`}
      ariaLabel={tr('cardDiff.changesOf', { code: turn.title })}
      onClose={onClose}
      testId="change-set-diff"
    >
      <div className="flex min-h-0 flex-1 flex-col gap-2 px-4 pb-3 pt-1">
        {error !== null ? <p role="alert" data-testid="change-set-diff-error" className="text-xs text-status-error">{error}</p> : null}
        {diff === null ? (error === null ? <p className={quiet}>{tr('cardDiff.loading')}</p> : null) : (
          <>
            {record.diff_note != null ? <p data-testid="change-set-diff-note" className={quiet}>{record.diff_note}</p> : null}
            <div className="min-h-0 flex-1">
              <Suspense fallback={<p className={quiet}>{tr('cardDiff.loading')}</p>}>
                <CardDiffViewer
                  diff={diff}
                  storageKey={REVIEWER_LAYOUT_KEY}
                  onLoadLines={readLines === undefined ? undefined : (path, start, lines) => readLines(path, 'head', start, lines)}
                  onLoadFileLines={readLines}
                  comments={comments}
                  onCreateComment={onCreateComment}
                  onUpdateComment={onUpdateComment}
                  onDeleteComment={onDeleteComment}
                  singleKeysEnabled={singleKeyShortcutsEnabled}
                />
              </Suspense>
            </div>
          </>
        )}
      </div>
    </ReviewerOverlay>
  );
}

export interface ChangeSetReviewPanelProps {
  readonly session: Session;
  readonly turn: SessionTurn;
  readonly client?: ChangeSetsApiClient | undefined;
  /** Told how many of the step's comments of this round are drafts, which a Send back takes. */
  readonly onDraftsChange?: ((drafts: number) => void) | undefined;
}

/**
 * What the turn's step put on the session branch this round, one calm line per chain with
 * Review changes; earlier change sets of a chain fold under one line. Nothing when there is none.
 */
export function ChangeSetReviewPanel(props: ChangeSetReviewPanelProps): ReactElement | null {
  const { session, turn, client: clientProp, onDraftsChange } = props;
  useI18n();
  const client = useMemo(() => clientProp ?? createChangeSetsApiClient(resolveApiBaseUrl()), [clientProp]);
  const folders = useProjectStore((s) => s.projects.find((p) => p.id === session.project_id)?.linked_folders);
  const [records, setRecords] = useState<readonly ChangeSetRecord[]>([]);
  const [unfolded, setUnfolded] = useState<ReadonlySet<string>>(() => new Set());
  const [open, setOpen] = useState<ChangeSetRecord | null>(null);
  const [comments, setComments] = useState<readonly ReviewComment[]>([]);
  const activeRequestRef = useRef<{ readonly client: ChangeSetsApiClient; readonly token: string } | null>(null);
  const refreshToken = `${session.id}\0${turn.id}\0${String(turn.round)}\0${turn.status}\0${String(session.updated_at_utc_ms)}`;

  useEffect(() => {
    const request = { client, token: refreshToken };
    activeRequestRef.current = request;
    // A read that fails keeps what was shown: the delivery bar still counts the work.
    void client.listChangeSets(session.id, turn.id, turn.round).then(
      (entries) => { if (activeRequestRef.current === request) setRecords(entries.map((e) => e.record)); },
      () => undefined,
    );
    void client.listStepComments(session.id, turn.id, turn.round).then(
      (read) => { if (activeRequestRef.current === request) setComments(read); },
      () => undefined,
    );
    return (): void => {
      if (activeRequestRef.current === request) activeRequestRef.current = null;
    };
  }, [client, session.id, turn.id, turn.round, refreshToken]);

  // Only this step's comments of this round count: a read of another turn may still be on screen.
  const mine = comments.filter((c) => c.turn_id === turn.id && c.round === turn.round);
  const drafts = mine.filter((c) => c.state === 'Draft').length;
  useEffect(() => { onDraftsChange?.(drafts); }, [drafts, onDraftsChange]);
  const commentOn = (folderId: string) => async (comment: NewReviewComment): Promise<void> => {
    const made = await client.createStepComment(session.id, turn.id, turn.round, { ...comment, folder_id: folderId });
    setComments((was) => [...was, made]);
  };
  const updateComment = async (commentId: ReviewCommentId, patch: ReviewCommentPatch): Promise<void> => {
    const next = await client.updateStepComment(session.id, turn.id, turn.round, commentId, patch);
    setComments((was) => was.map((c) => (c.id === commentId ? next : c)));
  };
  const deleteComment = async (commentId: ReviewCommentId): Promise<void> => {
    await client.deleteStepComment(session.id, turn.id, turn.round, commentId);
    setComments((was) => was.filter((c) => c.id !== commentId));
  };

  const chains = chainsOf(records);
  if (chains.length === 0) return null;
  const labelOf = (id: string): string => folders?.find((f) => f.id === id)?.label ?? id;

  const line = (record: ChangeSetRecord): ReactElement => {
    const files = record.summary.files.length + (record.files_left_out ?? 0);
    const secrets = record.secrets_removed ?? 0;
    return (
      <li key={record.id} data-testid={`change-set-${record.id}`} className="space-y-0.5">
        <div className={`flex min-w-0 items-center gap-2 ${quiet}`}>
          <Icon name="git-commit-horizontal" className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="min-w-0 truncate font-medium text-foreground">{labelOf(record.folder_id)}</span>
          <span className="tabular-nums">{count(files, 'settings.storage.count.file')}</span>
          <span className="tabular-nums">
            <span className="text-status-success">{`+${String(record.summary.insertions)}`}</span>{' '}
            <span className="text-status-error">{`-${String(record.summary.deletions)}`}</span>
          </span>
          <span className="tabular-nums">{count(record.commit_count, 'deleteImpact.count.commit')}</span>
          <Button variant="ghost" size="xs" className="ml-auto" testId={`change-set-review-${record.id}`} onClick={() => { setOpen(record); }}>
            {tr('changeSets.review')}
          </Button>
        </div>
        {secrets > 0 ? (
          <p data-testid={`change-set-secrets-${record.id}`} className="flex items-center gap-1.5 pl-5 text-xs text-status-warning">
            <Icon name="alert-triangle" className="size-3.5 shrink-0" aria-hidden="true" />
            {count(secrets, 'changeSets.secrets', { branch: record.branch })}
          </p>
        ) : null}
      </li>
    );
  };

  return (
    <section data-testid="turn-change-sets" aria-label={tr('cardDetail.changes')} className="space-y-1">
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
                  {...part('button', { variant: 'ghost', size: 'xs' })}
                  type="button"
                  data-testid={`change-set-earlier-${first.id}`}
                  aria-expanded={shown}
                  onClick={() => {
                    setUnfolded((was) => { const next = new Set(was); if (shown) next.delete(first.id); else next.add(first.id); return next; });
                  }}
                  className="flex items-center gap-1 rounded-sm px-1 py-0.5 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                >
                  {shown ? <Icon name="chevron-down" className="size-3.5" aria-hidden="true" /> : <Icon name="chevron-right" className="size-3.5" aria-hidden="true" />}
                  <span className="tabular-nums">{count(earlier.length, 'changeSets.earlier')}</span>
                </button>
                {shown ? <ul className="space-y-1">{earlier.map(line)}</ul> : null}
              </li>
            ) : null,
          ];
        })}
      </ul>
      {open !== null ? (
          <ChangeSetDiff
            key={open.id}
            client={client}
            session={session}
            turn={turn}
            record={open}
            folder={labelOf(open.folder_id)}
            comments={mine.filter((c) => c.folder_id === open.folder_id)}
            onCreateComment={commentOn(open.folder_id)}
            onUpdateComment={updateComment}
            onDeleteComment={deleteComment}
            onClose={() => { setOpen(null); }}
          />
        ) : null}
    </section>
  );
}
