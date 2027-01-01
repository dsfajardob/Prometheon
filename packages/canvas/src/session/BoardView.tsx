import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { DragEvent, ReactElement } from 'react';
import { ALL_BOARD_COLUMNS } from '@prometheon/contracts';
import type {
  AgentProfile,
  BoardColumn,
  FailureInfo,
  CardDependencyEdge,
  CardId,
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
  ThemePartTone,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  computeCardWaves,
  hasRoundLeft,
  isQuestionPending,
  selectCardQuestions,
  selectPendingByCard,
  useProjectStore,
  useQuestionStore,
  useSessionStore,
} from '@prometheon/domain';
import type { RefusalText } from '@prometheon/domain';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  ErrorBanner,
  FIELD_CLASS,
  Icon,
  copyText,
  cn,
  part,
  toast,
  useDragLook,
  useI18n,
} from '@prometheon/ui';
import { formatBoardColumnLabel, formatRefusal } from './sessionFormatters';
import { cardEdges } from './PlanDependencyOverlay';
import type { HoverMark } from './PlanDependencyOverlay';
import { CardEditDialog } from './CardEditDialog';
import { useDeliveryFolders } from './cardLanding';
import { CardDetailContext } from './cardDetailContext';
import { useRunningInvocations } from './LiveActivityLine';
import { AnswerContext } from './AnswerGatePanel';
import { AllBoardsView, BoardScopeToggle, useNestedBoards } from './ChildFlowsPanel';
import { BoardCard } from './board/BoardCard';
import type { BoardCardHandlers } from './board/BoardCard';
import { cardFace, faceKey } from './board/cardFace';
import type { CardFace, CardFaceContext, CardFaceError } from './board/cardFace';
import { cardChecksFailed, cardIsRunning, cardNeedsYou, cardTakenBack } from './board/cardFacts';
import { StageGlyph } from './board/StageGlyph';
import { DEFAULT_BOARD_DISPLAY, NO_BOARD_FILTERS } from './board/types';
import type { BoardDisplay, BoardFactsContext, BoardFilters, BoardNeed, CardActionId } from './board/types';

export { lastMoveAddsSomething, moveReasonWords } from './board/cardSignal';

/** Statuses after which a session runs nothing more (a Completed one is reopened for redone cards). */
const SESSION_ENDED_FOR_GOOD: ReadonlySet<SessionStatus> = new Set<SessionStatus>(['Stopped', 'StoppedAtLimit', 'Cancelled', 'Failed']);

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

/** The tone a pack may give each stage's title (`board-column-title`); the host adds no colour for it. */
const STAGE_TITLE_TONE: Readonly<Record<BoardColumn, ThemePartTone<'board-column-title'>>> = {
  Backlog: 'neutral',
  InProgress: 'info',
  ToTest: 'info',
  HumanReview: 'warning',
  Done: 'success',
  Blocked: 'danger',
};

/** Whether a card is in the State filter's value. */
function matchesNeed(need: BoardNeed, card: SessionCard, facts: BoardFactsContext): boolean {
  switch (need) {
    case 'needs_you': return cardNeedsYou(card, facts);
    case 'running': return cardIsRunning(card, facts);
    case 'checks_failed': return cardChecksFailed(card);
    case 'taken_back': return cardTakenBack(card);
    default: return need satisfies never;
  }
}

/** The cards the filters let through: every non-empty property must match, any value inside it. */
function filterBoardCards(cards: readonly SessionCard[], filters: BoardFilters, facts: BoardFactsContext): readonly SessionCard[] {
  const needle = filters.text.trim().toLowerCase();
  return cards.filter((card) => {
    if (needle.length > 0 && !card.title.toLowerCase().includes(needle) && !card.code.toLowerCase().includes(needle)) return false;
    if (filters.agents.length > 0 && !filters.agents.includes(card.assigned_agent_name ?? '')) return false;
    if (filters.tags.length > 0 && !card.tags.some((tag) => filters.tags.includes(tag))) return false;
    if (filters.rounds.length > 0 && !filters.rounds.includes(card.round)) return false;
    return filters.needs.length === 0 || filters.needs.some((need) => matchesNeed(need, card, facts));
  });
}

