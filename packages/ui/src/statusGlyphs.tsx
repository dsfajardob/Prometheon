import type { ReactElement } from 'react';
import type { ThemePartStatus, ThemePartVariant } from '@prometheon/contracts';
import { cn } from './classNames';
import { part } from './theming/part';
import type { PartAttributes } from './theming/part';
import type { ThemeEffectsLevel } from './theming/runtime';

/** One geometric shape per state, so a state reads without its color. */
export type StatusShape =
  | 'running'
  | 'done'
  | 'waiting'
  | 'blocked'
  | 'failed'
  | 'skipped'
  | 'stuck'
  | 'idle';

/** Host-drawn status glyph family from the theme contract (`status.glyph`). */
export type StatusGlyphFamily = ThemePartVariant<'status-glyph'>;

export const STATUS_GLYPH_FAMILIES: readonly StatusGlyphFamily[] = ['dot', 'mark', 'lamp', 'block'];

export const STATUS_SHAPES: readonly StatusShape[] = [
  'idle',
  'waiting',
  'skipped',
  'running',
  'blocked',
  'stuck',
  'done',
  'failed',
];

const DOT_STROKE = {
  fill: 'none',
  stroke: 'currentColor',
  strokeWidth: 2,
  strokeLinecap: 'round',
  strokeLinejoin: 'round',
} as const;

const MARK_STROKE = {
  fill: 'none',
  stroke: 'currentColor',
  strokeWidth: 1.5,
  strokeLinecap: 'round',
  strokeLinejoin: 'round',
} as const;

/** Maps a host `StatusShape` to the contract's five-way run status (`statuses`). */
export function statusShapeToStatus(shape: StatusShape): ThemePartStatus<'status-glyph'> {
  switch (shape) {
    case 'idle':
    case 'waiting':
    case 'skipped':
      return 'idle';
    case 'running':
      return 'running';
    case 'blocked':
    case 'stuck':
      return 'blocked';
    case 'done':
      return 'done';
    case 'failed':
      return 'failed';
    default:
      return shape satisfies never;
  }
}

/** Semantic color class for a status shape, in the status color itself (`text-status-*-glyph`), not
 *  the darker color of status words; only `running` pulses, and stops under reduced effects. */
export function statusGlyphColorClass(
  shape: StatusShape,
  effectsLevel: ThemeEffectsLevel = 'full',
): string {
  switch (shape) {
    case 'running':
      return effectsLevel === 'reduced' ? 'text-status-running-glyph' : 'text-status-running-glyph animate-pulse';
    case 'done':
      return 'text-status-success-glyph';
    case 'failed':
      return 'text-status-error-glyph';
    case 'blocked':
    case 'stuck':
      return 'text-status-warning-glyph';
    case 'waiting':
    case 'skipped':
    case 'idle':
      return 'text-status-idle-glyph';
    default:
      return shape satisfies never;
  }
}

/** Keeps today's 10px box for `dot` and gives the richer families a crisp 12px grid. */
export function statusGlyphSizeClass(family: StatusGlyphFamily): string {
  switch (family) {
    case 'dot':
      return 'size-2.5';
    case 'mark':
    case 'lamp':
    case 'block':
      return 'size-3';
    default:
      return family satisfies never;
  }
}

/** Whether a `lamp` glyph is illuminated and emits a halo under full effects. */
export function isLampLit(shape: StatusShape): boolean {
  switch (shape) {
    case 'running':
    case 'done':
    case 'blocked':
    case 'stuck':
    case 'failed':
      return true;
    case 'idle':
    case 'waiting':
    case 'skipped':
      return false;
    default:
      return shape satisfies never;
  }
}

function renderDotArt(shape: StatusShape): ReactElement {
  switch (shape) {
    case 'running':
      return <circle cx={6} cy={6} r={5} fill="currentColor" />;
    case 'done':
      return <path d="M2 6.5 4.8 9.2 10 3" {...DOT_STROKE} />;
    case 'waiting':
      return (
        <>
          <circle cx={6} cy={6} r={4.5} {...DOT_STROKE} strokeWidth={1.5} />
          <path d="M6 1.5a4.5 4.5 0 0 0 0 9Z" fill="currentColor" />
        </>
      );
    case 'blocked':
      return <rect x={1.5} y={1.5} width={9} height={9} rx={1.5} fill="currentColor" />;
    case 'failed':
      return <path d="M2.5 2.5 9.5 9.5M9.5 2.5 2.5 9.5" {...DOT_STROKE} />;
    case 'skipped':
      return <rect x={1.5} y={5} width={9} height={2} rx={1} fill="currentColor" />;
    case 'stuck':
      return <path d="M6 1.2 11 10.5H1Z" fill="currentColor" />;
    case 'idle':
      return <circle cx={6} cy={6} r={4.25} {...DOT_STROKE} strokeWidth={1.5} />;
    default:
      return shape satisfies never;
  }
}

