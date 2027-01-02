import { Suspense, lazy, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  CardId,
  FailureInfo,
  HarnessId,
  OpenGate,
  PluginHostRunsApi,
  PluginRunBatchView,
  Project,
  ProjectId,
  Session,
  SessionId,
  SessionViewTab,
  TriggerId,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  createLimitsApiClient,
  createPluginHostApiClient,
  findGateForAttention,
  selectAttentionCount,
  specCheckWaits,
  useAttentionStore,
  useDisclaimerStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type { AttentionResolutionDecision, AttentionRow, LimitsApiClient, PluginHostApiClient, QuestionApiClient } from '@prometheon/domain';
import { Button, Dialog, DialogContent, DialogHeader, DialogTitle, SectionHeading, formatNumber, formatRelativeTime, part, useI18n } from '@prometheon/ui';
import { describeFailure } from '@prometheon/contracts';
const LazyRunBatchCard = lazy(() => import('./LazyRunBatchCard'));
import { resolveApiBaseUrl } from '../origin';
import { rememberSession } from '../session/SessionTreeBreadcrumb';
import type { AnswerScope } from '../session/QuestionAnswerForm';
import { NeedsYouAnswerRow, answerScopeOf } from './NeedsYouAnswerRow';

const MAX_ROWS = 50;

/** The clock the ages read: it moves once a minute, never more often. */
export function useMinuteNow(): number {
  const [now, setNow] = useState<number>(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => { setNow(Date.now()); }, 60_000);
    return (): void => { clearInterval(timer); };
  }, []);
  return now;
}

/** How long ago, in the app's one wording ("3 hours ago"); a moment ahead of the clock is "now". */
/** Why a failed step failed, as one plain line: what usually went wrong, then its own words. */
function FailedBecause(props: { readonly failure: FailureInfo; readonly testId: string }): ReactElement {
  const { t } = useI18n();
  const described = describeFailure(props.failure);
  return (
    <p data-testid={props.testId} data-failure-kind={props.failure.kind} className="line-clamp-2 break-words text-xs">
      <span className="text-status-error">{t(described.keys.title)}</span>
      {described.said !== null ? <span className="text-muted-foreground"> · {described.said}</span> : null}
    </p>
  );
}

export function formatAge(atUtcMs: number, now: number): string {
  return formatRelativeTime(Math.min(atUtcMs, now), now);
}

function dotClass(kind: AttentionRow['kind']): string {
  switch (kind) {
    case 'FailedTurn':
    case 'DeliveryWaiting':
    case 'QuotaExhausted':
    case 'BlockedCard':
      return 'bg-status-error';
    case 'QuotaWarning':
    case 'AppetiteExceeded':
      return 'bg-status-idle';
    case 'HumanReviewGate':
    case 'TurnWaitingForYou':
    case 'AgentQuestion':
    case 'ModelRemoved':
    case 'BreakpointReached':
    case 'BlockedTrigger':
    case 'SessionPaused':
    case 'UnreadProgram':
    case 'UnreadCodeNode':
    case 'PictureWanted':
    case null:
      return 'bg-status-warning';
    default:
      return kind satisfies never;
  }
}

/** What a row's one button does; its word is always the daemon's `action_label`. */
type RowAction =
  | { readonly kind: 'resolve'; readonly decision: AttentionResolutionDecision }
  | { readonly kind: 'open-session'; readonly tab: SessionViewTab | null; readonly cardId: CardId | null }
  | { readonly kind: 'inspect-breakpoint'; readonly breakpointId: string }
  | { readonly kind: 'open-trigger'; readonly projectId: ProjectId; readonly triggerId: TriggerId | null }
  | { readonly kind: 'resume' }
  | { readonly kind: 'try-now'; readonly harnessId: HarnessId }
  | { readonly kind: 'open-agent'; readonly projectId: ProjectId | null }
  | { readonly kind: 'open-flows' }
  | { readonly kind: 'hand-in-picture' }
  | { readonly kind: 'answer'; readonly scope: AnswerScope };

