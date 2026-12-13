import { useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowTurnDef } from '@prometheon/contracts';
import { Pencil, Plus } from 'lucide-react';
import { joinClassNames } from './classNames';

export type TurnGroupTone = 'slate' | 'violet' | 'emerald' | 'amber' | 'sky';

export interface TurnGroupContainerProps {
  readonly turn: FlowTurnDef;
  readonly tone: TurnGroupTone;
  readonly width: number;
  readonly height: number;
  readonly memberCount: number;
  readonly completedCount?: number | undefined;
  readonly subtitle?: string | undefined;
  readonly consultAgentNames?: readonly string[] | undefined;
  readonly active?: boolean | undefined;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly onRenameTurn?: ((turnId: string, nextTitle: string) => void) | undefined;
}

interface ToneStyles {
  readonly containerClass: string;
  readonly activeRingClass: string;
  readonly checkClass: string;
  readonly dotClass: string;
}

const CONSULT_DOT_CLASSES: readonly string[] = [
  'bg-violet-400',
  'bg-sky-400',
  'bg-amber-400',
  'bg-emerald-400',
  'bg-indigo-400',
];

function getToneStyles(tone: TurnGroupTone): ToneStyles {
  switch (tone) {
    case 'slate':
      return {
        containerClass: 'border-indigo-500/25 bg-[#121521]/80',
        activeRingClass: 'border-indigo-400/50 ring-1 ring-indigo-400/25',
        checkClass: 'text-emerald-400',
        dotClass: 'text-indigo-300/80',
      };
    case 'violet':
      return {
        containerClass: 'border-violet-500/25 bg-[#171321]/80',
        activeRingClass: 'border-violet-400/50 ring-1 ring-violet-400/25',
        checkClass: 'text-emerald-400',
        dotClass: 'text-violet-300/80',
      };
    case 'emerald':
      return {
        containerClass: 'border-emerald-500/25 bg-[#101c17]/80',
        activeRingClass: 'border-emerald-400/50 ring-1 ring-emerald-400/25',
        checkClass: 'text-emerald-400',
        dotClass: 'text-emerald-300/80',
      };
    case 'amber':
      return {
        containerClass: 'border-amber-500/25 bg-[#1e1811]/80',
        activeRingClass: 'border-amber-400/50 ring-1 ring-amber-400/25',
        checkClass: 'text-emerald-400',
        dotClass: 'text-amber-300/80',
      };
    case 'sky':
      return {
        containerClass: 'border-sky-500/25 bg-[#111922]/80',
        activeRingClass: 'border-sky-400/50 ring-1 ring-sky-400/25',
        checkClass: 'text-emerald-400',
        dotClass: 'text-sky-300/80',
      };
    default:
      return tone satisfies never;
  }
}

interface TurnHeaderParts {
  readonly numberLabel: string;
  readonly cleanTitle: string;
}

const LEADING_TURN_NUMBER_PATTERN: RegExp = /^(\d+)\s+(.+)$/;

function extractTurnHeaderParts(turn: FlowTurnDef): TurnHeaderParts {
  const trimmedTitle = turn.title.trim();
  const match = LEADING_TURN_NUMBER_PATTERN.exec(trimmedTitle);
  if (match !== null && match[1] !== undefined && match[2] !== undefined) {
    return {
      numberLabel: match[1],
      cleanTitle: match[2].trim(),
    };
  }
  const fallbackNumber = turn.order_index > 0 ? turn.order_index : 1;
  return {
    numberLabel: String(fallbackNumber),
    cleanTitle: trimmedTitle,
  };
}

function getConsultDotClass(index: number): string {
  const paletteLength = CONSULT_DOT_CLASSES.length;
  const normalizedIndex = ((index % paletteLength) + paletteLength) % paletteLength;
  return CONSULT_DOT_CLASSES[normalizedIndex] ?? 'bg-zinc-400';
}