function renderMarkArt(shape: StatusShape): ReactElement {
  switch (shape) {
    case 'running':
      return (
        <>
          <path d="M6 1.6a4.4 4.4 0 1 1-4.1 2.8" {...MARK_STROKE} />
          <path d="M1.9 1.9v2.7h2.7" {...MARK_STROKE} strokeWidth={1.35} />
        </>
      );
    case 'done':
      return <path d="M1.6 6.7Q3.4 8.5 4.7 9.8Q7.1 5.5 10.5 2.2" {...MARK_STROKE} strokeWidth={1.9} />;
    case 'waiting':
      return (
        <>
          <path d="M2.8 1.9h6.4M2.8 10.1h6.4" {...MARK_STROKE} strokeWidth={1.35} />
          <path d="M3.5 2.1 6 5.9 8.5 2.1M3.5 9.9 6 6.1 8.5 9.9" {...MARK_STROKE} strokeWidth={1.25} />
        </>
      );
    case 'blocked':
      return (
        <>
          <path d="M6 1.3 10.7 6 6 10.7 1.3 6Z" {...MARK_STROKE} strokeWidth={1.35} />
          <path d="M3.7 3.7 8.3 8.3" {...MARK_STROKE} strokeWidth={1.35} />
        </>
      );
    case 'failed':
      return <path d="M2.2 2.4Q5.9 5.9 9.7 9.8M9.8 2.2Q6.1 6.1 2.3 9.7" {...MARK_STROKE} strokeWidth={1.85} />;
    case 'skipped':
      return <path d="M1.6 6.9Q5.8 5.2 10.4 5.9" {...MARK_STROKE} strokeWidth={1.8} />;
    case 'stuck':
      return (
        <>
          <path d="M6 1.4 10.8 10.2H1.2Z" {...MARK_STROKE} strokeWidth={1.3} />
          <path d="M6 4.4v2.6" {...MARK_STROKE} strokeWidth={1.4} />
          <circle cx={6} cy={8.6} r={0.7} fill="currentColor" />
        </>
      );
    case 'idle':
      return <path d="M8.9 2.7a4.3 4.3 0 1 0 1.4 4.4" {...MARK_STROKE} strokeWidth={1.35} strokeDasharray="3 2" />;
    default:
      return shape satisfies never;
  }
}