/** The place of a row, by its kind; null when it has none (then no button is drawn). */
function rowAction(item: AttentionRow, gates: readonly OpenGate[], sessions: readonly Session[]): RowAction | null {
  const turnId = item.turn_id ?? null;
  const projectId = item.project_id ?? null;
  const breakpointId = item.breakpoint_id ?? null;
  const harnessId = item.harness_id ?? null;
  // A row without a session has "" as its session: it never opens one.
  const inSession = item.session_id.length > 0;
  const open = (tab: SessionViewTab | null = turnId === null ? null : 'turn', cardId: CardId | null = null): RowAction | null =>
    inSession ? { kind: 'open-session', tab, cardId } : null;
  switch (item.kind) {
    case 'HumanReviewGate':
    case 'TurnWaitingForYou':
    case 'FailedTurn': {
      const gate = findGateForAttention(item, gates, sessions);
      // A turn held by its spec check is answered in the turn, whichever row found it.
      if (item.action_label === 'Decide' || specCheckWaits(sessions.find((s) => s.id === item.session_id)?.turns.find((t) => t.id === turnId))) return open('turn');
      // Cards are chosen and reviewed on the Board, never decided from here.
      if (gate?.kind === 'select_items') return open('board');
      if (gate?.kind === 'approve_card') return open('board', gate.card_id ?? null);
      if (gate !== null) return { kind: 'resolve', decision: 'approve' };
      // A card without its gate, or a turn that waits at a card's gate: the daemon decides neither here.
      const atCardGate = turnId !== null && gates.some((g) => g.session_id === item.session_id && g.turn_id === turnId && (g.card_id ?? null) !== null);
      if ((item.card_code ?? null) !== null || atCardGate) return open('board');
      // A review asked without a gate is done where the turn is.
      if (item.kind === 'HumanReviewGate') return open();
      return { kind: 'resolve', decision: item.kind === 'FailedTurn' ? 'retry' : 'continue' };
    }
    case 'BlockedCard':
      return open('board', item.card_id ?? null);
    case 'BreakpointReached':
      return inSession && breakpointId !== null ? { kind: 'inspect-breakpoint', breakpointId } : open();
    case 'BlockedTrigger':
      return projectId === null ? null : { kind: 'open-trigger', projectId, triggerId: item.trigger_id ?? null };
    case 'SessionPaused':
      return inSession ? { kind: 'resume' } : null;
    case 'QuotaExhausted':
      return harnessId === null ? null : { kind: 'try-now', harnessId };
    // An agent of a project opens in that project; the quota windows are typed on global agents.
    case 'UnreadProgram':
    case 'ModelRemoved':
      return { kind: 'open-agent', projectId };
    case 'QuotaWarning':
      return { kind: 'open-agent', projectId: null };
    case 'UnreadCodeNode':
      return { kind: 'open-flows' };
    case 'PictureWanted':
      return inSession ? { kind: 'hand-in-picture' } : null;
    // Questions are answered in the row itself; a row that names no turn opens its session.
    case 'AgentQuestion': {
      const scope = answerScopeOf(item);
      return scope === null ? open() : { kind: 'answer', scope };
    }
    // A kind this build does not know opens its session too.
    case 'DeliveryWaiting':
    case 'AppetiteExceeded':
    case null:
      return open();
    default:
      return item.kind satisfies never;
  }
}

export interface NeedsYouSectionProps {
  readonly sessions: readonly Session[];
  readonly projects?: readonly Project[] | undefined;
  readonly onOpenSession: (sessionId: SessionId, tab?: SessionViewTab) => void;
  readonly onOpenProject: (projectId: ProjectId) => void | Promise<void>;
  /** Decides a gate, goes on with a turn or retries it; without it the session store does. */
  readonly onResolveAttention?: ((item: AttentionRow, decision: AttentionResolutionDecision) => void | Promise<void>) | undefined;
  /** Tries a held CLI now; without it one is made for the daemon's address. */
  readonly limitsClient?: LimitsApiClient | undefined;
  /** Reads and settles plugin run batches waiting for confirmation; without it one is made for the daemon's address. */
  readonly pluginHostClient?: PluginHostApiClient | undefined;
  /** Opens the dialog of a wanted picture; without it the row opens its session. */
  readonly onHandInPicture?: ((item: AttentionRow) => Promise<void>) | undefined;
  /** Reads and answers a row's questions; without it one is made for the daemon's address. */
  readonly questionClient?: QuestionApiClient | undefined;
}

