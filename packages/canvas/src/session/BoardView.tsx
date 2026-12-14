import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { ALL_BOARD_COLUMNS } from '@prometheon/contracts';
import type {
  AgentProfile,
  BoardColumn,
  CardId,
  CardSize,
  CreateSessionCardRequest,
  Session,
  SessionCard,
  SessionTurn,
  TurnId,
  UpdateSessionCardRequest,
} from '@prometheon/contracts';
import {
  computeCardWaves,
  getUnmetCardDependencies,
  useSessionStore,
} from '@prometheon/domain';
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  CircleDot,
  Play,
  Plus,
  RotateCcw,
  Search,
} from 'lucide-react';
import {
  formatBoardColumnLabel,
  formatRelativeTime,
  formatTokensCompact,
} from './sessionFormatters';

export interface BoardViewProps {
  readonly session: Session;
  readonly agents: readonly AgentProfile[];
  readonly onAddCard: (req: CreateSessionCardRequest) => Promise<void> | void;
  readonly onUpdateCard: (
    cardId: CardId,
    req: UpdateSessionCardRequest,
  ) => Promise<void> | void;
  readonly onSelectTurn?: ((turnId: TurnId) => void) | undefined;
}

const CARD_SIZES: readonly CardSize[] = ['S', 'M', 'L'];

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

