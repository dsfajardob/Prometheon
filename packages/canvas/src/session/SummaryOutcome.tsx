import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { sessionFailure } from '@prometheon/contracts';
import type {
  FolderDeliveryStatus, LimitKind, LinkedFolder, PullRequestOutcome, Session, SessionSummaryReport, SessionTurn, TurnStatus,
} from '@prometheon/contracts';
import { Spec002ApiError, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { DeliveryToolsClient, PlatformApiClient } from '@prometheon/domain';
import { Button, Icon, StatusIndicator, part, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams, StatusShape } from '@prometheon/ui';
import { normalizeFolderPath } from '../projects/nativeFolderPicker';
import { folderHasGit } from '../workspace/TargetBranchPicker';
import { formatDeliveryNotice, formatDurationCompact } from './sessionFormatters';
import { shortSha } from './cardLanding';

type Translate = (key: MessageKey, params?: MessageParams) => string;

export type OutcomeTone = 'success' | 'error' | 'warning' | 'running' | 'quiet';

/** The session's state in words: one line, sometimes a muted second one. */
export interface OutcomeState {
  readonly text: string;
  readonly detail: string | null;
  readonly tone: OutcomeTone;
  readonly shape: StatusShape;
}

const TONE_CLASS: Readonly<Record<OutcomeTone, string>> = {
  success: 'text-status-success',
  error: 'text-status-error',
  warning: 'text-status-warning',
  running: 'text-status-running',
  quiet: 'text-foreground',
};

const LIMIT_KEYS: Readonly<Record<LimitKind, MessageKey>> = {
  rounds: 'summary.outcome.limit.rounds',
  wall_clock: 'summary.outcome.limit.wallClock',
  token_budget: 'summary.outcome.limit.tokens',
  quota: 'summary.outcome.limit.quota',
  conversation: 'summary.outcome.limit.conversation',
  billed_cost: 'summary.outcome.limit.cost',
};

const firstTurn = (session: Session, status: TurnStatus): SessionTurn | undefined => session.turns.find((turn) => turn.status === status);
const turnTitle = (session: Session, id: string | null | undefined): string | null =>
  id == null ? null : (session.turns.find((turn) => turn.id === id)?.title ?? null);

/** From the session's start to the end of its last step (or the person's Finish); null while no step has ended. */
export function workDurationMs(session: Session): number | null {
  const ends = session.turns.flatMap((turn) => (turn.ended_at_utc_ms == null ? [] : [turn.ended_at_utc_ms]));
  const end = ends.length > 0 ? Math.max(...ends) : (session.finished_by_user_at_utc_ms ?? null);
  return end !== null && end > session.created_at_utc_ms ? end - session.created_at_utc_ms : null;
}

/**
 * For a session that ended with cards left: "2 of 4 cards were done" and the cards left whose
 * latest QA verdict did not pass (newest first); null when every card is done or there are none.
 */
export function cardsLeft(session: Session, t: Translate): string | null {
  const total = session.cards.length;
  const done = session.cards.filter((card) => card.column === 'Done').length;
  if (total === 0 || done === total) return null;
  const notPassed = session.cards
    .filter((card) => card.column !== 'Done' && card.qa_passed === false)
    .toSorted((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms);
  const [only] = notPassed;
  const qa = only === undefined
    ? []
    : [t('summary.outcome.qaNotPassed', { cards: notPassed.length === 1 ? `${only.code} (${only.title})` : notPassed.map((card) => card.code).join(', ') })];
  return [t(total === 1 ? 'summary.outcome.cardsDone.one' : 'summary.outcome.cardsDone.other', { done, total }), ...qa].join(' · ');
}

function stoppedState(session: Session, t: Translate): OutcomeState {
  const stop = session.stop ?? null;
  // No stop record: `Stopped` is the person's "Stop here", `StoppedAtLimit` the round limit (the status says so).
  const cause = stop?.cause ?? (session.status === 'StoppedAtLimit' ? { cause: 'limit' as const, kind: 'rounds' as const } : { cause: 'gate' as const });
  const byYou = t('summary.outcome.stoppedByYou');
  const left = cardsLeft(session, t);
  switch (cause.cause) {
    case 'user':
      return { text: byYou, detail: left, tone: 'quiet', shape: 'skipped' };
    case 'gate': {
      const step = turnTitle(session, stop?.turn_id);
      return { text: step === null ? byYou : t('summary.outcome.stoppedByYouAt', { step }), detail: left, tone: 'quiet', shape: 'skipped' };
    }
    case 'rule': {
      // The rule's own sentence, as the session stored it, says which rule and why.
      const detail = [stop?.reason.trim() ?? '', left ?? ''].filter((bit) => bit.length > 0).join(' · ');
      return { text: t('summary.outcome.stoppedByRule'), detail: detail.length > 0 ? detail : null, tone: 'quiet', shape: 'skipped' };
    }
    case 'limit':
      return { text: t(LIMIT_KEYS[cause.kind]), detail: left, tone: 'warning', shape: 'blocked' };
    default:
      return cause satisfies never;
  }
}

/**
 * The session's state in plain words: finished, stopped (by the person, a rule or a limit,
 * with the cards left and the ones QA did not pass), cancelled, waiting, working. A failed session that a failure banner already announces (`failureShown`)
 * gets no line here, so the failure is said once; without a banner the line names the step only.
 */
export function outcomeState(session: Session, failureShown: boolean, t: Translate): OutcomeState | null {
  switch (session.status) {
    case 'Completed': {
      const ms = workDurationMs(session);
      return {
        text: ms === null ? t('summary.outcome.finished') : t('summary.outcome.finishedIn', { duration: formatDurationCompact(ms) }),
        detail: null,
        tone: 'success',
        shape: 'done',
      };
    }
    case 'Failed': {
      if (failureShown) return null;
      const step = firstTurn(session, 'Failed')?.title ?? null;
      return { text: step === null ? t('summary.outcome.failed') : t('summary.outcome.failedAt', { step }), detail: null, tone: 'error', shape: 'failed' };
    }
    case 'Stopped':
    case 'StoppedAtLimit':
      return stoppedState(session, t);
    case 'Cancelled':
      return { text: t('summary.outcome.cancelled'), detail: cardsLeft(session, t), tone: 'quiet', shape: 'skipped' };
    case 'NeedsYou':
    case 'BlockedNeedsYou': {
      const step = firstTurn(session, 'WaitingForYou')?.title ?? null;
      return { text: step === null ? t('summary.outcome.waiting') : t('summary.outcome.waitingAt', { step }), detail: null, tone: 'warning', shape: 'waiting' };
    }
    case 'Running': {
      const step = turnTitle(session, session.active_turn_id) ?? firstTurn(session, 'Running')?.title ?? null;
      return { text: step === null ? t('summary.outcome.working') : t('summary.outcome.workingOn', { step }), detail: null, tone: 'running', shape: 'running' };
    }
    case 'Pausing':
      return { text: t('summary.outcome.pausing'), detail: null, tone: 'quiet', shape: 'idle' };
    case 'Paused':
      return { text: t('summary.outcome.paused'), detail: null, tone: 'quiet', shape: 'idle' };
    case 'BetweenRounds':
      return { text: t('summary.outcome.betweenRounds'), detail: null, tone: 'quiet', shape: 'idle' };
    default:
      return session.status satisfies never;
  }
}

/** What the person can deliver now: the waits that Deliver now ends. A conflict, a refusal or a review waits on something else. */
const DELIVERABLE_WAITS: ReadonlySet<string> = new Set(['due', 'you', 'final_turn', 'round_integration']);
const ENDS_WITH_WORK: ReadonlySet<Session['status']> = new Set<Session['status']>(['Completed', 'Stopped', 'StoppedAtLimit']);

/**
 * Whether Deliver now is the next step: the session ended with work kept (finished or stopped, not
 * failed or cancelled), it is not a session inside another, and some folder holds done work that
 * has not reached its branch and that nothing blocks. Only as true as the delivery status it reads.
 */
export function deliveryDue(session: Session, folders: readonly FolderDeliveryStatus[] | null): boolean {
  if (session.child_of != null || folders === null || !ENDS_WITH_WORK.has(session.status)) return false;
  return folders.some((folder) => {
    const waiting = folder.undelivered.length + (folder.undelivered_change_sets?.length ?? 0);
    return waiting > 0 && (folder.waiting == null || DELIVERABLE_WAITS.has(folder.waiting.wait));
  });
}

/** Whether `path` is one of `roots` or inside one (the daemon opens nothing else). */
export function insideAnyRoot(path: string, roots: readonly string[]): boolean {
  const target = normalizeFolderPath(path);
  if (target.length === 0) return false;
  return roots.some((raw) => {
    const root = normalizeFolderPath(raw);
    if (root.length === 0) return false;
    if (target === root) return true;
    const lead = /[\\/]$/u.test(root) ? root : `${root}/`;
    return target.startsWith(lead) || target.startsWith(`${root}\\`);
  });
}

/** One folder the session works in, as the block shows it. */
export interface OutcomeFolder {
  readonly id: string;
  readonly label: string;
  readonly path: string;
  /** The branch that holds the session's work there; null when the folder has no Git or none is known. */
  readonly branch: string | null;
  /** The branch its latest delivery that was not taken back reached. */
  readonly deliveredTo: string | null;
  /** The commit that delivery left on it, short; null when none. */
  readonly deliveredSha: string | null;
  /** That delivery, for a pull request of it. */
  readonly deliveryId: string | null;
  /** Inside a project folder, so the daemon may open it. */
  readonly openable: boolean;
}

/**
 * The folders that hold the session's work: its bound writable folders (every writable folder of
 * the project when it binds none), each with the session branch it knows and where it delivered.
 */
export function outcomeFolders(
  session: Session,
  projectFolders: readonly LinkedFolder[],
  roots: readonly string[],
  report: SessionSummaryReport | null,
): readonly OutcomeFolder[] {
  const bindings = new Map((session.folder_bindings ?? []).map((binding) => [binding.folder_id, binding]));
  const used = (bindings.size === 0 ? projectFolders : projectFolders.filter((folder) => bindings.has(folder.id))).filter((folder) => folder.access === 'ReadWrite');
  return used.map((folder) => {
    const git = folderHasGit(folder);
    const branch = git ? (bindings.get(folder.id)?.session_branch?.trim() ?? '') : '';
    // A delivery record without its folder belongs to the only folder there is.
    const deliveries = git ? (report?.deliveries ?? []).filter((d) => !d.taken_back && (d.folder_id == null ? used.length === 1 : d.folder_id === folder.id)) : [];
    const latest = deliveries.reduce<(typeof deliveries)[number] | null>((last, d) => (last === null || d.delivered_at_utc_ms >= last.delivered_at_utc_ms ? d : last), null);
    return {
      id: folder.id,
      label: folder.label,
      path: folder.path,
      branch: branch.length > 0 ? branch : null,
      deliveredTo: latest?.target_branch ?? null,
      deliveredSha: latest === null || latest.delivered_head.trim() === '' ? null : shortSha(latest.delivered_head),
      deliveryId: latest?.delivery_id ?? null,
      openable: folder.link_status !== 'NotFound' && insideAnyRoot(folder.path, roots),
    };
  });
}

export interface SummaryOutcomeProps {
  readonly session: Session;
  /** The daemon's summary, for where the work was delivered; null until it is in. */
  readonly report: SessionSummaryReport | null;
  /** Opens a folder with the person's own apps; null where there is no daemon. */
  readonly platformClient: Pick<PlatformApiClient, 'open'> | null;
  /** The person's editor and `gh` (Open in editor, Open pull request); null or absent where there is no daemon. */
  readonly toolsClient?: DeliveryToolsClient | null | undefined;
}

/** A pull request asked for one folder: on its way, or what came of it. */
type PullRequestState = { readonly outcome: 'asking' } | PullRequestOutcome | { readonly outcome: 'no_answer' };

const NONE: ReadonlySet<string> = new Set();

/** What came of a pull request, under the folder's branch line: its address, or why not in words. */
function PullRequestNote(props: { readonly folderId: string; readonly state: Exclude<PullRequestState, { readonly outcome: 'asking' }> }): ReactElement {
  const { folderId, state } = props;
  const { t } = useI18n();
  const testId = `summary-pr-note-${folderId}`;
  switch (state.outcome) {
    case 'opened':
      return (
        <p data-testid={testId} role="status" className="flex min-w-0 items-center gap-1.5 pl-5.5 text-muted-foreground">
          <span className="shrink-0 text-status-success">{t('summary.outcome.pullRequestOpened')}</span>
          <a {...part('link')} href={state.url} target="_blank" rel="noreferrer" className="min-w-0 truncate font-mono text-2xs text-foreground underline-offset-2 hover:underline">{state.url}</a>
        </p>
      );
    case 'unavailable':
      return <p data-testid={testId} role="status" className="pl-5.5 text-muted-foreground">{state.reason}</p>;
    case 'failed':
      return <p data-testid={testId} role="alert" className="pl-5.5 text-status-error">{t('summary.outcome.pullRequestFailed', { reason: state.reason })}</p>;
    case 'no_answer':
      return <p data-testid={testId} role="alert" className="pl-5.5 text-status-error">{t('summary.outcome.pullRequestNoAnswer')}</p>;
    default:
      return state satisfies never;
  }
}

/**
 * The Summary's first block: the state in words, where the work is (each folder with `Open
 * folder`, the branch with a copy button, where it was delivered) and the one filled action,
 * `Deliver now`, while finished work waits to be delivered. A failure the session's failure
 * banner announces (its record of a failed step, with Try again) is not said again here.
 */
export function SummaryOutcome(props: SummaryOutcomeProps): ReactElement | null {
  const { session, report, platformClient } = props;
  const toolsClient = props.toolsClient ?? null;
  const { t } = useI18n();
  const projects = useProjectStore((s) => s.projects);
  const delivery = useSessionStore((s) => s.deliveries[session.id]);
  const hasDaemon = useSessionStore((s) => s.client !== null);
  const [refused, setRefused] = useState<ReadonlySet<string>>(NONE);
  const [note, setNote] = useState<{ readonly text: string; readonly error: boolean } | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [pullRequests, setPullRequests] = useState<Readonly<Record<string, PullRequestState>>>({});

  const project = projects.find((p) => p.id === session.project_id);
  const projectFolders = project?.linked_folders ?? [];
  const roots = projects.filter((p) => p.deleted_at_utc_ms == null).map((p) => p.root_path);
  const folders = outcomeFolders(session, projectFolders, roots, report);
  // Read as the header's delivery row reads it; a read already made or running is not asked again.
  const delivers = session.child_of == null && projectFolders.some((f) => f.access === 'ReadWrite' && folderHasGit(f));
  useEffect(() => {
    if (!delivers || !hasDaemon) return;
    const store = useSessionStore.getState();
    if (store.deliveries[session.id] === undefined) void store.loadDeliveryStatus(session.id);
  }, [delivers, hasDaemon, session.id]);

  useEffect(() => {
    if (copied === null) return undefined;
    const timer = setTimeout(() => { setCopied(null); }, 2000);
    return (): void => { clearTimeout(timer); };
  }, [copied]);

  const state = outcomeState(session, sessionFailure(session) !== null, t);
  const due = deliveryDue(session, delivery?.folders ?? null);
  const busy = delivery?.busy === true;
  if (state === null && !due && folders.length === 0) return null;

  const deliver = (): void => {
    setNote(null);
    void useSessionStore.getState().deliverSession(session.id).then((done) => {
      setNote(done.error !== null ? { text: done.error, error: true } : done.notice === null ? null : { text: formatDeliveryNotice(done.notice), error: false });
    });
  };

  const openFolder = async (folder: OutcomeFolder): Promise<void> => {
    if (platformClient === null) return;
    setNote(null);
    try {
      const outcome = await platformClient.open({ target: 'path', path: folder.path });
      if (outcome.outcome !== 'opened') setNote({ text: outcome.outcome === 'failed' ? outcome.reason : outcome.manual_guidance, error: true });
    } catch (err: unknown) {
      // The daemon opens only project folders and what is inside them: a refusal hides the button.
      if (err instanceof Spec002ApiError && err.status === 403) setRefused((prev) => new Set([...prev, folder.id]));
      else setNote({ text: t('summary.outcome.openFailed'), error: true });
    }
  };

  // The daemon opens only a folder of the session (or a file inside it) and says what came of it.
  const openInEditor = async (folder: OutcomeFolder): Promise<void> => {
    if (toolsClient === null) return;
    setNote(null);
    try {
      const done = await toolsClient.openInEditor(session.id, { folder_id: folder.id });
      if (done.outcome.outcome !== 'opened') setNote({ text: done.outcome.outcome === 'failed' ? done.outcome.reason : done.outcome.manual_guidance, error: true });
    } catch (err: unknown) {
      setNote({ text: err instanceof Spec002ApiError ? err.detail : t('summary.outcome.openInEditorFailed'), error: true });
    }
  };

  // `gh` is asked at this click only (installed? signed in?): unavailable keeps the button off, with why.
  const openPullRequest = async (folder: OutcomeFolder): Promise<void> => {
    const deliveryId = folder.deliveryId;
    if (toolsClient === null || deliveryId === null) return;
    const set = (next: PullRequestState): void => { setPullRequests((prev) => ({ ...prev, [folder.id]: next })); };
    set({ outcome: 'asking' });
    try {
      set(await toolsClient.openPullRequest(session.id, deliveryId));
    } catch (err: unknown) {
      set(err instanceof Spec002ApiError ? { outcome: 'failed', reason: err.detail } : { outcome: 'no_answer' });
    }
  };

  const copyBranch = (folder: OutcomeFolder): void => {
    const branch = folder.branch;
    if (branch === null || typeof navigator === 'undefined' || navigator.clipboard === undefined) return;
    void navigator.clipboard.writeText(branch).then(() => { setCopied(folder.id); }, () => undefined);
  };

  return (
    <section
      {...part('card')}
      data-testid="summary-outcome"
      aria-label={t('summary.outcome.label')}
      className="space-y-3 rounded-lg border border-border bg-card p-4 text-card-foreground"
    >
      {state !== null || due ? (
        <div className="flex flex-wrap items-center justify-between gap-3">
          {state !== null ? (
            <div className="min-w-0 space-y-0.5">
              <p data-testid="summary-outcome-state" data-tone={state.tone} className={`flex items-center gap-2 text-mid font-medium tabular-nums ${TONE_CLASS[state.tone]}`}>
                <StatusIndicator shape={state.shape} className="shrink-0" />
                <span>{state.text}</span>
              </p>
              {state.detail !== null ? (
                <p data-testid="summary-outcome-detail" className="text-xs tabular-nums text-muted-foreground">{state.detail}</p>
              ) : null}
            </div>
          ) : <span />}
          {due ? (
            <Button variant="primary" size="sm" testId="summary-deliver-now" disabled={busy} ariaBusy={busy} onClick={deliver}>
              {t('session.deliverNow')}
            </Button>
          ) : null}
        </div>
      ) : null}

      {folders.length > 0 ? (
        <ul className="space-y-2 text-xs">
          {folders.map((folder) => {
            const canOpen = platformClient !== null && folder.openable && !refused.has(folder.id);
            const canEdit = toolsClient !== null && folder.openable;
            const pr = pullRequests[folder.id] ?? null;
            const offerPr = toolsClient !== null && folder.deliveryId !== null;
            return (
              <li key={folder.id} data-testid={`summary-outcome-folder-${folder.id}`} className="space-y-1">
                <div className="flex min-h-7 min-w-0 items-center gap-2">
                  <Icon name="folder-open" className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="shrink-0 font-medium text-foreground">{folder.label}</span>
                  <span className="min-w-0 truncate font-mono text-2xs text-muted-foreground" title={folder.path}>{folder.path}</span>
                  {canEdit || canOpen ? (
                    <span className="ml-auto flex shrink-0 items-center gap-1">
                      {canEdit ? (
                        <Button variant="ghost" size="xs" testId={`summary-open-editor-${folder.id}`} onClick={() => { void openInEditor(folder); }}>
                          {t('summary.outcome.openInEditor')}
                        </Button>
                      ) : null}
                      {canOpen ? (
                        <Button variant="ghost" size="xs" testId={`summary-open-folder-${folder.id}`} onClick={() => { void openFolder(folder); }}>
                          {t('summary.outcome.openFolder')}
                        </Button>
                      ) : null}
                    </span>
                  ) : null}
                </div>
                {folder.branch !== null || folder.deliveredTo !== null ? (
                  <div className="flex min-h-7 min-w-0 items-center gap-2">
                    <Icon name="git-branch" className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                    {folder.branch !== null ? (
                      <>
                        <span data-testid={`summary-outcome-branch-${folder.id}`} className="min-w-0 truncate font-mono text-2xs text-foreground" title={folder.branch}>
                          {folder.branch}
                        </span>
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          className="shrink-0"
                          testId={`summary-copy-branch-${folder.id}`}
                          ariaLabel={t('summary.outcome.copyBranch', { branch: folder.branch })}
                          title={copied === folder.id ? t('summary.outcome.copied') : t('summary.outcome.copyBranch', { branch: folder.branch })}
                          onClick={() => { copyBranch(folder); }}
                        >
                          <Icon name={copied === folder.id ? 'check' : 'copy'} aria-hidden="true" />
                        </Button>
                      </>
                    ) : null}
                    {folder.deliveredTo !== null ? (
                      <span data-testid={`summary-outcome-delivered-${folder.id}`} className="shrink-0 text-muted-foreground">
                        {folder.deliveredSha === null
                          ? t('summary.outcome.deliveredTo', { branch: folder.deliveredTo })
                          : t('session.deliveredTo', { branch: folder.deliveredTo, sha: folder.deliveredSha })}
                      </span>
                    ) : null}
                    {offerPr && pr?.outcome !== 'opened' ? (
                      <Button
                        variant="ghost"
                        size="xs"
                        className="ml-auto shrink-0"
                        testId={`summary-open-pr-${folder.id}`}
                        disabled={pr?.outcome === 'asking' || pr?.outcome === 'unavailable'}
                        ariaBusy={pr?.outcome === 'asking'}
                        title={pr?.outcome === 'unavailable' ? pr.reason : undefined}
                        onClick={() => { void openPullRequest(folder); }}
                      >
                        {pr?.outcome === 'asking' ? t('summary.outcome.pullRequestAsking') : t('summary.outcome.openPullRequest')}
                      </Button>
                    ) : null}
                  </div>
                ) : null}
                {pr !== null && pr.outcome !== 'asking' ? <PullRequestNote folderId={folder.id} state={pr} /> : null}
              </li>
            );
          })}
        </ul>
      ) : null}

      {note !== null ? (
        <p data-testid="summary-outcome-note" role={note.error ? 'alert' : 'status'} className={`text-xs ${note.error ? 'text-status-error' : 'text-status-success'}`}>
          {note.text}
        </p>
      ) : null}
    </section>
  );
}
