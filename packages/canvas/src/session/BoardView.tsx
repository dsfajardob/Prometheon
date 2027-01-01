import { useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { DragEvent, ReactElement } from 'react';
import { ALL_BOARD_COLUMNS, gateCanSendBack } from '@prometheon/contracts';
import type {
  AgentProfile,
  BoardColumn,
  FailureInfo,
  CardDependencyEdge,
  CardId,
  CardMoveReason,
  GateDecision,
  LinkedFolder,
  OpenGate,
  Session,
  SessionCard,
  SessionId,
  SessionStatus,
  SessionTurn,
  SessionViewProps,
  TestRunReport,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  cardDeletable,
  cardHasDiff,
  computeCardWaves,
  hasRoundLeft,
  isQuestionPending,
  isWaitingToResume,
  runningInvocationOf,
  selectCardQuestions,
  selectPendingByCard,
  useProjectStore,
  useQuestionStore,
  useSessionStore,
} from '@prometheon/domain';
import type { CardMove, RefusalText } from '@prometheon/domain';
import { TestResultsPanel } from '@prometheon/inspectors';
import {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DropdownMenuItem,
  ErrorBanner,
  FIELD_CLASS,
  FailureReasonLine,
  Icon,
  getLocale,
  part,
  toast,
  translate,
  useDragLook,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { formatBoardColumnLabel, formatCardKindLabel, formatRefusal, formatTokensCompact } from './sessionFormatters';
import { HOVER_CLASS, cardEdges } from './PlanDependencyOverlay';
import type { HoverMark } from './PlanDependencyOverlay';
import { CardEditDialog } from './CardEditDialog';
import { cardLanding, cardRetestLine, useDeliveryFolders } from './cardLanding';
import { CardDetailContext } from './cardDetailContext';
import { LiveActivityLine, useRunningInvocations } from './LiveActivityLine';
import { motionDuration } from '../settings/applySettings';
import { OfflineGuard } from '../ConnectionStatusStrip';
import { AnswerContext } from './AnswerGatePanel';
import { AllBoardsView, BoardScopeToggle, CardChildHistory, useNestedBoards } from './ChildFlowsPanel';

/** Statuses after which a session runs nothing more (a Completed one is reopened for redone cards). */
const SESSION_ENDED_FOR_GOOD: ReadonlySet<SessionStatus> = new Set<SessionStatus>(['Stopped', 'StoppedAtLimit', 'Cancelled', 'Failed']);

const PILL_CLASS = 'rounded-sm px-1.5 py-0.5 text-2xs leading-4 tabular-nums';

/** Why a card moved, in the words a person uses; a new reason fails the build until it has words. */
export function moveReasonWords(reason: CardMoveReason): string {
  const tr = (key: MessageKey): string => translate(getLocale(), key, { backlog: translate(getLocale(), 'board.column.backlog') });
  switch (reason) {
    case 'finished': return tr('session.done');
    case 'requeued': return tr('board.move.requeued');
    case 'sent_back_to_fix': return tr('board.move.sentBackToFix');
    case 'merge_blocked': return tr('board.move.mergeBlocked');
    case 'returned': return tr('board.move.returned');
    case 'started': return tr('board.move.started');
    case 'checking': return tr('board.light.checked');
    case 'findings_returned': return tr('board.move.findingsReturned');
    case 'passed_checks': return tr('board.move.passedChecks');
    case 'checks_not_passed': return tr('board.light.qaNotPassed');
    case 'next_round': return tr('board.move.nextRound');
    case 'failed': return tr('board.move.failed');
    case 'sent_back': return tr('board.sendBack.done');
    case 'prerequisite_blocked': return tr('board.move.prerequisiteBlocked');
    default: return reason satisfies never;
  }
}

/**
 * Whether a card's last move earns its own line: always with a comment; without one only when the
 * reason says why the card is where it is, never when it repeats the column or the QA badge.
 */
export function lastMoveAddsSomething(reason: CardMoveReason, comment: string | null): boolean {
  if (comment !== null) return true;
  switch (reason) {
    case 'returned': case 'requeued': case 'sent_back': case 'sent_back_to_fix': case 'findings_returned':
    case 'next_round': case 'merge_blocked': case 'prerequisite_blocked': case 'failed':
      return true;
    case 'started': case 'checking': case 'finished': case 'passed_checks': case 'checks_not_passed':
      return false;
    default: return reason satisfies never;
  }
}

/** The moves whose reason and comment the card keeps showing: it went back for something. */
const SENT_BACK_REASONS: ReadonlySet<CardMoveReason> = new Set<CardMoveReason>(['sent_back', 'findings_returned', 'sent_back_to_fix', 'returned']);

/** A move this recent slides in; older ones (the log read again on connect) do not. */
const FRESH_MOVE_MS = 5_000;
const MOVE_MS = 180;

type Light = { readonly tone: 'idle' | 'running' | 'success' | 'warning' | 'error'; readonly label: MessageKey };

/** Session statuses in which the run works on cards: only then does a card's light pulse. */
const SESSION_RUNS: ReadonlySet<SessionStatus> = new Set<SessionStatus>(['Running', 'NeedsYou', 'Pausing']);

/**
 * The status light, from what the card carries (its column, how its last attempt ended, the QA
 * flags), whether the session runs at all and the cards the daemon reports as worked on now
 * (`worked`: the card ids of the session's active nodes; `null` on an answer without them, where
 * the column decides). The one place that picks a card's tone.
 */
function cardLight(card: SessionCard, status: SessionStatus, worked: ReadonlySet<CardId> | null): Light {
  const runs = SESSION_RUNS.has(status) && card.stopped_by == null;
  if (runs && worked?.has(card.id) === true) return { tone: 'running', label: card.column === 'ToTest' ? 'board.light.checked' : 'board.light.working' };
  if (card.qa_not_passed_flag === true && card.column !== 'Done') return { tone: 'warning', label: 'board.light.qaNotPassed' };
  switch (card.column) {
    case 'Done':
      return { tone: 'success', label: 'session.done' };
    case 'Blocked':
      return { tone: 'error', label: 'board.column.blocked' };
    case 'HumanReview':
      return { tone: 'warning', label: 'board.light.waitsForReview' };
    case 'InProgress':
    case 'ToTest':
      if (card.stopped_by != null) return { tone: 'idle', label: 'board.light.stoppedPartWay' };
      if (!SESSION_RUNS.has(status)) return { tone: 'idle', label: 'board.light.notRunning' };
      if (worked !== null) return { tone: 'idle', label: 'board.light.idle' };
      return { tone: 'running', label: card.column === 'ToTest' ? 'board.light.checked' : 'board.light.working' };
    case 'Backlog':
      return { tone: 'idle', label: 'board.light.waiting' };
    default:
      return card.column satisfies never;
  }
}

const LIGHT_CLASS: Record<Light['tone'], string> = {
  idle: 'bg-status-idle',
  running: 'bg-status-running motion-safe:animate-pulse',
  success: 'bg-status-success',
  warning: 'bg-status-warning',
  error: 'bg-status-error',
};

function findFirstCardProducingTurn(
  session: Session,
  agents: readonly AgentProfile[],
): SessionTurn | undefined {
  const agentById = new Map<string, AgentProfile>();
  const agentByNameLower = new Map<string, AgentProfile>();
  for (const agent of agents) {
    agentById.set(agent.id, agent);
    const key = agent.name.trim().toLowerCase();
    if (key.length > 0 && !agentByNameLower.has(key)) {
      agentByNameLower.set(key, agent);
    }
  }

  return session.turns.find((turn) => {
    if (
      turn.output_spec.expected_kind === 'Cards' ||
      turn.outputs.some((output) => output.kind === 'Cards')
    ) {
      return true;
    }
    return turn.agents.some((exec) => {
      let profile: AgentProfile | undefined;
      if (exec.agent_id !== undefined && exec.agent_id !== null) {
        profile = agentById.get(exec.agent_id);
      } else {
        const execKey = exec.agent_name.trim().toLowerCase();
        if (execKey.length > 0) {
          profile = agentByNameLower.get(execKey);
        }
      }
      return profile !== undefined && profile.output_contract.kind === 'cards';
    });
  });
}

/** Asks for an optional comment, then returns the card to the Backlog (or takes a held Backlog card out of this round); a refusal stays here in the daemon's words. */
function ReturnDialog(props: {
  readonly session: Session;
  readonly card: SessionCard;
  readonly initialComment?: string | undefined;
  readonly onClose: () => void;
}): ReactElement {
  const { session, card, initialComment, onClose } = props;
  const takingOut = card.column === 'Backlog' && card.chosen_for_round === true;
  const [comment, setComment] = useState(initialComment ?? '');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const { t } = useI18n();
  const backlog = t('board.column.backlog');
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogContent testId="board-return-dialog">
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (busy) return;
            setBusy(true);
            setError(null);
            void useSessionStore.getState().returnCard(session.id, card.id, comment.trim() || null).then((refused) => {
              setBusy(false);
              if (refused === null) onClose();
              else setError(refused);
            });
          }}
        >
          <DialogHeader>
            <DialogTitle>
              {t(takingOut ? 'board.takeOut.title' : 'board.return.title', { code: card.code, backlog })}
            </DialogTitle>
            <DialogDescription>
              {t(takingOut ? 'board.takeOut.description' : 'board.return.description', { backlog })}
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-2 px-5 py-4">
            <textarea
              {...part('field')}
              aria-label={t('board.comment')}
              data-testid="board-return-comment"
              rows={3}
              autoFocus
              value={comment}
              onChange={(e) => { setComment(e.target.value); }}
              placeholder={t(takingOut ? 'board.takeOut.why' : 'board.return.why')}
              className={`${FIELD_CLASS} min-h-16 w-full py-1.5`}
            />
            {error !== null ? <p role="alert" data-testid="board-return-error" className="text-xs text-status-error">{error}</p> : null}
          </div>
          <DialogFooter>
            <Button variant="ghost" onClick={onClose}>{t('ui.common.cancel')}</Button>
            <Button type="submit" variant="primary" disabled={busy} testId="board-return-submit">{t(takingOut ? 'board.takeOut' : 'board.return')}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Confirms deleting a Backlog card; when its branch holds commits or uncommitted work, asks once more before sending `confirmDeleteCommits`. */
function DeleteCardDialog(props: { readonly session: Session; readonly card: SessionCard; readonly onClose: () => void }): ReactElement {
  const { session, card, onClose } = props;
  const [confirmCommits, setConfirmCommits] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const footerRef = useRef<HTMLDivElement>(null);
  const { t } = useI18n();

  useEffect(() => {
    if (!busy && (confirmCommits || error !== null)) {
      footerRef.current?.querySelector<HTMLElement>('[data-testid="board-delete-cancel"]')?.focus();
    }
  }, [busy, confirmCommits, error]);

  const confirm = async (): Promise<void> => {
    if (busy) return;
    setBusy(true);
    setError(null);
    const store = useSessionStore.getState();
    if (store.client === null) {
      await store.removeCard(session.id, card.id);
      setBusy(false);
      onClose();
      return;
    }
    try {
      const updated = confirmCommits
        ? await store.client.deleteSessionCard(session.id, card.id, true)
        : await store.client.deleteSessionCard(session.id, card.id);
      const latest = useSessionStore.getState();
      const next = latest.sessions.some((s) => s.id === updated.id)
        ? latest.sessions.map((s) => (s.id === updated.id ? updated : s))
        : [...latest.sessions, updated];
      latest.setSessions(next);
      // No event follows a delete: the status bar is read again so it drops the card.
      if (latest.deliveries[session.id] !== undefined) void latest.loadDeliveryStatus(session.id, store.client);
      setBusy(false);
      onClose();
    } catch (err: unknown) {
      setBusy(false);
      const code = err instanceof Spec002ApiError ? err.fields[0]?.code : undefined;
      if (!confirmCommits && (code === 'card_has_commits' || code === 'uncommitted_changes_would_be_lost')) {
        setConfirmCommits(true);
        return;
      }
      const first = err instanceof Spec002ApiError ? err.fields[0]?.message : undefined;
      const sentence = first !== undefined && first.trim() !== '' ? first : err instanceof Spec002ApiError ? err.detail : t('session.cardDelete.failed');
      setError(sentence);
    }
  };

  return (
    <AlertDialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <AlertDialogContent testId="board-delete-dialog">
        <AlertDialogHeader>
          <AlertDialogTitle>{t('summary.deleteCard', { code: card.code })}</AlertDialogTitle>
          <AlertDialogDescription>
            {confirmCommits ? t('board.delete.withWork') : t('board.delete.description', { backlog: t('board.column.backlog') })}
          </AlertDialogDescription>
        </AlertDialogHeader>
        {error !== null ? (
          <div className="px-5 py-3">
            <p role="alert" data-testid="board-delete-error" className="text-xs text-status-error">{error}</p>
          </div>
        ) : null}
        <div ref={footerRef}>
          <AlertDialogFooter>
            <Button variant="ghost" testId="board-delete-cancel" onClick={onClose}>{t('ui.common.cancel')}</Button>
            <Button variant="destructive" disabled={busy} testId="board-delete-confirm" onClick={() => { void confirm(); }}>
              {confirmCommits ? t('board.delete.cardAndWork') : t('summary.delete')}
            </Button>
          </AlertDialogFooter>
        </div>
      </AlertDialogContent>
    </AlertDialog>
  );
}

/** How long a card has been in its column, from the Board's one clock: "5m", "2h", "under 1m". */
function columnAge(enteredMs: number, nowMs: number): string {
  const minutes = Math.floor(Math.max(0, nowMs - enteredMs) / 60_000);
  if (minutes < 1) return 'under 1m';
  const hours = Math.floor(minutes / 60);
  return minutes < 60 ? `${String(minutes)}m` : hours < 24 ? `${String(hours)}h` : `${String(Math.floor(hours / 24))}d`;
}

/** The acceptance criteria on a card's face: how many, one per non-empty line. */
function acceptanceCount(text: string): string {
  const n = text.split('\n').filter((line) => line.trim().length > 0).length;
  return translate(getLocale(), n === 1 ? 'board.criteria.one' : 'board.criteria.other', { count: n });
}

/** The move each card element last slid in for, so that a render never slides it twice. */
const slidFor = new WeakMap<HTMLElement, CardMove>();

/** A fresh move into the card's column slides it in; a move that starts and ends in one column does not. */
function slideIn(el: HTMLElement | null, move: CardMove | undefined, column: BoardColumn): void {
  if (el === null || move === undefined || move.to !== column || slidFor.get(el) === move) return;
  slidFor.set(el, move);
  const duration = motionDuration(MOVE_MS);
  if (move.from === move.to || Date.now() - move.atUtcMs > FRESH_MOVE_MS || typeof el.animate !== 'function' || duration === 0) return;
  el.animate([{ opacity: 0, transform: 'translateY(-6px)' }, { opacity: 1, transform: 'none' }], { duration, easing: 'ease-out' });
}

const EMPTY_STRING_LIST: readonly string[] = Object.freeze([]);
const EMPTY_COLUMN_CARDS: readonly SessionCard[] = Object.freeze([]);
const NO_HOVER_MARK = (): HoverMark | undefined => undefined;

/** Pre-indexed dependency & status structures built once per `session.cards` reference in O(C + E_dep). */
export interface BoardCardIndex {
  readonly cardByCode: ReadonlyMap<string, SessionCard>;
  readonly cardsByCode: ReadonlyMap<string, readonly SessionCard[]>;
  readonly unmetDepsByCardId: ReadonlyMap<CardId, readonly string[]>;
  readonly dependencyEdges: readonly CardDependencyEdge[];
  readonly prereqsByCode: ReadonlyMap<string, readonly string[]>;
  readonly dependentsByCode: ReadonlyMap<string, readonly string[]>;
  readonly takenBackCards: readonly SessionCard[];
  readonly hasRunCards: boolean;
}

/** Builds all card lookup indices, unmet dependencies, and dependency adjacency maps in one O(C + E_dep) pass. */
export function buildBoardCardIndex(cards: readonly SessionCard[]): BoardCardIndex {
  const cardByCode = new Map<string, SessionCard>();
  const cardsByCode = new Map<string, SessionCard[]>();
  const takenBackCards: SessionCard[] = [];
  let hasRunCards = false;

  for (const card of cards) {
    cardByCode.set(card.code, card);
    let holders = cardsByCode.get(card.code);
    if (holders === undefined) {
      holders = [];
      cardsByCode.set(card.code, holders);
    }
    holders.push(card);
    if (card.column === 'Done' && card.taken_back_delivery_id != null) {
      takenBackCards.push(card);
    }
    if (!hasRunCards && (card.column !== 'Backlog' || card.iteration > 0)) {
      hasRunCards = true;
    }
  }

  const unmetDepsByCardId = new Map<CardId, readonly string[]>();
  const dependencyEdges = cardEdges(cards);
  const prereqsByCode = new Map<string, string[]>();
  const dependentsByCode = new Map<string, string[]>();

  for (const card of cards) {
    if (card.depends_on_codes.length === 0) {
      unmetDepsByCardId.set(card.id, EMPTY_STRING_LIST);
      continue;
    }
    const unmet: string[] = [];
    for (const depCode of card.depends_on_codes) {
      const dep = cardByCode.get(depCode);
      if (dep !== undefined && dep.column !== 'Done') {
        unmet.push(depCode);
      }
    }
    unmetDepsByCardId.set(card.id, unmet.length === 0 ? EMPTY_STRING_LIST : unmet);
  }

  for (const edge of dependencyEdges) {
    let prereqs = prereqsByCode.get(edge.card_code);
    if (prereqs === undefined) {
      prereqs = [];
      prereqsByCode.set(edge.card_code, prereqs);
    }
    prereqs.push(edge.prerequisite_code);

    let dependents = dependentsByCode.get(edge.prerequisite_code);
    if (dependents === undefined) {
      dependents = [];
      dependentsByCode.set(edge.prerequisite_code, dependents);
    }
    dependents.push(edge.card_code);
  }

  return {
    cardByCode,
    cardsByCode,
    unmetDepsByCardId,
    dependencyEdges,
    prereqsByCode,
    dependentsByCode,
    takenBackCards,
    hasRunCards,
  };
}

function walkAdjacency(
  adjacency: ReadonlyMap<string, readonly string[]>,
  startCode: string,
  target: Set<string>,
): void {
  const seen = new Set<string>();
  const stack: string[] = [startCode];
  for (let current = stack.pop(); current !== undefined; current = stack.pop()) {
    const neighbors = adjacency.get(current);
    if (neighbors === undefined) continue;
    for (const next of neighbors) {
      if (!seen.has(next)) {
        seen.add(next);
        target.add(next);
        stack.push(next);
      }
    }
  }
}

/** O(V_rel + E_rel) hover highlighter matching `hoverMarks(cardEdges(cards), hovered)` without rebuilding edges. */
export function computeHoverMarksFromIndex(
  index: BoardCardIndex,
  hovered: string | null,
): (code: string) => HoverMark | undefined {
  if (hovered === null) return NO_HOVER_MARK;
  const related = new Set<string>([hovered]);
  walkAdjacency(index.prereqsByCode, hovered, related);
  walkAdjacency(index.dependentsByCode, hovered, related);
  return (code: string): HoverMark => (related.has(code) ? 'related' : 'dimmed');
}

export interface UnchosenPrereqPair {
  readonly cardCode: string;
  readonly prereqCode: string;
}

/** O(C + P * D) unchosen prerequisite finder matching BoardView's select-gate warning rule. */
export function computeUnchosenPrereqs(
  cards: readonly SessionCard[],
  cardsByCode: ReadonlyMap<string, readonly SessionCard[]>,
  chosenSet: ReadonlySet<CardId>,
): readonly UnchosenPrereqPair[] {
  if (chosenSet.size === 0) return [];
  const pairs: UnchosenPrereqPair[] = [];
  for (const card of cards) {
    if (!chosenSet.has(card.id) || card.depends_on_codes.length === 0) continue;
    for (const prereqCode of card.depends_on_codes) {
      const holders = cardsByCode.get(prereqCode);
      if (
        holders !== undefined &&
        holders.length > 0 &&
        !holders.some((d) => d.column === 'Done') &&
        !holders.some((d) => chosenSet.has(d.id))
      ) {
        pairs.push({ cardCode: card.code, prereqCode });
      }
    }
  }
  return pairs;
}

export function BoardView(props: SessionViewProps): ReactElement {
  const openDetail = useContext(CardDetailContext);
  const { session, agents, onSelectTurn, onOpenView } = props;
  const { t } = useI18n();

  const errorMessage = useSessionStore((state) => state.errorMessage);
  const ownerRouteRefusal = useSessionStore((state) => state.ownerRouteRefusal);
  const client = useSessionStore((state) => state.client);
  const moves = useSessionStore((state) => state.cardMoves[session.id]);
  const cardsIndex = useMemo<BoardCardIndex>(() => buildBoardCardIndex(session.cards), [session.cards]);
  const cardFailures: Readonly<Partial<Record<string, FailureInfo>>> = session.card_failures ?? {};
  const { hasRunCards, takenBackCards } = cardsIndex;
  const [testRunsState, setTestRunsState] = useState<{ readonly sessionId: SessionId; readonly updatedAt: number; readonly runs: readonly TestRunReport[] }>({ sessionId: session.id, updatedAt: 0, runs: [] });
  useEffect(() => {
    const getTests = client?.getSessionTestResults;
    if (!hasRunCards || getTests === undefined) return undefined;
    let cancelled = false;
    void getTests(session.id).then((res) => {
      if (!cancelled) setTestRunsState({ sessionId: session.id, updatedAt: session.updated_at_utc_ms, runs: res.runs });
    }).catch(() => undefined);
    return (): void => { cancelled = true; };
  }, [client, hasRunCards, session.id, session.updated_at_utc_ms]);
  const testRunsByCardId = useMemo(() => {
    const map = new Map<CardId, TestRunReport[]>();
    if (testRunsState.sessionId !== session.id) return map;
    for (const run of testRunsState.runs) {
      if (run.card_id == null) continue;
      const list = map.get(run.card_id);
      if (list !== undefined) list.push(run);
      else map.set(run.card_id, [run]);
    }
    return map;
  }, [testRunsState, session.id]);
  const projects = useProjectStore((state) => state.projects);
  const project = useMemo(() => projects.find((p) => p.id === session.project_id), [projects, session.project_id]);
  const folderLabelById = useMemo(() => new Map((project?.linked_folders ?? []).map((f) => [f.id, f.label])), [project]);
  // No bindings, or an empty list, means every folder of the project.
  const bound = session.folder_bindings?.length ?? 0;
  const severalFolders = (bound > 0 ? bound : (project?.linked_folders.length ?? 0)) > 1;
  // Where each Done card's work stands on its target branch, from the delivery status the header reads.
  const deliveryFolders = useDeliveryFolders(session.id);
  const writableScopedFolders = useMemo<readonly LinkedFolder[]>(() => {
    const folders = project?.linked_folders ?? [];
    const scoped = new Set((session.folder_bindings ?? []).map((b) => b.folder_id));
    return folders.filter((f) => f.access === 'ReadWrite' && (scoped.size === 0 || scoped.has(f.id)));
  }, [project, session.folder_bindings]);
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [agentFilter, setAgentFilter] = useState<string>('ALL');
  const [tagFilter, setTagFilter] = useState<string>('ALL');
  const [roundFilter, setRoundFilter] = useState<string>('ALL');
  const [takenBackOnly, setTakenBackOnly] = useState<boolean>(false);
  // The card dialog: `card: null` creates a Backlog card.
  const [editing, setEditing] = useState<{ readonly card: SessionCard | null } | null>(null);
  const [returning, setReturning] = useState<{ readonly card: SessionCard; readonly initialComment: string } | null>(null);
  const [deleting, setDeleting] = useState<SessionCard | null>(null);
  const [dragging, setDragging] = useState<SessionCard | null>(null);
  const dragLook = useDragLook<HTMLDivElement>();
  const [chatCardBusyId, setChatCardBusyId] = useState<CardId | null>(null);
  // A refusal shows in the open dialog, else in the banner.
  const bannerMessage = editing !== null ? null : (errorMessage ?? ownerRouteRefusal);
  // Back to Backlog: what is being sent (a card id, or 'all') and the refusal it got.
  const [backlogBusy, setBacklogBusy] = useState<string | null>(null);
  const [backlogError, setBacklogError] = useState<{ readonly key: string; readonly text: RefusalText } | null>(null);
  // The retry of a blocked merge: the card being tried and the refusal it got.
  const [mergeBusy, setMergeBusy] = useState<CardId | null>(null);
  const [mergeError, setMergeError] = useState<{ readonly cardId: CardId; readonly text: string } | null>(null);
  // A session that ended any way but Completed, or used all its rounds, runs nothing more: its
  // cards cannot be redone. The limit is the daemon's: the launch's, else the flow's, else 1.
  const snapshot = session.launch_snapshot;
  const maxRounds = snapshot == null ? null : (snapshot.max_rounds ?? snapshot.flow.settings?.max_rounds ?? 1);
  const canRedo = !SESSION_ENDED_FOR_GOOD.has(session.status) && hasRoundLeft(session.current_round, maxRounds);
  const sendToBacklog = (key: string, cardIds?: readonly CardId[]): void => {
    setBacklogBusy(key);
    setBacklogError(null);
    void useSessionStore.getState().sendTakenBackToBacklog(session.id, cardIds).then((refused) => {
      setBacklogBusy(null);
      if (refused !== null) setBacklogError({ key, text: refused });
    });
  };
  const backlogErrorLine = (key: string): ReactElement | null => (backlogError?.key === key ? (
    <p role="alert" data-testid={`board-backlog-error-${key}`} className="mt-1.5 text-2xs text-status-error">
      {formatRefusal(backlogError.text)}
      {backlogError.text.detail !== null ? <span className="block text-muted-foreground">{backlogError.text.detail}</span> : null}
    </p>
  ) : null);

  const pendingByCard = useQuestionStore(selectPendingByCard(session.id));
  const answerContext = useContext(AnswerContext);
  // The card's panel opens with the focus on its first question.
  const openQuestions = (card: SessionCard): void => {
    answerContext?.focusQuestion(selectCardQuestions(session.id, card.id)(useQuestionStore.getState()).find(isQuestionPending)?.id ?? null);
    useSessionStore.getState().openCardDiff(session.id, card.id);
  };

  const retryMerge = (card: SessionCard): void => {
    setMergeBusy(card.id);
    setMergeError(null);
    void useSessionStore.getState().retryCardMerge(session.id, card.id).then((refused) => {
      setMergeBusy(null);
      if (refused !== null) setMergeError({ cardId: card.id, text: refused });
    });
  };

  const acceptChatDraft = (card: SessionCard): void => {
    setChatCardBusyId(card.id);
    void useSessionStore.getState().updateCard(session.id, card.id, { chat_draft: false }).then((saved) => {
      setChatCardBusyId(null);
      if (saved !== null) void useSessionStore.getState().loadGates();
    });
  };

  const dismissChatReturn = (card: SessionCard): void => {
    setChatCardBusyId(card.id);
    void useSessionStore.getState().updateCard(session.id, card.id, { dismiss_chat_return: true }).finally(() => {
      setChatCardBusyId(null);
    });
  };

  // One clock for the whole Board: the time cards have been in their column moves once a minute.
  const [nowMs, setNowMs] = useState<number>(() => Date.now());
  useEffect(() => {
    const tick = setInterval(() => { setNowMs(Date.now()); }, 60_000);
    return (): void => { clearInterval(tick); };
  }, []);
  const gates = useSessionStore((state) => state.gates);
  const gateNotice = useSessionStore((state) => state.gateNotice);
  // The ticks belong to one select gate: a new one starts with no card chosen.
  const [chosen, setChosen] = useState<{ readonly gateId: string | null; readonly ids: readonly CardId[] }>({ gateId: null, ids: [] });
  const [busyGateId, setBusyGateId] = useState<string | null>(null);
  const [sendBack, setSendBack] = useState<{ readonly cardId: CardId; readonly note: string } | null>(null);
  const [hovered, setHovered] = useState<string | null>(null);
  const hoverOf = useMemo(
    () => computeHoverMarksFromIndex(cardsIndex, hovered),
    [cardsIndex, hovered],
  );
  const { sessionGates, selectGate, gateByCardId } = useMemo(() => {
    const forSession: OpenGate[] = [];
    let firstSelect: OpenGate | null = null;
    const byCard = new Map<CardId, OpenGate>();
    for (const gate of gates ?? []) {
      if (gate.session_id !== session.id) continue;
      forSession.push(gate);
      if (firstSelect === null && gate.kind === 'select_items') {
        firstSelect = gate;
      }
      if (gate.card_id != null && !byCard.has(gate.card_id)) {
        byCard.set(gate.card_id, gate);
      }
    }
    return { sessionGates: forSession, selectGate: firstSelect, gateByCardId: byCard };
  }, [gates, session.id]);
  const selectGateId = selectGate?.gate_id ?? null;
  const chosenCardIds = useMemo<readonly CardId[]>(
    () => (chosen.gateId === selectGateId ? chosen.ids : EMPTY_STRING_LIST),
    [chosen, selectGateId],
  );
  const chosenSet = useMemo<ReadonlySet<CardId>>(() => new Set(chosenCardIds), [chosenCardIds]);
  // The daemon's rule and words: a chosen card waits for a card that is on the board, not Done
  // and not chosen (also while that card is being worked on).
  const unchosenPrereqs = useMemo<readonly string[]>(
    () =>
      computeUnchosenPrereqs(session.cards, cardsIndex.cardsByCode, chosenSet).map(
        ({ cardCode, prereqCode }) => t('board.prereq', { card: cardCode, code: prereqCode }),
      ),
    [session.cards, cardsIndex.cardsByCode, chosenSet, t],
  );
  const workedNow = useMemo<ReadonlySet<string> | null>(
    () => (session.active_nodes == null ? null : new Set(session.active_nodes.flatMap((n) => n.card_ids))),
    [session.active_nodes],
  );
  const running = useRunningInvocations(session.id);
  // The boards of the sessions inside, and the card the Board and the graph's card strips share.
  const nested = useNestedBoards(session, agents);
  const focusedCode = useSessionStore((state) => state.boardCardFocus[session.id] ?? null);
  useEffect(() => {
    void useSessionStore.getState().loadGates();
    return (): void => { useSessionStore.getState().clearGateNotice(); };
  }, []);
  /** Sends one decision at a time per gate; its buttons stay disabled until the daemon answers. */
  const decideOnBoard = (gate: OpenGate, decision: GateDecision): Promise<boolean> => {
    setBusyGateId(gate.gate_id);
    return useSessionStore.getState().decideGate(gate, decision).finally(() => {
      setBusyGateId(null);
    });
  };

  const waveByCardId = useMemo<ReadonlyMap<CardId, number>>(
    () => computeCardWaves(session.cards),
    [session.cards],
  );

  const cardProducingTurn = useMemo<SessionTurn | undefined>(
    () => findFirstCardProducingTurn(session, agents),
    [session, agents],
  );

  const distinctAgents = useMemo<readonly string[]>(() => {
    const names = new Set<string>();
    for (const card of session.cards) {
      if (
        card.assigned_agent_name !== null &&
        card.assigned_agent_name !== undefined &&
        card.assigned_agent_name.length > 0
      ) {
        names.add(card.assigned_agent_name);
      }
    }
    return Array.from(names).sort();
  }, [session.cards]);

  const distinctTags = useMemo<readonly string[]>(() => {
    const tags = new Set<string>();
    for (const card of session.cards) {
      for (const tag of card.tags) {
        tags.add(tag);
      }
    }
    return Array.from(tags).sort();
  }, [session.cards]);

  const distinctRounds = useMemo<readonly number[]>(() => {
    const rounds = new Set<number>();
    for (const card of session.cards) {
      rounds.add(card.round);
    }
    return Array.from(rounds).sort((a, b) => a - b);
  }, [session.cards]);

  const filteredCards = useMemo<readonly SessionCard[]>(() => {
    const needle = searchQuery.trim().toLowerCase();
    return session.cards.filter((card) => {
      if (needle.length > 0) {
        const matchesTitle = card.title.toLowerCase().includes(needle);
        const matchesCode = card.code.toLowerCase().includes(needle);
        if (!matchesTitle && !matchesCode) {
          return false;
        }
      }
      if (agentFilter !== 'ALL' && card.assigned_agent_name !== agentFilter) {
        return false;
      }
      if (tagFilter !== 'ALL' && !card.tags.includes(tagFilter)) {
        return false;
      }
      if (roundFilter !== 'ALL' && String(card.round) !== roundFilter) {
        return false;
      }
      return !takenBackOnly || card.taken_back_delivery_id != null;
    });
  }, [session.cards, searchQuery, agentFilter, tagFilter, roundFilter, takenBackOnly]);

  const cardsByColumn = useMemo<ReadonlyMap<BoardColumn, readonly SessionCard[]>>(() => {
    const map = new Map<BoardColumn, SessionCard[]>();
    for (const card of filteredCards) {
      let bucket = map.get(card.column);
      if (bucket === undefined) {
        bucket = [];
        map.set(card.column, bucket);
      }
      bucket.push(card);
    }
    return map;
  }, [filteredCards]);

  // A person moves a card only back to the Backlog; the run moves it everywhere else.
  const startDrag = (event: DragEvent<HTMLDivElement>, card: SessionCard): void => {
    if (card.column === 'Done') {
      event.preventDefault();
      toast.warning('A Done card stays Done', { description: 'Its work is finished; add a new card for anything more.' });
      return;
    }
    event.dataTransfer.setData('text/plain', card.code);
    setDragging(card);
    dragLook.onDragStart(event);
  };
  const dropOn = (column: BoardColumn): void => {
    const card = dragging;
    setDragging(null);
    // A drop on the card's own column is the cancel gesture.
    if (card === null || card.column === column) return;
    if (column === 'Backlog') setReturning({ card, initialComment: card.pending_chat_return ?? '' });
    else toast.warning(t('board.onlyBacklog'), { description: t('board.onlyBacklogHint') });
  };

  if (nested.scope === 'all') return <AllBoardsView nested={nested} />;
  return (
    <div
      data-testid="session-view-board"
      className="min-w-0 space-y-4 px-4 pt-2 pb-6 text-foreground"
    >
      <BoardScopeToggle nested={nested} />
      {/* Filter bar */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <div className="relative">
            <Icon name="search" className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <input
              {...part('field')}
              type="text"
              value={searchQuery}
              onChange={(e) => {
                setSearchQuery(e.target.value);
              }}
              placeholder={t('board.search')}
              className={`${FIELD_CLASS} w-56 pl-8`}
            />
          </div>

          <select
            {...part('field')}
            aria-label={t('board.filterAgent')}
            value={agentFilter}
            onChange={(e) => {
              setAgentFilter(e.target.value);
            }}
            className={FIELD_CLASS}
          >
            <option value="ALL">{t('board.allAgents')}</option>
            {distinctAgents.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </select>

          <select
            {...part('field')}
            aria-label={t('board.filterTag')}
            value={tagFilter}
            onChange={(e) => {
              setTagFilter(e.target.value);
            }}
            className={FIELD_CLASS}
          >
            <option value="ALL">{t('board.allTags')}</option>
            {distinctTags.map((tag) => (
              <option key={tag} value={tag}>
                {tag}
              </option>
            ))}
          </select>

          <select
            {...part('field')}
            aria-label={t('board.filterRound')}
            value={roundFilter}
            onChange={(e) => {
              setRoundFilter(e.target.value);
            }}
            className={`${FIELD_CLASS} tabular-nums`}
          >
            <option value="ALL">{t('board.allRounds')}</option>
            {distinctRounds.map((round) => (
              <option key={round} value={String(round)}>
                {t('session.round', { round })}
              </option>
            ))}
          </select>

          {takenBackCards.length > 0 || takenBackOnly ? (
            <Button variant="ghost" size="sm" testId="board-filter-taken-back" ariaPressed={takenBackOnly} onClick={() => { setTakenBackOnly((on) => !on); }} className={takenBackOnly ? 'bg-primary/14' : undefined}>
              {t('board.takenBack')} <span className="tabular-nums text-muted-foreground">{String(takenBackCards.length)}</span>
            </Button>
          ) : null}
          {canRedo && takenBackCards.length > 1 ? (
            <Button variant="ghost" size="sm" testId="board-backlog-all" disabled={backlogBusy !== null} onClick={() => { sendToBacklog('all'); }}>
              <Icon name="rotate-ccw" />
              {t('board.allTakenBackToBacklog', { backlog: t('board.column.backlog') })}
            </Button>
          ) : null}
        </div>

        <Button variant="secondary" testId="board-add-card-toggle" onClick={() => { setEditing({ card: null }); }}>
          <Icon name="plus" />
          {t('board.addCard')}
        </Button>
      </div>

      {backlogErrorLine('all')}

      {bannerMessage !== null ? (
        <ErrorBanner
          title={t('board.actionFailed')}
          messages={[bannerMessage]}
          onDismiss={() => {
            useSessionStore.getState().clearError();
          }}
          testId="board-error-banner"
          dismissTestId="board-error-dismiss"
        />
      ) : null}

      {gateNotice !== null && sessionGates.some((g) => g.gate_id === gateNotice.gateId) ? (
        <p role="status" data-testid="gate-notice" className="text-xs text-muted-foreground">{gateNotice.text}</p>
      ) : null}

      {selectGate !== null ? (
        <div data-testid="board-select-gate" className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border border-status-warning/30 bg-status-warning/10 px-3.5 py-2 text-xs">
          <p className="min-w-0 flex-1 text-foreground">
            {selectGate.prompt}{' '}
            <span className="tabular-nums text-muted-foreground">{t('board.chosen', { count: chosenCardIds.length })}</span>
          </p>
          <Button
            variant="primary"
            size="sm"
            testId="board-select-gate-submit"
            disabled={chosenCardIds.length === 0 || busyGateId === selectGate.gate_id}
            onClick={() => {
              void decideOnBoard(selectGate, { decision: 'select', item_ids: [...chosenCardIds] }).then((ok) => {
                if (ok) setChosen({ gateId: null, ids: [] });
              });
            }}
          >
            {t('board.startChosen')}
          </Button>
          {unchosenPrereqs.length > 0 ? <p data-testid="board-select-gate-warning" className="basis-full text-status-warning">{unchosenPrereqs.map((line, i) => <span key={`${String(i)}-${line}`} className="block">{line}</span>)}</p> : null}
        </div>
      ) : null}

      {session.cards.length === 0 ? (
        <div
          data-testid="board-empty-state"
          className="flex flex-wrap items-center gap-x-3 gap-y-2"
        >
          <p className="text-mid text-muted-foreground">
            {t('board.empty')}
          </p>
          {cardProducingTurn !== undefined ? (
            <Button
              variant="secondary"
              size="sm"
              testId="board-empty-open-planning-turn"
              onClick={() => {
                onSelectTurn(cardProducingTurn.id);
                onOpenView('turn');
              }}
            >
              {t('board.goToCardTurn')}
              <Icon name="arrow-right" />
            </Button>
          ) : null}
        </div>
      ) : null}

      {/* Lanes */}
      <div className="relative grid min-w-0 grid-cols-[repeat(6,minmax(9rem,1fr))] gap-2.5 overflow-x-auto">
        {ALL_BOARD_COLUMNS.map((column) => {
          const columnCards = cardsByColumn.get(column) ?? EMPTY_COLUMN_CARDS;
          // While a card is dragged only the Backlog shows itself as a target.
          const target = dragging !== null && column === 'Backlog';
          return (
            <div
              {...part('board-column', { state: target ? 'drop-target' : undefined })}
              key={column}
              data-testid={`board-col-${column}`}
              onDragOver={(e) => { if (dragging !== null) e.preventDefault(); }}
              onDrop={(e) => { e.preventDefault(); dropOn(column); }}
              className={`flex min-w-0 flex-col rounded-lg bg-muted/40 transition-[outline-color] ${target ? 'outline-1 outline-offset-2 outline-dashed outline-primary/60' : 'outline-transparent'}`}
            >
              <div className="flex items-baseline gap-2 px-3 pt-2.5 pb-1">
                <span {...part('board-column-title')} className="text-xs font-medium text-foreground">
                  {formatBoardColumnLabel(column)}
                </span>
                <span className="text-xs tabular-nums text-muted-foreground">
                  {String(columnCards.length)}
                </span>
              </div>

              <div className="flex-1 space-y-2 p-2">
                {columnCards.map((card) => {
                  const wave = waveByCardId.get(card.id) ?? 1;
                  const unmetDeps = cardsIndex.unmetDepsByCardId.get(card.id) ?? EMPTY_STRING_LIST;
                  const reviewGate = gateByCardId.get(card.id) ?? null;
                  const reviewBusy = reviewGate !== null && busyGateId === reviewGate.gate_id;
                  const isChosen = chosenSet.has(card.id);
                  const heldForRound = card.column === 'Backlog' && card.chosen_for_round === true;
                  const move = moves?.[card.id];
                  const light = cardLight(card, session.status, workedNow);
                  // The reason and comment of the card's last move stay while it went back for something.
                  const reason = move?.to === card.column ? (move.reason ?? null) : null;
                  const showMove = reason !== null && (card.column === 'Blocked' || SENT_BACK_REASONS.has(reason));
                  // Each fact shows once there is something to show: a card that never ran shows none.
                  const ran = card.column !== 'Backlog' || card.iteration > 1 || card.total_tokens > 0;
                  const entered = card.column_entered_at_utc_ms ?? null;
                  // The column is the heading already: the line shows the loop and the time alone; the
                  // sentence is its name, and the title adds the tokens, shown nowhere else.
                  const loop = ran && card.max_iterations > 1 ? t('board.loop', { n: card.iteration, max: card.max_iterations }) : null;
                  const age = entered === null ? null : columnAge(entered, nowMs);
                  const ageSentence = age === null ? null : t('board.columnFor', { column: formatBoardColumnLabel(card.column), age });
                  const tokens = card.total_tokens > 0 ? `${formatTokensCompact(card.total_tokens)} tok` : null;
                  const lineTitle = [ageSentence, tokens].filter((piece) => piece !== null).join(' · ');
                  const kindLabel = formatCardKindLabel(card.kind);
                  const isIntegration = card.kind === 'integration';
                  const cardTestRuns = testRunsByCardId.get(card.id) ?? [];
                  const cardFailure = cardFailures[card.id];
                  const showMenu = card.column === 'Backlog'
                    ? !isChosen
                    : (card.column !== 'Done' && !isIntegration) || cardHasDiff(card);
                  return (
                    <div
                      {...part('board-card', { state: dragging?.id === card.id ? dragLook.dragState : undefined })}
                      key={card.id}
                      ref={(el) => { slideIn(el, move, card.column); }}
                      data-testid={`board-card-${card.code}`}
                      data-hover={hoverOf(card.code)}
                      data-focused={focusedCode === card.code ? 'true' : undefined}
                      draggable={card.column !== 'Backlog' && !isIntegration}
                      onDragStart={(e) => { startDrag(e, card); }}
                      onDragEnd={() => { setDragging(null); dragLook.onDragEnd(); }}
                      onMouseEnter={() => { setHovered(card.code); }}
                      onMouseLeave={() => { setHovered(null); }}
                      onClick={(e) => {
                        useSessionStore.getState().focusBoardCard(session.id, card.code);
                        // A click on one of the card's own controls stays with that control.
                        const control = e.target instanceof Element ? e.target.closest('button,input,a,summary,textarea,select,label,details') : null;
                        if (control === null || control === e.currentTarget) openDetail?.(card.id);
                      }}
                      // The card owns the ink (a theme may set the part's `color`): its texts inherit
                      // it, the quiet ones as a softer share of it, so a recoloured card keeps them.
                      className={`relative rounded-lg bg-card p-3 text-xs text-card-foreground shadow-card transition-[opacity,box-shadow] ${HOVER_CLASS[hoverOf(card.code) ?? 'none']}${focusedCode === card.code ? ' ring-2 ring-primary/50' : ''}`}
                    >
                      <div className="flex items-center justify-between">
                        <span className="flex items-center gap-1.5 font-mono text-2xs tabular-nums text-current/72">
                          {selectGate !== null && card.column === 'Backlog' && card.chat_draft !== true ? (
                            <input
                              {...part('checkbox', { state: { checked: isChosen } })}
                              type="checkbox"
                              aria-label={t('board.choose', { code: card.code })}
                              data-testid={`board-choose-${card.code}`}
                              checked={isChosen}
                              onChange={() => {
                                setChosen({ gateId: selectGateId, ids: isChosen ? chosenCardIds.filter((id) => id !== card.id) : [...chosenCardIds, card.id] });
                              }}
                              className="size-3.5 accent-primary"
                            />
                          ) : null}
                          {card.code}
                        </span>
                        <span data-testid={`board-card-light-${card.code}`} data-tone={light.tone} role="img" aria-label={t(light.label)} title={t(light.label)} className={`size-2 rounded-full ${LIGHT_CLASS[light.tone]}`} />
                      </div>

                      <h4 className="mt-1.5 text-xs font-medium leading-snug">
                        {openDetail === null ? card.title : (
                          <button {...part('link')} type="button" data-testid={`board-card-open-${card.code}`} onClick={() => { openDetail(card.id); }} className="cursor-pointer text-left hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                            {card.title}
                          </button>
                        )}
                      </h4>

                      {card.acceptance_criteria !== null &&
                      card.acceptance_criteria !== undefined &&
                      card.acceptance_criteria.trim().length > 0 ? (
                        <details className="mt-1.5 text-2xs leading-snug text-current/72">
                          <summary {...part('button', { variant: 'ghost', size: 'xs' })} className="cursor-pointer tabular-nums">{acceptanceCount(card.acceptance_criteria)}</summary>
                          <p data-testid={`board-card-ac-${card.code}`} className="mt-1 whitespace-pre-line">{card.acceptance_criteria}</p>
                        </details>
                      ) : null}
                      <CardChildHistory code={card.code} runs={nested.runsByCard.get(card.code)} open={focusedCode === card.code} />

                      {showMove ? (
                        <div {...part('well')} data-testid={`board-card-move-${card.code}`} className="mt-2 rounded-md bg-muted/50 px-2 py-1.5 text-2xs leading-snug">
                          <p className={card.column === 'Blocked' ? 'font-medium text-status-error' : 'font-medium text-foreground'}>{moveReasonWords(reason)}</p>
                          {move?.comment != null ? <p className="text-muted-foreground">{move.comment}</p> : null}
                          {reason === 'merge_blocked' ? <p className="text-muted-foreground">{t('board.mergeRetried')}</p> : null}
                        </div>
                      ) : reason !== null && lastMoveAddsSomething(reason, move?.comment ?? null) ? (
                        <p data-testid={`board-card-last-move-${card.code}`} className="mt-1.5 text-2xs leading-snug text-current/72">
                          {moveReasonWords(reason)}{move?.comment != null ? ` · ${move.comment}` : ''}
                        </p>
                      ) : null}
                      {/* A card whose work failed says why, the whole reason on hover. */}
                      {cardFailure !== undefined ? (
                        <FailureReasonLine failure={cardFailure} testId={`board-card-failure-${card.code}`} className="mt-1.5" />
                      ) : null}

                      <div className="mt-2 flex flex-wrap gap-1">
                        {(pendingByCard[card.id] ?? 0) > 0 ? (
                          <button
                            {...part('chip', { tone: 'warning' })}
                            type="button"
                            data-testid={`board-card-question-${card.code}`}
                            onClick={() => { openQuestions(card); }}
                            className={`${PILL_CLASS} cursor-pointer bg-status-warning/14 font-medium text-status-warning transition-colors hover:bg-status-warning/22 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50`}
                          >
                            {t('board.waitsForAnswer')}
                          </button>
                        ) : null}
                        {kindLabel !== null ? <Badge tone="neutral" testId={`board-card-kind-${card.code}`}>{kindLabel}</Badge> : null}
                        {card.qa_not_passed_flag === true ? <Badge tone="danger" testId={`board-card-qa-${card.code}`}>{t('board.light.qaNotPassed')}</Badge> : null}
                        {card.sent_back_count > 0 ? (
                          <Badge tone="warning" testId={`board-card-sent-back-${card.code}`}>{t('board.sendBack.done')} <span className="tabular-nums">{String(card.sent_back_count)}</span></Badge>
                        ) : null}
                        {card.auto_approved === true ? (
                          <Badge tone="warning" variant="outline" testId={`board-card-auto-approved-${card.code}`} title={t('board.autoApprovedHint')} className="gap-1">
                            <Icon name="zap" className="size-2.5" aria-hidden="true" />
                            {t('board.autoApproved')}
                          </Badge>
                        ) : null}
                        {card.column === 'Done' && card.taken_back_delivery_id != null ? (
                          <Badge tone="warning" testId={`board-card-taken-back-${card.code}`} title={t('board.takenBackHint')}>{t('board.takenBackOne')}</Badge>
                        ) : null}
                        {isWaitingToResume(session, card) ? (
                          <span
                            data-testid={`board-card-waiting-${card.code}`}
                            className={`${PILL_CLASS} bg-status-warning/14 font-medium text-status-warning`}
                          >
                            {t('board.waitingToResume')}
                          </span>
                        ) : null}
                        {card.column === 'Backlog' && card.chat_draft === true ? (
                          <span
                            data-testid={`board-card-chat-draft-${card.code}`}
                            className={`${PILL_CLASS} bg-status-warning/14 font-medium text-status-warning`}
                          >
                            {t('board.chatDraft')}
                          </span>
                        ) : card.column === 'Backlog' ? (
                          <span
                            data-testid={`board-card-wave-${card.code}`}
                            className={`${PILL_CLASS} bg-status-running/14 font-medium text-status-running`}
                          >
                            {t('board.wave', { n: wave })}
                          </span>
                        ) : null}
                        {card.tags.map((tag) => (
                          <span
                            key={tag}
                            className={`${PILL_CLASS} bg-secondary text-secondary-foreground`}
                          >
                            {tag}
                          </span>
                        ))}
                        {severalFolders && card.folder_id ? (
                          <span data-testid={`board-card-folder-${card.code}`} className={`inline-flex items-center gap-1 ${PILL_CLASS} bg-primary/14 font-medium text-foreground`}>
                            <Icon name="folder" className="size-2.5" aria-hidden="true" />{folderLabelById.get(card.folder_id) ?? card.folder_id}
                          </span>
                        ) : null}
                        {card.group_id ? (
                          <span data-testid={`board-card-group-id-${card.code}`} className={`inline-flex items-center gap-1 ${PILL_CLASS} bg-status-accent/14 font-medium text-status-accent`}>
                            <Icon name="link-2" className="size-2.5" aria-hidden="true" />{card.group_id}
                          </span>
                        ) : null}
                      </div>

                      {unmetDeps.length > 0 ? (
                        <div
                          data-testid={`board-card-blocked-deps-${card.code}`}
                          className={`mt-1.5 inline-flex items-center gap-1 ${PILL_CLASS} bg-status-warning/14 font-medium text-status-warning`}
                        >
                          {t('session.stand.waitingOn', { name: unmetDeps.join(', ') })}
                        </div>
                      ) : null}

                      {(() => {
                        const retest = cardRetestLine(card);
                        if (retest === null) return null;
                        const tone = retest.state === 'failed' ? 'text-status-warning' : 'text-muted-foreground';
                        return <p data-testid={`board-card-retest-${card.code}`} data-retest={retest.state} className={`mt-1.5 truncate text-2xs ${tone}`} title={retest.text}>{retest.text}</p>;
                      })()}

                      {(() => {
                        const landing = cardLanding(session, card, deliveryFolders);
                        if (landing === null) return null;
                        const tone = landing.state === 'on' ? 'text-status-success' : landing.state === 'held' ? 'text-status-warning' : 'text-muted-foreground';
                        return <p data-testid={`board-card-landing-${card.code}`} data-landing={landing.state} className={`mt-1.5 truncate text-2xs tabular-nums ${tone}`} title={landing.text}>{landing.text}</p>;
                      })()}

                      {loop !== null || age !== null || card.assigned_agent_name != null ? (
                        <div data-testid={`board-card-facts-${card.code}`} className="mt-2.5 flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-2xs text-muted-foreground">
                          {/* A live line takes a row of its own: beside the loop it had room for one word. */}
                          <LiveActivityLine sessionId={session.id} invocationId={light.tone === 'running' ? runningInvocationOf(running, { cardId: card.id }) : null} widthClassName="basis-full" withAction={false}>
                            <span className="min-w-0 truncate">{card.assigned_agent_name ?? ''}</span>
                          </LiveActivityLine>
                          <span data-testid={`board-card-line-${card.code}`} className="ml-auto shrink-0 tabular-nums" {...(lineTitle === '' ? {} : { title: lineTitle })}>
                            {loop}
                            {loop !== null && age !== null ? ' · ' : null}
                            {age === null ? null : <><span aria-hidden="true">{age}</span><span className="sr-only">{ageSentence}</span></>}
                          </span>
                        </div>
                      ) : null}

                      {cardTestRuns.length > 0 ? (
                        <div className="mt-2 border-t border-border pt-2">
                          <TestResultsPanel runs={cardTestRuns} compact testIdPrefix={`board-card-tests-${card.code}`} />
                        </div>
                      ) : null}

                      {reviewGate !== null && reviewGate.kind !== 'approve_card' && sendBack?.cardId === card.id ? (
                        <form
                          className="mt-2 flex gap-1.5"
                          onSubmit={(event) => {
                            event.preventDefault();
                            void decideOnBoard(reviewGate, { decision: 'send_back', note: sendBack.note.trim() }).then((ok) => {
                              if (ok) setSendBack(null);
                            });
                          }}
                        >
                          <input
                            {...part('field')}
                            aria-label={t('board.whatChangesIn', { code: card.code })}
                            data-testid={`board-send-back-note-${card.code}`}
                            value={sendBack.note}
                            autoFocus
                            onChange={(e) => { setSendBack({ cardId: card.id, note: e.target.value }); }}
                            placeholder={t('board.whatChanges')}
                            className={`${FIELD_CLASS} h-7 min-w-0 flex-1 text-xs`}
                          />
                          <Button type="submit" variant="secondary" size="xs" testId={`board-send-back-submit-${card.code}`} disabled={reviewBusy}>{t('turn.send')}</Button>
                        </form>
                      ) : null}
                      {card.pending_chat_return != null && card.column !== 'Backlog' && card.column !== 'Done' ? (
                        <div
                          data-testid={`board-chat-return-request-${card.code}`}
                          className="mt-2 space-y-1.5 rounded-md border border-status-warning/30 bg-status-warning/10 px-2.5 py-2 text-2xs leading-snug"
                        >
                          <p className="font-medium text-foreground">
                            {t('board.chatReturn', { backlog: t('board.column.backlog') })}
                          </p>
                          {card.pending_chat_return.trim().length > 0 ? (
                            <p className="text-muted-foreground">{card.pending_chat_return}</p>
                          ) : null}
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Button
                              variant="secondary"
                              size="xs"
                              testId={`board-confirm-chat-return-${card.code}`}
                              disabled={chatCardBusyId === card.id}
                              onClick={() => { setReturning({ card, initialComment: card.pending_chat_return ?? '' }); }}
                            >
                              {`${t('board.return')}…`}
                            </Button>
                            <Button
                              variant="ghost"
                              size="xs"
                              testId={`board-dismiss-chat-return-${card.code}`}
                              disabled={chatCardBusyId === card.id}
                              onClick={() => { dismissChatReturn(card); }}
                            >
                              {t('board.keepRunning')}
                            </Button>
                          </div>
                        </div>
                      ) : null}

                      <div className="mt-2 flex flex-wrap items-center justify-between gap-1.5">
                        {card.column === 'Backlog' && card.chat_draft === true ? (
                          <Button
                            variant="secondary"
                            size="xs"
                            testId={`board-accept-draft-${card.code}`}
                            disabled={chatCardBusyId === card.id}
                            onClick={() => { acceptChatDraft(card); }}
                          >
                            {t('board.accept')}
                          </Button>
                        ) : reviewGate !== null && reviewGate.kind === 'approve_card' ? (
                          <Button
                            variant="secondary"
                            size="xs"
                            testId={`board-review-${card.code}`}
                            onClick={() => { useSessionStore.getState().openCardDiff(session.id, card.id); }}
                          >
                            {t('turn.review')}
                          </Button>
                        ) : reviewGate !== null ? (
                          <div className="flex items-center gap-1">
                            <OfflineGuard control="card-approve">{(offline) => (
                              <Button
                                variant="secondary"
                                size="xs"
                                testId={`board-approve-${card.code}`}
                                disabled={reviewBusy || offline}
                                onClick={() => { void decideOnBoard(reviewGate, { decision: 'approve' }); }}
                                className="bg-status-success/14 text-status-success hover:bg-status-success/22 hover:text-status-success"
                              >
                                {t('board.approve')}
                              </Button>
                            )}</OfflineGuard>
                            {gateCanSendBack(reviewGate) ? (
                              <Button
                                variant="ghost"
                                size="xs"
                                testId={`board-send-back-${card.code}`}
                                disabled={reviewBusy}
                                onClick={() => { setSendBack({ cardId: card.id, note: '' }); }}
                              >
                                {t('board.sendBack')}
                              </Button>
                            ) : null}
                          </div>
                        ) : canRedo && card.column === 'Done' && card.taken_back_delivery_id != null ? (
                          <Button variant="ghost" size="xs" testId={`board-backlog-${card.code}`} disabled={backlogBusy !== null} onClick={() => { sendToBacklog(card.id, [card.id]); }}>
                            <Icon name="rotate-ccw" />
                            {t('board.backTo', { backlog: t('board.column.backlog') })}
                          </Button>
                        ) : card.column === 'Blocked' && reason === 'merge_blocked' ? (
                          <Button variant="ghost" size="xs" testId={`board-retry-merge-${card.code}`} disabled={mergeBusy === card.id} onClick={() => { retryMerge(card); }}>
                            <Icon name="rotate-ccw" />
                            {t('board.retryMerge')}
                          </Button>
                        ) : (
                          <span />
                        )}

                        {showMenu ? (
                          <ActionMenu ariaLabel={t('board.moreActions', { code: card.code })} testId={`board-card-menu-${card.code}`}>
                            {heldForRound ? (
                              <DropdownMenuItem testId={`board-return-${card.code}`} onSelect={() => { setReturning({ card, initialComment: card.pending_chat_return ?? '' }); }}>{t('board.takeOutOfRound')}</DropdownMenuItem>
                            ) : (
                              <>
                                {cardHasDiff(card) ? <DropdownMenuItem testId={`board-view-changes-${card.code}`} onSelect={() => { useSessionStore.getState().openCardDiff(session.id, card.id); }}>{t('board.viewChanges')}</DropdownMenuItem> : null}
                                {card.column === 'Backlog' ? <DropdownMenuItem testId={`board-edit-${card.code}`} onSelect={() => { setEditing({ card }); }}>{t('board.edit')}</DropdownMenuItem> : null}
                                {card.column === 'Backlog' && cardDeletable(card, session.cards) ? <DropdownMenuItem destructive testId={`board-delete-${card.code}`} onSelect={() => { setDeleting(card); }}>{t('summary.delete')}</DropdownMenuItem> : null}
                                {card.column !== 'Backlog' && card.column !== 'Done' && !isIntegration ? <DropdownMenuItem testId={`board-return-${card.code}`} onSelect={() => { setReturning({ card, initialComment: card.pending_chat_return ?? '' }); }}>{t('board.returnTo', { backlog: t('board.column.backlog') })}</DropdownMenuItem> : null}
                              </>
                            )}
                          </ActionMenu>
                        ) : null}
                      </div>
                      {mergeError?.cardId === card.id ? <p role="alert" data-testid={`board-retry-merge-error-${card.code}`} className="mt-1.5 text-2xs text-status-error">{mergeError.text}</p> : null}
                      {backlogErrorLine(card.id)}
                    </div>
                  );
                })}
              </div>
            </div>
          );
        })}
      </div>

      {editing !== null ? (
        <CardEditDialog session={session} agents={agents} card={editing.card} folders={writableScopedFolders} onClose={() => { setEditing(null); }} />
      ) : null}
      {returning !== null ? <ReturnDialog session={session} card={returning.card} initialComment={returning.initialComment} onClose={() => { setReturning(null); }} /> : null}
      {deleting !== null ? <DeleteCardDialog session={session} card={deleting} onClose={() => { setDeleting(null); }} /> : null}
    </div>
  );
}

export default BoardView;