function renderLampArt(shape: StatusShape, effectsLevel: ThemeEffectsLevel): ReactElement {
  const glow = effectsLevel === 'full' && isLampLit(shape);
  switch (shape) {
    case 'running':
      return (
        <>
          {glow ? <circle data-lamp-glow="on" cx={6} cy={6} r={5.7} fill="currentColor" fillOpacity={0.28} /> : null}
          <circle cx={6} cy={6} r={4.3} fill="currentColor" />
          <circle cx={6} cy={6} r={4.3} fill="none" strokeWidth={1} className="stroke-foreground/55" />
          <circle cx={4.8} cy={4.7} r={0.95} className="fill-background/75" />
        </>
      );
    case 'done':
      return (
        <>
          {glow ? <polygon data-lamp-glow="on" points="6,0.4 11,3.2 11,8.8 6,11.6 1,8.8 1,3.2" fill="currentColor" fillOpacity={0.24} /> : null}
          <polygon points="6,1.6 9.8,3.8 9.8,8.2 6,10.4 2.2,8.2 2.2,3.8" fill="currentColor" />
          <polygon points="6,1.6 9.8,3.8 9.8,8.2 6,10.4 2.2,8.2 2.2,3.8" fill="none" strokeWidth={1} className="stroke-foreground/55" />
          <path d="M4.2 6.2 5.5 7.5 8 4.6" fill="none" strokeWidth={1.25} strokeLinecap="round" strokeLinejoin="round" className="stroke-background/85" />
        </>
      );
    case 'waiting':
      return (
        <>
          <circle cx={6} cy={6} r={4.2} className="fill-background stroke-foreground/55" strokeWidth={1} />
          <path d="M2.2 6a3.8 3.8 0 0 0 7.6 0Z" fill="currentColor" />
          <line x1={2.1} y1={6} x2={9.9} y2={6} strokeWidth={1} className="stroke-foreground/55" />
        </>
      );
    case 'blocked':
      return (
        <>
          {glow ? <rect data-lamp-glow="on" x={0.7} y={0.7} width={10.6} height={10.6} rx={2.2} fill="currentColor" fillOpacity={0.24} /> : null}
          <rect x={1.8} y={1.8} width={8.4} height={8.4} rx={1.4} fill="currentColor" />
          <rect x={1.8} y={1.8} width={8.4} height={8.4} rx={1.4} fill="none" strokeWidth={1} className="stroke-foreground/55" />
          <rect x={4.3} y={4} width={1.2} height={4} rx={0.4} className="fill-background/85" />
          <rect x={6.5} y={4} width={1.2} height={4} rx={0.4} className="fill-background/85" />
        </>
      );
    case 'failed':
      return (
        <>
          {glow ? <polygon data-lamp-glow="on" points="6,0.3 11.7,6 6,11.7 0.3,6" fill="currentColor" fillOpacity={0.26} /> : null}
          <polygon points="6,1.5 10.5,6 6,10.5 1.5,6" fill="currentColor" />
          <polygon points="6,1.5 10.5,6 6,10.5 1.5,6" fill="none" strokeWidth={1} className="stroke-foreground/55" />
          <path d="M4.4 4.4 7.6 7.6M7.6 4.4 4.4 7.6" fill="none" strokeWidth={1.2} strokeLinecap="round" className="stroke-background/85" />
        </>
      );
    case 'skipped':
      return (
        <>
          <rect x={1.4} y={4.2} width={9.2} height={3.6} rx={1.8} className="fill-background stroke-foreground/55" strokeWidth={1} />
          <line x1={3.4} y1={6} x2={8.6} y2={6} stroke="currentColor" strokeWidth={1.4} strokeLinecap="round" />
        </>
      );
    case 'stuck':
      return (
        <>
          {glow ? <polygon data-lamp-glow="on" points="6,0.4 11.6,10.8 0.4,10.8" fill="currentColor" fillOpacity={0.24} /> : null}
          <polygon points="6,1.8 10.5,9.9 1.5,9.9" fill="currentColor" />
          <polygon points="6,1.8 10.5,9.9 1.5,9.9" fill="none" strokeWidth={1} className="stroke-foreground/55" />
          <rect x={5.4} y={4.5} width={1.2} height={2.5} rx={0.4} className="fill-background/85" />
          <circle cx={6} cy={8.2} r={0.65} className="fill-background/85" />
        </>
      );
    case 'idle':
      return (
        <>
          <circle cx={6} cy={6} r={4.2} className="fill-background stroke-foreground/55" strokeWidth={1} />
          <circle cx={6} cy={6} r={1.8} fill="none" stroke="currentColor" strokeWidth={1.2} strokeOpacity={0.75} />
        </>
      );
    default:
      return shape satisfies never;
  }
}

