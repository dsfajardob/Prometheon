import type { ReactElement } from 'react';
import { cn } from './classNames';
import { getLocale, translate } from './i18n';

export interface AgentFigureArtProps {
  readonly name: string;
  readonly runtimeKind?:
    | 'cli_harness'
    | 'custom_program'
    | 'asset_worker'
    | (string & {})
    | undefined;
  readonly size?: number | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

type SvgShape =
  | {
      readonly kind: 'rect';
      readonly x: number;
      readonly y: number;
      readonly width: number;
      readonly height: number;
      readonly rx?: number;
      readonly fill?: string;
      readonly fillOpacity?: number;
      readonly stroke?: string;
      readonly strokeWidth?: number;
      readonly strokeOpacity?: number;
    }
  | {
      readonly kind: 'circle';
      readonly cx: number;
      readonly cy: number;
      readonly r: number;
      readonly fill?: string;
      readonly fillOpacity?: number;
      readonly stroke?: string;
      readonly strokeWidth?: number;
      readonly strokeOpacity?: number;
      readonly strokeDasharray?: string;
    }
  | {
      readonly kind: 'line';
      readonly x1: number;
      readonly y1: number;
      readonly x2: number;
      readonly y2: number;
      readonly stroke: string;
      readonly strokeWidth?: number;
      readonly strokeOpacity?: number;
    }
  | {
      readonly kind: 'polygon';
      readonly points: string;
      readonly fill?: string;
      readonly fillOpacity?: number;
      readonly stroke?: string;
      readonly strokeWidth?: number;
      readonly strokeOpacity?: number;
    }
  | {
      readonly kind: 'path';
      readonly d: string;
      readonly fill?: string;
      readonly fillOpacity?: number;
      readonly stroke?: string;
      readonly strokeWidth?: number;
      readonly strokeOpacity?: number;
      readonly strokeLinecap?: 'round' | 'square' | 'butt';
      readonly strokeLinejoin?: 'round' | 'miter' | 'bevel';
    };

const DEFAULT_SIZE = 96;
const VIEWBOX_SIZE = 96;
const FNV1A_OFFSET = 0x811c9dc5;
const FNV1A_PRIME = 0x01000193;
const ACCENTS: readonly string[] = ['var(--primary)', 'var(--status-accent)', 'var(--foreground)'];

function fnv1a32(input: string): number {
  let hash = FNV1A_OFFSET;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, FNV1A_PRIME) >>> 0;
  }
  return hash >>> 0;
}

function sanitizeSize(size: number | undefined): number {
  if (size === undefined || !Number.isFinite(size) || size <= 0) {
    return DEFAULT_SIZE;
  }
  return Math.max(24, Math.round(size));
}

function normalizeRuntimeKind(runtimeKind: string | undefined): string {
  return runtimeKind ?? 'cli_harness';
}

function bit(hash: number, index: number): boolean {
  return ((hash >>> (index % 32)) & 1) === 1;
}

function buildCliHarnessShapes(h0: number, h1: number, accent: string): readonly SvgShape[] {
  const shapes: SvgShape[] = [
    { kind: 'path', d: 'M14 8 H82 L88 14 V82 L82 88 H14 L8 82 V14 Z', fill: 'var(--card)', stroke: 'var(--border)', strokeWidth: 1.5 },
    { kind: 'line', x1: 12, y1: 20, x2: 84, y2: 20, stroke: 'var(--border)', strokeWidth: 1 },
    { kind: 'rect', x: 15, y: 12.5, width: 8, height: 3, rx: 1, fill: accent, fillOpacity: 0.9 },
    { kind: 'rect', x: 26, y: 12.5, width: 4, height: 3, rx: 1, fill: 'var(--muted-foreground)', fillOpacity: 0.45 },
    { kind: 'rect', x: 20, y: 26, width: 56, height: 52, rx: 3, fill: 'none', stroke: 'var(--border)', strokeWidth: 1 },
    { kind: 'line', x1: 14, y1: 30, x2: 14, y2: 74, stroke: 'var(--muted-foreground)', strokeWidth: 1, strokeOpacity: 0.35 },
    { kind: 'line', x1: 82, y1: 30, x2: 82, y2: 74, stroke: 'var(--muted-foreground)', strokeWidth: 1, strokeOpacity: 0.35 },
    { kind: 'path', d: 'M34 39 L44 47 L34 55', fill: 'none', stroke: accent, strokeWidth: 2.25, strokeLinecap: 'square', strokeLinejoin: 'miter' },
    { kind: 'line', x1: 48, y1: 55, x2: 60 + (h0 % 3) * 2, y2: 55, stroke: 'var(--foreground)', strokeWidth: 2, strokeOpacity: 0.85 },
  ];
  for (let i = 0; i < 4; i += 1) {
    const active = bit(h0, i) || (i === 1 && (h0 & 0xf) === 0);
    const barW = active ? 8 + ((h1 >>> (i * 2)) & 3) * 2 : 4;
    shapes.push({
      kind: 'rect',
      x: 26 + i * 12,
      y: 65,
      width: barW,
      height: 5,
      rx: 1,
      fill: active ? accent : 'var(--muted-foreground)',
      fillOpacity: active ? 0.78 : 0.3,
    });
    if (bit(h1, i + 8)) {
      shapes.push({ kind: 'rect', x: 64, y: 31 + i * 6, width: 6, height: 3, rx: 0.5, fill: 'var(--muted-foreground)', fillOpacity: 0.45 });
    }
  }
  return shapes;
}

