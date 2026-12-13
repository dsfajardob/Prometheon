import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type { FlowNode, FlowTurnDef } from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import { Plus, X } from 'lucide-react';

export interface FlowTurnsStripProps {
  readonly activeTurnFilter: string | null;
  readonly onChangeTurnFilter: (turnId: string | null) => void;
}

export function FlowTurnsStrip(props: FlowTurnsStripProps): ReactElement {
  const { activeTurnFilter, onChangeTurnFilter } = props;

  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const selectedNodeId = useFlowGraphStore((state) => state.selectedNodeId);

  const [newTurnTitle, setNewTurnTitle] = useState<string>('');

  const orderedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort((left, right) => left.order_index - right.order_index);
  }, [flowUiMeta]);

  const nodeCountsByTurn = useMemo<ReadonlyMap<string, number>>(() => {
    const counts = new Map<string, number>();
    for (const node of nodes) {
      const turnId = node.ui_meta?.turn_id;
      if (turnId !== undefined && turnId !== null && turnId.length > 0) {
        counts.set(turnId, (counts.get(turnId) ?? 0) + 1);
      }
    }
    return counts;
  }, [nodes]);

  const selectedNode: FlowNode | null = useMemo(
    () =>
      selectedNodeId !== null
        ? (nodes.find((node) => node.id === selectedNodeId) ?? null)
        : null,
    [nodes, selectedNodeId],
  );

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

  return (
    <div
      data-testid="flow-turns-strip"
      className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-zinc-800/90 bg-[#0b0b0d] px-3 py-1.5 text-xs text-zinc-200"
    >
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
        <span className="mr-1 text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
          Turns
        </span>

        <button
          type="button"
          data-testid="flow-turn-filter-all"
          aria-pressed={activeTurnFilter === null}
          onClick={(): void => {
            onChangeTurnFilter(null);
          }}
          className={
            activeTurnFilter === null
              ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-full bg-zinc-100 px-2.5 py-0.5 text-[11px] font-semibold text-zinc-950 transition-colors'
              : 'inline-flex cursor-pointer items-center gap-1.5 rounded-full border border-zinc-800 bg-[#121215] px-2.5 py-0.5 text-[11px] font-medium text-zinc-300 transition-colors hover:border-zinc-700'
          }
        >
          <span>All turns</span>
          <span
            className={
              activeTurnFilter === null
                ? 'rounded-full bg-zinc-300/80 px-1.5 font-mono text-[10px] text-zinc-800'
                : 'rounded-full bg-zinc-900 px-1.5 font-mono text-[10px] text-zinc-400'
            }
          >
            {String(nodes.length)}
          </span>
        </button>

        {orderedTurns.map((turn) => {
          const isSelected = activeTurnFilter === turn.id;
          const count = nodeCountsByTurn.get(turn.id) ?? 0;
          return (
            <div
              key={turn.id}
              className={
                isSelected
                  ? 'inline-flex items-center rounded-full border border-zinc-300 bg-zinc-800 text-zinc-100'
                  : 'inline-flex items-center rounded-full border border-zinc-800 bg-[#121215] text-zinc-300 hover:border-zinc-700'
              }
            >
              <button
                type="button"
                data-testid={`flow-turn-pill-${turn.id}`}
                aria-pressed={isSelected}
                title={
                  turn.description.length > 0 ? turn.description : turn.title
                }
                onClick={(): void => {
                  onChangeTurnFilter(isSelected ? null : turn.id);
                }}
                className="inline-flex cursor-pointer items-center gap-1.5 py-0.5 pl-2.5 pr-1 text-[11px] font-medium"
              >
                <span>{turn.title}</span>
                <span className="rounded-full bg-[#0b0b0d] px-1.5 font-mono text-[10px] text-zinc-400">
                  {String(count)}
                </span>
              </button>
              <button
                type="button"
                aria-label={`Remove turn ${turn.title}`}
                data-testid={`flow-turn-remove-${turn.id}`}
                onClick={(): void => {
                  handleRemoveTurn(turn.id);
                }}
                className="mr-1 inline-flex h-4 w-4 cursor-pointer items-center justify-center rounded-full text-zinc-500 transition-colors hover:bg-zinc-700 hover:text-zinc-200"
              >
                <X className="h-2.5 w-2.5" aria-hidden="true" />
              </button>
            </div>
          );
        })}

        <form
          onSubmit={handleAddTurnSubmit}
          className="ml-1 inline-flex items-center gap-1"
        >
          <input
            type="text"
            aria-label="New turn title"
            data-testid="flow-add-turn-input"
            value={newTurnTitle}
            onChange={(event): void => {
              setNewTurnTitle(event.currentTarget.value);
            }}
            placeholder="New turn..."
            className="h-6 w-28 rounded-md border border-zinc-800 bg-[#121215] px-2 text-[11px] text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-600 focus:outline-none"
          />
          <button
            type="submit"
            data-testid="flow-add-turn-submit"
            disabled={newTurnTitle.trim().length === 0}
            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#121215] px-2 text-[11px] font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-800 disabled:cursor-not-allowed disabled:opacity-45"
          >
            <Plus className="h-3 w-3" aria-hidden="true" />
            <span>+ Add turn</span>
          </button>
        </form>
      </div>

      {selectedNode !== null ? (
        <div className="flex shrink-0 items-center gap-1.5">
          <label
            htmlFor="flow-assign-node-turn-select"
            className="text-[11px] text-zinc-400"
          >
            {`Turn for ${selectedNode.label}:`}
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
            className="h-6 rounded-md border border-zinc-800 bg-[#121215] px-2 text-[11px] text-zinc-100 focus:border-zinc-600 focus:outline-none"
          >
            <option value="">Unassigned</option>
            {orderedTurns.map((turn) => (
              <option key={turn.id} value={turn.id}>
                {turn.title}
              </option>
            ))}
          </select>
        </div>
      ) : null}
    </div>
  );
}
