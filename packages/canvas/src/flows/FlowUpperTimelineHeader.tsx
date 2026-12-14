import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowNode, FlowRoundDef, FlowTurnDef } from '@prometheon/contracts';
import {
  formatFlowStepOutputBadge,
  resolveFlowStepOutputSpec,
  useFlowGraphStore,
} from '@prometheon/domain';
import { ArrowRight, HelpCircle, Repeat } from 'lucide-react';
import { FlowRoundsManagerPopover } from './FlowRoundsManagerPopover';

export interface FlowUpperTimelineHeaderProps {
  readonly activeTurnFilter: string | null;
  readonly selectedStepId?: string | null | undefined;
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

function StepDagConnector(): ReactElement {
  return (
    <div
      aria-hidden="true"
      className="flex shrink-0 items-center gap-0.5 px-1 text-muted-foreground"
    >
      <span className="h-px w-3 bg-border-strong" />
      <ArrowRight className="h-3 w-3 text-muted-foreground" />
    </div>
  );
}

export function FlowUpperTimelineHeader(
  props: FlowUpperTimelineHeaderProps,
): ReactElement {
  const {
    activeTurnFilter,
    selectedStepId,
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

  const membersByTurnId = useMemo<ReadonlyMap<string, readonly FlowNode[]>>(
    () => {
      const map = new Map<string, FlowNode[]>();
      for (const node of nodes) {
        const turnId = node.ui_meta?.turn_id;
        if (turnId !== undefined && turnId !== null && turnId.length > 0) {
          const list = map.get(turnId);
          if (list === undefined) {
            map.set(turnId, [node]);
          } else {
            list.push(node);
          }
        }
      }
      return map;
    },
    [nodes],
  );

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
    const isSelected =
      activeTurnFilter === turn.id || selectedStepId === turn.id;
    const isPopulated = isSelected || populatedTurnIds.has(turn.id);
    const badgeNum = parseTurnNumber(turn, fallbackIndex);
    const shortName = parseTurnShortName(turn);
    const stepOutputSpec = resolveFlowStepOutputSpec(
      turn,
      membersByTurnId.get(turn.id) ?? [],
    );
    const stepOutputLabel = formatFlowStepOutputBadge(stepOutputSpec);

    return (
      <button
        key={turn.id}
        type="button"
        data-testid={`timeline-turn-${turn.id}`}
        aria-pressed={isSelected}
        onClick={(): void => {
          onSelectTurn(isSelected && activeTurnFilter === turn.id ? null : turn.id);
        }}
        title={`${turn.title} → out ${stepOutputLabel}${turn.description.length > 0 ? ` — ${turn.description}` : ''}`}
        className={
          isSelected
            ? 'group flex min-w-[84px] max-w-[148px] cursor-pointer flex-col items-start rounded-md bg-primary/10 px-2.5 py-1 text-left transition-colors'
            : 'group flex min-w-[84px] max-w-[148px] cursor-pointer flex-col items-start rounded-md px-2.5 py-1 text-left transition-colors hover:bg-accent/60'
        }
      >
        <div className="flex w-full items-center gap-1.5">
          <span
            className={
              isSelected
                ? 'shrink-0 font-mono text-[10.5px] font-semibold tabular-nums text-primary'
                : isPopulated
                  ? 'shrink-0 font-mono text-[10.5px] font-medium tabular-nums text-muted-foreground'
                  : 'shrink-0 font-mono text-[10.5px] tabular-nums text-muted-foreground/60'
            }
          >
            {badgeNum}
          </span>
          <span
            className={
              isSelected
                ? 'line-clamp-1 text-xs font-semibold text-primary'
                : 'line-clamp-1 text-xs font-medium text-foreground'
            }
          >
            {shortName}
          </span>
        </div>
        <span className="line-clamp-1 font-mono text-[9.5px] text-muted-foreground">
          {stepOutputLabel}
        </span>
      </button>
    );
  };

  return (
    <>
      <div
        data-testid="flow-upper-timeline"
        className="flex shrink-0 items-center justify-between gap-3 border-b border-border bg-background px-4 py-1"
      >
        <div className="prometheon-sidebar-scroll flex min-w-0 flex-1 items-center gap-2 overflow-x-auto py-0.5">
          <span className="shrink-0 pr-1 text-[11px] font-medium text-muted-foreground">
            Step DAG
          </span>

          {timelineSegments.length === 0 ? (
            <span className="px-2 text-xs text-muted-foreground">
              No steps configured yet — click + Step to structure this flow.
            </span>
          ) : (
            <div className="flex items-center gap-0.5">
              {timelineSegments.map((segment, segIndex) => (
                <div
                  key={
                    segment.kind === 'round'
                      ? `seg-round-${segment.round.id}`
                      : `seg-turn-${segment.turn.id}`
                  }
                  className="flex items-center"
                >
                  {segIndex > 0 ? <StepDagConnector /> : null}

                  {segment.kind === 'round' ? (
                    <div
                      data-testid={`timeline-round-container-${segment.round.id}`}
                      className={
                        activeRoundFilter === segment.round.id
                          ? 'flex flex-col gap-1 rounded-xl border border-dashed border-status-warning/65 bg-status-warning/10 px-2.5 pb-1.5 pt-1.5 transition-colors'
                          : 'flex flex-col gap-1 rounded-xl border border-dashed border-border-strong bg-muted/60 px-2.5 pb-1.5 pt-1.5 transition-colors'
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
                              ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-status-warning/60 bg-status-warning/15 px-2 py-0.5 text-[10px] font-semibold text-status-warning transition-colors'
                              : 'inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-border bg-card px-2 py-0.5 text-[10px] font-medium text-card-foreground transition-colors hover:border-border-strong hover:bg-accent'
                          }
                        >
                          <span className="font-mono font-semibold text-status-warning">
                            {`${segment.round.short_label} · ${segment.round.title}`}
                          </span>
                          <span className="inline-flex items-center gap-0.5 text-[9px] text-muted-foreground">
                            <Repeat
                              className="h-2.5 w-2.5 text-status-warning"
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
                                  className="h-px w-3 border-t border-dashed border-border-strong"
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
                          className="cursor-pointer rounded-lg border border-dashed border-border px-2.5 py-2 text-[10px] text-muted-foreground transition-colors hover:border-border-strong hover:text-foreground"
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
                .addFlowTurn(`${String(nextIndex)} Step ${String(nextIndex)}`);
            }}
            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
          >
            <span>+ Step</span>
          </button>

          {sortedRounds.length > 0 ? (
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
                  ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-status-warning/50 bg-status-warning/15 px-2.5 text-[11px] font-semibold text-status-warning transition-colors'
                  : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-border bg-secondary px-2.5 text-[11px] font-medium text-secondary-foreground transition-colors hover:border-border-strong hover:bg-accent hover:text-accent-foreground'
              }
            >
              <HelpCircle
                className="h-3 w-3 text-status-warning"
                aria-hidden="true"
              />
              <span>Legacy rounds</span>
            </button>
          ) : null}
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