function buildCustomProgramShapes(h0: number, h1: number, accent: string): readonly SvgShape[] {
  const shapes: SvgShape[] = [
    { kind: 'polygon', points: '26,8 70,8 88,26 88,70 70,88 26,88 8,70 8,26', fill: 'var(--card)', stroke: 'var(--border)', strokeWidth: 1.5 },
    { kind: 'polygon', points: '31,16 65,16 80,31 80,65 65,80 31,80 16,65 16,31', fill: 'none', stroke: 'var(--muted-foreground)', strokeWidth: 1, strokeOpacity: 0.35 },
    { kind: 'line', x1: 48, y1: 12, x2: 48, y2: 26, stroke: 'var(--border)', strokeWidth: 1.25 },
    { kind: 'line', x1: 48, y1: 70, x2: 48, y2: 84, stroke: 'var(--border)', strokeWidth: 1.25 },
    { kind: 'line', x1: 12, y1: 48, x2: 26, y2: 48, stroke: 'var(--border)', strokeWidth: 1.25 },
    { kind: 'line', x1: 70, y1: 48, x2: 84, y2: 48, stroke: 'var(--border)', strokeWidth: 1.25 },
  ];
  for (let row = 0; row < 3; row += 1) {
    const left = bit(h0, row * 2);
    const mid = bit(h0, row * 2 + 1) || (row === 1 && !left);
    const cols: readonly boolean[] = [left, mid, left];
    for (let col = 0; col < 3; col += 1) {
      if (cols[col]) {
        shapes.push({
          kind: 'rect',
          x: 31 + col * 13,
          y: 31 + row * 13,
          width: 8,
          height: 8,
          rx: 1.5,
          fill: row === 1 && col === 1 ? accent : 'var(--foreground)',
          fillOpacity: row === 1 && col === 1 ? 0.92 : 0.42,
        });
      }
    }
  }
  const coreRadius = 6 + (h1 % 3) * 2;
  shapes.push({
    kind: 'polygon',
    points: `48,${48 - coreRadius} ${48 + coreRadius},48 48,${48 + coreRadius} ${48 - coreRadius},48`,
    fill: 'none',
    stroke: accent,
    strokeWidth: 1.75,
  });
  return shapes;
}