export function TurnGroupContainer(
  props: TurnGroupContainerProps,
): ReactElement {
  const {
    turn,
    tone,
    width,
    height,
    memberCount,
    completedCount,
    subtitle,
    consultAgentNames,
    active,
    onSelectTurn,
    onAddAgentToTurn,
    onRenameTurn,
  } = props;

  const [isEditing, setIsEditing] = useState<boolean>(false);
  const [titleDraft, setTitleDraft] = useState<string>(turn.title);
  const skipNextBlurCommitRef = useRef<boolean>(false);

  const toneStyles = getToneStyles(tone);
  const { numberLabel, cleanTitle } = extractTurnHeaderParts(turn);
  const isCompleted =
    completedCount !== undefined &&
    completedCount >= memberCount &&
    memberCount > 0;
  const secondaryLine =
    subtitle ??
    `${String(memberCount)} ${memberCount === 1 ? 'node' : 'nodes'}`;
  const hasConsultAgents =
    consultAgentNames !== undefined && consultAgentNames.length > 0;
  const isInteractive =
    onSelectTurn !== undefined ||
    onAddAgentToTurn !== undefined ||
    onRenameTurn !== undefined;

  function beginEditing(): void {
    if (onRenameTurn === undefined) {
      return;
    }
    skipNextBlurCommitRef.current = false;
    setTitleDraft(turn.title);
    setIsEditing(true);
  }

  function commitRename(): void {
    if (skipNextBlurCommitRef.current) {
      skipNextBlurCommitRef.current = false;
      return;
    }
    const trimmed = titleDraft.trim();
    setIsEditing(false);
    if (trimmed.length > 0 && onRenameTurn !== undefined) {
      onRenameTurn(turn.id, trimmed);
    }
  }

  function cancelRename(): void {
    skipNextBlurCommitRef.current = true;
    setTitleDraft(turn.title);
    setIsEditing(false);
  }

  return (
    <div
      data-testid={`turn-group-container-${turn.id}`}
      data-turn-tone={tone}
      data-turn-active={active === true ? 'true' : 'false'}
      style={{
        width: `${String(width)}px`,
        height: `${String(height)}px`,
      }}
      className={joinClassNames(
        'pointer-events-none select-none flex flex-col justify-between rounded-2xl border px-3.5 py-2.5 backdrop-blur-xs transition-colors',
        toneStyles.containerClass,
        active === true ? toneStyles.activeRingClass : '',
      )}
    >
      {/* Top Turn Header */}
      <div
        onClick={() => {
          if (!isEditing) {
            onSelectTurn?.(turn.id);
          }
        }}
        className={joinClassNames(
          'turn-group-drag-handle pointer-events-auto space-y-0.5',
          isInteractive ? 'cursor-grab active:cursor-grabbing' : '',
        )}
      >
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 flex-1 items-center gap-1.5 text-xs font-semibold leading-4 text-zinc-100">
            <span
              data-testid={`turn-group-indicator-${turn.id}`}
              className={joinClassNames(
                'shrink-0 font-mono text-[11px] leading-4',
                isCompleted ? toneStyles.checkClass : 'text-zinc-400',
              )}
            >
              {isCompleted ? '✓' : numberLabel}
            </span>

            {isEditing ? (
              <input
                type="text"
                autoFocus
                data-testid={`turn-group-rename-input-${turn.id}`}
                aria-label={`Turn title for ${turn.title}`}
                value={titleDraft}
                onChange={(event) => {
                  setTitleDraft(event.target.value);
                }}
                onMouseDown={(event) => {
                  event.stopPropagation();
                }}
                onClick={(event) => {
                  event.stopPropagation();
                }}
                onBlur={commitRename}
                onKeyDown={(event) => {
                  event.stopPropagation();
                  if (event.key === 'Enter') {
                    event.preventDefault();
                    commitRename();
                  } else if (event.key === 'Escape') {
                    event.preventDefault();
                    cancelRename();
                  }
                }}
                className="nodrag nopan min-w-0 flex-1 rounded border border-zinc-600 bg-[#0b0b0d] px-1.5 py-0.5 text-xs font-semibold text-zinc-100 focus:border-zinc-400 focus:outline-none"
              />
            ) : (
              <>
                <span
                  onDoubleClick={(event) => {
                    if (onRenameTurn !== undefined) {
                      event.stopPropagation();
                      beginEditing();
                    }
                  }}
                  className="truncate"
                >
                  {cleanTitle}
                </span>
                <span
                  aria-hidden="true"
                  className={joinClassNames(
                    'shrink-0 text-[10px] leading-4',
                    isCompleted
                      ? 'text-emerald-400'
                      : active === true
                        ? toneStyles.dotClass
                        : 'text-zinc-500',
                  )}
                >
                  ○
                </span>
                {onRenameTurn !== undefined ? (
                  <button
                    type="button"
                    data-testid={`turn-group-rename-btn-${turn.id}`}
                    aria-label={`Rename turn ${turn.title}`}
                    onMouseDown={(event) => {
                      event.stopPropagation();
                    }}
                    onClick={(event) => {
                      event.stopPropagation();
                      beginEditing();
                    }}
                    className="nodrag nopan inline-flex h-4 w-4 shrink-0 items-center justify-center rounded text-zinc-500 transition-colors hover:bg-zinc-800/80 hover:text-zinc-200"
                  >
                    <Pencil className="h-2.5 w-2.5" aria-hidden="true" />
                  </button>
                ) : null}
              </>
            )}
          </div>

          {onAddAgentToTurn !== undefined ? (
            <button
              type="button"
              data-testid={`turn-group-add-agent-${turn.id}`}
              onMouseDown={(event) => {
                event.stopPropagation();
              }}
              onClick={(event) => {
                event.stopPropagation();
                onAddAgentToTurn(turn.id);
              }}
              className="nodrag nopan inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-full border border-zinc-700/80 bg-[#0b0b0d]/85 px-2 py-0.5 text-[10px] font-medium leading-4 text-zinc-200 transition-colors hover:border-zinc-500 hover:bg-zinc-800 hover:text-zinc-100"
            >
              <Plus className="h-2.5 w-2.5 shrink-0" aria-hidden="true" />
              <span>Agent</span>
            </button>
          ) : null}
        </div>
        <p
          data-testid={`turn-group-subtitle-${turn.id}`}
          title={secondaryLine}
          className="truncate text-[11px] leading-4 text-zinc-400"
        >
          {secondaryLine}
        </p>
      </div>

      {/* Empty-Turn Placeholder Body */}
      {memberCount === 0 ? (
        <div
          data-testid={`turn-group-empty-${turn.id}`}
          className="flex flex-1 items-center justify-center py-3"
        >
          <div className="rounded-xl border border-dashed border-zinc-700/75 bg-[#0b0b0d]/55 px-3.5 py-2.5 text-center text-[11px] leading-4 text-zinc-400">
            Drop an agent here or click + Agent
          </div>
        </div>
      ) : null}

      {/* Bottom Consultation Footer */}
      {hasConsultAgents ? (
        <div
          data-testid={`turn-group-consults-${turn.id}`}
          className="pointer-events-auto flex flex-wrap items-center gap-1.5 pt-2"
        >
          {consultAgentNames.map((agentName, index) => (
            <span
              key={`${turn.id}-consult-${agentName}`}
              className="inline-flex items-center gap-1.5 rounded-md border border-zinc-800/90 bg-[#0b0b0d]/90 px-2 py-0.5 text-[11px] leading-4 text-zinc-300"
            >
              <span
                aria-hidden="true"
                className={joinClassNames(
                  'h-1.5 w-1.5 shrink-0 rounded-full',
                  getConsultDotClass(index),
                )}
              />
              <span className="truncate">{agentName}</span>
            </span>
          ))}
        </div>
      ) : null}
    </div>
  );
}
