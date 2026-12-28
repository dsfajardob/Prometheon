import type { ReactElement } from 'react';
import type { ThemeSlotValues } from '@prometheon/contracts';
import { cn } from '../classNames';
import { part, useThemeSlot } from '../theming';

/** Maximum number of discrete cells drawn before falling back to a continuous bar (build plan §B.1). */
export const MAX_SEGMENTS: number = 24;

export type SegmentState = 'ran' | 'current' | 'pending';
export type SegmentsVariant = ThemeSlotValues['meter.turns'];

export interface SegmentsProps {
  /** Total turns or rounds. Values `<= 0` or `> 24` fall back to the continuous bar. */
  readonly total: number;
  readonly completed: number;
  readonly currentIndex?: number | undefined;
  readonly cells?: readonly SegmentState[] | undefined;
  readonly role?: 'progressbar' | 'meter' | undefined;
  readonly ariaLabel: string;
  readonly valueNow?: number | undefined;
  readonly valueMax?: number | undefined;
  readonly valueText?: string | undefined;
  readonly progressPercent?: number | undefined;
  readonly variant?: SegmentsVariant | undefined;
  readonly fillClassName?: string | undefined;
  readonly currentClassName?: string | undefined;
  readonly emptyClassName?: string | undefined;
  readonly trackClassName?: string | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly as?: 'div' | 'span' | undefined;
}

const clampPercent = (v: number): number => (Number.isFinite(v) ? Math.max(0, Math.min(100, v)) : 0);

function resolveCells(
  total: number,
  completed: number,
  currentIndex: number | undefined,
  explicit: readonly SegmentState[] | undefined,
): readonly SegmentState[] {
  if (explicit !== undefined && explicit.length === total) return explicit;
  const done = Math.max(0, Math.min(total, Math.floor(completed)));
  const out: SegmentState[] = [];
  for (let i = 0; i < total; i += 1) {
    out.push(currentIndex !== undefined && i === currentIndex ? 'current' : i < done ? 'ran' : 'pending');
  }
  return out;
}

/** Turn and round progress meter switching between `bar` and up to 24 `segments` via `meter.turns`. */
export function Segments(props: SegmentsProps): ReactElement {
  const {
    total, completed, currentIndex, cells: explicitCells, role = 'progressbar',
    ariaLabel, valueNow, valueMax, valueText, progressPercent, variant: variantProp,
    fillClassName = 'bg-status-running', currentClassName, emptyClassName = 'bg-muted-foreground/20',
    trackClassName = 'bg-muted', className, testId, as = 'div',
  } = props;

  const slotVariant = useThemeSlot('meter.turns');
  const requestedVariant = variantProp ?? slotVariant;
  const safeTotal = Number.isFinite(total) && total > 0 ? Math.floor(total) : 0;
  const showSegments = requestedVariant === 'segments' && safeTotal >= 1 && safeTotal <= MAX_SEGMENTS;
  const ariaMax = valueMax ?? safeTotal;
  const ariaNow = valueNow ?? Math.max(0, Math.min(ariaMax, Math.floor(completed)));
  const pct = progressPercent !== undefined
    ? clampPercent(progressPercent)
    : safeTotal > 0 ? clampPercent((completed / safeTotal) * 100) : 0;

  const Tag = as;
  const commonProps = {
    ...part('segments'),
    role,
    'aria-label': ariaLabel,
    'aria-valuemin': 0,
    'aria-valuemax': ariaMax,
    'aria-valuenow': ariaNow,
    ...(valueText !== undefined ? { 'aria-valuetext': valueText } : {}),
    ...(testId !== undefined ? { 'data-testid': testId } : {}),
  };

  if (showSegments) {
    const activeClass = currentClassName ?? fillClassName;
    return (
      <Tag {...commonProps} data-segments-mode="segments" className={cn(as === 'span' ? 'inline-flex' : 'flex', 'items-center gap-0.5 rounded-full', className)}>
        {resolveCells(safeTotal, completed, currentIndex, explicitCells).map((cell, index) => (
          <Tag
            key={index}
            {...part('segment', { state: { ran: cell === 'ran', current: cell === 'current' } })}
            className={cn(
              'block h-full min-w-0 flex-1 rounded-full transition-colors duration-200',
              cell === 'current' ? activeClass : cell === 'ran' ? fillClassName : emptyClassName,
            )}
          />
        ))}
      </Tag>
    );
  }

  return (
    <Tag {...commonProps} data-segments-mode="bar" className={cn(as === 'span' ? 'inline-block' : 'block', 'overflow-hidden rounded-full', trackClassName, className)}>
      <Tag {...part('meter-fill', { variant: 'bar' })} className={cn('block h-full rounded-full', fillClassName)} style={{ width: `${String(pct)}%` }} />
    </Tag>
  );
}