function buildAssetWorkerShapes(h0: number, h1: number, accent: string): readonly SvgShape[] {
  const outerR = 25 + (h0 % 3) * 2;
  const innerR = 14 + (h1 % 3) * 2;
  const shapes: SvgShape[] = [
    { kind: 'rect', x: 8, y: 8, width: 80, height: 80, rx: 6, fill: 'var(--card)', stroke: 'var(--border)', strokeWidth: 1.5 },
    { kind: 'path', d: 'M15 24 V15 H24 M72 15 H81 V24 M15 72 V81 H24 M72 81 H81 V72', fill: 'none', stroke: 'var(--muted-foreground)', strokeWidth: 1.5, strokeOpacity: 0.7 },
    { kind: 'circle', cx: 48, cy: 48, r: outerR, fill: 'none', stroke: 'var(--border)', strokeWidth: 1.25, strokeDasharray: '4 3' },
    { kind: 'circle', cx: 48, cy: 48, r: innerR, fill: 'none', stroke: 'var(--muted-foreground)', strokeWidth: 1, strokeOpacity: 0.55 },
    { kind: 'polygon', points: '48,30 64,39 64,57 48,66 32,57 32,39', fill: accent, fillOpacity: 0.14, stroke: accent, strokeWidth: 1.75 },
    { kind: 'line', x1: 48, y1: 30, x2: 48, y2: 48, stroke: accent, strokeWidth: 1.25, strokeOpacity: 0.8 },
    { kind: 'line', x1: 48, y1: 48, x2: 64, y2: 57, stroke: accent, strokeWidth: 1.25, strokeOpacity: 0.8 },
    { kind: 'line', x1: 48, y1: 48, x2: 32, y2: 57, stroke: accent, strokeWidth: 1.25, strokeOpacity: 0.8 },
  ];
  for (let i = 0; i < 4; i += 1) {
    if (bit(h0, i + 4)) {
      const y = 26 + i * 14;
      shapes.push({ kind: 'line', x1: 16, y1: y, x2: 22, y2: y, stroke: 'var(--foreground)', strokeWidth: 1.25, strokeOpacity: 0.55 });
      shapes.push({ kind: 'line', x1: 74, y1: y, x2: 80, y2: y, stroke: 'var(--foreground)', strokeWidth: 1.25, strokeOpacity: 0.55 });
    }
  }
  return shapes;
}

function buildFallbackKindShapes(h0: number, accent: string): readonly SvgShape[] {
  const span = 12 + (h0 % 4) * 3;
  return [
    { kind: 'polygon', points: '48,8 84,28 84,68 48,88 12,68 12,28', fill: 'var(--card)', stroke: 'var(--border)', strokeWidth: 1.5 },
    { kind: 'polygon', points: '48,18 74,33 74,63 48,78 22,63 22,33', fill: 'none', stroke: 'var(--muted-foreground)', strokeWidth: 1, strokeOpacity: 0.45 },
    { kind: 'rect', x: 48 - span, y: 48 - span, width: span * 2, height: span * 2, rx: 3, fill: accent, fillOpacity: 0.16, stroke: accent, strokeWidth: 1.5 },
    { kind: 'circle', cx: 48, cy: 48, r: 4, fill: accent },
  ];
}

function buildFigureShapes(name: string, runtimeKind: string): readonly SvgShape[] {
  const seed = `${name}:${runtimeKind}`;
  const h0 = fnv1a32(`${seed}:0`);
  const h1 = fnv1a32(`${seed}:1`);
  const accent = ACCENTS[h0 % ACCENTS.length] ?? 'var(--primary)';
  if (runtimeKind === 'cli_harness') {
    return buildCliHarnessShapes(h0, h1, accent);
  }
  if (runtimeKind === 'custom_program') {
    return buildCustomProgramShapes(h0, h1, accent);
  }
  if (runtimeKind === 'asset_worker') {
    return buildAssetWorkerShapes(h0, h1, accent);
  }
  return buildFallbackKindShapes(h0, accent);
}

function escapeXml(value: string): string {
  return value
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&apos;');
}

function formatAttrs(entries: readonly (readonly [string, string | number | undefined])[]): string {
  return entries
    .filter((entry): entry is readonly [string, string | number] => entry[1] !== undefined)
    .map(([key, val]) => `${key}="${escapeXml(String(val))}"`)
    .join(' ');
}

function serializeShape(shape: SvgShape): string {
  switch (shape.kind) {
    case 'rect':
      return `<rect ${formatAttrs([['x', shape.x], ['y', shape.y], ['width', shape.width], ['height', shape.height], ['rx', shape.rx], ['fill', shape.fill], ['fill-opacity', shape.fillOpacity], ['stroke', shape.stroke], ['stroke-width', shape.strokeWidth], ['stroke-opacity', shape.strokeOpacity]])} />`;
    case 'circle':
      return `<circle ${formatAttrs([['cx', shape.cx], ['cy', shape.cy], ['r', shape.r], ['fill', shape.fill], ['fill-opacity', shape.fillOpacity], ['stroke', shape.stroke], ['stroke-width', shape.strokeWidth], ['stroke-opacity', shape.strokeOpacity], ['stroke-dasharray', shape.strokeDasharray]])} />`;
    case 'line':
      return `<line ${formatAttrs([['x1', shape.x1], ['y1', shape.y1], ['x2', shape.x2], ['y2', shape.y2], ['stroke', shape.stroke], ['stroke-width', shape.strokeWidth], ['stroke-opacity', shape.strokeOpacity]])} />`;
    case 'polygon':
      return `<polygon ${formatAttrs([['points', shape.points], ['fill', shape.fill], ['fill-opacity', shape.fillOpacity], ['stroke', shape.stroke], ['stroke-width', shape.strokeWidth], ['stroke-opacity', shape.strokeOpacity]])} />`;
    case 'path':
      return `<path ${formatAttrs([['d', shape.d], ['fill', shape.fill], ['fill-opacity', shape.fillOpacity], ['stroke', shape.stroke], ['stroke-width', shape.strokeWidth], ['stroke-opacity', shape.strokeOpacity], ['stroke-linecap', shape.strokeLinecap], ['stroke-linejoin', shape.strokeLinejoin]])} />`;
    default: {
      const exhaustive: never = shape;
      return exhaustive;
    }
  }
}

