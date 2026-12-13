import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowRoundDef, FlowTurnDef } from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import { Diamond, HelpCircle, Plus, Repeat } from 'lucide-react';
import { FlowRoundsManagerPopover } from './FlowRoundsManagerPopover';

export interface FlowUpperTimelineHeaderProps {
  readonly activeTurnFilter: string | null;
  readonly onSelectTurn: (turnId: string | null) => void;
  readonly activeRoundFilter?: string | null | undefined;
  readonly onSelectRound?: ((roundId: string | null) => void) | undefined;
}

type TimelineSegment =
  | {
      readonly kind: 'round';
      readonly sortOrder: number;
      readonly tieBreak: number;
      readonly round: FlowRoundDef;
      readonly turns: readonly FlowTurnDef[];
    }
  | {
      readonly kind: 'turn';
      readonly sortOrder: number;
      readonly tieBreak: number;
      readonly turn: FlowTurnDef;
    };

function parseTurnNumber(turn: FlowTurnDef, fallbackIndex: number): string {
  const match = /^(\d+)\b/.exec(turn.title.trim());
  if (match !== null && match[1] !== undefined) {
    return match[1];
  }
  return String(turn.order_index > 0 ? turn.order_index : fallbackIndex + 1);
}

function parseTurnShortName(turn: FlowTurnDef): string {
  const trimmed = turn.title.trim();
  const stripped = trimmed.replace(/^\d+\s+/, '').trim();
  return stripped.length > 0 ? stripped : trimmed;
}

function AutoConnector(): ReactElement {
  return (
    <div
      aria-hidden="true"
      className="flex shrink-0 items-center gap-1 px-1 text-zinc-600"
    >
      <span className="h-px w-4 bg-zinc-800" />
      <Diamond className="h-2.5 w-2.5 text-zinc-500" />
      <span className="text-[10px] text-zinc-500">auto</span>
      <span className="h-px w-4 bg-zinc-800" />
    </div>
  );
}

