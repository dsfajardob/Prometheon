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
  UpdateSessionCardRequest,
} from '@prometheon/contracts';
import {
  AlertTriangle,
  CheckCircle2,
  CircleDot,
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
}

const CARD_SIZES: readonly CardSize[] = ['S', 'M', 'L'];

function renderCardStatusIcon(column: BoardColumn): ReactElement {
  switch (column) {
    case 'Done':
      return <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400" />;
    case 'Blocked':
      return <AlertTriangle className="h-3.5 w-3.5 text-rose-400" />;
    case 'HumanReview':
      return <CircleDot className="h-3.5 w-3.5 text-amber-400" />;
    case 'Backlog':
    case 'InProgress':
    case 'ToTest':
      return <CircleDot className="h-3.5 w-3.5 text-zinc-500" />;
    default: {
      const unreachable: never = column;
      return unreachable;
    }
  }
}

export function BoardView(props: BoardViewProps): ReactElement {
  const { session, agents, onAddCard, onUpdateCard } = props;

  const [searchQuery, setSearchQuery] = useState<string>('');
  const [agentFilter, setAgentFilter] = useState<string>('ALL');
  const [tagFilter, setTagFilter] = useState<string>('ALL');
  const [roundFilter, setRoundFilter] = useState<string>('ALL');
  const [showAddForm, setShowAddForm] = useState<boolean>(false);

  const [newTitle, setNewTitle] = useState<string>('');
  const [newGroup, setNewGroup] = useState<string>('');
  const [newTags, setNewTags] = useState<string>('');
  const [newAgent, setNewAgent] = useState<string>('');
  const [newColumn, setNewColumn] = useState<BoardColumn>('Backlog');
  const [newSize, setNewSize] = useState<CardSize>('M');
  const [renderClockMs] = useState<number>(() => Date.now());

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
    const req: CreateSessionCardRequest = {
      title: trimmed,
      brief: trimmed,
      column: newColumn,
      group_name: newGroup.trim().length > 0 ? newGroup.trim() : null,
      tags,
      depends_on_codes: [],
      assigned_agent_name: newAgent.length > 0 ? newAgent : null,
      author_name: 'You',
      round: session.current_round,
      size: newSize,
    };
    setNewTitle('');
    setNewGroup('');
    setNewTags('');
    setShowAddForm(false);
    void onAddCard(req);
  };

  return (
    <div data-testid="session-view-board" className="space-y-4 px-5 py-4">
      {/* Filter bar */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <div className="relative">
            <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-zinc-500" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => {
                setSearchQuery(e.target.value);
              }}
              placeholder="Search by title or ID"
              className="w-56 rounded-lg border border-zinc-800 bg-[#121215] py-1.5 pl-8 pr-3 text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-600 focus:outline-none"
            />
          </div>

          <select
            aria-label="Filter by agent"
            value={agentFilter}
            onChange={(e) => {
              setAgentFilter(e.target.value);
            }}
            className="rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1.5 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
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
            className="rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1.5 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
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
            className="rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1.5 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
          >
            <option value="ALL">All rounds</option>
            {distinctRounds.map((round) => (
              <option key={round} value={String(round)}>
                Round {String(round)}
              </option>
            ))}
          </select>
        </div>

        <button
          type="button"
          data-testid="board-add-card-toggle"
          onClick={() => {
            setShowAddForm((prev) => !prev);
          }}
          className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-1.5 text-xs font-medium text-zinc-200 hover:border-zinc-700 hover:bg-zinc-900"
        >
          <Plus className="h-3.5 w-3.5" />
          Add card
        </button>
      </div>

      {showAddForm ? (
        <form
          onSubmit={handleCreateCard}
          className="grid grid-cols-12 gap-2 rounded-xl border border-zinc-800 bg-[#121215] p-3"
        >
          <input
            type="text"
            required
            value={newTitle}
            onChange={(e) => {
              setNewTitle(e.target.value);
            }}
            placeholder="Card title..."
            className="col-span-4 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:outline-none"
          />
          <input
            type="text"
            value={newGroup}
            onChange={(e) => {
              setNewGroup(e.target.value);
            }}
            placeholder="Group (e.g. setup)"
            className="col-span-2 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:outline-none"
          />
          <input
            type="text"
            value={newTags}
            onChange={(e) => {
              setNewTags(e.target.value);
            }}
            placeholder="Tags (comma-separated)"
            className="col-span-2 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:outline-none"
          />
          <select
            value={newAgent}
            onChange={(e) => {
              setNewAgent(e.target.value);
            }}
            className="col-span-1 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2 py-1.5 text-xs text-zinc-200"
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
            className="col-span-1 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2 py-1.5 text-xs text-zinc-200"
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
            className="col-span-1 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2 py-1.5 text-xs text-zinc-200"
          >
            {CARD_SIZES.map((s) => (
              <option key={s} value={s}>
                Size {s}
              </option>
            ))}
          </select>
          <button
            type="submit"
            className="col-span-1 rounded-lg bg-zinc-100 px-2.5 py-1.5 text-xs font-semibold text-zinc-950 hover:bg-white"
          >
            Create
          </button>
        </form>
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
              className="flex min-w-[200px] flex-col rounded-xl border border-zinc-800/90 bg-[#0e0e11]"
            >
              <div className="flex items-center justify-between border-b border-zinc-800/80 px-3 py-2.5">
                <span className="text-[11px] font-semibold tracking-wider text-zinc-400">
                  {formatBoardColumnLabel(column)}
                </span>
                <span className="rounded-full bg-zinc-900 px-2 py-0.5 text-[10px] font-medium text-zinc-400">
                  {String(columnCards.length)}
                </span>
              </div>

              <div className="flex-1 space-y-2.5 p-2.5">
                {columnCards.map((card) => (
                  <div
                    key={card.id}
                    data-testid={`board-card-${card.code}`}
                    className="rounded-xl border border-zinc-800/90 bg-[#121215] p-3 text-xs"
                  >
                    <div className="flex items-center justify-between">
                      <span className="font-mono text-[11px] text-zinc-500">
                        {card.code}
                      </span>
                      {renderCardStatusIcon(card.column)}
                    </div>

                    <h4 className="mt-1.5 text-xs font-medium leading-snug text-zinc-100">
                      {card.title}
                    </h4>

                    <div className="mt-2 flex flex-wrap gap-1">
                      {card.tags.map((tag) => (
                        <span
                          key={tag}
                          className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] text-zinc-400"
                        >
                          {tag}
                        </span>
                      ))}
                      {card.group_name !== null &&
                      card.group_name !== undefined &&
                      card.group_name.length > 0 ? (
                        <span className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] text-zinc-400">
                          group: {card.group_name}
                        </span>
                      ) : null}
                      <span className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] text-zinc-500">
                        iter {String(card.iteration)}/{String(card.max_iterations)}
                      </span>
                    </div>

                    {card.depends_on_codes.length > 0 ? (
                      <p className="mt-2 text-[10px] text-zinc-500">
                        Depends on {card.depends_on_codes.join(', ')}
                      </p>
                    ) : null}

                    <div className="mt-2.5 flex items-center justify-between border-t border-zinc-800/70 pt-2 text-[10px] text-zinc-500">
                      <span>
                        by {card.assigned_agent_name ?? card.author_name}
                      </span>
                      <span>
                        {formatTokensCompact(card.total_tokens)} tok &middot;{' '}
                        {formatRelativeTime(
                          card.updated_at_utc_ms,
                          Math.max(renderClockMs, session.updated_at_utc_ms),
                        )}
                      </span>
                    </div>

                    <div className="mt-2 flex items-center justify-between gap-1.5">
                      {card.column === 'HumanReview' ? (
                        <button
                          type="button"
                          onClick={() => {
                            void onUpdateCard(card.id, { column: 'Done' });
                          }}
                          className="rounded border border-emerald-500/40 bg-emerald-500/10 px-2 py-0.5 text-[10px] font-medium text-emerald-300 hover:bg-emerald-500/20"
                        >
                          Approve
                        </button>
                      ) : card.column === 'Blocked' ? (
                        <button
                          type="button"
                          onClick={() => {
                            void onUpdateCard(card.id, { column: 'Backlog' });
                          }}
                          className="inline-flex items-center gap-1 rounded border border-zinc-700 bg-zinc-900 px-2 py-0.5 text-[10px] font-medium text-zinc-200 hover:bg-zinc-800"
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
                        className="rounded border border-zinc-800 bg-[#0b0b0d] px-1.5 py-0.5 text-[10px] text-zinc-400 focus:outline-none"
                      >
                        {ALL_BOARD_COLUMNS.map((col) => (
                          <option key={col} value={col}>
                            {formatBoardColumnLabel(col)}
                          </option>
                        ))}
                      </select>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