interface PendingPluginBatch {
  readonly project: Project;
  readonly batch: PluginRunBatchView;
}

/** "Needs you": what waits for the person, in the daemon's order, one button per row. */
export function NeedsYouSection(props: NeedsYouSectionProps): ReactElement {
  const { sessions, onOpenSession, onOpenProject, onResolveAttention, limitsClient, pluginHostClient, onHandInPicture, questionClient } = props;
  const items = useAttentionStore((state) => state.items);
  const notices = useAttentionStore((state) => state.notices);
  const count = useAttentionStore(selectAttentionCount);
  const storeProjects = useProjectStore((state) => state.projects);
  const projects = props.projects ?? storeProjects;
  const gates = useSessionStore((state) => state.gates) ?? [];
  const gateNotice = useSessionStore((state) => state.gateNotice);
  // On a cold start the workbench hands the daemon client to the store after this page's own
  // effects ran: the gates are read when the client is there, not only when the page mounts.
  const sessionClient = useSessionStore((state) => state.client);
  useEffect(() => {
    if (sessionClient !== null) void useSessionStore.getState().loadGates(sessionClient);
  }, [sessionClient]);
  useEffect(() => (): void => { useSessionStore.getState().clearGateNotice(); }, []);
  const hostClient = useMemo(
    () => pluginHostClient ?? (projects.length > 0 ? createPluginHostApiClient(resolveApiBaseUrl()) : null),
    [pluginHostClient, projects.length],
  );
  const projectsKey = useMemo(() => projects.map((p) => p.id).join('\u0000'), [projects]);
  const [loadedBatches, setLoadedBatches] = useState<{ readonly key: string; readonly items: readonly PendingPluginBatch[] }>({ key: '', items: [] });
  const [reviewingBatch, setReviewingBatch] = useState<PendingPluginBatch | null>(null);
  useEffect(() => {
    if (hostClient === null || projects.length === 0) return undefined;
    let live = true;
    void Promise.all(
      projects.map(async (project): Promise<PendingPluginBatch[]> => {
        try {
          const res = await hostClient.listAllRunBatches({ project_id: project.id, open_only: true });
          return res.batches
            .filter((b) => b.state === 'awaiting_confirmation')
            .map((batch) => ({ project, batch }));
        } catch {
          return [];
        }
      }),
    ).then((groups) => {
      if (live) setLoadedBatches({ key: projectsKey, items: groups.flat() });
    });
    return (): void => { live = false; };
  }, [hostClient, projects, projectsKey]);
  const pendingBatches = projects.length === 0 || loadedBatches.key !== projectsKey ? [] : loadedBatches.items;
  const now = useMinuteNow();
  const { locale, t } = useI18n();
  const [showAll, setShowAll] = useState<boolean>(false);
  // The rows whose button is working: only the pressed one, and never twice at once.
  const inFlight = useRef(new Set<string>());
  const [working, setWorking] = useState<ReadonlySet<string>>(new Set());
  const [failures, setFailures] = useState<ReadonlyMap<string, string>>(new Map());

  const run = (item: AttentionRow, work: () => Promise<void>): void => {
    if (inFlight.current.has(item.id)) return;
    inFlight.current.add(item.id);
    setWorking((prev) => new Set([...prev, item.id]));
    setFailures((prev) => new Map([...prev].filter(([id]) => id !== item.id)));
    void work()
      .catch((err: unknown) => {
        const message = err instanceof Error && err.message.trim().length > 0 ? err.message : t('home.needsYou.failed');
        setFailures((prev) => new Map(prev).set(item.id, message));
      })
      .finally(() => {
        inFlight.current.delete(item.id);
        setWorking((prev) => new Set([...prev].filter((id) => id !== item.id)));
      });
  };

  // A row of a session inside opens that session, read first when the session list does not hold it.
  const openSession = (item: AttentionRow, tab?: SessionViewTab): void => {
    const open = (): void => {
      if (tab === undefined) onOpenSession(item.session_id);
      else onOpenSession(item.session_id, tab);
    };
    const { client, sessions: known } = useSessionStore.getState();
    if ((item.top_session_id ?? null) === null || client === null || known.some((s) => s.id === item.session_id)) {
      open();
      return;
    }
    run(item, async () => {
      rememberSession(await client.getSession(item.session_id));
      open();
    });
  };

  const press = (item: AttentionRow, action: RowAction): void => {
    const sessionId = item.session_id;
    switch (action.kind) {
      case 'resolve':
        run(item, async () => {
          const resolve = onResolveAttention ?? ((row: AttentionRow, decision: AttentionResolutionDecision) => useSessionStore.getState().resolveAttentionItem(row, decision));
          await resolve(item, action.decision);
          // The read may have found a select-cards gate, which is never decided here: its cards are chosen on the Board.
          if (findGateForAttention(item, useSessionStore.getState().gates ?? [], sessions)?.kind === 'select_items') onOpenSession(sessionId, 'board');
        });
        return;
      case 'open-session':
        if (action.cardId !== null) useSessionStore.getState().openCardDiff(sessionId, action.cardId);
        openSession(item, action.tab ?? undefined);
        return;
      case 'inspect-breakpoint':
        useSessionStore.getState().focusBreakpoint(action.breakpointId);
        openSession(item, 'graph');
        return;
      case 'open-trigger':
        if (action.triggerId !== null) useProjectStore.getState().focusTrigger(action.triggerId);
        else useProjectStore.getState().setActiveTab('triggers');
        void onOpenProject(action.projectId);
        return;
      case 'resume':
        run(item, async () => {
          const store = useSessionStore.getState();
          let session = sessions.find((s) => s.id === sessionId) ?? store.sessions.find((s) => s.id === sessionId);
          if (session === undefined && store.client !== null) {
            try {
              session = await store.client.getSession(sessionId);
            } catch (err: unknown) {
              if (err instanceof Spec002ApiError && (err.status === 404 || err.status === 409)) {
                useAttentionStore.getState().dropItem(item.id);
                return;
              }
              throw err;
            }
          }
          // Resumed, a session held for the disclaimer only pauses again: its banner asks for the disclaimer.
          if (session?.pause_reason?.reason === 'disclaimer_required') {
            onOpenSession(sessionId);
            return;
          }
          if (session !== undefined && session.status !== 'Paused') {
            useAttentionStore.getState().dropItem(item.id);
            return;
          }
          if (await store.controlSession(sessionId, 'resume')) {
            useAttentionStore.getState().dropItem(item.id);
            return;
          }
          const after = useSessionStore.getState();
          if (after.lastControlConflict) {
            after.clearError();
            useAttentionStore.getState().dropItem(item.id);
            return;
          }
          if (useDisclaimerStore.getState().promptOpen) {
            return;
          }
          throw new Error(after.errorMessage ?? '');
        });
        return;
      case 'try-now':
        run(item, async () => {
          const holds = await (limitsClient ?? createLimitsApiClient(resolveApiBaseUrl())).tryNow(action.harnessId);
          useRunTelemetryStore.getState().setLimitHolds(holds);
        });
        return;
      case 'open-agent':
        if (action.projectId === null) {
          useNavigationStore.getState().setActivePage('agents');
          return;
        }
        useProjectStore.getState().setActiveTab('agents');
        void onOpenProject(action.projectId);
        return;
      case 'open-flows':
        useNavigationStore.getState().setActivePage('flows');
        return;
      case 'hand-in-picture':
        if (onHandInPicture === undefined) onOpenSession(sessionId);
        else run(item, () => onHandInPicture(item));
        return;
      // The row opens its own form (`NeedsYouAnswerRow`).
      case 'answer':
        return;
      default:
        return action satisfies never;
    }
  };

  const renderRow = (item: AttentionRow, quiet: boolean): ReactElement => {
    const action = rowAction(item, gates, sessions);
    const busy = working.has(item.id);
    const failure = failures.get(item.id);
    const reason = item.reason ?? '';
    // A session inside is named by its path, the top first: `Top › Parent › Child`.
    const path = item.session_path_titles ?? [];
    const sessionName = path.length > 0 ? [...path, item.session_title].join(' › ') : item.session_title;
    const where = [item.project_name, sessionName].filter((seg) => seg.length > 0);
    // The row's dot and words; while its answer form is open the first question is not said twice.
    const words = (answering: boolean): ReactElement => (
      <>
        <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${quiet ? 'bg-status-idle' : dotClass(item.kind)}`} />
        <div className="min-w-0 flex-1 break-words">
          <p className={`text-mid ${quiet ? 'text-muted-foreground' : 'font-medium text-card-foreground'}`}>{item.sentence}</p>
          {item.failure != null ? (
            <FailedBecause failure={item.failure} testId={`attention-item-reason-${item.id}`} />
          ) : reason.length > 0 && !answering ? <p className="text-xs text-muted-foreground">{reason}</p> : null}
          <p className="text-xs text-muted-foreground">
            {where.map((seg) => `${seg} · `).join('')}
            <span className="tabular-nums">{formatAge(item.waiting_since_utc_ms, now)}</span>
          </p>
          {failure !== undefined ? <p role="alert" className="text-xs text-status-error">{failure}</p> : null}
        </div>
      </>
    );
    if (action?.kind === 'answer') {
      const { scope } = action;
      // The questions past the form's three are answered in the session: a card's on the Board with its panel open.
      const rest: RowAction = scope.kind === 'card' ? { kind: 'open-session', tab: 'board', cardId: scope.cardId } : { kind: 'open-session', tab: 'turn', cardId: null };
      return (
        <NeedsYouAnswerRow key={item.id} item={item} scope={scope} questionClient={questionClient} onOpenSession={(): void => { press(item, rest); }}>
          {words}
        </NeedsYouAnswerRow>
      );
    }
    return (
      <li
        key={item.id}
        data-testid={`attention-item-${item.id}`}
        className="flex items-center gap-3 px-4 py-3"
        onKeyDown={action === null ? undefined : (event): void => {
          // Enter presses the row's one button, once (the browser's own press is held back).
          if (event.key !== 'Enter') return;
          event.preventDefault();
          press(item, action);
        }}
      >
        {words(false)}
        {action !== null ? (
          <Button
            variant={quiet ? 'link' : 'secondary'}
            size="sm"
            className="shrink-0"
            disabled={busy}
            ariaBusy={busy}
            testId={`attention-${action.kind}-${item.id}`}
            onClick={(): void => { press(item, action); }}
          >
            {busy ? t('home.needsYou.working') : item.action_label}
          </Button>
        ) : null}
      </li>
    );
  };

  const reviewingPluginId = reviewingBatch?.batch.plugin_id ?? null;
  const reviewingProjectId = reviewingBatch?.project.id ?? null;
  const reviewingRunsApi = useMemo<Pick<PluginHostRunsApi, 'getBatch' | 'confirmBatch' | 'declineBatch' | 'cancelBatch' | 'subscribeBatch'> | null>(() => {
    if (hostClient === null || reviewingPluginId === null || reviewingProjectId === null) return null;
    return {
      getBatch: (batchId) => hostClient.getRunBatch(reviewingPluginId, batchId, reviewingProjectId),
      confirmBatch: (batchId, hash) => hostClient.confirmRunBatch(reviewingPluginId, batchId, { project_id: reviewingProjectId, confirmed_preflight_hash: hash }),
      declineBatch: (batchId) => hostClient.declineRunBatch(reviewingPluginId, batchId, { project_id: reviewingProjectId }),
      cancelBatch: (batchId) => hostClient.cancelRunBatch(reviewingPluginId, batchId, { project_id: reviewingProjectId }),
      subscribeBatch: (batchId, onEvent) => hostClient.subscribeRunBatch(reviewingPluginId, batchId, reviewingProjectId, onEvent),
    };
  }, [hostClient, reviewingPluginId, reviewingProjectId]);

  const totalCount = count + pendingBatches.length;
  const shown = showAll ? items : items.slice(0, MAX_ROWS);
  return (
    <section data-testid="home-section-needs-you" aria-label={t('palette.needsYou')} className="space-y-2">
      <SectionHeading title={t('palette.needsYou')} count={totalCount > 0 ? totalCount : undefined} countTestId="home-needs-you-count" />
      {gateNotice !== null && gates.some((g) => g.gate_id === gateNotice.gateId) ? (
        <p role="status" data-testid="gate-notice" className="text-xs text-muted-foreground">{gateNotice.text}</p>
      ) : null}
      {items.length === 0 && pendingBatches.length === 0 ? (
        <p data-testid="home-needs-you-empty" className="text-mid text-muted-foreground">{t('home.needsYou.empty')}</p>
      ) : (
        <ul {...part('card')} className="divide-y divide-border rounded-lg border border-border bg-card shadow-card">
          {shown.map((item) => renderRow(item, false))}
          {pendingBatches.map((entry) => {
            const { batch, project } = entry;
            const planned = batch.preflight.runs + batch.preflight.follow_up_runs;
            const sentence = planned === 1
              ? t('home.needsYou.pluginBatch.one', { plugin: batch.plugin_id, title: batch.title })
              : t('home.needsYou.pluginBatch.other', { plugin: batch.plugin_id, count: formatNumber(planned, locale), title: batch.title });
            return (
              <li
                key={`plugin-batch-${project.id}-${batch.batch_id}`}
                data-testid={`attention-plugin-batch-item-${batch.batch_id}`}
                className="flex items-center gap-3 px-4 py-3"
                onKeyDown={(event): void => {
                  if (event.key !== 'Enter') return;
                  event.preventDefault();
                  setReviewingBatch(entry);
                }}
              >
                <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-status-warning" />
                <div className="min-w-0 flex-1 break-words">
                  <p className="text-mid font-medium text-card-foreground">{sentence}</p>
                  <p className="text-xs text-muted-foreground">
                    {project.name.length > 0 ? `${project.name} · ` : ''}
                    <span className="tabular-nums">{formatAge(batch.requested_at_utc_ms, now)}</span>
                  </p>
                </div>
                <Button
                  variant="secondary"
                  size="sm"
                  className="shrink-0"
                  testId={`attention-plugin-batch-${batch.batch_id}`}
                  onClick={(): void => { setReviewingBatch(entry); }}
                >
                  {t('home.needsYou.pluginBatch.action')}
                </Button>
              </li>
            );
          })}
        </ul>
      )}
      {shown.length < items.length ? (
        <Button variant="ghost" size="sm" testId="home-needs-you-show-all" onClick={(): void => { setShowAll(true); }}>
          {t('home.needsYou.showAll')}
        </Button>
      ) : null}
      {/* What only informs follows the list, quieter, and is never counted. */}
      {notices.length > 0 ? <ul data-testid="home-needs-you-notices">{notices.map((item) => renderRow(item, true))}</ul> : null}
      <Dialog open={reviewingBatch !== null} onOpenChange={(open): void => { if (!open) setReviewingBatch(null); }}>
        <DialogContent testId="needs-you-plugin-batch-dialog" className="max-w-2xl">
          <DialogHeader>
            <DialogTitle>{t('home.needsYou.pluginBatch.dialogTitle')}</DialogTitle>
          </DialogHeader>
          {reviewingBatch !== null && reviewingRunsApi !== null ? (
            <div className="p-4">
              <Suspense fallback={null}>
                <LazyRunBatchCard
                  batch={reviewingBatch.batch}
                  api={reviewingRunsApi}
                  onUpdated={(next): void => {
                    setReviewingBatch((prev) => (prev === null ? null : { ...prev, batch: next }));
                    setLoadedBatches((prev) => ({
                      key: prev.key,
                      items: next.state === 'awaiting_confirmation'
                        ? prev.items.map((e) => (e.batch.batch_id === next.batch_id ? { ...e, batch: next } : e))
                        : prev.items.filter((e) => e.batch.batch_id !== next.batch_id),
                    }));
                  }}
                />
              </Suspense>
            </div>
          ) : null}
        </DialogContent>
      </Dialog>
    </section>
  );
}