export function FlowUpperTimelineHeader(
  props: FlowUpperTimelineHeaderProps,
): ReactElement {
  const {
    activeTurnFilter,
    onSelectTurn,
    activeRoundFilter,
    onSelectRound,
  } = props;

  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);

  const [isRoundsManagerOpen, setIsRoundsManagerOpen] =
    useState<boolean>(false);
  const [focusedRoundId, setFocusedRoundId] = useState<string | null>(null);

  const sortedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const sortedRounds = useMemo<readonly FlowRoundDef[]>(() => {
    const rounds = flowUiMeta?.rounds ?? [];
    return [...rounds].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const populatedTurnIds = useMemo<ReadonlySet<string>>(() => {
    const set = new Set<string>();
    for (const node of nodes) {
      const turnId = node.ui_meta?.turn_id;
      if (turnId !== undefined && turnId !== null && turnId.length > 0) {
        set.add(turnId);
      }
    }
    return set;
  }, [nodes]);

  const turnIndexById = useMemo<ReadonlyMap<string, number>>(() => {
    const map = new Map<string, number>();
    sortedTurns.forEach((turn, idx) => {
      map.set(turn.id, idx);
    });
    return map;
  }, [sortedTurns]);

  const timelineSegments = useMemo<readonly TimelineSegment[]>(() => {
    const segments: TimelineSegment[] = [];
    const assignedTurnIds = new Set<string>();

    for (const round of sortedRounds) {
      const roundTurnIdSet = new Set(round.turn_ids);
      const memberTurns = sortedTurns.filter((turn) => {
        if (!roundTurnIdSet.has(turn.id) || assignedTurnIds.has(turn.id)) {
          return false;
        }
        assignedTurnIds.add(turn.id);
        return true;
      });
      const firstMember = memberTurns[0];
      const sortOrder =
        firstMember !== undefined
          ? firstMember.order_index
          : 100_000 + round.order_index;

      segments.push({
        kind: 'round',
        sortOrder,
        tieBreak: round.order_index,
        round,
        turns: memberTurns,
      });
    }

    for (const turn of sortedTurns) {
      if (!assignedTurnIds.has(turn.id)) {
        segments.push({
          kind: 'turn',
          sortOrder: turn.order_index,
          tieBreak: turn.order_index,
          turn,
        });
      }
    }

    segments.sort(
      (left, right) =>
        left.sortOrder - right.sortOrder || left.tieBreak - right.tieBreak,
    );
    return segments;
  }, [sortedRounds, sortedTurns]);

  const renderTurnNode = (
    turn: FlowTurnDef,
    fallbackIndex: number,
  ): ReactElement => {
    const isSelected = activeTurnFilter === turn.id;
    const isPopulated = isSelected || populatedTurnIds.has(turn.id);
    const badgeNum = parseTurnNumber(turn, fallbackIndex);
    const shortName = parseTurnShortName(turn);

    return (
      <button
        key={turn.id}
        type="button"
        data-testid={`timeline-turn-${turn.id}`}
        aria-pressed={isSelected}
        onClick={(): void => {
          onSelectTurn(isSelected ? null : turn.id);
        }}
        title={turn.description.length > 0 ? turn.description : turn.title}
        className={
          isSelected
            ? 'group flex min-w-[76px] max-w-[116px] cursor-pointer flex-col items-center rounded-lg border border-emerald-400/60 bg-emerald-500/10 px-2 py-1 text-center transition-colors'
            : 'group flex min-w-[72px] max-w-[116px] cursor-pointer flex-col items-center rounded-lg border border-transparent px-2 py-1 text-center transition-colors hover:border-zinc-800 hover:bg-zinc-900/60'
        }
      >
        <span
          className={
            isPopulated
              ? 'flex h-6 w-6 items-center justify-center rounded-full border border-emerald-400 bg-emerald-500 text-[11px] font-semibold text-zinc-950'
              : 'flex h-6 w-6 items-center justify-center rounded-full border border-zinc-700 bg-zinc-900 text-[11px] font-semibold text-zinc-400'
          }
        >
          {badgeNum}
        </span>
        <span className="mt-1 line-clamp-1 text-[11px] font-medium text-zinc-200">
          {shortName}
        </span>
      </button>
    );
  };

  return (
    <>
      <div
        data-testid="flow-upper-timeline"
        className="flex shrink-0 items-center justify-between gap-3 overflow-x-auto border-b border-zinc-800/80 bg-[#0b0b0d] px-4 py-2"
      >
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <span className="shrink-0 rounded border border-amber-500/35 bg-amber-500/10 px-2 py-0.5 font-mono text-[10px] font-semibold tracking-wider text-amber-300">
            TurnRound
          </span>

          {timelineSegments.length === 0 ? (
            <span className="px-2 text-xs text-zinc-500">
              No turns configured yet — add a turn or round to structure this
              flow.
            </span>
          ) : (
            <div className="flex items-center gap-1">
              {timelineSegments.map((segment, segIndex) => (
                <div
                  key={
                    segment.kind === 'round'
                      ? `seg-round-${segment.round.id}`
                      : `seg-turn-${segment.turn.id}`
                  }
                  className="flex items-center"
                >
                  {segIndex > 0 ? <AutoConnector /> : null}

                  {segment.kind === 'round' ? (
                    <div
                      data-testid={`timeline-round-container-${segment.round.id}`}
                      className={
                        activeRoundFilter === segment.round.id
                          ? 'flex flex-col gap-1 rounded-xl border border-dashed border-amber-400/70 bg-amber-500/10 px-2.5 pb-1.5 pt-1.5 transition-colors'
                          : 'flex flex-col gap-1 rounded-xl border border-dashed border-zinc-700/80 bg-[#101013] px-2.5 pb-1.5 pt-1.5 transition-colors'
                      }
                    >
                      <div className="flex items-center justify-between gap-2 px-0.5">
                        <button
                          type="button"
                          data-testid={`timeline-round-${segment.round.id}`}
                          aria-pressed={activeRoundFilter === segment.round.id}
                          onClick={(): void => {
                            const next =
                              activeRoundFilter === segment.round.id
                                ? null
                                : segment.round.id;
                            onSelectRound?.(next);
                            useFlowGraphStore
                              .getState()
                              .setActiveFlowRound(segment.round.id);
                          }}
                          title={`Focus ${segment.round.short_label} · ${segment.round.title}`}
                          className={
                            activeRoundFilter === segment.round.id
                              ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-amber-400/60 bg-amber-500/20 px-2 py-0.5 text-[10px] font-semibold text-amber-200 transition-colors'
                              : 'inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 py-0.5 text-[10px] font-medium text-zinc-300 transition-colors hover:border-zinc-700 hover:text-zinc-100'
                          }
                        >
                          <span className="font-mono font-semibold text-amber-300">
                            {`${segment.round.short_label} · ${segment.round.title}`}
                          </span>
                          <span className="inline-flex items-center gap-0.5 text-[9px] text-zinc-400">
                            <Repeat
                              className="h-2.5 w-2.5 text-amber-400/80"
                              aria-hidden="true"
                            />
                            <span>
                              {segment.round.auto_advance
                                ? 'repeat pass · auto'
                                : 'repeat pass'}
                            </span>
                          </span>
                        </button>
                      </div>

                      {segment.turns.length > 0 ? (
                        <div className="flex items-center gap-1">
                          {segment.turns.map((turn, innerIdx) => (
                            <div
                              key={turn.id}
                              className="flex items-center gap-1"
                            >
                              {innerIdx > 0 ? (
                                <span
                                  className="h-px w-3 border-t border-dashed border-zinc-700"
                                  aria-hidden="true"
                                />
                              ) : null}
                              {renderTurnNode(
                                turn,
                                turnIndexById.get(turn.id) ?? innerIdx,
                              )}
                            </div>
                          ))}
                        </div>
                      ) : (
                        <button
                          type="button"
                          onClick={(): void => {
                            setFocusedRoundId(segment.round.id);
                            setIsRoundsManagerOpen(true);
                          }}
                          className="cursor-pointer rounded-lg border border-dashed border-zinc-800 px-2.5 py-2 text-[10px] text-zinc-400 transition-colors hover:border-zinc-700 hover:text-zinc-200"
                        >
                          No turns assigned — click Define rounds
                        </button>
                      )}
                    </div>
                  ) : (
                    renderTurnNode(
                      segment.turn,
                      turnIndexById.get(segment.turn.id) ?? segIndex,
                    )
                  )}
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            data-testid="timeline-add-turn"
            onClick={(): void => {
              const nextIndex = sortedTurns.length + 1;
              useFlowGraphStore
                .getState()
                .addFlowTurn(`${String(nextIndex)} Turn ${String(nextIndex)}`);
            }}
            className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#121215] px-2.5 text-[11px] font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-800"
          >
            <Plus className="h-3 w-3" aria-hidden="true" />
            <span>+ Turn</span>
          </button>

          <button
            type="button"
            data-testid="timeline-add-round"
            onClick={(): void => {
              const created = useFlowGraphStore.getState().addFlowRound();
              setFocusedRoundId(created.id);
              setIsRoundsManagerOpen(true);
            }}
            className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#121215] px-2.5 text-[11px] font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-800"
          >
            <Repeat className="h-3 w-3 text-amber-400" aria-hidden="true" />
            <span>+ Round</span>
          </button>

          <button
            type="button"
            data-testid="timeline-define-rounds"
            aria-expanded={isRoundsManagerOpen}
            onClick={(): void => {
              setFocusedRoundId(null);
              setIsRoundsManagerOpen((prev) => !prev);
            }}
            className={
              isRoundsManagerOpen
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-amber-500/50 bg-amber-500/15 px-2.5 text-[11px] font-medium text-amber-200 transition-colors'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#121215] px-2.5 text-[11px] font-medium text-zinc-300 transition-colors hover:border-zinc-700 hover:bg-zinc-800 hover:text-zinc-100'
            }
          >
            <HelpCircle className="h-3 w-3 text-amber-400" aria-hidden="true" />
            <span>Define rounds</span>
          </button>
        </div>
      </div>

      <FlowRoundsManagerPopover
        isOpen={isRoundsManagerOpen}
        focusedRoundId={focusedRoundId}
        activeRoundFilter={activeRoundFilter}
        onSelectRound={onSelectRound}
        onClose={(): void => {
          setIsRoundsManagerOpen(false);
        }}
      />
    </>
  );
}
