import { useEffect, useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { ALL_BOARD_COLUMNS, gateCanSendBack } from '@prometheon/contracts';
import type {
  AgentProfile,
  BoardColumn,
  CardId,
  CardSize,
  CreateSessionCardRequest,
  GateDecision,
  LinkedFolder,
  OpenGate,
  RouteTarget,
  Session,
  SessionCard,
  SessionStatus,
  SessionTurn,
  SessionViewProps,
} from '@prometheon/contracts';
import {
  computeCardWaves,
  getUnmetCardDependencies,
  hasRoundLeft,
  isWaitingToResume,
  ownerRoutesKey,
  useAppSettingsStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type { RefusalText } from '@prometheon/domain';
import { AlertTriangle, ArrowRight, CheckCircle2, CircleDot, Folder, Link2, Play, Plus, RotateCcw, Search, Zap } from 'lucide-react';
import { Badge, Button, FIELD_CLASS } from '@prometheon/ui';
import {
  formatBoardColumnLabel,
  formatRelativeTime,
  formatTokensCompact,
} from './sessionFormatters';
import { HOVER_CLASS, cardEdges, hoverMarks } from './PlanDependencyOverlay';

/** The user's display name when one is set, else You. Recorded in the session only, never passed to Git. */
function recordedName(): string {
  const name = useAppSettingsStore.getState().settings.profile?.display_name?.trim() ?? '';
  return name.length > 0 ? name : 'You';
}

const CARD_SIZES: readonly CardSize[] = ['S', 'M', 'L'];

/** An owner route as a picker shows it: the agent, and the tag that leads there. */
export function ownerLabel(route: RouteTarget): string {
  return route.tag != null ? `${route.agent_name} (${route.tag})` : route.agent_name;
}

/** Statuses after which a session runs nothing more (a Completed one is reopened for redone cards). */
const SESSION_ENDED_FOR_GOOD: ReadonlySet<SessionStatus> = new Set<SessionStatus>(['Stopped', 'StoppedAtLimit', 'Cancelled', 'Failed']);

const PILL_CLASS = 'rounded-sm px-1.5 py-0.5 text-[11px] leading-4 tabular-nums';

function renderCardStatusIcon(column: BoardColumn): ReactElement {
  switch (column) {
    case 'Done':
      return <CheckCircle2 className="h-3.5 w-3.5 text-status-success" />;
    case 'Blocked':
      return <AlertTriangle className="h-3.5 w-3.5 text-status-error" />;
    case 'HumanReview':
      return <CircleDot className="h-3.5 w-3.5 text-status-warning" />;
    case 'Backlog':
    case 'InProgress':
    case 'ToTest':
      return <CircleDot className="h-3.5 w-3.5 text-status-idle" />;
    default: {
      const unreachable: never = column;
      return unreachable;
    }
  }
}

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

export function BoardView(props: SessionViewProps): ReactElement {
  const { session, agents, onSelectTurn, onOpenView } = props;

  const errorMessage = useSessionStore((state) => state.errorMessage);
  const ownerRouteRefusal = useSessionStore((state) => state.ownerRouteRefusal);
  const projects = useProjectStore((state) => state.projects);
  const project = useMemo(() => projects.find((p) => p.id === session.project_id), [projects, session.project_id]);
  const folderLabelById = useMemo(() => new Map((project?.linked_folders ?? []).map((f) => [f.id, f.label])), [project]);
  const writableScopedFolders = useMemo<readonly LinkedFolder[]>(() => {
    const folders = project?.linked_folders ?? [];
    const scoped = new Set((session.folder_bindings ?? []).map((b) => b.folder_id));
    return folders.filter((f) => f.access === 'ReadWrite' && (scoped.size === 0 || scoped.has(f.id)));
  }, [project, session.folder_bindings]);
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [agentFilter, setAgentFilter] = useState<string>('ALL');
  const [tagFilter, setTagFilter] = useState<string>('ALL');
  const [roundFilter, setRoundFilter] = useState<string>('ALL');
  const [showAddForm, setShowAddForm] = useState<boolean>(false);
  const [takenBackOnly, setTakenBackOnly] = useState<boolean>(false);
  // A missing owner route shows by the open add form, else in the banner.
  const bannerMessage = errorMessage ?? (showAddForm ? null : ownerRouteRefusal);
  // Back to Backlog: what is being sent (a card id, or 'all') and the refusal it got.
  const [backlogBusy, setBacklogBusy] = useState<string | null>(null);
  const [backlogError, setBacklogError] = useState<{ readonly key: string; readonly text: RefusalText } | null>(null);
  const takenBackCards = session.cards.filter((c) => c.column === 'Done' && c.taken_back_delivery_id != null);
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
    <p role="alert" data-testid={`board-backlog-error-${key}`} className="mt-1.5 text-[11px] text-status-error">
      {backlogError.text.sentence}
      {backlogError.text.detail !== null ? <span className="block text-muted-foreground">{backlogError.text.detail}</span> : null}
    </p>
  ) : null);

  const [newTitle, setNewTitle] = useState<string>('');
  const [newGroup, setNewGroup] = useState<string>('');
  const [newTags, setNewTags] = useState<string>('');
  const [newAcceptanceCriteria, setNewAcceptanceCriteria] = useState<string>('');
  const [newDependsOn, setNewDependsOn] = useState<string>('');
  // The folder ('' lets the daemon pick it) and the owner: a route, by its place in that
  // folder's routes, when owners are checked; else an agent of the session, by name.
  const [newFolder, setNewFolder] = useState<string>('');
  const [newOwner, setNewOwner] = useState<string>('');
  const folderRoutes = useSessionStore((state) => state.ownerRoutes[ownerRoutesKey(session.id, newFolder || null)]) ?? [];
  const ownersChecked = useSessionStore((state) => state.ownersChecked[session.id] === true);
  useEffect(() => {
    if (showAddForm) void useSessionStore.getState().loadOwnerRoutes(session.id, newFolder || null);
  }, [showAddForm, session.id, newFolder]);
  const [newColumn, setNewColumn] = useState<BoardColumn>('Backlog');
  const [newSize, setNewSize] = useState<CardSize>('M');
  const [renderClockMs] = useState<number>(() => Date.now());
  const gates = useSessionStore((state) => state.gates);
  const gateNotice = useSessionStore((state) => state.gateNotice);
  // The ticks belong to one select gate: a new one starts with no card chosen.
  const [chosen, setChosen] = useState<{ readonly gateId: string | null; readonly ids: readonly CardId[] }>({ gateId: null, ids: [] });
  const [busyGateId, setBusyGateId] = useState<string | null>(null);
  const [sendBack, setSendBack] = useState<{ readonly cardId: CardId; readonly note: string } | null>(null);
  const [hovered, setHovered] = useState<string | null>(null);
  const hoverOf = useMemo(() => hoverMarks(cardEdges(session.cards), hovered), [session.cards, hovered]);
  const sessionGates = (gates ?? []).filter((g) => g.session_id === session.id);
  const selectGate = sessionGates.find((g) => g.kind === 'select_items') ?? null;
  const selectGateId = selectGate?.gate_id ?? null;
  const chosenCardIds = chosen.gateId === selectGateId ? chosen.ids : [];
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

  const readyWaveBacklogCards = useMemo<readonly SessionCard[]>(
    () =>
      session.cards.filter((card) => {
        if (card.column !== 'Backlog') {
          return false;
        }
        const unmet = getUnmetCardDependencies(card, session.cards);
        const wave = waveByCardId.get(card.id) ?? 1;
        return unmet.length === 0 && wave === 1;
      }),
    [session.cards, waveByCardId],
  );

  const hasReadyBacklogCard = useMemo<boolean>(
    () =>
      session.cards.some(
        (card) =>
          card.column === 'Backlog' &&
          getUnmetCardDependencies(card, session.cards).length === 0,
      ),
    [session.cards],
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

  const handleCreateCard = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    const trimmed = newTitle.trim();
    if (trimmed.length === 0) {
      return;
    }
    const tags = newTags
      .split(',')
      .map((t) => t.trim())
      .filter((t) => t.length > 0);
    const dependsOnCodes = newDependsOn
      .split(',')
      .map((code) => code.trim())
      .filter((code) => code.length > 0);
    const acceptanceCriteria = newAcceptanceCriteria.trim();
    const owner = ownersChecked && newOwner !== '' ? folderRoutes[Number(newOwner)] : undefined;
    if (owner?.tag != null && !tags.includes(owner.tag)) tags.push(owner.tag);
    const ownerName = ownersChecked ? owner?.agent_name : newOwner || undefined;
    const req: CreateSessionCardRequest = {
      title: trimmed,
      brief: trimmed,
      acceptance_criteria:
        acceptanceCriteria.length > 0 ? acceptanceCriteria : null,
      column: newColumn,
      group_name: newGroup.trim().length > 0 ? newGroup.trim() : null,
      tags,
      depends_on_codes: dependsOnCodes,
      assigned_agent_name: ownerName ?? null,
      ...(newFolder !== '' ? { folder_id: newFolder } : {}),
      author_name: recordedName(),
      round: session.current_round,
      size: newSize,
    };
    // A refused card keeps the form open with the daemon's words by the owner.
    if ((await useSessionStore.getState().addCard(session.id, req)) === null) return;
    setNewTitle('');
    setNewGroup('');
    setNewTags('');
    setNewAcceptanceCriteria('');
    setNewDependsOn('');
    setNewOwner('');
    setShowAddForm(false);
  };

  const handlePromoteReadyWave = async (): Promise<void> => {
    for (const card of readyWaveBacklogCards) {
      await useSessionStore
        .getState()
        .updateCard(session.id, card.id, { column: 'InProgress' });
    }
  };

  return (
    <div
      data-testid="session-view-board"
      className="space-y-4 px-4 pt-2 pb-6 text-foreground"
    >
      {/* Filter bar */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <div className="relative">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => {
                setSearchQuery(e.target.value);
              }}
              placeholder="Search by title or ID"
              className={`${FIELD_CLASS} w-56 pl-8`}
            />
          </div>

          <select
            aria-label="Filter by agent"
            value={agentFilter}
            onChange={(e) => {
              setAgentFilter(e.target.value);
            }}
            className={FIELD_CLASS}
          >
            <option value="ALL">All agents</option>
            {distinctAgents.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </select>

          <select
            aria-label="Filter by tag"
            value={tagFilter}
            onChange={(e) => {
              setTagFilter(e.target.value);
            }}
            className={FIELD_CLASS}
          >
            <option value="ALL">All tags</option>
            {distinctTags.map((tag) => (
              <option key={tag} value={tag}>
                {tag}
              </option>
            ))}
          </select>

          <select
            aria-label="Filter by round"
            value={roundFilter}
            onChange={(e) => {
              setRoundFilter(e.target.value);
            }}
            className={`${FIELD_CLASS} tabular-nums`}
          >
            <option value="ALL">All rounds</option>
            {distinctRounds.map((round) => (
              <option key={round} value={String(round)}>
                Round {String(round)}
              </option>
            ))}
          </select>

          {takenBackCards.length > 0 || takenBackOnly ? (
            <Button variant="ghost" size="sm" testId="board-filter-taken-back" ariaPressed={takenBackOnly} onClick={() => { setTakenBackOnly((on) => !on); }} className={takenBackOnly ? 'bg-primary/14' : undefined}>
              Taken back <span className="tabular-nums text-muted-foreground">{String(takenBackCards.length)}</span>
            </Button>
          ) : null}
          {canRedo && takenBackCards.length > 1 ? (
            <Button variant="ghost" size="sm" testId="board-backlog-all" disabled={backlogBusy !== null} onClick={() => { sendToBacklog('all'); }}>
              <RotateCcw />
              Send all taken-back to Backlog
            </Button>
          ) : null}
        </div>

        <div className="flex items-center gap-1.5">
          {hasReadyBacklogCard && readyWaveBacklogCards.length > 0 ? (
            <Button
              variant="ghost"
              testId="board-promote-ready-wave"
              onClick={() => {
                void handlePromoteReadyWave();
              }}
            >
              <Play />
              Start ready wave
            </Button>
          ) : null}

          <Button
            variant="secondary"
            testId="board-add-card-toggle"
            ariaPressed={showAddForm}
            onClick={() => {
              setShowAddForm((prev) => !prev);
            }}
          >
            <Plus />
            Add card
          </Button>
        </div>
      </div>

      {backlogErrorLine('all')}

      {bannerMessage !== null ? (
        <div
          data-testid="board-error-banner"
          className="flex items-center justify-between gap-3 rounded-md bg-status-error/10 px-3.5 py-2 text-xs text-status-error"
        >
          <div className="flex items-center gap-2">
            <AlertTriangle className="size-3.5 shrink-0 text-status-error" />
            <span>{bannerMessage}</span>
          </div>
          <button
            type="button"
            data-testid="board-error-dismiss"
            onClick={() => {
              useSessionStore.getState().clearError();
            }}
            className="shrink-0 text-[11px] font-medium text-status-error underline hover:opacity-80"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {gateNotice !== null && sessionGates.some((g) => g.gate_id === gateNotice.gateId) ? (
        <p role="status" data-testid="gate-notice" className="text-xs text-muted-foreground">{gateNotice.text}</p>
      ) : null}

      {selectGate !== null ? (
        <div data-testid="board-select-gate" className="flex items-center gap-3 rounded-lg border border-status-warning/30 bg-status-warning/10 px-3.5 py-2 text-xs">
          <p className="min-w-0 flex-1 text-foreground">
            {selectGate.prompt}{' '}
            <span className="tabular-nums text-muted-foreground">{String(chosenCardIds.length)} chosen</span>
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
            Go on with these cards
          </Button>
        </div>
      ) : null}

      {showAddForm ? (
        <form
          onSubmit={(e) => { void handleCreateCard(e); }}
          className="grid grid-cols-12 gap-2 rounded-lg border border-border bg-card p-3 shadow-card"
        >
          <input
            type="text"
            required
            value={newTitle}
            onChange={(e) => {
              setNewTitle(e.target.value);
            }}
            placeholder="Card title..."
            className={`${FIELD_CLASS} col-span-4`}
          />
          <input
            type="text"
            value={newGroup}
            onChange={(e) => {
              setNewGroup(e.target.value);
            }}
            placeholder="Group (e.g. setup)"
            className={`${FIELD_CLASS} col-span-2`}
          />
          <input
            type="text"
            value={newTags}
            onChange={(e) => {
              setNewTags(e.target.value);
            }}
            placeholder="Tags (comma-separated)"
            className={`${FIELD_CLASS} col-span-2`}
          />
          <select aria-label="Owner" data-testid="board-add-card-owner" value={newOwner} onChange={(e) => { setNewOwner(e.target.value); }} className={`${FIELD_CLASS} col-span-1 px-2`}>
            <option value="">Any owner</option>
            {ownersChecked
              ? folderRoutes.map((r, i) => <option key={`${r.node_id}-${r.tag ?? ''}`} value={String(i)}>{ownerLabel(r)}</option>)
              : agents.map((a) => <option key={a.id} value={a.name}>{a.name}</option>)}
          </select>
          <select
            aria-label="Column"
            value={newColumn}
            onChange={(e) => {
              const found = ALL_BOARD_COLUMNS.find((c) => c === e.target.value);
              if (found !== undefined) {
                setNewColumn(found);
              }
            }}
            className={`${FIELD_CLASS} col-span-1 px-2`}
          >
            {ALL_BOARD_COLUMNS.map((col) => (
              <option key={col} value={col}>
                {formatBoardColumnLabel(col)}
              </option>
            ))}
          </select>
          <select
            aria-label="Size"
            value={newSize}
            onChange={(e) => {
              const found = CARD_SIZES.find((s) => s === e.target.value);
              if (found !== undefined) {
                setNewSize(found);
              }
            }}
            className={`${FIELD_CLASS} col-span-1 px-2`}
          >
            {CARD_SIZES.map((s) => (
              <option key={s} value={s}>
                Size {s}
              </option>
            ))}
          </select>
          <Button type="submit" variant="primary" className="col-span-1">
            Create
          </Button>
          <input
            type="text"
            data-testid="board-add-card-ac"
            value={newAcceptanceCriteria}
            onChange={(e) => {
              setNewAcceptanceCriteria(e.target.value);
            }}
            placeholder="Acceptance criteria (optional)..."
            className={`${FIELD_CLASS} col-span-7`}
          />
          <input
            type="text"
            data-testid="board-add-card-deps"
            value={newDependsOn}
            onChange={(e) => {
              setNewDependsOn(e.target.value);
            }}
            placeholder="Depends on codes (e.g. C-1, C-2)"
            className={`${FIELD_CLASS} ${writableScopedFolders.length > 0 ? 'col-span-3' : 'col-span-5'}`}
          />
          {writableScopedFolders.length > 0 ? (
            <select aria-label="Folder" data-testid="board-add-card-folder" value={newFolder} onChange={(e) => { setNewFolder(e.target.value); setNewOwner(''); }} className={`${FIELD_CLASS} col-span-2 px-2`}>
              <option value="">Default folder</option>
              {writableScopedFolders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
            </select>
          ) : null}
          {ownersChecked && folderRoutes.length === 0 ? <p data-testid="board-add-card-no-owner" className="col-span-12 text-[11px] text-muted-foreground">No agent can take cards in this folder.</p> : null}
          {ownerRouteRefusal !== null ? <p role="alert" data-testid="board-add-card-owner-error" className="col-span-12 text-[11px] text-status-error">{ownerRouteRefusal}</p> : null}
        </form>
      ) : null}

      {session.cards.length === 0 ? (
        <div
          data-testid="board-empty-state"
          className="flex flex-wrap items-center gap-x-3 gap-y-2"
        >
          <p className="text-[13px] text-muted-foreground">
            No cards yet. Cards from card-producing turns appear here, or add
            one by hand.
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
              Go to card-producing turn
              <ArrowRight />
            </Button>
          ) : null}
        </div>
      ) : null}

      {/* Lanes */}
      <div className="grid grid-cols-6 gap-2.5 overflow-x-auto">
        {ALL_BOARD_COLUMNS.map((column) => {
          const columnCards = filteredCards.filter(
            (card) => card.column === column,
          );
          return (
            <div
              key={column}
              data-testid={`board-col-${column}`}
              className="flex min-w-[200px] flex-col rounded-lg bg-muted/40"
            >
              <div className="flex items-baseline gap-2 px-3 pt-2.5 pb-1">
                <span className="text-xs font-medium text-foreground">
                  {formatBoardColumnLabel(column)}
                </span>
                <span className="text-xs tabular-nums text-muted-foreground">
                  {String(columnCards.length)}
                </span>
              </div>

              <div className="flex-1 space-y-2 p-2">
                {columnCards.map((card) => {
                  const wave = waveByCardId.get(card.id) ?? 1;
                  const unmetDeps = getUnmetCardDependencies(
                    card,
                    session.cards,
                  );
                  const reviewGate = sessionGates.find((g) => g.card_id === card.id) ?? null;
                  const reviewBusy = reviewGate !== null && busyGateId === reviewGate.gate_id;
                  const isChosen = chosenCardIds.includes(card.id);
                  return (
                    <div
                      key={card.id}
                      data-testid={`board-card-${card.code}`}
                      data-hover={hoverOf(card.code)}
                      onMouseEnter={() => { setHovered(card.code); }}
                      onMouseLeave={() => { setHovered(null); }}
                      className={`rounded-lg bg-card p-3 text-xs shadow-card transition-[opacity,box-shadow] ${HOVER_CLASS[hoverOf(card.code) ?? 'none']}`}
                    >
                      <div className="flex items-center justify-between">
                        <span className="flex items-center gap-1.5 font-mono text-[11px] text-muted-foreground">
                          {selectGate !== null ? (
                            <input
                              type="checkbox"
                              aria-label={`Choose ${card.code}`}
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
                        {renderCardStatusIcon(card.column)}
                      </div>

                      <h4 className="mt-1.5 text-xs font-medium leading-snug text-card-foreground">
                        {card.title}
                      </h4>

                      {card.acceptance_criteria !== null &&
                      card.acceptance_criteria !== undefined &&
                      card.acceptance_criteria.trim().length > 0 ? (
                        <p
                          data-testid={`board-card-ac-${card.code}`}
                          className="mt-1.5 text-[11px] leading-snug text-muted-foreground"
                        >
                          {card.acceptance_criteria}
                        </p>
                      ) : null}

                      <div className="mt-2 flex flex-wrap gap-1">
                        {card.auto_approved === true ? (
                          <Badge tone="warning" variant="outline" testId={`board-card-auto-approved-${card.code}`} title="YOLO approved this card; review it later" className="gap-1">
                            <Zap className="size-2.5" aria-hidden="true" />
                            Auto-approved
                          </Badge>
                        ) : null}
                        {card.column === 'Done' && card.taken_back_delivery_id != null ? (
                          <Badge tone="warning" testId={`board-card-taken-back-${card.code}`} title="Its delivery was taken back">Taken back</Badge>
                        ) : null}
                        {isWaitingToResume(session, card) ? (
                          <span
                            data-testid={`board-card-waiting-${card.code}`}
                            className={`${PILL_CLASS} bg-status-warning/14 font-medium text-status-warning`}
                          >
                            Waiting to resume
                          </span>
                        ) : null}
                        {card.column !== 'Done' ? (
                          <span
                            data-testid={`board-card-wave-${card.code}`}
                            className={`${PILL_CLASS} bg-status-running/14 font-medium text-status-running`}
                          >
                            Wave {String(wave)}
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
                        {card.folder_id ? (
                          <span data-testid={`board-card-folder-${card.code}`} className={`inline-flex items-center gap-1 ${PILL_CLASS} bg-primary/14 font-medium text-foreground`}>
                            <Folder className="size-2.5" aria-hidden="true" />{folderLabelById.get(card.folder_id) ?? card.folder_id}
                          </span>
                        ) : null}
                        {card.group_id ? (
                          <span data-testid={`board-card-group-id-${card.code}`} className={`inline-flex items-center gap-1 ${PILL_CLASS} bg-status-accent/14 font-medium text-status-accent`}>
                            <Link2 className="size-2.5" aria-hidden="true" />{card.group_id}
                          </span>
                        ) : null}
                        {card.group_name !== null &&
                        card.group_name !== undefined &&
                        card.group_name.length > 0 ? (
                          <span
                            className={`${PILL_CLASS} bg-secondary text-secondary-foreground`}
                          >
                            group: {card.group_name}
                          </span>
                        ) : null}
                        <span
                          className={`${PILL_CLASS} bg-secondary text-muted-foreground`}
                        >
                          iter {String(card.iteration)}/{String(card.max_iterations)}
                        </span>
                      </div>

                      {unmetDeps.length > 0 ? (
                        <div
                          data-testid={`board-card-blocked-deps-${card.code}`}
                          className={`mt-1.5 inline-flex items-center gap-1 ${PILL_CLASS} bg-status-warning/14 font-medium text-status-warning`}
                        >
                          Waiting on {unmetDeps.join(', ')}
                        </div>
                      ) : null}

                      {card.depends_on_codes.length > 0 ? (
                        <p className="mt-2 text-[11px] text-muted-foreground">
                          Depends on {card.depends_on_codes.join(', ')}
                        </p>
                      ) : null}

                      <div className="mt-2.5 flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
                        <span className="truncate">
                          by {card.assigned_agent_name ?? card.author_name}
                        </span>
                        <span className="shrink-0 tabular-nums">
                          {formatTokensCompact(card.total_tokens)} tok &middot;{' '}
                          {formatRelativeTime(
                            card.updated_at_utc_ms,
                            Math.max(renderClockMs, session.updated_at_utc_ms),
                          )}
                        </span>
                      </div>

                      {reviewGate !== null && sendBack?.cardId === card.id ? (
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
                            aria-label={`What should change in ${card.code}`}
                            data-testid={`board-send-back-note-${card.code}`}
                            value={sendBack.note}
                            autoFocus
                            onChange={(e) => { setSendBack({ cardId: card.id, note: e.target.value }); }}
                            placeholder="What should change?"
                            className={`${FIELD_CLASS} h-7 min-w-0 flex-1 text-xs`}
                          />
                          <Button type="submit" variant="secondary" size="xs" testId={`board-send-back-submit-${card.code}`} disabled={reviewBusy}>Send</Button>
                        </form>
                      ) : null}
                      <div className="mt-2 flex flex-wrap items-center justify-between gap-1.5">
                        {card.column === 'HumanReview' || reviewGate !== null ? (
                          <div className="flex items-center gap-1">
                            <Button
                              variant="secondary"
                              size="xs"
                              testId={`board-approve-${card.code}`}
                              disabled={reviewBusy}
                              onClick={() => {
                                void (reviewGate !== null
                                  ? decideOnBoard(reviewGate, { decision: 'approve' })
                                  : useSessionStore.getState().updateCard(session.id, card.id, { column: 'Done' }));
                              }}
                              className="bg-status-success/14 text-status-success hover:bg-status-success/22 hover:text-status-success"
                            >
                              Approve
                            </Button>
                            {reviewGate === null || gateCanSendBack(reviewGate) ? (
                              <Button
                                variant="ghost"
                                size="xs"
                                testId={`board-send-back-${card.code}`}
                                disabled={reviewBusy}
                                onClick={() => {
                                  if (reviewGate !== null) setSendBack({ cardId: card.id, note: '' });
                                  else void useSessionStore.getState().updateCard(session.id, card.id, { column: 'InProgress' });
                                }}
                              >
                                Send back
                              </Button>
                            ) : null}
                          </div>
                        ) : canRedo && card.column === 'Done' && card.taken_back_delivery_id != null ? (
                          <Button variant="ghost" size="xs" testId={`board-backlog-${card.code}`} disabled={backlogBusy !== null} onClick={() => { sendToBacklog(card.id, [card.id]); }}>
                            <RotateCcw />
                            Back to Backlog
                          </Button>
                        ) : card.column === 'Blocked' ? (
                          <Button
                            variant="ghost"
                            size="xs"
                            onClick={() => {
                              void useSessionStore
                                .getState()
                                .updateCard(session.id, card.id, {
                                  column: 'Backlog',
                                });
                            }}
                          >
                            <RotateCcw />
                            Backlog
                          </Button>
                        ) : (
                          <span />
                        )}

                        {card.column === 'Backlog' && writableScopedFolders.length > 0 ? (
                          <select aria-label={`Target folder for ${card.code}`} data-testid={`board-card-folder-select-${card.code}`} value={card.folder_id ?? ''}
                            onChange={(e) => { void useSessionStore.getState().updateCard(session.id, card.id, { folder_id: e.target.value || null }); }}
                            className="h-6 max-w-[115px] cursor-pointer rounded-sm bg-transparent px-1 text-[11px] text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                          >
                            <option value="">Folder...</option>
                            {writableScopedFolders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
                          </select>
                        ) : null}
                        <select
                          aria-label={`Move ${card.code} stage`}
                          value={card.column}
                          onChange={(e) => {
                            const found = ALL_BOARD_COLUMNS.find(
                              (c) => c === e.target.value,
                            );
                            if (found !== undefined) {
                              void useSessionStore
                                .getState()
                                .updateCard(session.id, card.id, {
                                  column: found,
                                });
                            }
                          }}
                          className="h-6 cursor-pointer rounded-sm bg-transparent px-1 text-[11px] text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                        >
                          {ALL_BOARD_COLUMNS.map((col) => (
                            <option key={col} value={col}>
                              {formatBoardColumnLabel(col)}
                            </option>
                          ))}
                        </select>
                      </div>
                      {backlogErrorLine(card.id)}
                    </div>
                  );
                })}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export default BoardView;