export function BoardView(props: BoardViewProps): ReactElement {
  const { session, agents, onAddCard, onUpdateCard, onSelectTurn } = props;

  const errorMessage = useSessionStore((state) => state.errorMessage);
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [agentFilter, setAgentFilter] = useState<string>('ALL');
  const [tagFilter, setTagFilter] = useState<string>('ALL');
  const [roundFilter, setRoundFilter] = useState<string>('ALL');
  const [showAddForm, setShowAddForm] = useState<boolean>(false);

  const [newTitle, setNewTitle] = useState<string>('');
  const [newGroup, setNewGroup] = useState<string>('');
  const [newTags, setNewTags] = useState<string>('');
  const [newAcceptanceCriteria, setNewAcceptanceCriteria] = useState<string>('');
  const [newDependsOn, setNewDependsOn] = useState<string>('');
  const [newAgent, setNewAgent] = useState<string>('');
  const [newColumn, setNewColumn] = useState<BoardColumn>('Backlog');
  const [newSize, setNewSize] = useState<CardSize>('M');
  const [renderClockMs] = useState<number>(() => Date.now());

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
      return true;
    });
  }, [session.cards, searchQuery, agentFilter, tagFilter, roundFilter]);

  const handleCreateCard = (event: FormEvent<HTMLFormElement>): void => {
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
    const req: CreateSessionCardRequest = {
      title: trimmed,
      brief: trimmed,
      acceptance_criteria:
        acceptanceCriteria.length > 0 ? acceptanceCriteria : null,
      column: newColumn,
      group_name: newGroup.trim().length > 0 ? newGroup.trim() : null,
      tags,
      depends_on_codes: dependsOnCodes,
      assigned_agent_name: newAgent.length > 0 ? newAgent : null,
      author_name: 'You',
      round: session.current_round,
      size: newSize,
    };
    setNewTitle('');
    setNewGroup('');
    setNewTags('');
    setNewAcceptanceCriteria('');
    setNewDependsOn('');
    setShowAddForm(false);
    void onAddCard(req);
  };

  const handlePromoteReadyWave = async (): Promise<void> => {
    for (const card of readyWaveBacklogCards) {
      await onUpdateCard(card.id, { column: 'InProgress' });
    }
  };

  return (
    <div
      data-testid="session-view-board"
      className="space-y-4 px-5 py-4 text-foreground"
    >
      {/* Filter bar */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <div className="relative">
            <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-muted-foreground" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => {
                setSearchQuery(e.target.value);
              }}
              placeholder="Search by title or ID"
              className="w-56 rounded-lg border border-input bg-card py-1.5 pl-8 pr-3 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
            />
          </div>

          <select
            aria-label="Filter by agent"
            value={agentFilter}
            onChange={(e) => {
              setAgentFilter(e.target.value);
            }}
            className="rounded-lg border border-input bg-card px-2.5 py-1.5 text-xs text-card-foreground focus:border-ring focus:outline-none"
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
            className="rounded-lg border border-input bg-card px-2.5 py-1.5 text-xs text-card-foreground focus:border-ring focus:outline-none"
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
            className="rounded-lg border border-input bg-card px-2.5 py-1.5 text-xs tabular-nums text-card-foreground focus:border-ring focus:outline-none"
          >
            <option value="ALL">All rounds</option>
            {distinctRounds.map((round) => (
              <option key={round} value={String(round)}>
                Round {String(round)}
              </option>
            ))}
          </select>
        </div>

        <div className="flex items-center gap-2">
          {hasReadyBacklogCard && readyWaveBacklogCards.length > 0 ? (
            <button
              type="button"
              data-testid="board-promote-ready-wave"
              onClick={() => {
                void handlePromoteReadyWave();
              }}
              className="inline-flex items-center gap-1.5 rounded-lg border border-status-running/40 bg-status-running/12 px-3 py-1.5 text-xs font-medium text-status-running hover:bg-status-running/20"
            >
              <Play className="h-3.5 w-3.5" />
              Start Ready Wave
            </button>
          ) : null}

          <button
            type="button"
            data-testid="board-add-card-toggle"
            onClick={() => {
              setShowAddForm((prev) => !prev);
            }}
            className="inline-flex items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1.5 text-xs font-medium text-card-foreground shadow-2xs hover:border-border-strong hover:bg-accent"
          >
            <Plus className="h-3.5 w-3.5" />
            Add card
          </button>
        </div>
      </div>

      {errorMessage !== null ? (
        <div
          data-testid="board-error-banner"
          className="flex items-center justify-between gap-3 rounded-lg border border-status-error/40 bg-status-error/10 px-3.5 py-2 text-xs text-status-error"
        >
          <div className="flex items-center gap-2">
            <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-status-error" />
            <span>{errorMessage}</span>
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

      {showAddForm ? (
        <form
          onSubmit={handleCreateCard}
          className="grid grid-cols-12 gap-2 rounded-xl border border-border bg-card p-3 shadow-2xs"
        >
          <input
            type="text"
            required
            value={newTitle}
            onChange={(e) => {
              setNewTitle(e.target.value);
            }}
            placeholder="Card title..."
            className="col-span-4 rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
          />
          <input
            type="text"
            value={newGroup}
            onChange={(e) => {
              setNewGroup(e.target.value);
            }}
            placeholder="Group (e.g. setup)"
            className="col-span-2 rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
          />
          <input
            type="text"
            value={newTags}
            onChange={(e) => {
              setNewTags(e.target.value);
            }}
            placeholder="Tags (comma-separated)"
            className="col-span-2 rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
          />
          <select
            value={newAgent}
            onChange={(e) => {
              setNewAgent(e.target.value);
            }}
            className="col-span-1 rounded-lg border border-input bg-background px-2 py-1.5 text-xs text-foreground"
          >
            <option value="">Unassigned</option>
            {agents.map((a) => (
              <option key={a.id} value={a.name}>
                {a.name}
              </option>
            ))}
          </select>
          <select
            value={newColumn}
            onChange={(e) => {
              const found = ALL_BOARD_COLUMNS.find((c) => c === e.target.value);
              if (found !== undefined) {
                setNewColumn(found);
              }
            }}
            className="col-span-1 rounded-lg border border-input bg-background px-2 py-1.5 text-xs text-foreground"
          >
            {ALL_BOARD_COLUMNS.map((col) => (
              <option key={col} value={col}>
                {formatBoardColumnLabel(col)}
              </option>
            ))}
          </select>
          <select
            value={newSize}
            onChange={(e) => {
              const found = CARD_SIZES.find((s) => s === e.target.value);
              if (found !== undefined) {
                setNewSize(found);
              }
            }}
            className="col-span-1 rounded-lg border border-input bg-background px-2 py-1.5 text-xs text-foreground"
          >
            {CARD_SIZES.map((s) => (
              <option key={s} value={s}>
                Size {s}
              </option>
            ))}
          </select>
          <button
            type="submit"
            className="col-span-1 rounded-lg bg-primary-solid px-2.5 py-1.5 text-xs font-semibold text-primary-solid-foreground hover:opacity-90"
          >
            Create
          </button>
          <input
            type="text"
            data-testid="board-add-card-ac"
            value={newAcceptanceCriteria}
            onChange={(e) => {
              setNewAcceptanceCriteria(e.target.value);
            }}
            placeholder="Acceptance criteria (optional)..."
            className="col-span-7 rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
          />
          <input
            type="text"
            data-testid="board-add-card-deps"
            value={newDependsOn}
            onChange={(e) => {
              setNewDependsOn(e.target.value);
            }}
            placeholder="Depends on codes (e.g. C-1, C-2)"
            className="col-span-5 rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none"
          />
        </form>
      ) : null}

      {session.cards.length === 0 ? (
        <div
          data-testid="board-empty-state"
          className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-dashed border-border bg-card px-5 py-4"
        >
          <div className="max-w-2xl space-y-1">
            <h3 className="text-xs font-semibold text-card-foreground">
              No Kanban cards yet
            </h3>
            <p className="text-xs leading-relaxed text-muted-foreground">
              This session declares a{' '}
              <span className="font-medium text-foreground">Cards</span> output
              contract. Structured cards emitted in card-producing turns will
              appear here automatically, or you can add cards manually.
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {cardProducingTurn !== undefined ? (
              <button
                type="button"
                data-testid="board-empty-open-planning-turn"
                onClick={() => {
                  onSelectTurn?.(cardProducingTurn.id);
                }}
                className="inline-flex items-center gap-1.5 rounded-lg border border-status-running/40 bg-status-running/12 px-3 py-1.5 text-xs font-medium text-status-running hover:bg-status-running/20"
              >
                Go to card-producing turn
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            ) : null}
            <button
              type="button"
              data-testid="board-empty-add-card"
              onClick={() => {
                setShowAddForm(true);
              }}
              className="inline-flex items-center gap-1.5 rounded-lg border border-border-strong bg-secondary px-3 py-1.5 text-xs font-medium text-secondary-foreground hover:bg-accent hover:text-accent-foreground"
            >
              <Plus className="h-3.5 w-3.5" />
              Add card
            </button>
          </div>
        </div>
      ) : null}

      {/* 6 columns */}
      <div className="grid grid-cols-6 gap-3 overflow-x-auto">
        {ALL_BOARD_COLUMNS.map((column) => {
          const columnCards = filteredCards.filter(
            (card) => card.column === column,
          );
          return (
            <div
              key={column}
              data-testid={`board-col-${column}`}
              className="flex min-w-[200px] flex-col rounded-xl border border-border bg-muted/60"
            >
              <div className="flex items-center justify-between border-b border-border px-3 py-2.5">
                <span className="text-[11px] font-semibold tracking-wider text-muted-foreground">
                  {formatBoardColumnLabel(column)}
                </span>
                <span className="rounded-full bg-card px-2 py-0.5 text-[10px] font-medium tabular-nums text-muted-foreground shadow-2xs">
                  {String(columnCards.length)}
                </span>
              </div>

              <div className="flex-1 space-y-2.5 p-2.5">
                {columnCards.map((card) => {
                  const wave = waveByCardId.get(card.id) ?? 1;
                  const unmetDeps = getUnmetCardDependencies(
                    card,
                    session.cards,
                  );
                  return (
                    <div
                      key={card.id}
                      data-testid={`board-card-${card.code}`}
                      className="rounded-xl border border-border bg-card p-3 text-xs shadow-2xs"
                    >
                      <div className="flex items-center justify-between">
                        <span className="font-mono text-[11px] text-muted-foreground">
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
                        {card.column !== 'Done' ? (
                          <span
                            data-testid={`board-card-wave-${card.code}`}
                            className="rounded border border-status-running/35 bg-status-running/12 px-1.5 py-0.5 text-[10px] font-medium tabular-nums text-status-running"
                          >
                            Wave {String(wave)}
                          </span>
                        ) : null}
                        {card.tags.map((tag) => (
                          <span
                            key={tag}
                            className="rounded border border-border bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground"
                          >
                            {tag}
                          </span>
                        ))}
                        {card.group_name !== null &&
                        card.group_name !== undefined &&
                        card.group_name.length > 0 ? (
                          <span className="rounded border border-border bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                            group: {card.group_name}
                          </span>
                        ) : null}
                        <span className="rounded border border-border bg-muted px-1.5 py-0.5 text-[10px] tabular-nums text-muted-foreground">
                          iter {String(card.iteration)}/{String(card.max_iterations)}
                        </span>
                      </div>

                      {unmetDeps.length > 0 ? (
                        <div
                          data-testid={`board-card-blocked-deps-${card.code}`}
                          className="mt-1.5 inline-flex items-center gap-1 rounded border border-status-warning/40 bg-status-warning/10 px-1.5 py-0.5 text-[10px] font-medium text-status-warning"
                        >
                          Waiting on {unmetDeps.join(', ')}
                        </div>
                      ) : null}

                      {card.depends_on_codes.length > 0 ? (
                        <p className="mt-2 text-[10px] text-muted-foreground">
                          Depends on {card.depends_on_codes.join(', ')}
                        </p>
                      ) : null}

                      <div className="mt-2.5 flex items-center justify-between border-t border-border pt-2 text-[10px] text-muted-foreground">
                        <span>
                          by {card.assigned_agent_name ?? card.author_name}
                        </span>
                        <span className="tabular-nums">
                          {formatTokensCompact(card.total_tokens)} tok &middot;{' '}
                          {formatRelativeTime(
                            card.updated_at_utc_ms,
                            Math.max(renderClockMs, session.updated_at_utc_ms),
                          )}
                        </span>
                      </div>

                      <div className="mt-2 flex items-center justify-between gap-1.5">
                        {card.column === 'HumanReview' ? (
                          <div className="flex items-center gap-1.5">
                            <button
                              type="button"
                              data-testid={`board-approve-${card.code}`}
                              onClick={() => {
                                void onUpdateCard(card.id, { column: 'Done' });
                              }}
                              className="rounded border border-status-success/40 bg-status-success/10 px-2 py-0.5 text-[10px] font-medium text-status-success hover:bg-status-success/20"
                            >
                              Approve
                            </button>
                            <button
                              type="button"
                              data-testid={`board-send-back-${card.code}`}
                              onClick={() => {
                                void onUpdateCard(card.id, {
                                  column: 'InProgress',
                                });
                              }}
                              className="rounded border border-status-warning/40 bg-status-warning/10 px-2 py-0.5 text-[10px] font-medium text-status-warning hover:bg-status-warning/20"
                            >
                              Send back
                            </button>
                          </div>
                        ) : card.column === 'Blocked' ? (
                          <button
                            type="button"
                            onClick={() => {
                              void onUpdateCard(card.id, { column: 'Backlog' });
                            }}
                            className="inline-flex items-center gap-1 rounded border border-border-strong bg-secondary px-2 py-0.5 text-[10px] font-medium text-secondary-foreground hover:bg-accent"
                          >
                            <RotateCcw className="h-2.5 w-2.5" />
                            Backlog
                          </button>
                        ) : (
                          <span />
                        )}

                        <select
                          aria-label={`Move ${card.code} stage`}
                          value={card.column}
                          onChange={(e) => {
                            const found = ALL_BOARD_COLUMNS.find(
                              (c) => c === e.target.value,
                            );
                            if (found !== undefined) {
                              void onUpdateCard(card.id, { column: found });
                            }
                          }}
                          className="rounded border border-input bg-muted px-1.5 py-0.5 text-[10px] text-secondary-foreground focus:outline-none"
                        >
                          {ALL_BOARD_COLUMNS.map((col) => (
                            <option key={col} value={col}>
                              {formatBoardColumnLabel(col)}
                            </option>
                          ))}
                        </select>
                      </div>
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