function sameFilters(a: BoardFilters, b: BoardFilters): boolean {
  return a.text === b.text && a.agents.join('\n') === b.agents.join('\n') && a.tags.join('\n') === b.tags.join('\n')
    && a.rounds.join(',') === b.rounds.join(',') && a.needs.join(',') === b.needs.join(',');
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
  const agentsByName = useMemo(() => new Map(agents.map((agent) => [agent.name.trim().toLowerCase(), agent])), [agents]);
  // Stand-ins until the toolbar and Display options land (W8-BOARD C): the filters live here, the
  // display is the default one.
  const [filters, setFilters] = useState<BoardFilters>(NO_BOARD_FILTERS);
  const display: BoardDisplay = DEFAULT_BOARD_DISPLAY;
  // The card dialog: `card: null` creates a Backlog card.
  const [editing, setEditing] = useState<{ readonly card: SessionCard | null } | null>(null);
  const [returning, setReturning] = useState<{ readonly card: SessionCard; readonly initialComment: string } | null>(null);
  const [deleting, setDeleting] = useState<SessionCard | null>(null);
  const [dragging, setDragging] = useState<SessionCard | null>(null);
  const [dragOver, setDragOver] = useState<BoardColumn | null>(null);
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
  // The card whose relations light up: its "waits on" chip is pointed at or focused.
  const [relationsOf, setRelationsOf] = useState<string | null>(null);
  const hoverOf = useMemo(
    () => computeHoverMarksFromIndex(cardsIndex, relationsOf),
    [cardsIndex, relationsOf],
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
  const facts = useMemo<BoardFactsContext>(
    () => ({ sessionStatus: session.status, workedNow, pendingQuestions: pendingByCard, gateByCardId }),
    [session.status, workedNow, pendingByCard, gateByCardId],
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
      if (card.assigned_agent_name != null && card.assigned_agent_name.length > 0) names.add(card.assigned_agent_name);
    }
    return Array.from(names).sort();
  }, [session.cards]);
  const distinctTags = useMemo<readonly string[]>(() => Array.from(new Set(session.cards.flatMap((card) => card.tags))).sort(), [session.cards]);
  const distinctRounds = useMemo<readonly number[]>(() => Array.from(new Set(session.cards.map((card) => card.round))).sort((a, b) => a - b), [session.cards]);

  const filteredCards = useMemo<readonly SessionCard[]>(() => filterBoardCards(session.cards, filters, facts), [session.cards, filters, facts]);
  const filtering = !sameFilters(filters, NO_BOARD_FILTERS);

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
  const totalByColumn = useMemo<ReadonlyMap<BoardColumn, number>>(() => {
    const map = new Map<BoardColumn, number>();
    for (const card of session.cards) map.set(card.column, (map.get(card.column) ?? 0) + 1);
    return map;
  }, [session.cards]);

  // A person moves a card only back to the Backlog; the run moves it everywhere else.
  const startDrag = (event: DragEvent<HTMLDivElement>, card: SessionCard): void => {
    if (card.column === 'Done' && !(cardTakenBack(card) && canRedo)) {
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
    setDragOver(null);
    // A drop on the card's own column is the cancel gesture; the run moves cards everywhere but the Backlog.
    if (card === null || card.column === column || column !== 'Backlog') return;
    if (card.column === 'Done') sendToBacklog(card.id, [card.id]);
    else setReturning({ card, initialComment: card.pending_chat_return ?? '' });
  };

  const copyToClipboard = (text: string): void => {
    void copyText(text).then((copied) => { if (copied) toast.success(t('board.copied', { what: text })); });
  };

  /** Runs one of a card's actions (the menu, the signal line's button, later the keys). */
  const runAction = (id: CardActionId, cardId: CardId): void => {
    const card = session.cards.find((c) => c.id === cardId);
    if (card === undefined) return;
    const gate = gateByCardId.get(card.id) ?? null;
    switch (id) {
      case 'open': openDetail?.(card.id); return;
      case 'view_changes':
      case 'review':
        useSessionStore.getState().openCardDiff(session.id, card.id);
        return;
      case 'answer': openQuestions(card); return;
      case 'approve': if (gate !== null) void decideOnBoard(gate, { decision: 'approve' }); return;
      case 'send_back': setSendBack({ cardId: card.id, note: '' }); return;
      case 'accept_draft': acceptChatDraft(card); return;
      case 'keep_running': dismissChatReturn(card); return;
      case 'edit': setEditing({ card }); return;
      case 'choose':
        setChosen({ gateId: selectGateId, ids: chosenSet.has(card.id) ? chosenCardIds.filter((c) => c !== card.id) : [...chosenCardIds, card.id] });
        return;
      case 'copy_key': copyToClipboard(card.code); return;
      case 'copy_branch': if (card.branch_name != null) copyToClipboard(card.branch_name); return;
      case 'return_to_backlog':
      case 'take_out_of_round':
        setReturning({ card, initialComment: card.pending_chat_return ?? '' });
        return;
      case 'retry_merge': retryMerge(card); return;
      case 'back_to_backlog': sendToBacklog(card.id, [card.id]); return;
      case 'delete': setDeleting(card); return;
      default: id satisfies never;
    }
  };

  // The cards read the Board through one stable object: the latest state sits in a ref.
  const latest = useRef({ runAction, startDrag, dropOn, sendBack, decideOnBoard, gateByCardId, session, dragLook });
  useLayoutEffect(() => {
    latest.current = { runAction, startDrag, dropOn, sendBack, decideOnBoard, gateByCardId, session, dragLook };
  });
  const canOpen = openDetail !== null;
  const handlers = useMemo<BoardCardHandlers>(() => ({
    open: canOpen ? (cardId) => { latest.current.runAction('open', cardId); } : null,
    focus: (code) => { useSessionStore.getState().focusBoardCard(latest.current.session.id, code); },
    action: (id, cardId) => { latest.current.runAction(id, cardId); },
    tick: (cardId) => { latest.current.runAction('choose', cardId); },
    dragStart: (event, cardId) => {
      const card = latest.current.session.cards.find((c) => c.id === cardId);
      if (card !== undefined) latest.current.startDrag(event, card);
    },
    dragEnd: () => { setDragging(null); setDragOver(null); latest.current.dragLook.onDragEnd(); },
    sendBackNote: (cardId, note) => { setSendBack({ cardId, note }); },
    sendBackSubmit: (cardId) => {
      const { sendBack: note, gateByCardId: byCard } = latest.current;
      const gate = byCard.get(cardId);
      if (gate === undefined || note === null || note.cardId !== cardId) return;
      void latest.current.decideOnBoard(gate, { decision: 'send_back', note: note.note.trim() }).then((ok) => {
        if (ok) setSendBack(null);
      });
    },
    relations: (code) => { setRelationsOf(code); },
  }), [canOpen]);

  // Actions in flight and refusals, by card: only the few cards they concern.
  const busyByCard = useMemo<ReadonlyMap<CardId, ReadonlySet<CardActionId>>>(() => {
    const map = new Map<CardId, Set<CardActionId>>();
    const mark = (cardId: CardId, ...ids: readonly CardActionId[]): void => {
      const set = map.get(cardId) ?? new Set<CardActionId>();
      for (const id of ids) set.add(id);
      map.set(cardId, set);
    };
    if (chatCardBusyId !== null) mark(chatCardBusyId, 'accept_draft', 'keep_running', 'return_to_backlog');
    if (mergeBusy !== null) mark(mergeBusy, 'retry_merge');
    if (backlogBusy !== null) for (const card of takenBackCards) mark(card.id, 'back_to_backlog');
    if (busyGateId !== null) for (const [cardId, gate] of gateByCardId) if (gate.gate_id === busyGateId) mark(cardId, 'approve', 'send_back');
    return map;
  }, [chatCardBusyId, mergeBusy, backlogBusy, takenBackCards, busyGateId, gateByCardId]);
  const errorsByCard = useMemo<ReadonlyMap<CardId, readonly CardFaceError[]>>(() => {
    const map = new Map<CardId, CardFaceError[]>();
    if (mergeError !== null) {
      const code = session.cards.find((c) => c.id === mergeError.cardId)?.code ?? mergeError.cardId;
      map.set(mergeError.cardId, [{ testId: `board-retry-merge-error-${code}`, text: mergeError.text, detail: null }]);
    }
    if (backlogError !== null && backlogError.key !== 'all') {
      const list = map.get(backlogError.key) ?? [];
      list.push({ testId: `board-backlog-error-${backlogError.key}`, text: formatRefusal(backlogError.text), detail: backlogError.text.detail });
      map.set(backlogError.key, list);
    }
    return map;
  }, [mergeError, backlogError, session.cards]);

  const shownStages: readonly BoardColumn[] = ALL_BOARD_COLUMNS;
  // With no cursor the first card shown takes the Board's one tab stop.
  const firstShown = shownStages.map((column) => cardsByColumn.get(column)?.[0]).find((card) => card !== undefined);
  const faceContext: CardFaceContext = {
    session,
    facts,
    display,
    unmetDeps: cardsIndex.unmetDepsByCardId,
    waves: waveByCardId,
    moves,
    failures: cardFailures,
    testRuns: testRunsByCardId,
    insideRuns: nested.runsByCard,
    deliveryFolders,
    severalFolders,
    folderLabels: folderLabelById,
    agentsByName,
    running,
    nowMs,
    canRedo,
    selectGateOpen: selectGate !== null,
    ticked: chosenSet,
    cursorCode: filteredCards.some((card) => card.code === focusedCode) ? focusedCode : null,
    selectedId: null,
    tabStopCode: firstShown?.code ?? null,
    hoverOf,
    draggingId: dragging?.id ?? null,
    dragState: dragLook.dragState ?? null,
    sendBack,
    busy: busyByCard,
    errors: errorsByCard,
  };

  // The cursor card is brought into view, its column first (the lanes scroll sideways).
  const lanesRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (focusedCode === null) return;
    const el = lanesRef.current?.querySelector<HTMLElement>(`[data-testid="board-card-${focusedCode.replaceAll('"', '\\"')}"]`);
    if (el !== null && el !== undefined && typeof el.scrollIntoView === 'function') el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }, [focusedCode]);

  if (nested.scope === 'all') return <AllBoardsView nested={nested} />;
  const backlogLabel = t('board.column.backlog');
  return (
    <div
      data-testid="session-view-board"
      className="flex h-full min-h-0 min-w-0 flex-col gap-3 px-4 pt-2 pb-3 text-foreground"
    >
      {/* Stand-in toolbar until the filter chips and Display options land (W8-BOARD C). */}
      <div data-testid="board-toolbar" className="flex min-h-8 shrink-0 flex-wrap items-center gap-2">
        <BoardScopeToggle nested={nested} />
        <div className="relative">
          <Icon name="search" className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <input
            {...part('field')}
            type="text"
            data-testid="board-search"
            value={filters.text}
            onChange={(e) => { setFilters({ ...filters, text: e.target.value }); }}
            placeholder={t('board.search')}
            className={`${FIELD_CLASS} h-7 w-44 pl-8 text-xs transition-[width] duration-150 focus:w-64`}
          />
        </div>
        <select
          {...part('field')}
          aria-label={t('board.filterAgent')}
          value={filters.agents[0] ?? 'ALL'}
          onChange={(e) => { setFilters({ ...filters, agents: e.target.value === 'ALL' ? [] : [e.target.value] }); }}
          className={`${FIELD_CLASS} h-7 text-xs`}
        >
          <option value="ALL">{t('board.allAgents')}</option>
          {distinctAgents.map((name) => <option key={name} value={name}>{name}</option>)}
        </select>
        <select
          {...part('field')}
          aria-label={t('board.filterTag')}
          value={filters.tags[0] ?? 'ALL'}
          onChange={(e) => { setFilters({ ...filters, tags: e.target.value === 'ALL' ? [] : [e.target.value] }); }}
          className={`${FIELD_CLASS} h-7 text-xs`}
        >
          <option value="ALL">{t('board.allTags')}</option>
          {distinctTags.map((tag) => <option key={tag} value={tag}>{tag}</option>)}
        </select>
        <select
          {...part('field')}
          aria-label={t('board.filterRound')}
          value={filters.rounds[0] === undefined ? 'ALL' : String(filters.rounds[0])}
          onChange={(e) => { setFilters({ ...filters, rounds: e.target.value === 'ALL' ? [] : [Number(e.target.value)] }); }}
          className={`${FIELD_CLASS} h-7 text-xs tabular-nums`}
        >
          <option value="ALL">{t('board.allRounds')}</option>
          {distinctRounds.map((round) => <option key={round} value={String(round)}>{t('session.round', { round })}</option>)}
        </select>
        {takenBackCards.length > 0 || filters.needs.includes('taken_back') ? (
          <Button
            variant="ghost"
            size="sm"
            testId="board-filter-taken-back"
            ariaPressed={filters.needs.includes('taken_back')}
            onClick={() => { setFilters({ ...filters, needs: filters.needs.includes('taken_back') ? filters.needs.filter((n) => n !== 'taken_back') : [...filters.needs, 'taken_back'] }); }}
            className={filters.needs.includes('taken_back') ? 'bg-primary/14' : undefined}
          >
            {t('board.takenBack')} <span className="tabular-nums text-muted-foreground">{String(takenBackCards.length)}</span>
          </Button>
        ) : null}
        {canRedo && takenBackCards.length > 1 ? (
          <Button variant="ghost" size="sm" testId="board-backlog-all" disabled={backlogBusy !== null} onClick={() => { sendToBacklog('all'); }}>
            <Icon name="rotate-ccw" />
            {t('board.allTakenBackToBacklog', { backlog: backlogLabel })}
          </Button>
        ) : null}
      </div>

      {backlogError?.key === 'all' ? (
        <p role="alert" data-testid="board-backlog-error-all" className="text-2xs text-status-error">
          {formatRefusal(backlogError.text)}
          {backlogError.text.detail !== null ? <span className="block text-muted-foreground">{backlogError.text.detail}</span> : null}
        </p>
      ) : null}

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
        <div data-testid="board-select-gate" className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 rounded-lg bg-status-warning/10 px-3 py-1.5 text-xs">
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
        <div data-testid="board-empty-state" className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-2">
          <p className="text-mid text-muted-foreground">{t('board.empty')}</p>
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
      ) : filtering && filteredCards.length === 0 ? (
        <p data-testid="board-filter-none" className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
          {t('board.filter.none')}
          <Button variant="ghost" size="xs" testId="board-filter-none-clear" onClick={() => { setFilters(NO_BOARD_FILTERS); }}>{t('board.filter.clear')}</Button>
        </p>
      ) : null}

      <div ref={lanesRef} data-testid="board-lanes" role="group" aria-label={t('board.label')} className="relative min-h-60 min-w-0 flex-1 overflow-x-auto overflow-y-hidden">
        <div className="grid h-full w-max auto-cols-[18rem] grid-flow-col gap-2">
          {shownStages.map((column, index) => {
            const columnCards = cardsByColumn.get(column) ?? EMPTY_COLUMN_CARDS;
            const total = totalByColumn.get(column) ?? 0;
            const stage = formatBoardColumnLabel(column);
            // While a card is dragged the Backlog is the one place it can go; the run moves cards everywhere else.
            const target = dragging !== null && column === 'Backlog';
            const closed = dragging !== null && column !== 'Backlog';
            return (
              <div
                {...part('board-column', { state: { first: index === 0, last: index === shownStages.length - 1, 'drop-target': target } })}
                key={column}
                data-testid={`board-col-${column}`}
                onDragOver={(e) => {
                  if (dragging === null) return;
                  if (column === 'Backlog') e.preventDefault();
                  if (dragOver !== column) setDragOver(column);
                }}
                onDrop={(e) => { e.preventDefault(); latest.current.dropOn(column); }}
                className={cn(
                  'flex min-h-0 min-w-0 flex-col rounded-lg bg-muted/40 transition-[opacity,outline-color] duration-120',
                  target ? 'outline-1 outline-offset-2 outline-dashed outline-primary/60' : 'outline-transparent',
                  closed && 'cursor-not-allowed opacity-60',
                )}
              >
                <div data-testid={`board-col-header-${column}`} className="flex h-9 shrink-0 items-center gap-2 px-2.5">
                  <StageGlyph column={column} size="header" testId={`board-col-glyph-${column}`} />
                  <span {...part('board-column-title', { tone: STAGE_TITLE_TONE[column] })} className="min-w-0 truncate text-mid font-medium text-foreground">
                    {stage}
                  </span>
                  <span
                    data-testid={`board-col-count-${column}`}
                    className="text-xs tabular-nums text-muted-foreground"
                    {...(filtering ? { title: t('board.stage.shownOf', { shown: columnCards.length, total }) } : {})}
                  >
                    {String(columnCards.length)}
                  </span>
                  {column === 'Backlog' ? (
                    <Button variant="ghost" size="icon-sm" testId="board-add-card-toggle" ariaLabel={t('board.addCard')} title={t('board.addCard')} className="ml-auto" onClick={() => { setEditing({ card: null }); }}>
                      <Icon name="plus" />
                    </Button>
                  ) : null}
                </div>
                {closed && dragOver === column && dragging.column !== column ? (
                  <p data-testid={`board-run-moves-${column}`} className="shrink-0 px-2.5 pb-1.5 text-2xs text-muted-foreground">{t('board.drag.runMoves')}</p>
                ) : null}
                <div
                  role="list"
                  aria-label={t(columnCards.length === 1 ? 'board.col.cards.one' : 'board.col.cards.other', { stage, n: columnCards.length })}
                  className="prometheon-sidebar-scroll min-h-0 flex-1 space-y-1.5 overflow-y-auto px-1.5 pt-0.5 pb-1.5"
                >
                  {target ? (
                    <div data-testid="board-drop-slot" className="flex h-9 items-center justify-center rounded-md border border-dashed border-primary/60 px-2 text-2xs text-muted-foreground">
                      {t('board.drag.toBacklog', { code: dragging.code, backlog: backlogLabel })}
                    </div>
                  ) : null}
                  {columnCards.map((card) => {
                    const face: CardFace = cardFace(card, faceContext);
                    return <BoardCard key={card.id} face={face} faceKey={faceKey(face)} sessionId={session.id} agents={agents} handlers={handlers} />;
                  })}
                </div>
              </div>
            );
          })}
        </div>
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
