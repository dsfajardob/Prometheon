import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowRoundDef, FlowTurnDef } from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import { Icon, part, useI18n } from '@prometheon/ui';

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
  const { t } = useI18n();

  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const [titleDrafts, setTitleDrafts] = useState<
    Readonly<Record<string, string>>
  >({});

  useEffect(() => {
    if (!isOpen) {
      return undefined;
    }
    function handleKeyDown(event: globalThis.KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    }
    window.addEventListener('keydown', handleKeyDown, true);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [isOpen, onClose]);

  const sortedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort(
      (left, right) => left.order_index - right.order_index,
    );
  }, [flowUiMeta]);

  const sortedRounds = useMemo<readonly FlowRoundDef[]>(() => {
    const rounds = flowUiMeta?.rounds ?? [];
    return [...rounds].sort(
      (left, right) => left.order_index - right.order_index,
    );
  }, [flowUiMeta]);

  if (!isOpen) {
    return null;
  }

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={t('flowRounds.define')}
      onClick={onClose}
      className="fixed inset-0 z-50 flex items-start justify-center bg-scrim p-4 pt-16 backdrop-blur-xs"
    >
      <div
        {...part('dialog', { state: 'open' })}
        data-testid="flow-rounds-manager-popover"
        onClick={(event): void => {
          event.stopPropagation();
        }}
        className="flex max-h-[80vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-pop"
      >
        {/* Header */}
        <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-3.5">
          <div className="min-w-0">
            <h2 className="text-sm font-semibold tracking-tight text-popover-foreground">
              {t('flowRepeat.rounds')}
            </h2>
            <p className="mt-0.5 text-xs leading-relaxed text-muted-foreground">
              {t('flowRounds.intro')}
            </p>
          </div>
          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            type="button"
            aria-label={t('flowRounds.close')}
            onClick={onClose}
            className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <Icon name="x" className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        {/* Rounds list */}
        <div className="flex-1 overflow-y-auto px-5 py-1">
          {sortedRounds.length === 0 ? (
            <p className="py-4 text-mid text-muted-foreground">
              {t('flowRounds.empty')}
            </p>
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
                      ? '-mx-2 space-y-3 rounded-md bg-status-warning/8 px-2 py-4'
                      : 'space-y-3 border-t border-border py-4 first:border-t-0'
                  }
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <span className="inline-flex h-6 shrink-0 items-center rounded-sm bg-status-warning/14 px-1.5 font-mono text-2xs font-semibold text-status-warning">
                        {round.short_label}
                      </span>
                      <input
                        {...part('field', { size: 'sm' })}
                        type="text"
                        aria-label={t('flowRounds.titleFor', { label: round.short_label })}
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
                        placeholder={t('flowRounds.titlePlaceholder')}
                        className="h-8 min-w-0 flex-1 rounded-md border border-input bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                      />
                    </div>

                    <div className="flex shrink-0 items-center gap-1.5">
                      <button
                        {...part('button', { variant: 'ghost', size: 'sm', state: { pressed: isCanvasFocused } })}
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
                            ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-status-warning/14 px-2 text-2xs font-medium text-status-warning transition-colors'
                            : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground'
                        }
                      >
                        <Icon name="eye" className="h-3 w-3" aria-hidden="true" />
                        <span>
                          {t(isCanvasFocused ? 'flowRounds.focused' : 'flowRounds.focus')}
                        </span>
                      </button>

                      <button
                        {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                        type="button"
                        data-testid={`round-editor-delete-${round.id}`}
                        aria-label={t('flowRounds.delete', { title: round.title })}
                        onClick={(): void => {
                          useFlowGraphStore
                            .getState()
                            .removeFlowRound(round.id);
                          if (activeRoundFilter === round.id) {
                            onSelectRound?.(null);
                          }
                        }}
                        title={t('flowRounds.delete', { title: round.title })}
                        className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-destructive/12 hover:text-destructive"
                      >
                        <Icon name="trash-2" className="h-3.5 w-3.5" aria-hidden="true" />
                      </button>
                    </div>
                  </div>

                  {/* Included Turns toggle pills */}
                  <div>
                    <div className="mb-1.5 text-xs font-medium text-muted-foreground">
                      {t('flowRounds.steps')}
                    </div>
                    {sortedTurns.length === 0 ? (
                      <div className="text-2xs text-muted-foreground">
                        {t('flowRounds.noTurns')}
                      </div>
                    ) : (
                      <div className="flex flex-wrap items-center gap-1.5">
                        {sortedTurns.map((turn, idx) => {
                          const isIncluded = round.turn_ids.includes(turn.id);
                          const turnLabel = formatNumberedTurnTitle(turn, idx);
                          return (
                            <button
                              {...part('chip', { tone: isIncluded ? 'accent' : 'neutral', state: { pressed: isIncluded, selected: isIncluded } })}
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
                                  ? 'inline-flex cursor-pointer items-center gap-1 rounded-sm bg-primary/14 px-2 py-0.5 text-2xs font-medium text-foreground transition-colors'
                                  : 'inline-flex cursor-pointer items-center gap-1 rounded-sm bg-secondary px-2 py-0.5 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground'
                              }
                            >
                              {isIncluded ? (
                                <Icon name="check"
                                  className="h-2.5 w-2.5 text-primary"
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
                  <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                    <input
                      {...part('checkbox', { state: { checked: round.auto_advance } })}
                      type="checkbox"
                      data-testid={`round-editor-auto-${round.id}`}
                      checked={round.auto_advance}
                      onChange={(event): void => {
                        useFlowGraphStore.getState().updateFlowRound(round.id, {
                          auto_advance: event.currentTarget.checked,
                        });
                      }}
                      className="h-3.5 w-3.5 rounded-sm border-input bg-background accent-primary focus:ring-0"
                    />
                    <Icon name="repeat"
                      className="h-3 w-3 text-muted-foreground"
                      aria-hidden="true"
                    />
                    <span>{t('flowRounds.autoAdvance')}</span>
                  </label>
                </div>
              );
            })
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between gap-2 border-t border-border px-5 py-3">
          <button
            {...part('button', { variant: 'secondary', size: 'sm' })}
            type="button"
            data-testid="round-editor-add-round"
            onClick={(): void => {
              useFlowGraphStore.getState().addFlowRound();
            }}
            className="inline-flex h-8 cursor-pointer items-center gap-1 rounded-md bg-secondary px-3 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <span>{`+ ${t('flowRounds.add')}`}</span>
          </button>

          <button
            {...part('button', { variant: 'primary', size: 'sm' })}
            type="button"
            data-testid="round-editor-close"
            onClick={onClose}
            className="inline-flex h-8 cursor-pointer items-center rounded-md bg-primary-solid px-3 text-xs font-medium text-primary-solid-foreground shadow-primary transition-[filter] hover:brightness-110 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            {t('flowRounds.done')}
          </button>
        </div>
      </div>
    </div>
  );
}
