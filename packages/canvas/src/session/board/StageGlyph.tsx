import type { ReactElement } from 'react';
import type { BoardColumn } from '@prometheon/contracts';
import { cn } from '@prometheon/ui';
import type { BoardTone } from './types';

/**
 * One family of circles, one shape per stage: the shape says how far a card has come, the tone
 * (colour) says who acts now. A dashed ring waits, a ring is chosen for the round, the ring fills
 * a quarter, a half, three quarters, and a filled disc carries a check (done) or a bar (blocked).
 */
export type StageShape = 'dashed' | 'ring' | 'quarter' | 'half' | 'three_quarters' | 'check' | 'bar';

/** The shape of a stage; a Backlog card chosen for this round is a plain ring. */
export function stageShapeOf(column: BoardColumn, chosenForRound: boolean): StageShape {
  switch (column) {
    case 'Backlog': return chosenForRound ? 'ring' : 'dashed';
    case 'InProgress': return 'quarter';
    case 'ToTest': return 'half';
    case 'HumanReview': return 'three_quarters';
    case 'Done': return 'check';
    case 'Blocked': return 'bar';
    default: return column satisfies never;
  }
}

/** A stage's own tone (the column header's glyph); a card's glyph takes its light's tone instead. */
export const STAGE_TONE: Readonly<Record<BoardColumn, BoardTone>> = {
  Backlog: 'idle',
  InProgress: 'running',
  ToTest: 'running',
  HumanReview: 'warning',
  Done: 'success',
  Blocked: 'error',
};

/** The glyph's colour: the status colour itself, as the other status glyphs use. */
const TONE_CLASS: Readonly<Record<BoardTone, string>> = {
  idle: 'text-status-idle-glyph',
  running: 'text-status-running-glyph',
  success: 'text-status-success-glyph',
  warning: 'text-status-warning-glyph',
  error: 'text-status-error-glyph',
};

/** 14 px beside a column title, 16 px on a card. */
export type StageGlyphSize = 'header' | 'card';
const SIZE_CLASS: Readonly<Record<StageGlyphSize, string>> = { header: 'size-3.5', card: 'size-4' };

/** The pie wedges, r = 3.25 from 12 o'clock, clockwise. */
const WEDGE: Readonly<Record<'quarter' | 'half' | 'three_quarters', string>> = {
  quarter: 'M8 8 V4.75 A3.25 3.25 0 0 1 11.25 8 Z',
  half: 'M8 8 V4.75 A3.25 3.25 0 0 1 8 11.25 Z',
  three_quarters: 'M8 8 V4.75 A3.25 3.25 0 1 1 4.75 8 Z',
};

const RING = { cx: 8, cy: 8, r: 5.25, fill: 'none', stroke: 'currentColor', strokeWidth: 1.5 } as const;
/** The mark on a disc is cut out in the page's own colour. */
const MARK = { fill: 'none', stroke: 'var(--background)', strokeWidth: 1.5, strokeLinecap: 'round', strokeLinejoin: 'round' } as const;

function Shape(props: { readonly shape: StageShape }): ReactElement {
  switch (props.shape) {
    case 'dashed':
      return <circle {...RING} strokeDasharray="1.6 1.7" strokeLinecap="round" />;
    case 'ring':
      return <circle {...RING} />;
    case 'quarter':
    case 'half':
    case 'three_quarters':
      return (
        <>
          <circle {...RING} />
          <path d={WEDGE[props.shape]} fill="currentColor" />
        </>
      );
    case 'check':
      return (
        <>
          <circle cx={8} cy={8} r={6} fill="currentColor" />
          <path d="M5.2 8.2 7.1 10.1 10.8 6.1" {...MARK} />
        </>
      );
    case 'bar':
      return (
        <>
          <circle cx={8} cy={8} r={6} fill="currentColor" />
          <path d="M5.2 8 H10.8" {...MARK} />
        </>
      );
    default:
      return props.shape satisfies never;
  }
}

export interface StageGlyphProps {
  readonly column: BoardColumn;
  /** A Backlog card chosen for this round draws a plain ring. */
  readonly chosenForRound?: boolean;
  /** Defaults to the stage's own tone (`STAGE_TONE`). */
  readonly tone?: BoardTone;
  /** Worked on now: a quarter arc turns around the shape (still under reduced motion). */
  readonly live?: boolean;
  /** Read out and shown on hover; without one the glyph is decoration (the words sit beside it). */
  readonly label?: string;
  readonly size?: StageGlyphSize;
  readonly testId?: string;
  readonly className?: string;
}

/**
 * A stage's glyph, drawn in `currentColor` from the tone's status colour. Not a theme part: no
 * pack animates or glows it. Only the live arc moves, and the global reduced-motion rules stop it.
 */
export function StageGlyph(props: StageGlyphProps): ReactElement {
  const shape = stageShapeOf(props.column, props.chosenForRound === true);
  const tone = props.tone ?? STAGE_TONE[props.column];
  const live = props.live === true;
  const label = props.label ?? null;
  return (
    <span
      data-testid={props.testId}
      data-shape={shape}
      data-tone={tone}
      data-live={live ? 'true' : undefined}
      {...(label === null ? { 'aria-hidden': true } : { role: 'img', 'aria-label': label, title: label })}
      className={cn('inline-flex shrink-0', SIZE_CLASS[props.size ?? 'card'], TONE_CLASS[tone], props.className)}
    >
      <svg viewBox="0 0 16 16" aria-hidden="true" focusable="false" className="size-full overflow-visible">
        <Shape shape={shape} />
        {live ? (
          <circle
            data-live-arc="true"
            cx={8}
            cy={8}
            r={7.25}
            fill="none"
            stroke="currentColor"
            strokeWidth={1}
            strokeLinecap="round"
            strokeDasharray="11.4 34.2"
            className="origin-center animate-[spin_1.4s_linear_infinite] [transform-box:view-box]"
          />
        ) : null}
      </svg>
    </span>
  );
}
