import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowRoundDef, FlowTurnDef } from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import { Check, Eye, Layers, Plus, Repeat, Trash2, X } from 'lucide-react';

export interface FlowRoundsManagerPopoverProps {
  readonly isOpen: boolean;
  readonly focusedRoundId?: string | null | undefined;
  readonly activeRoundFilter?: string | null | undefined;
  readonly onSelectRound?: ((roundId: string | null) => void) | undefined;
  readonly onClose: () => void;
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

export function FlowRoundsManagerPopover(
  props: FlowRoundsManagerPopoverProps,
): ReactElement | null {
  const {
    isOpen,
    focusedRoundId,
    activeRoundFilter,
    onSelectRound,
    onClose,
  } = props;

  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const [titleDrafts, setTitleDrafts] = useState<Readonly<Record<string, string>>>({});

  const sortedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort((left, right) => left.order_index - right.order_index);
  }, [flowUiMeta]);

  const sortedRounds = useMemo<readonly FlowRoundDef[]>(() => {
    const rounds = flowUiMeta?.rounds ?? [];
    return [...rounds].sort((left, right) => left.order_index - right.order_index);
  }, [flowUiMeta]);

  if (!isOpen) {
    return null;
  }

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Define Rounds"
      onClick={onClose}
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/60 p-4 pt-16 backdrop-blur-[1px]"
    >
      <div
        data-testid="flow-rounds-manager-popover"
        onClick={(event): void => {
          event.stopPropagation();
        }}
        className="flex max-h-[80vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-zinc-800 bg-[#121215] text-zinc-100 shadow-2xl"
      >
        {/* Header */}
        <div className="flex items-center justify-between gap-3 border-b border-zinc-800 px-4 py-3">
          <div className="flex items-center gap-2">
            <Layers className="h-4 w-4 text-amber-400" aria-hidden="true" />
            <h2 className="text-sm font-semibold text-zinc-100">
              Define Rounds
            </h2>
          </div>
          <button
            type="button"
            aria-label="Close Define Rounds"
            onClick={onClose}
            className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded-md text-zinc-400 transition-colors hover:bg-zinc-800 hover:text-zinc-100"
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>

        {/* Plain-language explanation */}
        <div className="border-b border-zinc-800/80 bg-[#0b0b0d]/80 px-4 py-3">
          <p className="text-xs font-semibold text-zinc-100">
            What is a Round?
          </p>
          <p className="mt-1 text-xs leading-relaxed text-zinc-400">
            A Round (<code className="font-mono text-amber-300">R1</code>,{' '}
            <code className="font-mono text-amber-300">R2</code>, ...) groups
            one or more <strong className="text-zinc-200">Turns</strong> into a
            repeatable pass. For example, group{' '}
            <code className="font-mono text-zinc-300">
              Implementation → Review
            </code>{' '}
            into a Round so agents iterate across those turns together before
            advancing to{' '}
            <code className="font-mono text-zinc-300">Integration</code>.
          </p>
        </div>

        {/* Rounds list */}
        <div className="flex-1 space-y-3 overflow-y-auto px-4 py-3">
          {sortedRounds.length === 0 ? (
            <div className="rounded-lg border border-dashed border-zinc-800 bg-[#0b0b0d] px-4 py-6 text-center text-xs text-zinc-400">
              No rounds defined yet. Click{' '}
              <span className="font-medium text-zinc-200">
                + Add another round
              </span>{' '}
              below to group turns into a repeatable pass.
            </div>
          ) : (
            sortedRounds.map((round) => {
              const isFocusedCard =
                focusedRoundId === round.id || activeRoundFilter === round.id;
              const isCanvasFocused = activeRoundFilter === round.id;
              const titleValue = titleDrafts[round.id] ?? round.title;

              return (
                <div
                  key={round.id}
                  data-testid={`round-editor-card-${round.id}`}
                  className={
                    isFocusedCard
                      ? 'space-y-3 rounded-lg border border-amber-500/45 bg-[#0b0b0d] p-3'
                      : 'space-y-3 rounded-lg border border-zinc-800 bg-[#0b0b0d] p-3'
                  }
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <span className="inline-flex h-6 shrink-0 items-center rounded border border-amber-500/35 bg-amber-500/10 px-2 font-mono text-[11px] font-semibold text-amber-300">
                        {round.short_label}
                      </span>
                      <input
                        type="text"
                        aria-label={`Round title for ${round.short_label}`}
                        data-testid={`round-editor-title-${round.id}`}
                        value={titleValue}
                        onChange={(event): void => {
                          const nextRaw = event.currentTarget.value;
                          setTitleDrafts((prev) => ({
                            ...prev,
                            [round.id]: nextRaw,
                          }));
                          if (nextRaw.trim().length > 0) {
                            useFlowGraphStore
                              .getState()
                              .updateFlowRound(round.id, {
                                title: nextRaw.trim(),
                              });
                          }
                        }}
                        onBlur={(): void => {
                          setTitleDrafts((prev) => {
                            if (!(round.id in prev)) {
                              return prev;
                            }
                            const next: Record<string, string> = {};
                            for (const [key, val] of Object.entries(prev)) {
                              if (key !== round.id) {
                                next[key] = val;
                              }
                            }
                            return next;
                          });
                        }}
                        placeholder="Round title..."
                        className="h-7 min-w-0 flex-1 rounded-md border border-zinc-800 bg-[#121215] px-2.5 text-xs font-medium text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-600 focus:outline-none"
                      />
                    </div>

                    <div className="flex shrink-0 items-center gap-1.5">
                      <button
                        type="button"
                        data-testid={`round-editor-focus-${round.id}`}
                        onClick={(): void => {
                          const next = isCanvasFocused ? null : round.id;
                          if (next !== null) {
                            useFlowGraphStore
                              .getState()
                              .setActiveFlowRound(next);
                          }
                          onSelectRound?.(next);
                          onClose();
                        }}
                        className={
                          isCanvasFocused
                            ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-amber-500/50 bg-amber-500/15 px-2 text-[11px] font-medium text-amber-200 transition-colors'
                            : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#121215] px-2 text-[11px] font-medium text-zinc-300 transition-colors hover:border-zinc-700 hover:text-zinc-100'
                        }
                      >
                        <Eye className="h-3 w-3" aria-hidden="true" />
                        <span>
                          {isCanvasFocused
                            ? 'Focused'
                            : 'Focus on canvas'}
                        </span>
                      </button>

                      <button
                        type="button"
                        data-testid={`round-editor-delete-${round.id}`}
                        aria-label={`Delete round ${round.title}`}
                        onClick={(): void => {
                          useFlowGraphStore
                            .getState()
                            .removeFlowRound(round.id);
                          if (activeRoundFilter === round.id) {
                            onSelectRound?.(null);
                          }
                        }}
                        className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#121215] px-2 text-[11px] font-medium text-rose-300 transition-colors hover:border-rose-500/40 hover:bg-rose-500/15"
                      >
                        <Trash2 className="h-3 w-3" aria-hidden="true" />
                        <span>Delete round</span>
                      </button>
                    </div>
                  </div>

                  {/* Included Turns toggle pills */}
                  <div>
                    <div className="mb-1.5 text-[11px] font-medium text-zinc-400">
                      Included Turns
                    </div>
                    {sortedTurns.length === 0 ? (
                      <div className="text-[11px] text-zinc-500">
                        No turns in this flow yet.
                      </div>
                    ) : (
                      <div className="flex flex-wrap items-center gap-1.5">
                        {sortedTurns.map((turn, idx) => {
                          const isIncluded = round.turn_ids.includes(turn.id);
                          const turnLabel = formatNumberedTurnTitle(turn, idx);
                          return (
                            <button
                              key={turn.id}
                              type="button"
                              data-testid={`round-editor-turn-${round.id}-${turn.id}`}
                              aria-pressed={isIncluded}
                              onClick={(): void => {
                                const nextTurnIds = isIncluded
                                  ? round.turn_ids.filter(
                                      (id) => id !== turn.id,
                                    )
                                  : [...round.turn_ids, turn.id];
                                useFlowGraphStore
                                  .getState()
                                  .updateFlowRound(round.id, {
                                    turn_ids: nextTurnIds,
                                  });
                              }}
                              className={
                                isIncluded
                                  ? 'inline-flex cursor-pointer items-center gap-1 rounded-full border border-emerald-500/50 bg-emerald-500/15 px-2.5 py-0.5 text-[11px] font-medium text-emerald-200 transition-colors'
                                  : 'inline-flex cursor-pointer items-center gap-1 rounded-full border border-zinc-800 bg-[#121215] px-2.5 py-0.5 text-[11px] font-medium text-zinc-400 transition-colors hover:border-zinc-700 hover:text-zinc-200'
                              }
                            >
                              {isIncluded ? (
                                <Check
                                  className="h-2.5 w-2.5 text-emerald-400"
                                  aria-hidden="true"
                                />
                              ) : null}
                              <span>{turnLabel}</span>
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>

                  {/* Auto-advance checkbox */}
                  <label className="inline-flex cursor-pointer items-center gap-2 text-[11px] text-zinc-300">
                    <input
                      type="checkbox"
                      data-testid={`round-editor-auto-${round.id}`}
                      checked={round.auto_advance}
                      onChange={(event): void => {
                        useFlowGraphStore.getState().updateFlowRound(round.id, {
                          auto_advance: event.currentTarget.checked,
                        });
                      }}
                      className="h-3.5 w-3.5 rounded border-zinc-700 bg-[#121215] text-emerald-500 focus:ring-0"
                    />
                    <Repeat
                      className="h-3 w-3 text-zinc-400"
                      aria-hidden="true"
                    />
                    <span>Auto-advance when pass succeeds</span>
                  </label>
                </div>
              );
            })
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between gap-2 border-t border-zinc-800 bg-[#0b0b0d]/90 px-4 py-2.5">
          <button
            type="button"
            data-testid="round-editor-add-round"
            onClick={(): void => {
              useFlowGraphStore.getState().addFlowRound();
            }}
            className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#121215] px-2.5 text-[11px] font-medium text-zinc-200 transition-colors hover:border-zinc-700 hover:bg-zinc-800"
          >
            <Plus className="h-3 w-3 text-amber-400" aria-hidden="true" />
            <span>+ Add another round</span>
          </button>

          <button
            type="button"
            data-testid="round-editor-close"
            onClick={onClose}
            className="inline-flex h-7 cursor-pointer items-center rounded-md bg-zinc-100 px-3 text-[11px] font-semibold text-zinc-950 transition-colors hover:bg-white"
          >
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
