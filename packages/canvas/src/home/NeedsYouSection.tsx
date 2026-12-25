import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  CardId,
  HarnessId,
  OpenGate,
  ProjectId,
  Session,
  SessionId,
  SessionViewTab,
  TriggerId,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  createLimitsApiClient,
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
import type { AttentionResolutionDecision, AttentionRow, LimitsApiClient } from '@prometheon/domain';
import { Button, SectionHeading } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { rememberSession } from '../session/SessionTreeBreadcrumb';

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

/** How long ago, in whole minutes, hours or days. */
export function formatAge(atUtcMs: number, now: number): string {
  const minutes = Math.floor(Math.max(0, now - atUtcMs) / 60_000);
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${String(minutes)}m ago`;
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${String(hours)}h ago` : `${String(Math.floor(hours / 24))}d ago`;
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
  | { readonly kind: 'hand-in-picture' };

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
      return open('board');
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
    // Questions are answered in their session; a kind this build does not know opens it too.
    case 'AgentQuestion':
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
  readonly onOpenSession: (sessionId: SessionId, tab?: SessionViewTab) => void;
  readonly onOpenProject: (projectId: ProjectId) => void | Promise<void>;
  /** Decides a gate, goes on with a turn or retries it; without it the session store does. */
  readonly onResolveAttention?: ((item: AttentionRow, decision: AttentionResolutionDecision) => void | Promise<void>) | undefined;
  /** Tries a held CLI now; without it one is made for the daemon's address. */
  readonly limitsClient?: LimitsApiClient | undefined;
  /** Opens the dialog of a wanted picture; without it the row opens its session. */
  readonly onHandInPicture?: ((item: AttentionRow) => Promise<void>) | undefined;
}

/** "Needs you": what waits for the person, in the daemon's order, one button per row. */
export function NeedsYouSection(props: NeedsYouSectionProps): ReactElement {
  const { sessions, onOpenSession, onOpenProject, onResolveAttention, limitsClient, onHandInPicture } = props;
  const items = useAttentionStore((state) => state.items);
  const notices = useAttentionStore((state) => state.notices);
  const count = useAttentionStore(selectAttentionCount);
  const gates = useSessionStore((state) => state.gates) ?? [];
  const gateNotice = useSessionStore((state) => state.gateNotice);
  // On a cold start the workbench hands the daemon client to the store after this page's own
  // effects ran: the gates are read when the client is there, not only when the page mounts.
  const sessionClient = useSessionStore((state) => state.client);
  useEffect(() => {
    if (sessionClient !== null) void useSessionStore.getState().loadGates(sessionClient);
  }, [sessionClient]);
  useEffect(() => (): void => { useSessionStore.getState().clearGateNotice(); }, []);
  const now = useMinuteNow();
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
        const message = err instanceof Error && err.message.trim().length > 0 ? err.message : 'That did not work. Try again.';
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
    const where = [item.project_name, sessionName].filter((part) => part.length > 0);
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
        <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${quiet ? 'bg-status-idle' : dotClass(item.kind)}`} />
        <div className="min-w-0 flex-1 break-words">
          <p className={`text-[13px] ${quiet ? 'text-muted-foreground' : 'font-medium text-card-foreground'}`}>{item.sentence}</p>
          {reason.length > 0 ? <p className="text-xs text-muted-foreground">{reason}</p> : null}
          <p className="text-xs text-muted-foreground">
            {where.map((part) => `${part} · `).join('')}
            <span className="tabular-nums">{formatAge(item.waiting_since_utc_ms, now)}</span>
          </p>
          {failure !== undefined ? <p role="alert" className="text-xs text-status-error">{failure}</p> : null}
        </div>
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
            {busy ? 'Working…' : item.action_label}
          </Button>
        ) : null}
      </li>
    );
  };

  const shown = showAll ? items : items.slice(0, MAX_ROWS);
  return (
    <section data-testid="home-section-needs-you" aria-label="Needs you" className="space-y-2">
      <SectionHeading title="Needs you" count={count > 0 ? count : undefined} countTestId="home-needs-you-count" />
      {gateNotice !== null && gates.some((g) => g.gate_id === gateNotice.gateId) ? (
        <p role="status" data-testid="gate-notice" className="text-xs text-muted-foreground">{gateNotice.text}</p>
      ) : null}
      {items.length === 0 ? (
        <p data-testid="home-needs-you-empty" className="text-[13px] text-muted-foreground">Nothing is waiting on you.</p>
      ) : (
        <ul className="divide-y divide-border rounded-lg border border-border bg-card shadow-card">
          {shown.map((item) => renderRow(item, false))}
        </ul>
      )}
      {shown.length < items.length ? (
        <Button variant="ghost" size="sm" testId="home-needs-you-show-all" onClick={(): void => { setShowAll(true); }}>
          Show all
        </Button>
      ) : null}
      {/* What only informs follows the list, quieter, and is never counted. */}
      {notices.length > 0 ? <ul data-testid="home-needs-you-notices">{notices.map((item) => renderRow(item, true))}</ul> : null}
    </section>
  );
}
