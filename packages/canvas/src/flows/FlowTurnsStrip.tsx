import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type {
  EdgeInteraction,
  EdgeKind,
  FlowNode,
  FlowRoundDef,
  FlowTurnDef,
} from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import {
  ArrowRight,
  Eye,
  EyeOff,
  MessageSquare,
  Repeat,
  X,
} from 'lucide-react';

export interface FlowTurnsStripProps {
  readonly activeTurnFilter: string | null;
  readonly onChangeTurnFilter: (turnId: string | null) => void;
  readonly activeRoundFilter?: string | null | undefined;
  readonly onChangeRoundFilter?: ((roundId: string | null) => void) | undefined;
  readonly edgeMode?: EdgeKind | undefined;
  readonly edgeInteraction?: EdgeInteraction | undefined;
  readonly onChangeEdgeMode?: ((mode: EdgeKind) => void) | undefined;
  readonly onChangeEdgeInteraction?:
    | ((interaction: EdgeInteraction) => void)
    | undefined;
  readonly hideTalkLines?: boolean | undefined;
  readonly onToggleHideTalkLines?: (() => void) | undefined;
  readonly showRightViewControls?: boolean | undefined;
}

function formatNumberedTurnTitle(
  turn: FlowTurnDef,
  fallbackIndex: number,
): string {
  const trimmed = turn.title.trim();
  if (/^\d+\b/.test(trimmed)) {
    return trimmed;
  }
  const num = turn.order_index > 0 ? turn.order_index : fallbackIndex + 1;
  return `${String(num)} ${trimmed}`;
}