function renderBlockArt(shape: StatusShape): ReactElement {
  switch (shape) {
    case 'running':
      return (
        <g shapeRendering="crispEdges" fill="currentColor">
          <rect x={4} y={1} width={4} height={2} />
          <rect x={2} y={3} width={8} height={2} />
          <rect x={1} y={5} width={10} height={2} />
          <rect x={2} y={7} width={8} height={2} />
          <rect x={4} y={9} width={4} height={2} />
        </g>
      );
    case 'done':
      return (
        <g shapeRendering="crispEdges" fill="currentColor">
          <rect x={1} y={6} width={2} height={2} />
          <rect x={3} y={8} width={2} height={2} />
          <rect x={5} y={6} width={2} height={2} />
          <rect x={7} y={4} width={2} height={2} />
          <rect x={9} y={2} width={2} height={2} />
        </g>
      );
    case 'waiting':
      return (
        <g shapeRendering="crispEdges" fill="currentColor">
          <rect x={2} y={1} width={8} height={2} />
          <rect x={3} y={3} width={6} height={2} />
          <rect x={5} y={5} width={2} height={2} />
          <rect x={3} y={7} width={2} height={2} />
          <rect x={7} y={7} width={2} height={2} />
          <rect x={2} y={9} width={8} height={2} />
        </g>
      );
    case 'blocked':
      return (
        <g shapeRendering="crispEdges" fill="currentColor">
          <rect x={1} y={1} width={10} height={2} />
          <rect x={1} y={9} width={10} height={2} />
          <rect x={1} y={3} width={2} height={6} />
          <rect x={9} y={3} width={2} height={6} />
          <rect x={4} y={4} width={4} height={4} />
        </g>
      );
    case 'failed':
      return (
        <g shapeRendering="crispEdges" fill="currentColor">
          <rect x={1} y={1} width={2} height={2} />
          <rect x={9} y={1} width={2} height={2} />
          <rect x={3} y={3} width={2} height={2} />
          <rect x={7} y={3} width={2} height={2} />
          <rect x={5} y={5} width={2} height={2} />
          <rect x={3} y={7} width={2} height={2} />
          <rect x={7} y={7} width={2} height={2} />
          <rect x={1} y={9} width={2} height={2} />
          <rect x={9} y={9} width={2} height={2} />
        </g>
      );
    case 'skipped':
      return (
        <g shapeRendering="crispEdges" fill="currentColor">
          <rect x={1} y={5} width={4} height={2} />
          <rect x={7} y={5} width={4} height={2} />
        </g>
      );
    case 'stuck':
      return (
        <g shapeRendering="crispEdges" fill="currentColor">
          <rect x={5} y={1} width={2} height={2} />
          <rect x={4} y={3} width={4} height={2} />
          <rect x={3} y={5} width={6} height={2} />
          <rect x={2} y={7} width={8} height={2} />
          <rect x={1} y={9} width={10} height={2} />
        </g>
      );
    case 'idle':
      return (
        <g shapeRendering="crispEdges" fill="currentColor">
          <rect x={2} y={2} width={8} height={2} />
          <rect x={2} y={8} width={8} height={2} />
          <rect x={2} y={4} width={2} height={4} />
          <rect x={8} y={4} width={2} height={4} />
        </g>
      );
    default:
      return shape satisfies never;
  }
}

/** Renders the inner SVG artwork for a status glyph family and shape. */
export function renderStatusGlyphArt(
  family: StatusGlyphFamily,
  shape: StatusShape,
  effectsLevel: ThemeEffectsLevel = 'full',
): ReactElement {
  switch (family) {
    case 'dot':
      return renderDotArt(shape);
    case 'mark':
      return renderMarkArt(shape);
    case 'lamp':
      return renderLampArt(shape, effectsLevel);
    case 'block':
      return renderBlockArt(shape);
    default:
      return family satisfies never;
  }
}

export interface StatusGlyphProps {
  readonly family: StatusGlyphFamily;
  readonly shape: StatusShape;
  readonly effectsLevel?: ThemeEffectsLevel | undefined;
  readonly partAttrs?: PartAttributes<'status-glyph'> | undefined;
  readonly colorClass?: string | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** Explicit-family status glyph renderer used by `StatusIndicator`, quota badges, and the specimen. */
export function StatusGlyph(props: StatusGlyphProps): ReactElement {
  const {
    family,
    shape,
    effectsLevel = 'full',
    partAttrs,
    colorClass,
    className,
    testId,
  } = props;
  const resolvedPart = partAttrs ?? part('status-glyph', { variant: family, status: statusShapeToStatus(shape) });
  const lampGlowOn = family === 'lamp' && effectsLevel === 'full' && isLampLit(shape);

  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 12 12"
      {...resolvedPart}
      data-shape={shape}
      {...(family === 'lamp' ? { 'data-lamp-glow': lampGlowOn ? 'on' : 'off' } : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        statusGlyphSizeClass(family),
        'shrink-0',
        colorClass ?? statusGlyphColorClass(shape, effectsLevel),
        className,
      )}
    >
      {renderStatusGlyphArt(family, shape, effectsLevel)}
    </svg>
  );
}
