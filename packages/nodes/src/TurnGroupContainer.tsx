import type { ReactElement } from 'react';
import type { FlowTurnDef } from '@prometheon/contracts';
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
  } = props;

  const toneStyles = getToneStyles(tone);
  const isCompleted =
    completedCount !== undefined &&
    completedCount >= memberCount &&
    memberCount > 0;
  const secondaryLine =
    subtitle ??
    `${String(memberCount)} ${memberCount === 1 ? 'node' : 'nodes'}`;
  const hasConsultAgents =
    consultAgentNames !== undefined && consultAgentNames.length > 0;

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
      <div className="space-y-0.5">
        <div className="flex items-center gap-1.5 text-xs font-semibold leading-4 text-zinc-100">
          <span
            data-testid={`turn-group-indicator-${turn.id}`}
            className={joinClassNames(
              'font-mono text-[11px] leading-4',
              isCompleted ? toneStyles.checkClass : 'text-zinc-400',
            )}
          >
            {isCompleted ? '✓' : String(turn.order_index)}
          </span>
          <span className="truncate">{turn.title}</span>
          <span
            aria-hidden="true"
            className={joinClassNames(
              'text-[10px] leading-4',
              isCompleted
                ? 'text-emerald-400'
                : active === true
                  ? toneStyles.dotClass
                  : 'text-zinc-500',
            )}
          >
            ○
          </span>
        </div>
        <p
          data-testid={`turn-group-subtitle-${turn.id}`}
          title={secondaryLine}
          className="truncate text-[11px] leading-4 text-zinc-400"
        >
          {secondaryLine}
        </p>
      </div>

      {/* Bottom Consultation Footer */}
      {hasConsultAgents ? (
        <div
          data-testid={`turn-group-consults-${turn.id}`}
          className="flex flex-wrap items-center gap-1.5 pt-2"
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