export function FlowTurnsStrip(props: FlowTurnsStripProps): ReactElement {
  const {
    activeTurnFilter,
    onChangeTurnFilter,
    activeRoundFilter,
    onChangeRoundFilter,
    edgeMode = 'Forward',
    edgeInteraction = 'OutputHandoff',
    onChangeEdgeMode,
    onChangeEdgeInteraction,
    hideTalkLines = false,
    onToggleHideTalkLines,
    showRightViewControls = false,
  } = props;

  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const nodeCount = useFlowGraphStore((state) => state.nodes.length);
  const edgeCount = useFlowGraphStore((state) => state.edges.length);
  const validationErrorCount = useFlowGraphStore(
    (state) => state.validationErrors.length,
  );
  const selectedNodeId = useFlowGraphStore((state) => state.selectedNodeId);

  const [newTurnTitle, setNewTurnTitle] = useState<string>('');

  const orderedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort(
      (left, right) => left.order_index - right.order_index,
    );
  }, [flowUiMeta]);

  const orderedRounds = useMemo<readonly FlowRoundDef[]>(() => {
    const rounds = flowUiMeta?.rounds ?? [];
    return [...rounds].sort(
      (left, right) => left.order_index - right.order_index,
    );
  }, [flowUiMeta]);

  const activeRoundId = flowUiMeta?.active_round_id ?? null;

  const turnLabelById = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    orderedTurns.forEach((turn, idx) => {
      map.set(turn.id, formatNumberedTurnTitle(turn, idx));
    });
    return map;
  }, [orderedTurns]);

  const selectedNode: FlowNode | null = useMemo(() => {
    if (selectedNodeId === null) {
      return null;
    }
    const matched = nodes.find((node) => node.id === selectedNodeId) ?? null;
    if (
      matched !== null &&
      ('Start' in matched.kind || 'End' in matched.kind)
    ) {
      return null;
    }
    return matched;
  }, [nodes, selectedNodeId]);

  const hasValidationErrors = validationErrorCount > 0;
  const validationLabel =
    validationErrorCount === 0
      ? 'Valid'
      : validationErrorCount === 1
        ? '1 issue'
        : `${String(validationErrorCount)} issues`;

  function handleAddTurnSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    const trimmed = newTurnTitle.trim();
    if (trimmed.length === 0) {
      return;
    }
    useFlowGraphStore.getState().addFlowTurn(trimmed);
    setNewTurnTitle('');
  }

  function handleRemoveTurn(turnId: string): void {
    useFlowGraphStore.getState().removeFlowTurn(turnId);
    if (activeTurnFilter === turnId) {
      onChangeTurnFilter(null);
    }
  }

  const hasRoundFilter =
    activeRoundFilter !== undefined && activeRoundFilter !== null;
  const isAllTurnsSelected = activeTurnFilter === null && !hasRoundFilter;

  return (
    <div
      data-testid="flow-turns-strip"
      className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-background px-4 py-1 text-xs text-foreground"
    >
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1">
        <button
          type="button"
          data-testid="flow-turn-filter-all"
          aria-pressed={isAllTurnsSelected}
          onClick={(): void => {
            onChangeTurnFilter(null);
            onChangeRoundFilter?.(null);
          }}
          className={
            isAllTurnsSelected
              ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-md bg-secondary px-2 py-0.5 text-[11px] font-semibold text-foreground transition-colors'
              : 'inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2 py-0.5 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent/60 hover:text-foreground'
          }
        >
          <span>All steps</span>
          <span
            data-testid="flow-turn-filter-all-count"
            className="font-mono text-[10px] tabular-nums text-muted-foreground"
          >
            {String(orderedTurns.length)}
          </span>
        </button>

        {orderedTurns.map((turn, idx) => {
          const isSelected = activeTurnFilter === turn.id;
          const pillLabel = formatNumberedTurnTitle(turn, idx);
          return (
            <div
              key={turn.id}
              className={
                isSelected
                  ? 'group/step inline-flex items-center rounded-md bg-primary/12 text-primary'
                  : 'group/step inline-flex items-center rounded-md text-muted-foreground transition-colors hover:bg-accent/60 hover:text-foreground'
              }
            >
              <button
                type="button"
                data-testid={`flow-turn-pill-${turn.id}`}
                aria-pressed={isSelected}
                title={
                  turn.description.length > 0 ? turn.description : pillLabel
                }
                onClick={(): void => {
                  onChangeTurnFilter(isSelected ? null : turn.id);
                  if (!isSelected) {
                    onChangeRoundFilter?.(null);
                  }
                }}
                className="inline-flex cursor-pointer items-center py-0.5 pl-2 pr-1 text-[11px] font-medium"
              >
                <span>{pillLabel}</span>
              </button>
              <button
                type="button"
                aria-label={`Remove step ${turn.title}`}
                data-testid={`flow-turn-remove-${turn.id}`}
                onClick={(): void => {
                  handleRemoveTurn(turn.id);
                }}
                className="mr-0.5 inline-flex h-4 w-4 cursor-pointer items-center justify-center rounded text-muted-foreground/70 opacity-0 transition-opacity hover:text-foreground group-hover/step:opacity-100 focus:opacity-100"
              >
                <X className="h-2.5 w-2.5" aria-hidden="true" />
              </button>
            </div>
          );
        })}

        {orderedRounds.length > 0 ? (
          <div className="ml-1 flex items-center gap-1 border-l border-border pl-2">
            {orderedRounds.map((round) => {
              const isRoundActive =
                activeRoundFilter !== undefined
                  ? activeRoundFilter === round.id
                  : activeRoundId === round.id;
              const groupedTurnTitles = round.turn_ids
                .map((id) => turnLabelById.get(id))
                .filter((title): title is string => title !== undefined);
              const roundTooltip =
                groupedTurnTitles.length > 0
                  ? `${round.title} · Turns: ${groupedTurnTitles.join(' → ')}`
                  : `${round.title} · No turns assigned`;
              return (
                <button
                  key={round.id}
                  type="button"
                  data-testid={`flow-round-pill-${round.id}`}
                  aria-pressed={isRoundActive}
                  title={roundTooltip}
                  onClick={(): void => {
                    const next =
                      activeRoundFilter === round.id ? null : round.id;
                    onChangeRoundFilter?.(next);
                    if (next !== null) {
                      useFlowGraphStore.getState().setActiveFlowRound(next);
                      onChangeTurnFilter(null);
                    }
                  }}
                  className={
                    isRoundActive
                      ? 'inline-flex cursor-pointer items-center rounded-md border border-status-warning/65 bg-status-warning/15 px-2 py-0.5 font-mono text-[11px] font-semibold text-status-warning transition-colors'
                      : 'inline-flex cursor-pointer items-center rounded-md border border-border bg-card px-2 py-0.5 font-mono text-[11px] font-medium text-muted-foreground transition-colors hover:border-border-strong hover:text-foreground'
                  }
                >
                  {round.short_label}
                </button>
              );
            })}
          </div>
        ) : null}

        <form
          onSubmit={handleAddTurnSubmit}
          className="ml-1 inline-flex items-center gap-1"
        >
          <input
            type="text"
            aria-label="New step title"
            data-testid="flow-add-turn-input"
            value={newTurnTitle}
            onChange={(event): void => {
              setNewTurnTitle(event.currentTarget.value);
            }}
            placeholder="New step..."
            className="h-6 w-24 rounded-md border border-border bg-transparent px-2 text-[11px] text-foreground placeholder:text-muted-foreground focus:border-ring focus:bg-card focus:outline-none"
          />
          <button
            type="submit"
            data-testid="flow-add-turn-submit"
            disabled={newTurnTitle.trim().length === 0}
            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:cursor-not-allowed disabled:opacity-35"
          >
            <span>+ Add step</span>
          </button>
        </form>
      </div>

      <div className="flex shrink-0 flex-wrap items-center gap-2">
        {selectedNode !== null ? (
          <div className="flex shrink-0 items-center gap-1.5">
            <label
              htmlFor="flow-assign-node-turn-select"
              className="text-[11px] text-muted-foreground"
            >
              {`Step for ${selectedNode.label}:`}
            </label>
            <select
              id="flow-assign-node-turn-select"
              data-testid="flow-assign-node-turn-select"
              value={selectedNode.ui_meta?.turn_id ?? ''}
              onChange={(event): void => {
                const nextTurnId = event.currentTarget.value;
                useFlowGraphStore
                  .getState()
                  .assignNodeToTurn(
                    selectedNode.id,
                    nextTurnId.length > 0 ? nextTurnId : null,
                  );
              }}
              className="h-6 rounded-md border border-input bg-card px-2 text-[11px] text-card-foreground focus:border-ring focus:outline-none"
            >
              <option value="">Entry / Unassigned</option>
              {orderedTurns.map((turn) => (
                <option key={turn.id} value={turn.id}>
                  {turn.title}
                </option>
              ))}
            </select>
          </div>
        ) : null}

        {showRightViewControls ? (
          <>
            <div
              role="group"
              aria-label="Edge mode"
              className="inline-flex items-center gap-0.5 rounded-md border border-border bg-muted p-0.5"
            >
              <button
                type="button"
                aria-pressed={
                  edgeMode === 'Forward' && edgeInteraction === 'OutputHandoff'
                }
                data-testid="edge-mode-forward"
                onClick={(): void => {
                  onChangeEdgeMode?.('Forward');
                  onChangeEdgeInteraction?.('OutputHandoff');
                }}
                className={
                  edgeMode === 'Forward' && edgeInteraction === 'OutputHandoff'
                    ? 'inline-flex cursor-pointer items-center gap-1 rounded-sm bg-card px-2 py-0.5 text-[11px] font-semibold text-card-foreground shadow-2xs transition-colors'
                    : 'inline-flex cursor-pointer items-center gap-1 rounded-sm px-2 py-0.5 text-[11px] font-medium text-muted-foreground transition-colors hover:text-foreground'
                }
              >
                <ArrowRight className="h-3 w-3" aria-hidden="true" />
                <span>Output</span>
              </button>

              <button
                type="button"
                aria-pressed={
                  edgeMode === 'Forward' && edgeInteraction === 'Conversation'
                }
                data-testid="edge-mode-conversation"
                onClick={(): void => {
                  onChangeEdgeMode?.('Forward');
                  onChangeEdgeInteraction?.('Conversation');
                }}
                className={
                  edgeMode === 'Forward' && edgeInteraction === 'Conversation'
                    ? 'inline-flex cursor-pointer items-center gap-1 rounded-sm bg-status-accent/15 px-2 py-0.5 text-[11px] font-semibold text-status-accent transition-colors'
                    : 'inline-flex cursor-pointer items-center gap-1 rounded-sm px-2 py-0.5 text-[11px] font-medium text-muted-foreground transition-colors hover:text-foreground'
                }
              >
                <MessageSquare className="h-3 w-3" aria-hidden="true" />
                <span>Talk line</span>
              </button>

              <button
                type="button"
                aria-pressed={edgeMode === 'LoopBack'}
                data-testid="edge-mode-loopback"
                onClick={(): void => {
                  onChangeEdgeMode?.('LoopBack');
                }}
                className={
                  edgeMode === 'LoopBack'
                    ? 'inline-flex cursor-pointer items-center gap-1 rounded-sm bg-status-warning/15 px-2 py-0.5 text-[11px] font-semibold text-status-warning transition-colors'
                    : 'inline-flex cursor-pointer items-center gap-1 rounded-sm px-2 py-0.5 text-[11px] font-medium text-muted-foreground transition-colors hover:text-foreground'
                }
              >
                <Repeat className="h-3 w-3" aria-hidden="true" />
                <span>LoopBack</span>
              </button>
            </div>

            <button
              type="button"
              data-testid="toggle-talk-lines"
              aria-pressed={hideTalkLines}
              onClick={onToggleHideTalkLines}
              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
            >
              {hideTalkLines ? (
                <Eye
                  className="h-3 w-3 text-status-accent"
                  aria-hidden="true"
                />
              ) : (
                <EyeOff
                  className="h-3 w-3 text-muted-foreground"
                  aria-hidden="true"
                />
              )}
              <span>{hideTalkLines ? 'Show talk lines' : 'Hide talk lines'}</span>
            </button>

            <span
              data-testid="toolbar-graph-counts"
              className="font-mono text-[10.5px] tabular-nums text-muted-foreground"
            >
              {`${String(nodeCount)} ${nodeCount === 1 ? 'node' : 'nodes'} · ${String(edgeCount)} ${edgeCount === 1 ? 'edge' : 'edges'}`}
            </span>

            <span className="inline-flex items-center gap-1.5 text-[11px] font-medium">
              <span
                aria-hidden="true"
                className={
                  hasValidationErrors
                    ? 'size-1.5 rounded-full bg-status-error'
                    : 'size-1.5 rounded-full bg-status-success'
                }
              />
              <span
                data-testid="toolbar-validation-status"
                className={
                  hasValidationErrors
                    ? 'text-status-error'
                    : 'text-muted-foreground'
                }
              >
                {validationLabel}
              </span>
            </span>
          </>
        ) : null}
      </div>
    </div>
  );
}