function renderShape(shape: SvgShape, index: number): ReactElement {
  const key = `${shape.kind}-${String(index)}`;
  switch (shape.kind) {
    case 'rect':
      return <rect key={key} x={shape.x} y={shape.y} width={shape.width} height={shape.height} rx={shape.rx} fill={shape.fill} fillOpacity={shape.fillOpacity} stroke={shape.stroke} strokeWidth={shape.strokeWidth} strokeOpacity={shape.strokeOpacity} />;
    case 'circle':
      return <circle key={key} cx={shape.cx} cy={shape.cy} r={shape.r} fill={shape.fill} fillOpacity={shape.fillOpacity} stroke={shape.stroke} strokeWidth={shape.strokeWidth} strokeOpacity={shape.strokeOpacity} strokeDasharray={shape.strokeDasharray} />;
    case 'line':
      return <line key={key} x1={shape.x1} y1={shape.y1} x2={shape.x2} y2={shape.y2} stroke={shape.stroke} strokeWidth={shape.strokeWidth} strokeOpacity={shape.strokeOpacity} />;
    case 'polygon':
      return <polygon key={key} points={shape.points} fill={shape.fill} fillOpacity={shape.fillOpacity} stroke={shape.stroke} strokeWidth={shape.strokeWidth} strokeOpacity={shape.strokeOpacity} />;
    case 'path':
      return <path key={key} d={shape.d} fill={shape.fill} fillOpacity={shape.fillOpacity} stroke={shape.stroke} strokeWidth={shape.strokeWidth} strokeOpacity={shape.strokeOpacity} strokeLinecap={shape.strokeLinecap} strokeLinejoin={shape.strokeLinejoin} />;
    default: {
      const exhaustive: never = shape;
      return exhaustive;
    }
  }
}

function figureLabel(name: string): string {
  const named = name.trim();
  return named.length > 0 ? translate(getLocale(), 'ui.agentFigure.named', { name: named }) : translate(getLocale(), 'ui.agentFigure.unnamed');
}

export function serializeAgentFigureSvg(opts: {
  readonly name: string;
  readonly runtimeKind?: string | undefined;
  readonly size?: number | undefined;
}): string {
  const safeSize = sanitizeSize(opts.size);
  const normalizedKind = normalizeRuntimeKind(opts.runtimeKind);
  const label = figureLabel(opts.name);
  const shapes = buildFigureShapes(opts.name, normalizedKind).map(serializeShape).join('');
  return `<svg xmlns="http://www.w3.org/2000/svg" role="img" aria-label="${escapeXml(label)}" width="${String(safeSize)}" height="${String(safeSize)}" viewBox="0 0 ${String(VIEWBOX_SIZE)} ${String(VIEWBOX_SIZE)}" data-runtime-kind="${escapeXml(normalizedKind)}">${shapes}</svg>`;
}

export function AgentFigureArt(props: AgentFigureArtProps): ReactElement {
  const { name, runtimeKind, size, className, testId } = props;
  const safeSize = sanitizeSize(size);
  const normalizedKind = normalizeRuntimeKind(runtimeKind);
  const label = figureLabel(name);
  const shapes = buildFigureShapes(name, normalizedKind);

  return (
    <svg
      role="img"
      aria-label={label}
      data-testid={testId ?? 'agent-figure-art'}
      data-runtime-kind={normalizedKind}
      width={safeSize}
      height={safeSize}
      viewBox={`0 0 ${String(VIEWBOX_SIZE)} ${String(VIEWBOX_SIZE)}`}
      className={cn('shrink-0', className)}
    >
      {shapes.map(renderShape)}
    </svg>
  );
}
