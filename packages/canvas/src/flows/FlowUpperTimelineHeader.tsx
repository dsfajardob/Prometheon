import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { FlowRoundDef, FlowTurnDef } from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import { Diamond, Plus, Repeat } from 'lucide-react';

export interface FlowUpperTimelineHeaderProps {
  readonly activeTurnFilter: string | null;
  readonly onSelectTurn: (turnId: string | null) => void;
}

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
  const { activeTurnFilter, onSelectTurn } = props;

  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);

  const sortedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const sortedRounds = useMemo<readonly FlowRoundDef[]>(() => {
    const rounds = flowUiMeta?.rounds ?? [];
    return [...rounds].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const activeRoundId =
    flowUiMeta?.active_round_id ??
    (sortedRounds.length > 0
      ? (sortedRounds[sortedRounds.length - 1]?.id ?? null)
      : null);

  const activeRound = useMemo<FlowRoundDef | null>(
    () =>
      activeRoundId !== null
        ? (sortedRounds.find((round) => round.id === activeRoundId) ?? null)
        : null,
    [sortedRounds, activeRoundId],
  );

  const nodeCountByTurn = useMemo<ReadonlyMap<string, number>>(() => {
    const counts = new Map<string, number>();
    for (const node of nodes) {
      const turnId = node.ui_meta?.turn_id;
      if (turnId !== undefined && turnId !== null && turnId.length > 0) {
        counts.set(turnId, (counts.get(turnId) ?? 0) + 1);
      }
    }
    return counts;
  }, [nodes]);

  const activeRoundTurnIdSet = useMemo<ReadonlySet<string>>(
    () => new Set(activeRound?.turn_ids ?? []),
    [activeRound],
  );

  const activeRoundTurns = useMemo<readonly FlowTurnDef[]>(
    () =>
      activeRound !== null
        ? sortedTurns.filter((turn) => activeRoundTurnIdSet.has(turn.id))
        : [],
    [activeRound, sortedTurns, activeRoundTurnIdSet],
  );

  const minActiveOrder =
    activeRoundTurns.length > 0
      ? (activeRoundTurns[0]?.order_index ?? Number.POSITIVE_INFINITY)
      : Number.POSITIVE_INFINITY;

  const beforeActiveTurns = sortedTurns.filter(
    (turn) =>
      !activeRoundTurnIdSet.has(turn.id) && turn.order_index < minActiveOrder,
  );
  const afterActiveTurns = sortedTurns.filter(
    (turn) =>
      !activeRoundTurnIdSet.has(turn.id) && turn.order_index >= minActiveOrder,
  );

  const priorRounds =
    activeRound !== null
      ? sortedRounds.filter(
          (round) => round.order_index < activeRound.order_index,
        )
      : sortedRounds;
  const laterRounds =
    activeRound !== null
      ? sortedRounds.filter(
          (round) => round.order_index > activeRound.order_index,
        )
      : [];

  const renderTurnNode = (
    turn: FlowTurnDef,
    index: number,
  ): ReactElement => {
    const isSelected = activeTurnFilter === turn.id;
    const nodeCount = nodeCountByTurn.get(turn.id) ?? 0;
    const badgeNum = parseTurnNumber(turn, index);
    const shortName = parseTurnShortName(turn);
    const isActiveOrPopulated = isSelected || nodeCount > 0;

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
            ? 'group flex min-w-[84px] max-w-[120px] cursor-pointer flex-col items-center rounded-lg border border-emerald-400/60 bg-emerald-500/10 px-2.5 py-1.5 text-center transition-colors'
            : 'group flex min-w-[80px] max-w-[120px] cursor-pointer flex-col items-center rounded-lg border border-transparent px-2.5 py-1.5 text-center transition-colors hover:border-zinc-800 hover:bg-zinc-900/60'
        }
      >
        <span
          className={
            isActiveOrPopulated
              ? 'flex h-6 w-6 items-center justify-center rounded-full border border-emerald-400 bg-emerald-500 text-[11px] font-semibold text-zinc-950'
              : 'flex h-6 w-6 items-center justify-center rounded-full border border-zinc-700 bg-zinc-900 text-[11px] font-semibold text-zinc-400'
          }
        >
          {badgeNum}
        </span>
        <span className="mt-1 line-clamp-1 text-[11px] font-medium text-zinc-200">
          {shortName}
        </span>
        <span className="mt-0.5 font-mono text-[10px] leading-tight text-zinc-500">
          {`${String(nodeCount)} ${nodeCount === 1 ? 'node' : 'nodes'}`}
        </span>
      </button>
    );
  };

  const renderRoundMarker = (round: FlowRoundDef): ReactElement => {
    const isSelected = activeRound?.id === round.id;
    return (
      <button
        key={round.id}
        type="button"
        data-testid={`timeline-round-${round.id}`}
        aria-pressed={isSelected}
        onClick={(): void => {
          useFlowGraphStore.getState().setActiveFlowRound(round.id);
        }}
        className={
          isSelected
            ? 'flex min-w-[78px] cursor-pointer flex-col items-center rounded-lg border border-emerald-400/60 bg-emerald-500/10 px-2.5 py-1.5 text-center transition-colors'
            : 'flex min-w-[74px] cursor-pointer flex-col items-center rounded-lg border border-transparent px-2.5 py-1.5 text-center transition-colors hover:border-zinc-800 hover:bg-zinc-900/60'
        }
      >
        <span className="flex h-6 w-6 items-center justify-center rounded-full border border-emerald-400/80 bg-emerald-500/90 font-mono text-[10px] font-bold text-zinc-950">
          {round.short_label}
        </span>
        <span className="mt-1 inline-flex items-center gap-0.5 text-[11px] font-medium text-zinc-300">
          <span>{round.title}</span>
          <span className="font-mono text-[10px] text-zinc-500">&lt;&gt;</span>
        </span>
        <span className="mt-0.5 font-mono text-[10px] leading-tight text-zinc-500">
          {`${String(round.turn_ids.length)} turns`}
        </span>
      </button>
    );
  };

  return (
    <div
      data-testid="flow-upper-timeline"
      className="flex shrink-0 items-center justify-between gap-3 overflow-x-auto border-b border-zinc-800/80 bg-[#0b0b0d] px-4 py-2"
    >
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        <span className="shrink-0 rounded border border-amber-500/35 bg-amber-500/10 px-2 py-0.5 font-mono text-[10px] font-semibold tracking-wider text-amber-300">
          TurnRound
        </span>

        {sortedTurns.length === 0 && sortedRounds.length === 0 ? (
          <span className="px-2 text-xs text-zinc-500">
            No turns configured yet — add a turn or round to structure this flow.
          </span>
        ) : (
          <div className="flex items-center gap-1">
            {beforeActiveTurns.map((turn, idx) => (
              <div key={turn.id} className="flex items-center">
                {idx > 0 ? (
                  <span className="h-px w-4 bg-zinc-800" aria-hidden="true" />
                ) : null}
                {renderTurnNode(turn, idx)}
              </div>
            ))}

            {priorRounds.map((round, idx) => (
              <div key={round.id} className="flex items-center">
                {beforeActiveTurns.length > 0 || idx > 0 ? (
                  <AutoConnector />
                ) : null}
                {renderRoundMarker(round)}
              </div>
            ))}

            {activeRound !== null && activeRoundTurns.length > 0 ? (
              <div className="flex items-center">
                {beforeActiveTurns.length > 0 || priorRounds.length > 0 ? (
                  <AutoConnector />
                ) : null}
                <div
                  data-testid={`timeline-round-container-${activeRound.id}`}
                  className="relative flex items-center gap-1.5 rounded-xl border border-dashed border-zinc-800 bg-[#101013] px-2.5 pb-1.5 pt-3.5"
                >
                  <span className="absolute -top-2 left-3 bg-[#0b0b0d] px-1.5 font-mono text-[9px] font-semibold uppercase tracking-widest text-zinc-400">
                    {`ROUND ${String(activeRound.order_index)}`}
                  </span>
                  {activeRoundTurns.map((turn, innerIdx) => (
                    <div key={turn.id} className="flex items-center gap-1">
                      {innerIdx > 0 ? (
                        <span
                          className="h-px w-4 border-t border-dashed border-zinc-700"
                          aria-hidden="true"
                        />
                      ) : null}
                      {renderTurnNode(turn, innerIdx)}
                    </div>
                  ))}
                </div>
              </div>
            ) : activeRound !== null ? (
              <div className="flex items-center">
                {beforeActiveTurns.length > 0 || priorRounds.length > 0 ? (
                  <AutoConnector />
                ) : null}
                {renderRoundMarker(activeRound)}
              </div>
            ) : null}

            {afterActiveTurns.map((turn, idx) => (
              <div key={turn.id} className="flex items-center">
                <span className="h-px w-4 bg-zinc-800" aria-hidden="true" />
                {renderTurnNode(turn, idx)}
              </div>
            ))}

            {laterRounds.map((round) => (
              <div key={round.id} className="flex items-center">
                <AutoConnector />
                {renderRoundMarker(round)}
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
            useFlowGraphStore.getState().addFlowRound();
          }}
          className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#121215] px-2.5 text-[11px] font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-800"
        >
          <Repeat className="h-3 w-3 text-amber-400" aria-hidden="true" />
          <span>+ Round</span>
        </button>
      </div>
    </div>
  );
}
